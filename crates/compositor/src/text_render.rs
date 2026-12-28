use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Wrap};

pub struct TextRasterizer {
    font_system: FontSystem,
    swash_cache: SwashCache,
}

impl Default for TextRasterizer {
    fn default() -> Self {
        Self::new()
    }
}

impl TextRasterizer {
    pub fn new() -> Self {
        Self {
            font_system: FontSystem::new(),
            swash_cache: SwashCache::new(),
        }
    }

    /// Renders Unicode text (including Persian/Arabic RTL via cosmic-text) into an RGBA8 buffer.
    pub fn rasterize(
        &mut self,
        content: &str,
        font_size: f32,
        text_color: [u8; 4],
        bg_color: [u8; 4],
        padding: f32,
        max_width: f32,
    ) -> (u32, u32, Vec<u8>) {
        let font_size = font_size.clamp(10.0, 160.0);
        let line_height = font_size * 1.35;
        let pad = padding.clamp(0.0, 80.0);
        let content_width = (max_width - pad * 2.0).max(64.0);

        let mut buffer = Buffer::new(&mut self.font_system, Metrics::new(font_size, line_height));
        buffer.set_wrap(&mut self.font_system, Wrap::WordOrGlyph);
        buffer.set_size(&mut self.font_system, Some(content_width), None);

        let attrs = Attrs::new().family(Family::SansSerif);
        let text = if content.is_empty() { " " } else { content };
        buffer.set_text(&mut self.font_system, text, attrs, Shaping::Advanced);
        buffer.shape_until_scroll(&mut self.font_system, false);

        // Measure tight bounding box of shaped layout
        let mut measured_w: f32 = 0.0;
        let mut line_count: usize = 0;
        for run in buffer.layout_runs() {
            measured_w = measured_w.max(run.line_w);
            line_count += 1;
        }
        line_count = line_count.max(1);

        let tex_w = ((measured_w.ceil() + pad * 2.0) as u32).clamp(32, 2048);
        let tex_h = (((line_count as f32 * line_height).ceil() + pad * 2.0) as u32).clamp(24, 2048);

        let mut rgba = vec![0u8; (tex_w * tex_h * 4) as usize];
        // Fill rounded-ish background box
        let radius = 10.0f32.min(tex_h as f32 * 0.25);
        for y in 0..tex_h {
            for x in 0..tex_w {
                let inside = in_rounded_rect(x as f32 + 0.5, y as f32 + 0.5, tex_w as f32, tex_h as f32, radius);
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
                    let py = y + dy + pad as i32;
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
