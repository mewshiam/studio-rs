use egui::{
    pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, Pos2, Rect,
    RichText, Sense, Stroke, StrokeKind, TextureId, Ui,
};
use protocol::{OverlayId, OverlaySpec, OverlayTransform};

use crate::theme::{
    ACCENT, ALERT_RED, BG_CARD, BG_CHROME, HAIRLINE, HAIRLINE_STRONG, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY,
};
use crate::widgets::keycap;

#[derive(Clone, Copy)]
pub enum DragMode {
    Move,
    ResizeBottomRight,
}

pub struct ActiveDrag {
    pub id: OverlayId,
    pub mode: DragMode,
    pub start_mouse: Pos2,
    pub start_transform: OverlayTransform,
}

pub struct MonitorTelemetryBar<'a> {
    pub format_label: &'a str,
    pub resolution_label: String,
    pub fps_label: String,
    pub latency_label: String,
    pub clean_feed_bypass: bool,
    pub clean_feed_hotkey_label: &'a str,
}

pub struct MonitorOutcome {
    pub updated_overlay: Option<OverlayId>,
    pub drag_finished_id: Option<OverlayId>,
    pub monitor_pixel_size: (u32, u32),
}

/// Renders the calibrated program monitor snapped to exact physical display pixels so the
/// bottom telemetry bar never clips off-screen and the image renders 1:1 without blur.
pub fn draw_program_monitor(
    ui: &mut Ui,
    texture: Option<TextureId>,
    aspect_ratio: f32,
    overlays: &mut [OverlaySpec],
    selected_id: &mut Option<OverlayId>,
    drag_state: &mut Option<ActiveDrag>,
    telemetry: &MonitorTelemetryBar<'_>,
    empty_title: &str,
    empty_hint: &str,
) -> MonitorOutcome {
    let safe_ar = if aspect_ratio.is_finite() && aspect_ratio > 0.1 {
        aspect_ratio
    } else {
        16.0 / 9.0
    };

    let full = ui.available_size();
    let footer_h = 38.0_f32;
    let gap = 12.0_f32;
    let monitor_area_h = (full.y - footer_h - gap).max(100.0);

    let ppp = ui.ctx().pixels_per_point().max(0.5);
    let avail_phys_w = (full.x * ppp).floor().max(160.0);
    let avail_phys_h = (monitor_area_h * ppp).floor().max(90.0);
    let mut phys_w = avail_phys_w.min((avail_phys_h * safe_ar).round());
    let mut phys_h = (phys_w / safe_ar).round();
    if phys_h > avail_phys_h {
        phys_h = avail_phys_h;
        phys_w = (phys_h * safe_ar).round().min(avail_phys_w);
    }
    let draw_w = phys_w / ppp;
    let draw_h = phys_h / ppp;

    let mut outcome = MonitorOutcome {
        updated_overlay: None,
        drag_finished_id: None,
        monitor_pixel_size: (phys_w.max(1.0) as u32, phys_h.max(1.0) as u32),
    };

    let top_pad = ((monitor_area_h - draw_h) * 0.5).max(0.0);
    let bottom_pad = (monitor_area_h - draw_h - top_pad).max(0.0);

    if top_pad > 0.5 {
        ui.add_space(top_pad);
    }

    ui.horizontal(|ui| {
        let left_pad = ((ui.available_width() - draw_w) * 0.5).max(0.0);
        if left_pad > 0.5 {
            ui.add_space(left_pad);
        }

        let (raw_rect, response) =
            ui.allocate_exact_size(vec2(draw_w, draw_h), Sense::click_and_drag());
        let snap_min = pos2(
            (raw_rect.left() * ppp).round() / ppp,
            (raw_rect.top() * ppp).round() / ppp,
        );
        let rect = Rect::from_min_size(snap_min, vec2(draw_w, draw_h));
        let mon_painter = ui.painter().with_clip_rect(rect);

        // Dark screen surface inside bezel
        mon_painter.rect_filled(rect, CornerRadius::same(4), BG_CHROME);

        if let Some(tex_id) = texture {
            mon_painter.image(
                tex_id,
                rect,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );

            if telemetry.clean_feed_bypass {
                // Keep Display 1 truly unobstructed during Clean Feed Bypass
                *drag_state = None;
            } else {
                // Overlay bounds & selection handles (clipped strictly to monitor rect)
                let pointer = ui.input(|i| i.pointer.interact_pos());
                for ov in overlays.iter() {
                    if !ov.transform.visible {
                        continue;
                    }
                    let r = overlay_rect(rect, &ov.transform);
                    let is_sel = *selected_id == Some(ov.id);
                    let stroke = if is_sel {
                        Stroke::new(1.5_f32, ACCENT)
                    } else {
                        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 58))
                    };
                    mon_painter.rect_stroke(r, CornerRadius::same(2), stroke, StrokeKind::Inside);

                    if is_sel {
                        let handle_center = pos2(
                            r.right().clamp(rect.left() + 6.0, rect.right() - 6.0),
                            r.bottom().clamp(rect.top() + 6.0, rect.bottom() - 6.0),
                        );
                        let handle = Rect::from_center_size(handle_center, vec2(10.0, 10.0));
                        mon_painter.rect_filled(handle, CornerRadius::same(2), ACCENT);
                        mon_painter.rect_stroke(
                            handle,
                            CornerRadius::same(2),
                            Stroke::new(1.0_f32, Color32::WHITE),
                            StrokeKind::Outside,
                        );

                        // Compact coordinate badge with Persian RTL shaping support
                        let has_rtl = crate::rtl::contains_rtl(&ov.name);
                        let display_name = crate::rtl::shape_for_egui(&ov.name);
                        let coords = format!(
                            "{}  {:.0}%×{:.0}%",
                            display_name,
                            ov.transform.width * 100.0,
                            ov.transform.height * 100.0
                        );
                        let badge_font = if has_rtl {
                            FontId::new(10.5, crate::rtl::persian_font_family())
                        } else {
                            FontId::monospace(10.5)
                        };
                        let galley = mon_painter.layout_no_wrap(coords, badge_font, TEXT_PRIMARY);
                        let badge_w = galley.size().x + 10.0;
                        let badge_h = galley.size().y + 4.0;
                        let bx = r.left().clamp(
                            rect.left() + 4.0,
                            (rect.right() - badge_w - 4.0).max(rect.left() + 4.0),
                        );
                        let by = if r.top() - badge_h - 4.0 >= rect.top() + 4.0 {
                            r.top() - badge_h - 4.0
                        } else {
                            (r.top() + 4.0).clamp(
                                rect.top() + 4.0,
                                (rect.bottom() - badge_h - 4.0).max(rect.top() + 4.0),
                            )
                        };
                        let bg_rect = Rect::from_min_size(pos2(bx, by), vec2(badge_w, badge_h));
                        mon_painter.rect_filled(
                            bg_rect,
                            CornerRadius::same(3),
                            Color32::from_rgba_unmultiplied(0x0B, 0x0B, 0x0C, 220),
                        );
                        mon_painter.rect_stroke(
                            bg_rect,
                            CornerRadius::same(3),
                            Stroke::new(1.0_f32, ACCENT),
                            StrokeKind::Inside,
                        );
                        mon_painter.galley(bg_rect.min + vec2(5.0, 2.0), galley, TEXT_PRIMARY);
                    }
                }

                // Drag & click selection
                if response.clicked() {
                    if let Some(pos) = pointer {
                        let mut hit = None;
                        let mut order: Vec<usize> = (0..overlays.len()).collect();
                        order.sort_by_key(|&i| -overlays[i].transform.z_index);
                        for i in order {
                            let ov = &overlays[i];
                            if !ov.transform.visible {
                                continue;
                            }
                            if overlay_rect(rect, &ov.transform).contains(pos) {
                                hit = Some(ov.id);
                                break;
                            }
                        }
                        *selected_id = hit;
                    }
                }

                if response.drag_started() {
                    if let Some(pos) = pointer {
                        let mut order: Vec<usize> = (0..overlays.len()).collect();
                        order.sort_by_key(|&i| -overlays[i].transform.z_index);
                        for i in order {
                            let ov = &overlays[i];
                            if !ov.transform.visible {
                                continue;
                            }
                            let r = overlay_rect(rect, &ov.transform);
                            let handle =
                                Rect::from_center_size(r.right_bottom(), vec2(18.0, 18.0));
                            if handle.contains(pos) {
                                *selected_id = Some(ov.id);
                                *drag_state = Some(ActiveDrag {
                                    id: ov.id,
                                    mode: DragMode::ResizeBottomRight,
                                    start_mouse: pos,
                                    start_transform: ov.transform.clone(),
                                });
                                break;
                            } else if r.contains(pos) {
                                *selected_id = Some(ov.id);
                                *drag_state = Some(ActiveDrag {
                                    id: ov.id,
                                    mode: DragMode::Move,
                                    start_mouse: pos,
                                    start_transform: ov.transform.clone(),
                                });
                                break;
                            }
                        }
                    }
                }

                if response.dragged() {
                    if let (Some(drag), Some(pos)) = (drag_state.as_ref(), pointer) {
                        if let Some(ov) = overlays.iter_mut().find(|o| o.id == drag.id) {
                            let dx = (pos.x - drag.start_mouse.x) / rect.width();
                            let dy = (pos.y - drag.start_mouse.y) / rect.height();
                            match drag.mode {
                                DragMode::Move => {
                                    ov.transform.x = drag.start_transform.x + dx;
                                    ov.transform.y = drag.start_transform.y + dy;
                                }
                                DragMode::ResizeBottomRight => {
                                    ov.transform.width = drag.start_transform.width + dx;
                                    ov.transform.height = drag.start_transform.height + dy;
                                }
                            }
                            ov.transform = ov.transform.clone().clamped();
                            outcome.updated_overlay = Some(ov.id);
                        }
                    }
                }

                if response.drag_stopped() {
                    if let Some(drag) = drag_state.take() {
                        outcome.drag_finished_id = Some(drag.id);
                    }
                }
            }
        } else {
            // Calm empty monitor state
            let c = rect.center();
            mon_painter.text(
                c - vec2(0.0, 10.0),
                Align2::CENTER_CENTER,
                empty_title,
                FontId::proportional(15.0),
                TEXT_PRIMARY,
            );
            mon_painter.text(
                c + vec2(0.0, 14.0),
                Align2::CENTER_CENTER,
                empty_hint,
                FontId::proportional(12.5),
                TEXT_MUTED,
            );
        }

        // Clean outer bezel stroke (turns red hairline during Clean Feed Bypass)
        let bezel_color = if telemetry.clean_feed_bypass {
            ALERT_RED
        } else {
            HAIRLINE_STRONG
        };
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(4),
            Stroke::new(
                if telemetry.clean_feed_bypass {
                    1.5_f32
                } else {
                    1.0_f32
                },
                bezel_color,
            ),
            StrokeKind::Outside,
        );

        // Top-left indicator when Clean Feed Bypass is active
        if telemetry.clean_feed_bypass {
            let tag_rect = Rect::from_min_size(rect.min + vec2(10.0, 10.0), vec2(96.0, 20.0));
            mon_painter.rect_filled(tag_rect, CornerRadius::same(4), ALERT_RED);
            mon_painter.text(
                tag_rect.center(),
                Align2::CENTER_CENTER,
                "CLEAN FEED",
                FontId::monospace(10.0),
                Color32::WHITE,
            );
        }
    });

    ui.add_space(bottom_pad + gap);

    // Bottom telemetry + responsive shortcut keycap strip (always fits cleanly)
    let cf_key = if telemetry.clean_feed_hotkey_label.is_empty() {
        "B"
    } else {
        telemetry.clean_feed_hotkey_label
    };
    let bar_w = ui.available_width();
    Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, HAIRLINE))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(14, 7))
        .show(ui, |ui| {
            let inner_w = (bar_w - 28.0).max(160.0);
            ui.set_width(inner_w);
            ui.set_height(24.0);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let mono = FontId::monospace(11.5);
                ui.label(
                    RichText::new(telemetry.resolution_label.as_str())
                        .font(mono.clone())
                        .color(TEXT_PRIMARY),
                );
                ui.label(RichText::new("·").size(12.0).color(TEXT_MUTED));
                ui.label(
                    RichText::new(telemetry.format_label)
                        .font(mono.clone())
                        .color(TEXT_SECONDARY),
                );
                ui.label(RichText::new("·").size(12.0).color(TEXT_MUTED));
                ui.label(
                    RichText::new(telemetry.fps_label.as_str())
                        .font(mono.clone())
                        .color(TEXT_SECONDARY),
                );
                ui.label(RichText::new("·").size(12.0).color(TEXT_MUTED));
                ui.label(
                    RichText::new(telemetry.latency_label.as_str())
                        .font(mono)
                        .color(TEXT_MUTED),
                );

                // Responsively render shortcut keycaps only when room permits
                let rem = ui.available_width();
                if rem >= 310.0 {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        ui.label(RichText::new("Delete").color(TEXT_MUTED).size(11.0));
                        keycap(ui, "Del");
                        ui.add_space(4.0);
                        ui.label(RichText::new("Hide").color(TEXT_MUTED).size(11.0));
                        keycap(ui, "H");
                        ui.add_space(4.0);
                        ui.label(RichText::new("Clean").color(TEXT_MUTED).size(11.0));
                        keycap(ui, cf_key);
                        ui.add_space(4.0);
                        ui.label(RichText::new("Paste").color(TEXT_MUTED).size(11.0));
                        keycap(ui, "Ctrl+V");
                    });
                } else if rem >= 150.0 {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        ui.label(RichText::new("Clean").color(TEXT_MUTED).size(11.0));
                        keycap(ui, cf_key);
                        ui.add_space(4.0);
                        ui.label(RichText::new("Paste").color(TEXT_MUTED).size(11.0));
                        keycap(ui, "Ctrl+V");
                    });
                }
            });
        });

    outcome
}

fn overlay_rect(canvas_rect: Rect, t: &OverlayTransform) -> Rect {
    Rect::from_min_size(
        pos2(
            canvas_rect.left() + t.x * canvas_rect.width(),
            canvas_rect.top() + t.y * canvas_rect.height(),
        ),
        vec2(t.width * canvas_rect.width(), t.height * canvas_rect.height()),
    )
}
