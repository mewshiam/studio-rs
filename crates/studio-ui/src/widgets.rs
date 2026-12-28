use egui::{
    pos2, vec2, Align, Align2, Button, Color32, CornerRadius, FontId, Frame, Layout, Margin, Rect,
    Response, RichText, Sense, Stroke, StrokeKind, Ui,
};
use protocol::{OverlayKind, OverlaySpec};

use crate::theme::{
    ACCENT, ALERT_RED, ALERT_RED_ACTIVE, ALERT_RED_HOVER, BG_CARD, BG_HOVER, BG_RAISED, HAIRLINE,
    HAIRLINE_STRONG, LIVE_GREEN, PRIMARY_ACTIVE, PRIMARY_FILL, PRIMARY_HOVER, PRIMARY_INK,
    RADIUS_CARD, RADIUS_CONTROL, RADIUS_KEYCAP, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
    WARN_AMBER,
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

/// Quiet hairline tally pill with a crisp vector status dot always on the left.
/// Uses exact allocated size + painter so it never reverses or stretches inside `right_to_left` rows.
pub fn tally_badge(ui: &mut Ui, state: TallyState, label: &str) {
    let dot_color = state.dot_color();
    let text_color = if matches!(state, TallyState::Offline) {
        TEXT_MUTED
    } else {
        TEXT_PRIMARY
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(11.5), text_color);
    let pad_x = 9.0_f32;
    let dot_d = 6.2_f32;
    let dot_gap = 6.0_f32;
    let height = 26.0_f32;
    let width = pad_x + dot_d + dot_gap + galley.size().x + pad_x;

    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(RADIUS_CONTROL), BG_CARD);
    painter.rect_stroke(
        rect,
        CornerRadius::same(RADIUS_CONTROL),
        Stroke::new(1.0_f32, HAIRLINE_STRONG),
        StrokeKind::Inside,
    );
    let dot_center = pos2(rect.left() + pad_x + dot_d * 0.5, rect.center().y);
    painter.circle_filled(dot_center, dot_d * 0.5, dot_color);
    let text_pos = pos2(
        rect.left() + pad_x + dot_d + dot_gap,
        rect.center().y - galley.size().y * 0.5,
    );
    painter.galley(text_pos, galley, text_color);
}

/// Grouped graphite surface card with sentence-case title and optional right-side header control.
pub fn section_card(
    ui: &mut Ui,
    title: &str,
    header_right: impl FnOnce(&mut Ui),
    body: impl FnOnce(&mut Ui),
) {
    let outer_w = ui.available_width();
    Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, HAIRLINE))
        .corner_radius(CornerRadius::same(RADIUS_CARD))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            let inner_w = (outer_w - 24.0).max(140.0);
            ui.set_width(inner_w);
            ui.set_max_width(inner_w);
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
            ui.add_space(8.0);
            body(ui);
        });
}

/// Equal-width row of raised secondary buttons flush to the card width.
pub fn equal_action_row(ui: &mut Ui, labels: &[&str]) -> Option<usize> {
    if labels.is_empty() {
        return None;
    }
    let gap = 6.0_f32;
    let total_w = ui.available_width();
    let btn_w = ((total_w - gap * (labels.len() as f32 - 1.0)) / labels.len() as f32).max(40.0);
    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (idx, label) in labels.iter().enumerate() {
            if ui
                .add(
                    Button::new(RichText::new(*label).color(TEXT_PRIMARY).size(12.0))
                        .fill(BG_RAISED)
                        .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
                        .corner_radius(CornerRadius::same(RADIUS_CONTROL))
                        .min_size(vec2(btn_w, 28.0)),
                )
                .clicked()
            {
                clicked = Some(idx);
            }
        }
    });
    clicked
}

/// High-contrast off-white primary action button on dark graphite with proper hover/active overrides.
pub fn primary_button(ui: &mut Ui, label: &str, min_width: Option<f32>) -> Response {
    ui.scope(|ui| {
        let r = CornerRadius::same(RADIUS_CONTROL);
        let w = &mut ui.visuals_mut().widgets;
        w.inactive.bg_fill = PRIMARY_FILL;
        w.inactive.weak_bg_fill = PRIMARY_FILL;
        w.inactive.bg_stroke = Stroke::NONE;
        w.inactive.fg_stroke = Stroke::new(1.0_f32, PRIMARY_INK);
        w.inactive.corner_radius = r;

        w.hovered.bg_fill = PRIMARY_HOVER;
        w.hovered.weak_bg_fill = PRIMARY_HOVER;
        w.hovered.bg_stroke = Stroke::NONE;
        w.hovered.fg_stroke = Stroke::new(1.0_f32, PRIMARY_INK);
        w.hovered.corner_radius = r;

        w.active.bg_fill = PRIMARY_ACTIVE;
        w.active.weak_bg_fill = PRIMARY_ACTIVE;
        w.active.bg_stroke = Stroke::NONE;
        w.active.fg_stroke = Stroke::new(1.0_f32, PRIMARY_INK);
        w.active.corner_radius = r;

        let btn = Button::new(RichText::new(label).color(PRIMARY_INK).size(12.5).strong())
            .corner_radius(r);
        if let Some(mw) = min_width {
            ui.add_sized(vec2(mw, 32.0), btn)
        } else {
            ui.add(btn.min_size(vec2(0.0, 26.0)))
        }
    })
    .inner
}

/// Quiet raised secondary action button with hairline stroke.
pub fn secondary_button(ui: &mut Ui, label: &str) -> Response {
    ui.add(
        Button::new(RichText::new(label).color(TEXT_PRIMARY).size(12.0))
            .fill(BG_RAISED)
            .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
            .corner_radius(CornerRadius::same(RADIUS_CONTROL))
            .min_size(vec2(0.0, 26.0)),
    )
}

/// Full-width raised secondary action button with centered text.
pub fn secondary_button_full(ui: &mut Ui, label: &str, width: f32) -> Response {
    ui.add_sized(
        vec2(width, 32.0),
        Button::new(RichText::new(label).color(TEXT_PRIMARY).size(12.5).strong())
            .fill(BG_RAISED)
            .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
            .corner_radius(CornerRadius::same(RADIUS_CONTROL)),
    )
}

/// Clean Feed Bypass toggle button with proper red hover/active states when engaged.
pub fn bypass_button(ui: &mut Ui, active: bool) -> Response {
    let r = CornerRadius::same(RADIUS_CONTROL);
    if active {
        ui.scope(|ui| {
            let w = &mut ui.visuals_mut().widgets;
            w.inactive.bg_fill = ALERT_RED;
            w.inactive.weak_bg_fill = ALERT_RED;
            w.inactive.bg_stroke = Stroke::new(1.0_f32, ALERT_RED);
            w.inactive.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
            w.inactive.corner_radius = r;

            w.hovered.bg_fill = ALERT_RED_HOVER;
            w.hovered.weak_bg_fill = ALERT_RED_HOVER;
            w.hovered.bg_stroke = Stroke::new(1.0_f32, ALERT_RED_HOVER);
            w.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
            w.hovered.corner_radius = r;

            w.active.bg_fill = ALERT_RED_ACTIVE;
            w.active.weak_bg_fill = ALERT_RED_ACTIVE;
            w.active.bg_stroke = Stroke::new(1.0_f32, ALERT_RED_ACTIVE);
            w.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
            w.active.corner_radius = r;

            ui.add(
                Button::new(RichText::new("Clean feed active").color(Color32::WHITE).size(12.0).strong())
                    .corner_radius(r)
                    .min_size(vec2(0.0, 26.0)),
            )
            .on_hover_text("Restore overlays on output (shortcut: B)")
        })
        .inner
    } else {
        ui.add(
            Button::new(RichText::new("Clean feed").color(TEXT_PRIMARY).size(12.0))
                .fill(BG_RAISED)
                .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
                .corner_radius(r)
                .min_size(vec2(0.0, 26.0)),
        )
        .on_hover_text("Hide all overlays on output (shortcut: B)")
    }
}

/// Small keyboard shortcut keycap using exact allocated size + painter (never expands inside `right_to_left`).
pub fn keycap(ui: &mut Ui, text: &str) {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::monospace(10.5), TEXT_SECONDARY);
    let width = galley.size().x + 12.0;
    let height = 20.0_f32;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(RADIUS_KEYCAP), BG_RAISED);
    painter.rect_stroke(
        rect,
        CornerRadius::same(RADIUS_KEYCAP),
        Stroke::new(1.0_f32, HAIRLINE_STRONG),
        StrokeKind::Inside,
    );
    let text_pos = pos2(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    painter.galley(text_pos, galley, TEXT_SECONDARY);
}

/// 24-segment hardware LED VU meter with exact custom-painted dB scale marks (never overflows).
pub fn vu_meter(ui: &mut Ui, peak: f32) {
    let peak = peak.clamp(0.0, 1.0);
    let segments = 24usize;
    let total_w = ui.available_width().max(120.0);
    let (rect, _) = ui.allocate_exact_size(vec2(total_w, 26.0), Sense::hover());

    let bar_h = 11.0_f32;
    let gap = 2.0_f32;
    let seg_w = ((rect.width() - gap * (segments as f32 - 1.0)) / segments as f32).max(2.0);
    let painter = ui.painter();

    for i in 0..segments {
        let ratio = (i as f32 + 0.5) / segments as f32;
        let x0 = rect.left() + i as f32 * (seg_w + gap);
        let seg_rect = Rect::from_min_size(pos2(x0, rect.top()), vec2(seg_w, bar_h));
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

    let scale_y = rect.top() + bar_h + 3.0;
    let font = FontId::monospace(9.5);
    painter.text(pos2(rect.left(), scale_y), Align2::LEFT_TOP, "-36", font.clone(), TEXT_MUTED);
    painter.text(
        pos2(rect.left() + rect.width() * 0.5, scale_y),
        Align2::CENTER_TOP,
        "-18 dB",
        font.clone(),
        TEXT_MUTED,
    );
    painter.text(
        pos2(rect.left() + rect.width() * 0.83, scale_y),
        Align2::CENTER_TOP,
        "-6",
        font.clone(),
        TEXT_MUTED,
    );
    painter.text(pos2(rect.right(), scale_y), Align2::RIGHT_TOP, "0", font, TEXT_MUTED);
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

/// Consistent 30px overlay layer row with vector selection accent, mono type tag, safe truncation,
/// scoped ON/OFF toggle, and non-overlapping delete button.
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
    let total_w = ui.available_width();

    let row_resp = Frame::new()
        .fill(fill)
        .stroke(border)
        .corner_radius(CornerRadius::same(RADIUS_CONTROL))
        .inner_margin(Margin::symmetric(6, 4))
        .show(ui, |ui| {
            let inner_w = (total_w - 12.0).max(120.0);
            ui.set_width(inner_w);
            ui.set_max_width(inner_w);
            ui.set_min_height(22.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;

                // Left accent bar when selected
                if selected {
                    let (bar, _) = ui.allocate_exact_size(vec2(3.0, 16.0), Sense::hover());
                    ui.painter().rect_filled(bar, CornerRadius::same(1), ACCENT);
                }

                // Scoped visibility toggle pill
                let vis_text = if visible { "ON" } else { "OFF" };
                let vis_fg = if visible { LIVE_GREEN } else { TEXT_MUTED };
                let vis_bg = if visible {
                    Color32::from_rgba_unmultiplied(0x4C, 0xC3, 0x8A, 28)
                } else {
                    BG_CARD
                };
                let vis_hover = if visible {
                    Color32::from_rgba_unmultiplied(0x4C, 0xC3, 0x8A, 48)
                } else {
                    BG_HOVER
                };
                let clicked_vis = ui
                    .scope(|ui| {
                        let w = &mut ui.visuals_mut().widgets;
                        let r = CornerRadius::same(4);
                        w.inactive.bg_fill = vis_bg;
                        w.inactive.weak_bg_fill = vis_bg;
                        w.inactive.bg_stroke = Stroke::new(1.0_f32, HAIRLINE);
                        w.inactive.fg_stroke = Stroke::new(1.0_f32, vis_fg);
                        w.inactive.corner_radius = r;
                        w.hovered.bg_fill = vis_hover;
                        w.hovered.weak_bg_fill = vis_hover;
                        w.hovered.bg_stroke = Stroke::new(1.0_f32, HAIRLINE_STRONG);
                        w.hovered.fg_stroke = Stroke::new(1.0_f32, vis_fg);
                        w.hovered.corner_radius = r;
                        ui.add(
                            Button::new(
                                RichText::new(vis_text)
                                    .font(FontId::monospace(9.5))
                                    .color(vis_fg),
                            )
                            .min_size(vec2(28.0, 20.0)),
                        )
                        .on_hover_text("Toggle visibility (H)")
                        .clicked()
                    })
                    .inner;
                if clicked_vis {
                    action = LayerRowAction::ToggleVisible;
                }

                // Quiet mono type tag
                ui.label(
                    RichText::new(kind_tag)
                        .font(FontId::monospace(10.0))
                        .color(TEXT_MUTED),
                );

                // Strictly bounded middle label so long names never collide with the × button
                let del_reserve = 26.0;
                let max_name_w = (ui.available_width() - del_reserve).max(32.0);
                let name_color = if !visible {
                    TEXT_MUTED
                } else if selected {
                    TEXT_PRIMARY
                } else {
                    TEXT_SECONDARY
                };
                let label_resp = ui.add_sized(
                    vec2(max_name_w, 20.0),
                    egui::Label::new(RichText::new(name).color(name_color).size(12.0))
                        .truncate()
                        .sense(Sense::click()),
                );
                if label_resp.clicked() {
                    action = LayerRowAction::Select;
                }

                // Right-aligned delete button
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
        })
        .response;

    let bg_click = ui.interact(row_resp.rect, ui.make_persistent_id(("layer_row_bg", name, kind_tag)), Sense::click());
    if bg_click.clicked() && action == LayerRowAction::None {
        action = LayerRowAction::Select;
    }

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
/// Designed cleanly for narrow ~236px inner card width with zero row collisions.
pub fn overlay_inspector(ui: &mut Ui, ov: &mut OverlaySpec) -> bool {
    let mut changed = false;

    ui.horizontal(|ui| {
        ui.label(RichText::new("Name").color(TEXT_MUTED).size(11.5));
        let w = ui.available_width().max(80.0);
        if ui
            .add(egui::TextEdit::singleline(&mut ov.name).desired_width(w))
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
        ui.label(
            RichText::new("Text content (English / فارسی)")
                .color(TEXT_MUTED)
                .size(11.5),
        );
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
            ui.label(RichText::new("Ink").color(TEXT_MUTED).size(11.5));
            if ui.color_edit_button_srgba_unmultiplied(text_color).changed() {
                changed = true;
            }
            ui.add_space(10.0);
            ui.label(RichText::new("Box").color(TEXT_MUTED).size(11.5));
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

    // Dedicated row for Display 2 checkbox (never collides with Z-order buttons)
    if ui
        .checkbox(&mut ov.transform.show_on_projector, "Show on Display 2")
        .changed()
    {
        changed = true;
    }

    // Dedicated row for Z-order buttons
    ui.horizontal(|ui| {
        ui.label(RichText::new("Layer order").color(TEXT_MUTED).size(11.5));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if ui
                .add(
                    Button::new(RichText::new("Raise").size(11.0).color(TEXT_PRIMARY))
                        .fill(BG_RAISED)
                        .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
                        .corner_radius(CornerRadius::same(4))
                        .min_size(vec2(48.0, 22.0)),
                )
                .clicked()
            {
                ov.transform.z_index += 10;
                changed = true;
            }
            if ui
                .add(
                    Button::new(RichText::new("Lower").size(11.0).color(TEXT_PRIMARY))
                        .fill(BG_RAISED)
                        .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
                        .corner_radius(CornerRadius::same(4))
                        .min_size(vec2(48.0, 22.0)),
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
    let snap_gap = 4.0_f32;
    let snap_w = ((ui.available_width() - snap_gap * 5.0) / 6.0).max(28.0);
    let w = ov.transform.width.clamp(0.05, 1.0);
    let h = ov.transform.height.clamp(0.05, 1.0);
    let m = 0.04_f32;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = snap_gap;
        let snap_btn = |ui: &mut Ui, label: &str| -> bool {
            ui.add(
                Button::new(
                    RichText::new(label)
                        .font(FontId::monospace(9.5))
                        .color(TEXT_SECONDARY),
                )
                .fill(BG_RAISED)
                .stroke(Stroke::new(1.0_f32, HAIRLINE))
                .corner_radius(CornerRadius::same(4))
                .min_size(vec2(snap_w, 22.0)),
            )
            .clicked()
        };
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
