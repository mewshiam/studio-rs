use egui::{
    pos2, vec2, Align, Align2, Button, Color32, CornerRadius, FontId, Frame, Layout, Margin,
    PointerButton, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, TextureId, Ui,
};
use protocol::{OverlayId, OverlaySpec, OverlayTransform};

use crate::theme::{
    ACCENT, ALERT_RED, BG_CARD, BG_CHROME, BG_RAISED, HAIRLINE, HAIRLINE_STRONG, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, WARN_AMBER,
};
use crate::widgets::keycap;

pub const MIN_MONITOR_ZOOM: f32 = 1.0;
pub const MAX_MONITOR_ZOOM: f32 = 5.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorViewState {
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
    pan_active: bool,
}

impl Default for MonitorViewState {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            pan_active: false,
        }
    }
}

impl MonitorViewState {
    pub fn clamp(&mut self) {
        if !self.zoom.is_finite() {
            self.zoom = 1.0;
        }
        self.zoom = self.zoom.clamp(MIN_MONITOR_ZOOM, MAX_MONITOR_ZOOM);
        let span = 1.0 / self.zoom;
        let max_pan = (1.0 - span).max(0.0);
        if !self.pan_x.is_finite() {
            self.pan_x = 0.0;
        }
        if !self.pan_y.is_finite() {
            self.pan_y = 0.0;
        }
        self.pan_x = self.pan_x.clamp(0.0, max_pan);
        self.pan_y = self.pan_y.clamp(0.0, max_pan);
    }

    pub fn is_zoomed(&self) -> bool {
        self.zoom > 1.005
    }

    pub fn reset(&mut self) {
        self.zoom = 1.0;
        self.pan_x = 0.0;
        self.pan_y = 0.0;
        self.pan_active = false;
    }

    pub fn uv_rect(&self) -> [f32; 4] {
        let z = self.zoom.clamp(MIN_MONITOR_ZOOM, MAX_MONITOR_ZOOM);
        let span = 1.0 / z;
        let max_pan = (1.0 - span).max(0.0);
        let x0 = self.pan_x.clamp(0.0, max_pan);
        let y0 = self.pan_y.clamp(0.0, max_pan);
        [x0, y0, x0 + span, y0 + span]
    }

    pub fn zoom_at(&mut self, factor: f32, norm_x: f32, norm_y: f32) {
        let nx = norm_x.clamp(0.0, 1.0);
        let ny = norm_y.clamp(0.0, 1.0);
        let old_span = 1.0 / self.zoom.clamp(MIN_MONITOR_ZOOM, MAX_MONITOR_ZOOM);
        let anchor_u = self.pan_x + nx * old_span;
        let anchor_v = self.pan_y + ny * old_span;
        self.zoom = (self.zoom * factor).clamp(MIN_MONITOR_ZOOM, MAX_MONITOR_ZOOM);
        let new_span = 1.0 / self.zoom;
        self.pan_x = anchor_u - nx * new_span;
        self.pan_y = anchor_v - ny * new_span;
        self.clamp();
    }

    pub fn pan_by_viewport_delta(&mut self, dx_frac: f32, dy_frac: f32) {
        let span = 1.0 / self.zoom.clamp(MIN_MONITOR_ZOOM, MAX_MONITOR_ZOOM);
        self.pan_x -= dx_frac * span;
        self.pan_y -= dy_frac * span;
        self.clamp();
    }
}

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
#[allow(clippy::too_many_arguments)]
pub fn draw_program_monitor(
    ui: &mut Ui,
    texture: Option<TextureId>,
    aspect_ratio: f32,
    overlays: &mut [OverlaySpec],
    selected_id: &mut Option<OverlayId>,
    drag_state: &mut Option<ActiveDrag>,
    view_state: &mut MonitorViewState,
    texture_pre_zoomed: bool,
    telemetry: &MonitorTelemetryBar<'_>,
    empty_title: &str,
    empty_hint: &str,
) -> MonitorOutcome {
    view_state.clamp();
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

        // Cursor-anchored scroll / pinch zoom on the Studio preview ONLY
        if response.hovered() {
            let (scroll_y, pinch, hover_pos) = ui.input(|i| {
                (
                    i.smooth_scroll_delta.y,
                    i.zoom_delta(),
                    i.pointer.hover_pos(),
                )
            });
            let mut factor = 1.0_f32;
            if scroll_y.abs() > 0.5 {
                factor *= if scroll_y > 0.0 { 1.15 } else { 1.0 / 1.15 };
            }
            if (pinch - 1.0).abs() > 0.005 {
                factor *= pinch;
            }
            if (factor - 1.0).abs() > 0.001 {
                let (nx, ny) = if let Some(hp) = hover_pos {
                    (
                        (hp.x - rect.left()) / rect.width().max(1.0),
                        (hp.y - rect.top()) / rect.height().max(1.0),
                    )
                } else {
                    (0.5, 0.5)
                };
                view_state.zoom_at(factor, nx, ny);
            }
        }

        // Middle or right drag pans the zoomed viewport immediately
        let middle_or_right_drag = response.hovered()
            && ui.input(|i| {
                i.pointer.button_down(PointerButton::Middle)
                    || i.pointer.button_down(PointerButton::Secondary)
            });
        if middle_or_right_drag && view_state.is_zoomed() {
            let delta = ui.input(|i| i.pointer.delta());
            if delta.x.abs() > 0.0 || delta.y.abs() > 0.0 {
                view_state.pan_by_viewport_delta(
                    delta.x / rect.width().max(1.0),
                    delta.y / rect.height().max(1.0),
                );
            }
        }

        // Dark screen surface inside bezel
        mon_painter.rect_filled(rect, CornerRadius::same(4), BG_CHROME);

        if let Some(tex_id) = texture {
            let uv = if texture_pre_zoomed {
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))
            } else {
                let [u0, v0, u1, v1] = view_state.uv_rect();
                Rect::from_min_max(pos2(u0, v0), pos2(u1, v1))
            };
            mon_painter.image(tex_id, rect, uv, Color32::WHITE);

            if telemetry.clean_feed_bypass {
                // Keep Display 1 truly unobstructed during Clean Feed Bypass
                *drag_state = None;
                view_state.pan_active = false;
            } else {
                // Overlay bounds & selection handles (clipped strictly to monitor rect)
                let pointer = ui.input(|i| i.pointer.interact_pos());
                for ov in overlays.iter() {
                    if !ov.transform.visible {
                        continue;
                    }
                    let r = overlay_rect(rect, view_state, &ov.transform);
                    let is_sel = *selected_id == Some(ov.id);
                    let locked = ov.transform.locked;
                    let stroke = if is_sel {
                        Stroke::new(1.5_f32, if locked { WARN_AMBER } else { ACCENT })
                    } else if locked {
                        Stroke::new(
                            1.0_f32,
                            Color32::from_rgba_unmultiplied(
                                WARN_AMBER.r(),
                                WARN_AMBER.g(),
                                WARN_AMBER.b(),
                                120,
                            ),
                        )
                    } else {
                        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 58))
                    };
                    mon_painter.rect_stroke(r, CornerRadius::same(2), stroke, StrokeKind::Inside);

                    if is_sel {
                        if !locked {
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
                        }

                        // Compact coordinate badge with Persian RTL shaping support
                        let has_rtl = crate::rtl::contains_rtl(&ov.name);
                        let display_name = crate::rtl::shape_for_egui(&ov.name);
                        let lock_suffix = if locked { " · LOCKED" } else { "" };
                        let coords = format!(
                            "{}  {:.0}%×{:.0}%{}",
                            display_name,
                            ov.transform.width * 100.0,
                            ov.transform.height * 100.0,
                            lock_suffix
                        );
                        let badge_font = if has_rtl {
                            FontId::new(10.5, crate::rtl::persian_font_family())
                        } else {
                            FontId::monospace(10.5)
                        };
                        let badge_border = if locked { WARN_AMBER } else { ACCENT };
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
                            Stroke::new(1.0_f32, badge_border),
                            StrokeKind::Inside,
                        );
                        mon_painter.galley(bg_rect.min + vec2(5.0, 2.0), galley, TEXT_PRIMARY);
                    }
                }

                // Double-click background resets zoom to 100%
                if response.double_clicked() {
                    if let Some(pos) = pointer {
                        let on_overlay = overlays.iter().any(|ov| {
                            ov.transform.visible && overlay_rect(rect, view_state, &ov.transform).contains(pos)
                        });
                        if !on_overlay {
                            view_state.reset();
                        }
                    } else {
                        view_state.reset();
                    }
                }

                // Click selection: prefer unlocked overlays first, fall back to locked so operator can unlock
                if response.clicked() {
                    if let Some(pos) = pointer {
                        let mut order: Vec<usize> = (0..overlays.len()).collect();
                        order.sort_by_key(|&i| -overlays[i].transform.z_index);
                        let mut hit_unlocked = None;
                        let mut hit_locked = None;
                        for i in order {
                            let ov = &overlays[i];
                            if !ov.transform.visible {
                                continue;
                            }
                            if overlay_rect(rect, view_state, &ov.transform).contains(pos) {
                                if ov.transform.locked {
                                    if hit_locked.is_none() {
                                        hit_locked = Some(ov.id);
                                    }
                                } else {
                                    hit_unlocked = Some(ov.id);
                                    break;
                                }
                            }
                        }
                        *selected_id = hit_unlocked.or(hit_locked);
                    }
                }

                // Left-drag: drag unlocked overlay, or pan canvas background when zoomed
                if response.drag_started_by(PointerButton::Primary) {
                    if let Some(pos) = pointer {
                        let mut order: Vec<usize> = (0..overlays.len()).collect();
                        order.sort_by_key(|&i| -overlays[i].transform.z_index);
                        let mut started_overlay = false;
                        for i in order {
                            let ov = &overlays[i];
                            if !ov.transform.visible || ov.transform.locked {
                                continue;
                            }
                            let r = overlay_rect(rect, view_state, &ov.transform);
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
                                started_overlay = true;
                                break;
                            } else if r.contains(pos) {
                                *selected_id = Some(ov.id);
                                *drag_state = Some(ActiveDrag {
                                    id: ov.id,
                                    mode: DragMode::Move,
                                    start_mouse: pos,
                                    start_transform: ov.transform.clone(),
                                });
                                started_overlay = true;
                                break;
                            }
                        }
                        if !started_overlay && view_state.is_zoomed() {
                            view_state.pan_active = true;
                        }
                    }
                }

                if response.dragged_by(PointerButton::Primary) {
                    if view_state.pan_active && drag_state.is_none() {
                        let delta = ui.input(|i| i.pointer.delta());
                        view_state.pan_by_viewport_delta(
                            delta.x / rect.width().max(1.0),
                            delta.y / rect.height().max(1.0),
                        );
                    } else if let (Some(drag), Some(pos)) = (drag_state.as_ref(), pointer) {
                        if let Some(ov) = overlays.iter_mut().find(|o| o.id == drag.id) {
                            if !ov.transform.locked {
                                let inv_z = 1.0 / view_state.zoom.clamp(MIN_MONITOR_ZOOM, MAX_MONITOR_ZOOM);
                                let dx = (pos.x - drag.start_mouse.x) / rect.width().max(1.0) * inv_z;
                                let dy = (pos.y - drag.start_mouse.y) / rect.height().max(1.0) * inv_z;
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
                }

                if response.drag_stopped() {
                    view_state.pan_active = false;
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

        // Top-right preview zoom badge when zoomed (never shown on Display 2)
        if view_state.is_zoomed() {
            let label = format!("ZOOM {:.0}%", view_state.zoom * 100.0);
            let tag_rect =
                Rect::from_min_size(pos2(rect.right() - 88.0, rect.top() + 10.0), vec2(78.0, 20.0));
            mon_painter.rect_filled(
                tag_rect,
                CornerRadius::same(4),
                Color32::from_rgba_unmultiplied(0x14, 0x14, 0x15, 220),
            );
            mon_painter.rect_stroke(
                tag_rect,
                CornerRadius::same(4),
                Stroke::new(1.0_f32, ACCENT),
                StrokeKind::Inside,
            );
            mon_painter.text(
                tag_rect.center(),
                Align2::CENTER_CENTER,
                label,
                FontId::monospace(10.0),
                TEXT_PRIMARY,
            );
        }
    });

    ui.add_space(bottom_pad + gap);

    // Bottom telemetry + zoom controls + responsive shortcut keycap strip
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

                ui.add_space(4.0);
                // Compact Studio preview zoom controls (- / 100% / +)
                ui.spacing_mut().item_spacing.x = 3.0;
                if ui
                    .add(
                        Button::new(RichText::new("−").font(FontId::monospace(11.5)).color(TEXT_PRIMARY))
                            .fill(BG_RAISED)
                            .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
                            .corner_radius(CornerRadius::same(4))
                            .min_size(vec2(20.0, 20.0)),
                    )
                    .on_hover_text("Zoom out preview (scroll wheel)")
                    .clicked()
                {
                    view_state.zoom_at(1.0 / 1.25, 0.5, 0.5);
                }
                let z_label = format!("{:.0}%", view_state.zoom * 100.0);
                let z_stroke = if view_state.is_zoomed() {
                    Stroke::new(1.0_f32, ACCENT)
                } else {
                    Stroke::new(1.0_f32, HAIRLINE_STRONG)
                };
                if ui
                    .add(
                        Button::new(RichText::new(z_label).font(FontId::monospace(10.5)).color(TEXT_PRIMARY))
                            .fill(BG_RAISED)
                            .stroke(z_stroke)
                            .corner_radius(CornerRadius::same(4))
                            .min_size(vec2(44.0, 20.0)),
                    )
                    .on_hover_text("Reset preview zoom to 100% (0 / double-click)")
                    .clicked()
                {
                    view_state.reset();
                }
                if ui
                    .add(
                        Button::new(RichText::new("+").font(FontId::monospace(11.5)).color(TEXT_PRIMARY))
                            .fill(BG_RAISED)
                            .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
                            .corner_radius(CornerRadius::same(4))
                            .min_size(vec2(20.0, 20.0)),
                    )
                    .on_hover_text("Zoom in preview (scroll wheel)")
                    .clicked()
                {
                    view_state.zoom_at(1.25, 0.5, 0.5);
                }

                // Responsively render shortcut keycaps only when room permits
                let rem = ui.available_width();
                if rem >= 300.0 {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        ui.label(RichText::new("Lock").color(TEXT_MUTED).size(11.0));
                        keycap(ui, "L");
                        ui.add_space(4.0);
                        ui.label(RichText::new("Del").color(TEXT_MUTED).size(11.0));
                        keycap(ui, "Del");
                        ui.add_space(4.0);
                        ui.label(RichText::new("Hide").color(TEXT_MUTED).size(11.0));
                        keycap(ui, "H");
                        ui.add_space(4.0);
                        ui.label(RichText::new("Clean").color(TEXT_MUTED).size(11.0));
                        keycap(ui, cf_key);
                    });
                } else if rem >= 120.0 {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        ui.label(RichText::new("Clean").color(TEXT_MUTED).size(11.0));
                        keycap(ui, cf_key);
                    });
                }
            });
        });

    outcome
}

fn overlay_rect(canvas_rect: Rect, view: &MonitorViewState, t: &OverlayTransform) -> Rect {
    let [u0, v0, u1, v1] = view.uv_rect();
    let span_x = (u1 - u0).max(0.01);
    let span_y = (v1 - v0).max(0.01);
    let sx = (t.x - u0) / span_x;
    let sy = (t.y - v0) / span_y;
    let sw = t.width / span_x;
    let sh = t.height / span_y;
    Rect::from_min_size(
        pos2(
            canvas_rect.left() + sx * canvas_rect.width(),
            canvas_rect.top() + sy * canvas_rect.height(),
        ),
        vec2(sw * canvas_rect.width(), sh * canvas_rect.height()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_view_state_zoom_anchor_and_clamp() {
        let mut v = MonitorViewState::default();
        assert!(!v.is_zoomed());
        assert_eq!(v.uv_rect(), [0.0, 0.0, 1.0, 1.0]);

        // Anchor point (0.25, 0.75) in normalized image space should stay under cursor (0.25, 0.75)
        v.zoom_at(2.0, 0.25, 0.75);
        assert!(v.is_zoomed());
        assert!((v.zoom - 2.0).abs() < 1e-5);
        let [u0, v0, u1, v1] = v.uv_rect();
        let anchor_u = u0 + 0.25 * (u1 - u0);
        let anchor_v = v0 + 0.75 * (v1 - v0);
        assert!((anchor_u - 0.25).abs() < 1e-5);
        assert!((anchor_v - 0.75).abs() < 1e-5);

        // Clamp upper/lower zoom and pan bounds
        v.zoom_at(10.0, 0.5, 0.5);
        assert_eq!(v.zoom, MAX_MONITOR_ZOOM);
        v.pan_by_viewport_delta(5.0, -5.0);
        let [cu0, cv0, cu1, cv1] = v.uv_rect();
        assert!(cu0 >= 0.0 && cu1 <= 1.0001);
        assert!(cv0 >= 0.0 && cv1 <= 1.0001);

        v.reset();
        assert!(!v.is_zoomed());
        assert_eq!(v.uv_rect(), [0.0, 0.0, 1.0, 1.0]);
    }
}
