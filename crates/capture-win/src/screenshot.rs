use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder};
use protocol::ScreenshotEntry;
use uuid::Uuid;

use crate::recorder::{format_local_timestamp_display, format_local_timestamp_stem};
use crate::video::{PixelFormat, VideoFrame};

const DEFAULT_SCREENSHOTS_DIR: &str = "screenshots";

/// Converts BT.709 limited-range NV12 (`Y: 16..235`, `Cb/Cr: 16..240`) into tightly packed RGBA8.
/// Matches `video_nv12.wgsl` and is the inverse of `recorder::pixels_to_nv12`.
pub fn nv12_to_rgba8(nv12: &[u8], width: u32, height: u32) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let y_len = w * h;
    let uv_w = w / 2;
    let uv_h = h / 2;
    let mut out = vec![0u8; y_len * 4];
    if w == 0 || h == 0 || nv12.len() < y_len + uv_w * uv_h * 2 {
        return out;
    }

    for y in 0..h {
        let uv_y = (y / 2).min(uv_h.saturating_sub(1));
        let uv_row = y_len + uv_y * uv_w * 2;
        let y_row = y * w;
        let out_row = y * w * 4;
        for x in 0..w {
            let uv_x = (x / 2).min(uv_w.saturating_sub(1));
            let y_raw = nv12[y_row + x] as f32;
            let u_raw = nv12[uv_row + uv_x * 2] as f32;
            let v_raw = nv12[uv_row + uv_x * 2 + 1] as f32;

            let luma = ((y_raw - 16.0) * (255.0 / 219.0)).max(0.0);
            let u = (u_raw - 128.0) * (255.0 / 224.0);
            let v = (v_raw - 128.0) * (255.0 / 224.0);

            let r = (luma + 1.5748 * v).round().clamp(0.0, 255.0) as u8;
            let g = (luma - 0.1873 * u - 0.4681 * v).round().clamp(0.0, 255.0) as u8;
            let b = (luma + 1.8556 * u).round().clamp(0.0, 255.0) as u8;

            let p = out_row + x * 4;
            out[p] = r;
            out[p + 1] = g;
            out[p + 2] = b;
            out[p + 3] = 255;
        }
    }
    out
}

pub fn frame_to_rgba8(frame: &VideoFrame) -> Option<(u32, u32, Vec<u8>)> {
    if frame.width == 0 || frame.height == 0 {
        return None;
    }
    match frame.format {
        PixelFormat::Rgba8 => {
            let expected = (frame.width as usize) * (frame.height as usize) * 4;
            if frame.data.len() < expected {
                return None;
            }
            Some((frame.width, frame.height, frame.data[..expected].to_vec()))
        }
        PixelFormat::Nv12 => {
            let expected = (frame.width as usize) * (frame.height as usize) * 3 / 2;
            if frame.data.len() < expected {
                return None;
            }
            Some((
                frame.width,
                frame.height,
                nv12_to_rgba8(&frame.data, frame.width, frame.height),
            ))
        }
    }
}

pub fn encode_rgba8_to_png(width: u32, height: u32, rgba: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut png = Vec::with_capacity((width * height) as usize);
    let enc = PngEncoder::new(BufWriter::new(&mut png));
    enc.write_image(rgba, width, height, ExtendedColorType::Rgba8)?;
    Ok(png)
}

fn effective_dir(dir: &Path) -> &Path {
    if dir.as_os_str().is_empty() {
        Path::new(DEFAULT_SCREENSHOTS_DIR)
    } else {
        dir
    }
}

fn unique_shot_path(dir: &Path, stem: &str) -> (String, PathBuf) {
    let first_name = format!("shot_{stem}.png");
    let first_path = dir.join(&first_name);
    if !first_path.exists() {
        return (first_name, first_path);
    }
    for n in 2..=999 {
        let name = format!("shot_{stem}_{n}.png");
        let path = dir.join(&name);
        if !path.exists() {
            return (name, path);
        }
    }
    let fallback = format!("shot_{stem}_{}.png", Uuid::new_v4().simple());
    let path = dir.join(&fallback);
    (fallback, path)
}

/// Saves a clean (pre-overlay) capture-card frame as PNG and returns `(entry, rgba, png_bytes)`.
pub fn save_clean_screenshot(
    frame: &VideoFrame,
    screenshots_dir: &Path,
) -> anyhow::Result<(ScreenshotEntry, Vec<u8>, Vec<u8>)> {
    let (width, height, rgba) =
        frame_to_rgba8(frame).ok_or_else(|| anyhow::anyhow!("Invalid or empty video frame"))?;
    let png_bytes = encode_rgba8_to_png(width, height, &rgba)?;

    let dir = effective_dir(screenshots_dir);
    std::fs::create_dir_all(dir)?;
    let stem = format_local_timestamp_stem();
    let (filename, path) = unique_shot_path(dir, &stem);
    {
        let mut f = File::create(&path)?;
        std::io::Write::write_all(&mut f, &png_bytes)?;
    }

    let entry = ScreenshotEntry {
        id: Uuid::new_v4(),
        timestamp_label: format_local_timestamp_display(),
        filename,
        file_path: path.display().to_string(),
        width,
        height,
    };
    Ok((entry, rgba, png_bytes))
}

/// Scans `screenshots_dir` for recent PNG screenshots (newest first, header-only dimension read).
pub fn scan_recent_screenshots(screenshots_dir: &Path, limit: usize) -> Vec<ScreenshotEntry> {
    let dir = effective_dir(screenshots_dir);
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut items: Vec<(SystemTime, String, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let path = e.path();
            if !path.is_file() {
                return None;
            }
            let ext = path.extension()?.to_str()?;
            if !ext.eq_ignore_ascii_case("png") {
                return None;
            }
            let filename = path.file_name()?.to_str()?.to_string();
            let mtime = e
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            Some((mtime, filename, path))
        })
        .collect();

    items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    items.truncate(limit);

    items
        .into_iter()
        .map(|(_, filename, path)| {
            let (width, height) = image::image_dimensions(&path).unwrap_or((0, 0));
            let timestamp_label = parse_shot_timestamp_label(&filename);
            ScreenshotEntry {
                id: Uuid::new_v4(),
                timestamp_label,
                filename,
                file_path: path.display().to_string(),
                width,
                height,
            }
        })
        .collect()
}

fn parse_shot_timestamp_label(filename: &str) -> String {
    let stem = filename
        .strip_prefix("shot_")
        .and_then(|s| s.strip_suffix(".png"))
        .unwrap_or(filename);
    if stem.len() >= 15 && stem.as_bytes()[8] == b'_' {
        let b = stem.as_bytes();
        if b[0..8].iter().all(|c| c.is_ascii_digit())
            && b[9..15].iter().all(|c| c.is_ascii_digit())
        {
            return format!(
                "{}-{}-{} {}:{}:{}",
                &stem[0..4],
                &stem[4..6],
                &stem[6..8],
                &stem[9..11],
                &stem[11..13],
                &stem[13..15]
            );
        }
    }
    stem.to_string()
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::recorder::pixels_to_nv12;

    #[test]
    fn nv12_to_rgba8_roundtrips_primary_colors() {
        let colors: [[u8; 4]; 4] = [
            [255, 255, 255, 255],
            [0, 0, 0, 255],
            [255, 0, 0, 255],
            [0, 0, 255, 255],
        ];
        for c in colors {
            let mut src = Vec::with_capacity(4 * 4 * 4);
            for _ in 0..16 {
                src.extend_from_slice(&c);
            }
            let (w, h, nv12) = pixels_to_nv12(&src, 4, 4, false);
            let out = nv12_to_rgba8(&nv12, w, h);
            assert_eq!(out.len(), 64);
            for ch in 0..3 {
                let diff = (out[ch] as i32 - c[ch] as i32).abs();
                assert!(
                    diff <= 8,
                    "color {c:?} ch {ch}: got {}, expected {} (diff {diff})",
                    out[ch],
                    c[ch]
                );
            }
            assert_eq!(out[3], 255);
        }
    }

    #[test]
    fn save_and_scan_clean_screenshot() {
        let dir = std::env::temp_dir().join(format!("studio_rs_shot_test_{}", Uuid::new_v4().simple()));
        let frame = VideoFrame {
            width: 8,
            height: 6,
            format: PixelFormat::Rgba8,
            data: vec![120u8; 8 * 6 * 4],
            captured_at: Instant::now(),
            sequence: 1,
        };
        let (entry, rgba, png) = save_clean_screenshot(&frame, &dir).expect("save shot");
        assert_eq!(entry.width, 8);
        assert_eq!(entry.height, 6);
        assert_eq!(rgba.len(), 8 * 6 * 4);
        assert!(png.starts_with(b"\x89PNG"));

        let scanned = scan_recent_screenshots(&dir, 10);
        assert_eq!(scanned.len(), 1);
        assert_eq!(scanned[0].filename, entry.filename);
        assert_eq!(scanned[0].width, 8);
        assert_eq!(scanned[0].height, 6);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
