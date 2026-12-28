use egui::{
    vec2, Align, Button, Color32, CornerRadius, FontId, Frame, Layout, Margin, Rect, Response,
    RichText, Sense, Stroke, StrokeKind, Ui,
};
use protocol::{OverlayKind, OverlaySpec};

use crate::theme::{
    ACCENT, ALERT_RED, BG_CARD, BG_HOVER, BG_RAISED, HAIRLINE, HAIRLINE_STRONG, LIVE_GREEN,
    PRIMARY_FILL, PRIMARY_INK, RADIUS_CARD, RADIUS_CONTROL, RADIUS_KEYCAP, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, WARN_AMBER,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TallyState {
    Live,
    Standby,
    Alert,
    Offline,
}

impl TallyState {
    pub fn dot_color(self) -> Color32 {
        match self {
            TallyState::Live => LIVE_GREEN,
            TallyState::Standby => WARN_AMBER,
            TallyState::Alert => ALERT_RED,
            TallyState::Offline => TEXT_MUTED,
        }
    }
}

/// Quiet hairline tally pill with a crisp vector status dot (zero unicode bullets or glow).
pub fn tally_badge(ui: &mut Ui, state: TallyState, label: &str) {
    let dot_color = state.dot_color();
    Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
        .corner_radius(CornerRadius::same(RADIUS_CONTROL))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (dot_rect, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 3.2, dot_color);
                ui.label(
                    RichText::new(label)
                        .color(if matches!(state, TallyState::Offline) {
                            TEXT_MUTED
                        } else {
                            TEXT_PRIMARY
                        })
                        .size(12.0),
                );
            });
        });
}

/// Grouped graphite surface card with sentence-case title and optional right-side header control.
pub fn section_card(
    ui: &mut Ui,
    title: &str,
    header_right: impl FnOnce(&mut Ui),
    body: impl FnOnce(&mut Ui),
) {
    Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, HAIRLINE))
        .corner_radius(CornerRadius::same(RADIUS_CARD))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(title)
                        .color(TEXT_PRIMARY)
                        .size(13.0)
                        .strong(),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    header_right(ui);
                });
            });
            ui.add_space(6.0);
            body(ui);
        });
}

/// High-contrast off-white primary action button on dark graphite.
pub fn primary_button(ui: &mut Ui, label: &str, min_width: Option<f32>) -> Response {
    let mut btn = Button::new(RichText::new(label).color(PRIMARY_INK).size(12.5).strong())
        .fill(PRIMARY_FILL)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(RADIUS_CONTROL));
    if let Some(w) = min_width {
        btn = btn.min_size(vec2(w, 32.0));
    } else {
        btn = btn.min_size(vec2(0.0, 30.0));
    }
    ui.add(btn)
}

/// Quiet raised secondary action button with hairline stroke.
pub fn secondary_button(ui: &mut Ui, label: &str) -> Response {
    ui.add(
        Button::new(RichText::new(label).color(TEXT_PRIMARY).size(12.5))
            .fill(BG_RAISED)
            .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
            .corner_radius(CornerRadius::same(RADIUS_CONTROL))
            .min_size(vec2(0.0, 28.0)),
    )
}

/// Clean Feed Bypass toggle button: quiet when off, crisp red alert when overlays are bypassed.
pub fn bypass_button(ui: &mut Ui, active: bool) -> Response {
    let (fill, stroke_col, ink, text) = if active {
        (ALERT_RED, ALERT_RED, Color32::WHITE, "Clean feed active")
    } else {
        (BG_RAISED, HAIRLINE_STRONG, TEXT_PRIMARY, "Clean feed")
    };
    ui.add(
        Button::new(RichText::new(text).color(ink).size(12.5).strong())
            .fill(fill)
            .stroke(Stroke::new(1.0_f32, stroke_col))
            .corner_radius(CornerRadius::same(RADIUS_CONTROL))
            .min_size(vec2(0.0, 28.0)),
    )
    .on_hover_text("Hide or restore all overlays on output (shortcut: B)")
}

/// Small keyboard shortcut keycap.
pub fn keycap(ui: &mut Ui, text: &str) {
    Frame::new()
        .fill(BG_RAISED)
        .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
        .corner_radius(CornerRadius::same(RADIUS_KEYCAP))
        .inner_margin(Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text)
                    .font(FontId::monospace(10.5))
                    .color(TEXT_SECONDARY),
            );
        });
}

/// 24-segment hardware LED VU meter with subtle dB ticks.
pub fn vu_meter(ui: &mut Ui, peak: f32) {
    let peak = peak.clamp(0.0, 1.0);
    let segments = 24usize;
    let total_w = ui.available_width().max(120.0);
    let (bar_rect, _) = ui.allocate_exact_size(vec2(total_w, 12.0), Sense::hover());

    let gap = 2.0_f32;
    let seg_w = ((bar_rect.width() - gap * (segments as f32 - 1.0)) / segments as f32).max(2.0);
    let painter = ui.painter();

    for i in 0..segments {
        let ratio = (i as f32 + 0.5) / segments as f32;
        let x0 = bar_rect.left() + i as f32 * (seg_w + gap);
        let seg_rect = Rect::from_min_size(egui::pos2(x0, bar_rect.top()), vec2(seg_w, bar_rect.height()));
        let lit = peak >= (i as f32 / segments as f32 + 0.015);
        let color = if !lit {
            BG_RAISED
        } else if ratio > 0.88 {
            ALERT_RED
        } else if ratio > 0.70 {
            WARN_AMBER
        } else {
            LIVE_GREEN
        };
        painter.rect_filled(seg_rect, CornerRadius::same(2), color);
    }

    ui.horizontal(|ui| {
        let scale_font = FontId::monospace(10.0);
        ui.label(RichText::new("-36").font(scale_font.clone()).color(TEXT_MUTED));
        ui.with_layout(Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
            ui.label(RichText::new("-18 dB").font(scale_font.clone()).color(TEXT_MUTED));
        });
        ui.label(RichText::new("-6").font(scale_font.clone()).color(TEXT_MUTED));
        ui.label(RichText::new("0").font(scale_font).color(TEXT_MUTED));
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerRowAction {
    None,
    Select,
    ToggleVisible,
    Delete,
}

pub fn overlay_kind_tag(kind: &OverlayKind) -> &'static str {
    match kind {
        OverlayKind::Text { .. } => "TXT",
        OverlayKind::Image { .. } => "IMG",
        OverlayKind::LiveWindow { .. } => "WIN",
    }
}

/// Consistent 32px overlay layer row with vector selection accent, mono type tag, eye toggle, and delete.
pub fn layer_row(
    ui: &mut Ui,
    name: &str,
    kind_tag: &str,
    visible: bool,
    selected: bool,
) -> LayerRowAction {
    let mut action = LayerRowAction::None;
    let fill = if selected { BG_RAISED } else { Color32::TRANSPARENT };
    let border = if selected {
        Stroke::new(1.0_f32, HAIRLINE_STRONG)
    } else {
        Stroke::NONE
    };

    let row_resp = Frame::new()
        .fill(fill)
        .stroke(border)
        .corner_radius(CornerRadius::same(RADIUS_CONTROL))
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.set_min_height(24.0);
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;

                // Left accent bar when selected
                if selected {
                    let (bar, _) = ui.allocate_exact_size(vec2(3.0, 18.0), Sense::hover());
                    ui.painter().rect_filled(bar, CornerRadius::same(1), ACCENT);
                }

                // Compact visibility toggle button
                let vis_text = if visible { "ON" } else { "OFF" };
                let vis_color = if visible { LIVE_GREEN } else { TEXT_MUTED };
                if ui
                    .add(
                        Button::new(
                            RichText::new(vis_text)
                                .font(FontId::monospace(9.5))
                                .color(vis_color),
                        )
                        .fill(if visible {
                            Color32::from_rgba_unmultiplied(0x4C, 0xC3, 0x8A, 24)
                        } else {
                            BG_RAISED
                        })
                        .stroke(Stroke::new(1.0_f32, HAIRLINE))
                        .corner_radius(CornerRadius::same(4))
                        .min_size(vec2(28.0, 20.0)),
                    )
                    .on_hover_text("Toggle visibility (H)")
                    .clicked()
                {
                    action = LayerRowAction::ToggleVisible;
                }

                // Quiet mono type tag
                ui.label(
                    RichText::new(kind_tag)
                        .font(FontId::monospace(10.0))
                        .color(TEXT_MUTED),
                );

                // Selectable layer name
                let name_color = if !visible {
                    TEXT_MUTED
                } else if selected {
                    TEXT_PRIMARY
                } else {
                    TEXT_SECONDARY
                };
                let label_resp = ui.add(
                    egui::Label::new(RichText::new(name).color(name_color).size(12.5))
                        .truncate()
                        .sense(Sense::click()),
                );
                if label_resp.clicked() {
                    action = LayerRowAction::Select;
                }

                // Right-aligned delete button
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            Button::new(RichText::new("×").color(TEXT_MUTED).size(14.0))
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE)
                                .min_size(vec2(20.0, 20.0)),
                        )
                        .on_hover_text("Remove layer (Delete)")
                        .clicked()
                    {
                        action = LayerRowAction::Delete;
                    }
                });
            });
        })
        .response;

    if row_resp.hovered() && !selected {
        ui.painter().rect_stroke(
            row_resp.rect,
            CornerRadius::same(RADIUS_CONTROL),
            Stroke::new(1.0_f32, HAIRLINE),
            StrokeKind::Inside,
        );
    }

    action
}

/// Shared overlay inspector used by both `studio-node` and `operator-desk`.
/// Returns `true` if any field changed.
pub fn overlay_inspector(ui: &mut Ui, ov: &mut OverlaySpec) -> bool {
    let mut changed = false;

    ui.horizontal(|ui| {
        ui.label(RichText::new("Name").color(TEXT_MUTED).size(12.0));
        if ui
            .add(egui::TextEdit::singleline(&mut ov.name).desired_width(ui.available_width()))
            .changed()
        {
            changed = true;
        }
    });

    if let OverlayKind::Text {
        content,
        font_size,
        text_color,
        bg_color,
        padding,
    } = &mut ov.kind
    {
        ui.add_space(4.0);
        ui.label(RichText::new("Text content (English / فارسی)").color(TEXT_MUTED).size(12.0));
        if ui
            .add(
                egui::TextEdit::multiline(content)
                    .desired_rows(3)
                    .desired_width(ui.available_width()),
            )
            .changed()
        {
            changed = true;
        }
        if ui
            .add(egui::Slider::new(font_size, 12.0..=120.0).text("Size"))
            .changed()
        {
            changed = true;
        }
        if ui
            .add(egui::Slider::new(padding, 0.0..=48.0).text("Padding"))
            .changed()
        {
            changed = true;
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Ink").color(TEXT_MUTED).size(12.0));
            if ui.color_edit_button_srgba_unmultiplied(text_color).changed() {
                changed = true;
            }
            ui.add_space(8.0);
            ui.label(RichText::new("Box").color(TEXT_MUTED).size(12.0));
            if ui.color_edit_button_srgba_unmultiplied(bg_color).changed() {
                changed = true;
            }
        });
    }

    ui.add_space(4.0);
    if ui
        .add(
            egui::Slider::new(&mut ov.transform.opacity, 0.0..=1.0)
                .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                .text("Opacity"),
        )
        .changed()
    {
        changed = true;
    }

    ui.horizontal(|ui| {
        if ui
            .checkbox(&mut ov.transform.show_on_projector, "Show on Display 2")
            .changed()
        {
            changed = true;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if ui
                .add(
                    Button::new(RichText::new("Raise").size(11.5))
                        .fill(BG_RAISED)
                        .stroke(Stroke::new(1.0_f32, HAIRLINE))
                        .corner_radius(CornerRadius::same(4)),
                )
                .clicked()
            {
                ov.transform.z_index += 10;
                changed = true;
            }
            if ui
                .add(
                    Button::new(RichText::new("Lower").size(11.5))
                        .fill(BG_RAISED)
                        .stroke(Stroke::new(1.0_f32, HAIRLINE))
                        .corner_radius(CornerRadius::same(4)),
                )
                .clicked()
            {
                ov.transform.z_index -= 10;
                changed = true;
            }
        });
    });

    ui.add_space(4.0);
    ui.label(RichText::new("Quick snap").color(TEXT_MUTED).size(11.5));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        let snap_btn = |ui: &mut Ui, label: &str| -> bool {
            ui.add(
                Button::new(RichText::new(label).font(FontId::monospace(10.5)).color(TEXT_SECONDARY))
                    .fill(BG_RAISED)
                    .stroke(Stroke::new(1.0_f32, HAIRLINE))
                    .corner_radius(CornerRadius::same(4))
                    .min_size(vec2(34.0, 22.0)),
            )
            .clicked()
        };
        let w = ov.transform.width.clamp(0.05, 1.0);
        let h = ov.transform.height.clamp(0.05, 1.0);
        let m = 0.04_f32;
        if snap_btn(ui, "TL") {
            ov.transform.x = m;
            ov.transform.y = m;
            changed = true;
        }
        if snap_btn(ui, "TR") {
            ov.transform.x = (1.0 - w - m).max(0.0);
            ov.transform.y = m;
            changed = true;
        }
        if snap_btn(ui, "BL") {
            ov.transform.x = m;
            ov.transform.y = (1.0 - h - m).max(0.0);
            changed = true;
        }
        if snap_btn(ui, "BR") {
            ov.transform.x = (1.0 - w - m).max(0.0);
            ov.transform.y = (1.0 - h - m).max(0.0);
            changed = true;
        }
        if snap_btn(ui, "CTR") {
            ov.transform.x = (1.0 - w) * 0.5;
            ov.transform.y = (1.0 - h) * 0.5;
            changed = true;
        }
        if snap_btn(ui, "FILL") {
            ov.transform.x = 0.0;
            ov.transform.y = 0.0;
            ov.transform.width = 1.0;
            ov.transform.height = 1.0;
            changed = true;
        }
    });

    ui.collapsing("Crop edges", |ui| {
        for (idx, label) in ["Left", "Top", "Right", "Bottom"].iter().enumerate() {
            if ui
                .add(
                    egui::Slider::new(&mut ov.transform.crop[idx], 0.0..=0.45)
                        .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                        .text(*label),
                )
                .changed()
            {
                changed = true;
            }
        }
        if ui
            .add(
                Button::new(RichText::new("Reset crop").size(11.5).color(TEXT_SECONDARY))
                    .fill(BG_HOVER)
                    .stroke(Stroke::new(1.0_f32, HAIRLINE))
                    .corner_radius(CornerRadius::same(4)),
            )
            .clicked()
        {
            ov.transform.crop = [0.0; 4];
            changed = true;
        }
    });

    changed
}
