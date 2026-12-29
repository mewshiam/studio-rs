use cosmic_text::{
    Align, Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Wrap,
};
use protocol::TextAlign;

const PERSIAN_FONT_CANDIDATES: &[&str] = &[
    "Vazirmatn",
    "Vazirmatn UI",
    "Vazir",
    "IRANSansX",
    "IRANSans",
    "Segoe UI",
    "Tahoma",
    "Arial",
    "Noto Sans Arabic",
    "Noto Naskh Arabic",
    "DejaVu Sans",
];

const LATIN_FONT_CANDIDATES: &[&str] = &["Segoe UI", "DejaVu Sans", "Liberation Sans", "Arial"];

pub struct TextRasterizer {
    font_system: FontSystem,
    swash_cache: SwashCache,
    persian_font_family: Option<String>,
    latin_font_family: Option<String>,
}

impl Default for TextRasterizer {
    fn default() -> Self {
        Self::new()
    }
}

impl TextRasterizer {
    pub fn new() -> Self {
        let mut font_system = FontSystem::new();

        // Load per-user Windows fonts directory so user-installed Persian fonts (e.g. Vazirmatn, IRANSans) work.
        #[cfg(target_os = "windows")]
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            let user_fonts = std::path::PathBuf::from(local_app_data)
                .join("Microsoft")
                .join("Windows")
                .join("Fonts");
            if user_fonts.is_dir() {
                font_system.db_mut().load_fonts_dir(user_fonts);
            }
        }

        let persian_font_family = find_first_installed(&font_system, PERSIAN_FONT_CANDIDATES);
        let latin_font_family = find_first_installed(&font_system, LATIN_FONT_CANDIDATES);

        Self {
            font_system,
            swash_cache: SwashCache::new(),
            persian_font_family,
            latin_font_family,
        }
    }

    /// Renders Unicode text (including Persian/Arabic RTL via cosmic-text) into an RGBA8 buffer
    /// matching the overlay box dimensions on a 1080p frame so aspect ratio stays exact (zero stretching)
    /// and right-aligned RTL glyphs never clip.
    #[allow(clippy::too_many_arguments)]
    pub fn rasterize(
        &mut self,
        content: &str,
        font_size: f32,
        text_color: [u8; 4],
        bg_color: [u8; 4],
        padding: f32,
        align: TextAlign,
        box_w: u32,
        box_h: u32,
    ) -> (u32, u32, Vec<u8>) {
        let tex_w = box_w.clamp(64, 2048);
        let tex_h = box_h.clamp(32, 2048);
        let font_size = font_size.clamp(10.0, 160.0);
        let line_height = font_size * 1.5; // Generous for Persian dots/ascenders/descenders
        let pad = padding.clamp(0.0, (tex_w.min(tex_h) as f32 * 0.35).min(80.0));
        let content_width = (tex_w as f32 - pad * 2.0).max(24.0);

        let has_rtl = contains_rtl(content);
        let chosen_family = if has_rtl {
            self.persian_font_family
                .as_deref()
                .map(Family::Name)
                .unwrap_or(Family::SansSerif)
        } else {
            self.latin_font_family
                .as_deref()
                .map(Family::Name)
                .unwrap_or(Family::SansSerif)
        };

        let raw_text = if content.is_empty() { " " } else { content };
        let prepared_text = if align == TextAlign::Right {
            raw_text
                .split('\n')
                .map(|line| {
                    if !line.is_empty() && !line.starts_with('\u{200F}') && contains_rtl(line) {
                        format!("\u{200F}{line}")
                    } else {
                        line.to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            raw_text.to_string()
        };

        let mut buffer = Buffer::new(&mut self.font_system, Metrics::new(font_size, line_height));
        buffer.set_wrap(&mut self.font_system, Wrap::WordOrGlyph);
        buffer.set_size(&mut self.font_system, Some(content_width), None);

        let attrs = Attrs::new().family(chosen_family);
        buffer.set_text(&mut self.font_system, &prepared_text, attrs, Shaping::Advanced);

        let cosmic_align = match align {
            TextAlign::Auto => None,
            TextAlign::Left => Some(Align::Left),
            TextAlign::Center => Some(Align::Center),
            TextAlign::Right => Some(Align::Right),
        };
        for line in buffer.lines.iter_mut() {
            line.set_align(cosmic_align);
        }

        buffer.shape_until_scroll(&mut self.font_system, false);

        // Compute vertical centering when text fits comfortably inside tex_h
        let mut total_text_h: f32 = 0.0;
        for run in buffer.layout_runs() {
            total_text_h = total_text_h.max(run.line_top + run.line_height);
        }
        let offset_y = if total_text_h + pad * 2.0 <= tex_h as f32 {
            ((tex_h as f32 - total_text_h) * 0.5).round() as i32
        } else {
            pad as i32
        };

        let mut rgba = vec![0u8; (tex_w * tex_h * 4) as usize];
        // Fill rounded background box
        let radius = 10.0f32.min(tex_h as f32 * 0.25);
        for y in 0..tex_h {
            for x in 0..tex_w {
                let inside = in_rounded_rect(
                    x as f32 + 0.5,
                    y as f32 + 0.5,
                    tex_w as f32,
                    tex_h as f32,
                    radius,
                );
                if inside {
                    let i = ((y * tex_w + x) * 4) as usize;
                    rgba[i..i + 4].copy_from_slice(&bg_color);
                }
            }
        }

        let fg = Color::rgba(text_color[0], text_color[1], text_color[2], text_color[3]);
        buffer.draw(
            &mut self.font_system,
            &mut self.swash_cache,
            fg,
            |x, y, w, h, color| {
                let a = color.a() as f32 / 255.0;
                if a <= 0.001 {
                    return;
                }
                let src_r = color.r() as f32;
                let src_g = color.g() as f32;
                let src_b = color.b() as f32;

                for dy in 0..h as i32 {
                    let py = y + dy + offset_y;
                    if py < 0 || py >= tex_h as i32 {
                        continue;
                    }
                    for dx in 0..w as i32 {
                        let px = x + dx + pad as i32;
                        if px < 0 || px >= tex_w as i32 {
                            continue;
                        }
                        let i = ((py as u32 * tex_w + px as u32) * 4) as usize;
                        let dst_r = rgba[i] as f32;
                        let dst_g = rgba[i + 1] as f32;
                        let dst_b = rgba[i + 2] as f32;
                        let dst_a = rgba[i + 3] as f32 / 255.0;

                        let out_a = a + dst_a * (1.0 - a);
                        if out_a > 0.001 {
                            rgba[i] = ((src_r * a + dst_r * dst_a * (1.0 - a)) / out_a)
                                .clamp(0.0, 255.0) as u8;
                            rgba[i + 1] = ((src_g * a + dst_g * dst_a * (1.0 - a)) / out_a)
                                .clamp(0.0, 255.0) as u8;
                            rgba[i + 2] = ((src_b * a + dst_b * dst_a * (1.0 - a)) / out_a)
                                .clamp(0.0, 255.0) as u8;
                            rgba[i + 3] = (out_a * 255.0).clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            },
        );

        (tex_w, tex_h, rgba)
    }
}

fn find_first_installed(font_system: &FontSystem, candidates: &[&str]) -> Option<String> {
    let db = font_system.db();
    for &candidate in candidates {
        if db.faces().any(|face| {
            face.families
                .iter()
                .any(|(fam, _)| fam.eq_ignore_ascii_case(candidate))
        }) {
            return Some(candidate.to_string());
        }
    }
    None
}

fn contains_rtl(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(
            c as u32,
            0x0600..=0x06FF
                | 0x0750..=0x077F
                | 0x08A0..=0x08FF
                | 0xFB50..=0xFDFF
                | 0xFE70..=0xFEFF
        )
    })
}

fn in_rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> bool {
    if r <= 0.5 {
        return true;
    }
    let cx = if x < r {
        r
    } else if x > w - r {
        w - r
    } else {
        x
    };
    let cy = if y < r {
        r
    } else if y > h - r {
        h - r
    } else {
        y
    };
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy <= r * r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count_fg_pixels(rgba: &[u8], w: u32, h: u32, x0: u32, x1: u32, y0: u32, y1: u32) -> usize {
        let mut count = 0usize;
        for y in y0.min(h)..y1.min(h) {
            for x in x0.min(w)..x1.min(w) {
                let i = ((y * w + x) * 4) as usize;
                // Background is [0, 0, 0, 0]; foreground is bright white
                if rgba[i + 3] > 20 && rgba[i] > 100 {
                    count += 1;
                }
            }
        }
        count
    }

    #[test]
    fn persian_text_renders_and_right_aligns() {
        let mut rast = TextRasterizer::new();
        let (w, h, rgba) = rast.rasterize(
            "سلام دنیا",
            40.0,
            [255, 255, 255, 255],
            [0, 0, 0, 0],
            16.0,
            TextAlign::Auto,
            640,
            160,
        );
        assert_eq!((w, h), (640, 160));
        let right_half = count_fg_pixels(&rgba, w, h, w / 2, w, 0, h);
        let left_half = count_fg_pixels(&rgba, w, h, 0, w / 2, 0, h);
        assert!(right_half > 200, "expected Persian glyphs on right half, got {right_half}");
        assert!(
            right_half > left_half,
            "expected Auto-aligned Persian text to favor right half ({right_half} vs {left_half})"
        );
    }

    #[test]
    fn persian_zwnj_and_digits_render_cleanly() {
        let mut rast = TextRasterizer::new();
        let (w, h, rgba) = rast.rasterize(
            "می‌خواهم تست کنم ۱۲۳۴۵",
            36.0,
            [255, 255, 255, 255],
            [0, 0, 0, 0],
            16.0,
            TextAlign::Right,
            640,
            140,
        );
        let fg = count_fg_pixels(&rgba, w, h, 0, w, 0, h);
        assert!(fg > 200, "expected visible ZWNJ+digits glyphs, got {fg}");
    }

    #[test]
    fn multiline_mixed_persian_english_renders_both_lines() {
        let mut rast = TextRasterizer::new();
        let (w, h, rgba) = rast.rasterize(
            "سلام Studio Live\nخط دوم فارسی",
            32.0,
            [255, 255, 255, 255],
            [0, 0, 0, 0],
            12.0,
            TextAlign::Auto,
            640,
            180,
        );
        let top = count_fg_pixels(&rgba, w, h, 0, w, 0, h / 2);
        let bot = count_fg_pixels(&rgba, w, h, 0, w, h / 2, h);
        assert!(top > 100, "expected line 1 glyphs in top half, got {top}");
        assert!(bot > 100, "expected line 2 glyphs in bottom half, got {bot}");
    }
}
