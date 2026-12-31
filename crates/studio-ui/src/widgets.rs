use egui::{
    pos2, vec2, Align, Align2, Button, Color32, CornerRadius, FontId, Frame, Layout, Margin, Rect,
    Response, RichText, Sense, Stroke, StrokeKind, Ui,
};
use protocol::{
    AudioDeviceInfo, HotRecordState, HotkeyBinding, OverlayId, OverlayKind, OverlaySpec,
    ScreenshotEntry, StoragePaths, TextAlign,
};
use uuid::Uuid;

use crate::rtl;
use crate::theme::{
    ACCENT, ALERT_RED, ALERT_RED_ACTIVE, ALERT_RED_HOVER, BG_CARD, BG_CHROME, BG_HOVER, BG_RAISED,
    HAIRLINE, HAIRLINE_STRONG, LIVE_GREEN, PRIMARY_ACTIVE, PRIMARY_FILL, PRIMARY_HOVER,
    PRIMARY_INK, RADIUS_CARD, RADIUS_CONTROL, RADIUS_KEYCAP, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, WARN_AMBER,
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

/// Strictly width-bounded ComboBox whose selected label and popup items truncate cleanly
/// inside `width` instead of overflowing sibling buttons or expanding off-screen.
pub fn studio_combo_box<R>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    selected_text: impl Into<egui::WidgetText>,
    width: f32,
    menu_contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    let width = width.max(100.0);
    ui.allocate_ui_with_layout(
        vec2(width, 26.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_width(width);
            ui.set_max_width(width);
            egui::ComboBox::from_id_salt(id_salt)
                .selected_text(selected_text)
                .truncate()
                .width(width)
                .show_ui(ui, |ui| {
                    let popup_inner_w = (width - 20.0).max(140.0);
                    ui.set_min_width(popup_inner_w);
                    ui.set_max_width(popup_inner_w);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.spacing_mut().button_padding = vec2(8.0, 4.0);
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                    menu_contents(ui)
                })
        },
    )
    .inner
}

/// Selectable item for `studio_combo_box` with an optional hover tooltip for truncated labels.
pub fn combo_selectable_item(
    ui: &mut Ui,
    selected: bool,
    label: impl Into<egui::WidgetText>,
    tooltip: Option<&str>,
) -> Response {
    let resp = ui.selectable_label(selected, label);
    if let Some(tip) = tooltip {
        if !tip.is_empty() {
            return resp.on_hover_text(tip);
        }
    }
    resp
}

/// Clean Feed Bypass toggle button with proper red hover/active states when engaged.
pub fn bypass_button(ui: &mut Ui, active: bool, hotkey_label: &str) -> Response {
    let r = CornerRadius::same(RADIUS_CONTROL);
    let hk = if hotkey_label.is_empty() {
        "B"
    } else {
        hotkey_label
    };
    let on_tip = format!("Restore overlays on output (hotkey: {hk} / B)");
    let off_tip = format!("Hide all overlays on output (hotkey: {hk} / B)");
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
            .on_hover_text(on_tip)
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
        .on_hover_text(off_tip)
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
    ToggleLock,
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
/// scoped ON/OFF toggle, vector padlock toggle, and non-overlapping delete button.
#[allow(clippy::too_many_arguments)]
pub fn layer_row(
    ui: &mut Ui,
    id: OverlayId,
    name: &str,
    kind_tag: &str,
    visible: bool,
    locked: bool,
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
                ui.spacing_mut().item_spacing.x = 5.0;

                // Left accent bar when selected
                if selected {
                    let (bar, _) = ui.allocate_exact_size(vec2(3.0, 16.0), Sense::hover());
                    ui.painter().rect_filled(
                        bar,
                        CornerRadius::same(1),
                        if locked { WARN_AMBER } else { ACCENT },
                    );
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

                // Strictly bounded middle label so long names never collide with lock / × buttons
                let trailing_reserve = 48.0;
                let max_name_w = (ui.available_width() - trailing_reserve).max(28.0);
                let name_color = if !visible {
                    TEXT_MUTED
                } else if selected {
                    TEXT_PRIMARY
                } else {
                    TEXT_SECONDARY
                };
                let label_resp = ui.add_sized(
                    vec2(max_name_w, 20.0),
                    egui::Label::new(rtl::ui_rich_text(name, 12.0, name_color))
                        .truncate()
                        .sense(Sense::click()),
                );
                if label_resp.clicked() {
                    action = LayerRowAction::Select;
                }

                // Custom vector-painted padlock toggle button
                let (lock_rect, lock_resp) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
                let lock_tip = if locked {
                    "Unlock layer (L)"
                } else {
                    "Lock layer (L)"
                };
                if lock_resp.hovered() {
                    ui.painter()
                        .rect_filled(lock_rect, CornerRadius::same(4), BG_HOVER);
                }
                paint_padlock(ui.painter(), lock_rect.center(), locked);
                if lock_resp.on_hover_text(lock_tip).clicked() {
                    action = LayerRowAction::ToggleLock;
                }

                // Right-aligned delete button (disabled while locked)
                let del_btn = ui.add_enabled(
                    !locked,
                    Button::new(
                        RichText::new("×")
                            .color(if locked {
                                Color32::from_rgba_unmultiplied(
                                    TEXT_MUTED.r(),
                                    TEXT_MUTED.g(),
                                    TEXT_MUTED.b(),
                                    70,
                                )
                            } else {
                                TEXT_MUTED
                            })
                            .size(14.0),
                    )
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::NONE)
                    .min_size(vec2(20.0, 20.0)),
                );
                if del_btn
                    .on_hover_text(if locked {
                        "Unlock layer to delete"
                    } else {
                        "Remove layer (Delete)"
                    })
                    .clicked()
                {
                    action = LayerRowAction::Delete;
                }
            });
        })
        .response;

    let bg_click = ui.interact(
        row_resp.rect,
        ui.make_persistent_id(("layer_row_bg", id)),
        Sense::click(),
    );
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

fn paint_padlock(painter: &egui::Painter, center: egui::Pos2, locked: bool) {
    let color = if locked { WARN_AMBER } else { TEXT_MUTED };
    let body = Rect::from_center_size(center + vec2(0.0, 2.0), vec2(9.0, 6.8));
    if locked {
        painter.rect_filled(body, CornerRadius::same(1), color);
        // Closed shackle arch
        let shackle = Rect::from_center_size(center + vec2(0.0, -2.6), vec2(5.4, 5.2));
        painter.rect_stroke(
            shackle,
            CornerRadius::same(3),
            Stroke::new(1.3_f32, color),
            StrokeKind::Middle,
        );
        painter.circle_filled(body.center(), 1.0, BG_CHROME);
    } else {
        painter.rect_stroke(
            body,
            CornerRadius::same(1),
            Stroke::new(1.1_f32, color),
            StrokeKind::Inside,
        );
        // Open shackle shifted slightly up-left
        let p0 = pos2(center.x - 2.6, center.y - 1.2);
        let p1 = pos2(center.x - 2.6, center.y - 4.4);
        let p2 = pos2(center.x + 1.8, center.y - 4.4);
        painter.line_segment([p0, p1], Stroke::new(1.2_f32, color));
        painter.line_segment([p1, p2], Stroke::new(1.2_f32, color));
    }
}

/// Shared overlay inspector used by both `studio-node` and `operator-desk`.
/// Designed cleanly for narrow ~236px inner card width with zero row collisions.
pub fn overlay_inspector(ui: &mut Ui, ov: &mut OverlaySpec) -> bool {
    let mut changed = false;

    ui.horizontal(|ui| {
        if ui
            .checkbox(&mut ov.transform.locked, "Lock overlay")
            .on_hover_text("Prevent moving, resizing, editing, or deleting this overlay (L)")
            .changed()
        {
            changed = true;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            keycap(ui, "L");
        });
    });
    ui.add_space(4.0);

    let locked = ov.transform.locked;
    ui.add_enabled_ui(!locked, |ui| {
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
        align,
    } = &mut ov.kind
    {
        let has_rtl = rtl::contains_rtl(content);
        ui.add_space(4.0);
        ui.label(rtl::ui_rich_text(
            "Text content (English / فارسی)",
            11.5,
            TEXT_MUTED,
        ));
        let mut te = egui::TextEdit::multiline(content)
            .desired_rows(3)
            .desired_width(ui.available_width());
        if has_rtl || *align == TextAlign::Right {
            te = te.font(FontId::new(13.0, rtl::persian_font_family()));
            let h_align = match *align {
                TextAlign::Left => Align::LEFT,
                TextAlign::Center => Align::Center,
                TextAlign::Right | TextAlign::Auto => Align::RIGHT,
            };
            te = te.horizontal_align(h_align);
        } else if *align == TextAlign::Center {
            te = te.horizontal_align(Align::Center);
        }
        if ui.add(te).changed() {
            changed = true;
        }

        if has_rtl {
            let shaped_preview = rtl::shape_for_egui(content);
            Frame::new()
                .fill(BG_CHROME)
                .stroke(Stroke::new(1.0_f32, HAIRLINE))
                .corner_radius(CornerRadius::same(RADIUS_KEYCAP))
                .inner_margin(Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let layout_align = match *align {
                        TextAlign::Left => Layout::left_to_right(Align::Center),
                        TextAlign::Center => Layout::top_down(Align::Center),
                        TextAlign::Right | TextAlign::Auto => {
                            Layout::top_down(Align::RIGHT)
                        }
                    };
                    ui.with_layout(layout_align, |ui| {
                        ui.label(
                            RichText::new(shaped_preview.as_ref())
                                .font(FontId::new(13.0, rtl::persian_font_family()))
                                .color(TEXT_PRIMARY),
                        );
                    });
                });
        }

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Align").color(TEXT_MUTED).size(11.5));
            let gap = 4.0_f32;
            let btn_w = ((ui.available_width() - gap * 3.0) / 4.0).max(36.0);
            ui.spacing_mut().item_spacing.x = gap;
            for (val, label) in [
                (TextAlign::Auto, "Auto"),
                (TextAlign::Left, "L"),
                (TextAlign::Center, "C"),
                (TextAlign::Right, "R"),
            ] {
                let active = *align == val;
                let fill = if active { BG_HOVER } else { BG_RAISED };
                let stroke = if active {
                    Stroke::new(1.0_f32, ACCENT)
                } else {
                    Stroke::new(1.0_f32, HAIRLINE)
                };
                let fg = if active { TEXT_PRIMARY } else { TEXT_SECONDARY };
                if ui
                    .add(
                        Button::new(RichText::new(label).size(11.0).color(fg))
                            .fill(fill)
                            .stroke(stroke)
                            .corner_radius(CornerRadius::same(4))
                            .min_size(vec2(btn_w, 22.0)),
                    )
                    .on_hover_text(match val {
                        TextAlign::Auto => "Auto (RTL right, LTR left)",
                        TextAlign::Left => "Align left",
                        TextAlign::Center => "Align center",
                        TextAlign::Right => "Align right (RTL)",
                    })
                    .clicked()
                {
                    *align = val;
                    changed = true;
                }
            }
        });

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
    }); // end add_enabled_ui(!locked)

    changed
}

/// Prominent Talkback button supporting both Toggle and Push-to-Talk (hold) modes.
/// Returns `(clicked_toggle, ptt_held)`.
pub fn talkback_button(
    ui: &mut Ui,
    live: bool,
    push_to_talk: bool,
    enabled: bool,
    hotkey_label: &str,
    width: f32,
) -> (bool, bool) {
    let hk = if hotkey_label.is_empty() {
        "none"
    } else {
        hotkey_label
    };
    let label = if push_to_talk {
        if live {
            "Talking (PTT) · Live"
        } else {
            "Hold to talk (PTT)"
        }
    } else if live {
        "Talking · Click to stop"
    } else if enabled {
        "Talkback armed"
    } else {
        "Talk to User 1"
    };
    let tip = if push_to_talk {
        format!("Hold button or global hotkey ({hk}) to talk to User 1")
    } else {
        format!("Toggle one-way talkback to User 1 (global hotkey: {hk})")
    };

    let r = CornerRadius::same(RADIUS_CONTROL);
    let sense = if push_to_talk {
        Sense::click_and_drag()
    } else {
        Sense::click()
    };

    let green_hover = Color32::from_rgb(0x5B, 0xD1, 0x99);
    let green_active = Color32::from_rgb(0x3D, 0xAB, 0x77);
    let resp = ui
        .scope(|ui| {
            let w = &mut ui.visuals_mut().widgets;
            if live {
                w.inactive.bg_fill = LIVE_GREEN;
                w.inactive.weak_bg_fill = LIVE_GREEN;
                w.inactive.bg_stroke = Stroke::new(1.0_f32, LIVE_GREEN);
                w.inactive.fg_stroke = Stroke::new(1.0_f32, PRIMARY_INK);
                w.inactive.corner_radius = r;

                w.hovered.bg_fill = green_hover;
                w.hovered.weak_bg_fill = green_hover;
                w.hovered.bg_stroke = Stroke::new(1.0_f32, green_hover);
                w.hovered.fg_stroke = Stroke::new(1.0_f32, PRIMARY_INK);
                w.hovered.corner_radius = r;

                w.active.bg_fill = green_active;
                w.active.weak_bg_fill = green_active;
                w.active.bg_stroke = Stroke::new(1.0_f32, green_active);
                w.active.fg_stroke = Stroke::new(1.0_f32, PRIMARY_INK);
                w.active.corner_radius = r;

                ui.add_sized(
                    vec2(width, 32.0),
                    Button::new(RichText::new(label).color(PRIMARY_INK).size(12.5).strong())
                        .corner_radius(r)
                        .sense(sense),
                )
            } else {
                ui.add_sized(
                    vec2(width, 32.0),
                    Button::new(RichText::new(label).color(TEXT_PRIMARY).size(12.5).strong())
                        .fill(BG_RAISED)
                        .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
                        .corner_radius(r)
                        .sense(sense),
                )
            }
        })
        .inner
        .on_hover_text(tip);

    let clicked_toggle = !push_to_talk && resp.clicked();
    let ptt_held = push_to_talk && (resp.is_pointer_button_down_on() || resp.dragged());
    (clicked_toggle, ptt_held)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyRowAction {
    None,
    StartRecord,
    Clear,
}

/// Compact hotkey binding row with live status dot, record button, and clear button.
pub fn hotkey_row(
    ui: &mut Ui,
    label: &str,
    binding: Option<&HotkeyBinding>,
    is_recording: bool,
    active: bool,
    error: Option<&str>,
) -> HotkeyRowAction {
    let mut action = HotkeyRowAction::None;

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let dot_color = if error.is_some() {
            ALERT_RED
        } else if active {
            LIVE_GREEN
        } else {
            TEXT_MUTED
        };
        let (dot_rect, _) = ui.allocate_exact_size(vec2(8.0, 18.0), Sense::hover());
        ui.painter()
            .circle_filled(dot_rect.center(), 3.0, dot_color);

        ui.label(RichText::new(label).color(TEXT_SECONDARY).size(12.0));

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if binding.is_some() && !is_recording {
                if ui
                    .add(
                        Button::new(RichText::new("×").color(TEXT_MUTED).size(13.0))
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::NONE)
                            .min_size(vec2(20.0, 22.0)),
                    )
                    .on_hover_text("Clear hotkey")
                    .clicked()
                {
                    action = HotkeyRowAction::Clear;
                }
            }

            let btn_text = if is_recording {
                "Press key…".to_string()
            } else {
                binding
                    .map(|b| b.display_label())
                    .unwrap_or_else(|| "Unbound".to_string())
            };
            let stroke = if is_recording {
                Stroke::new(1.0_f32, ACCENT)
            } else {
                Stroke::new(1.0_f32, HAIRLINE_STRONG)
            };
            let fg = if is_recording {
                ACCENT
            } else if binding.is_some() {
                TEXT_PRIMARY
            } else {
                TEXT_MUTED
            };
            let resp = ui.add(
                Button::new(RichText::new(btn_text).font(FontId::monospace(10.5)).color(fg))
                    .fill(BG_RAISED)
                    .stroke(stroke)
                    .corner_radius(CornerRadius::same(RADIUS_KEYCAP))
                    .min_size(vec2(76.0, 22.0)),
            );
            let resp = if let Some(err) = error {
                resp.on_hover_text(err)
            } else {
                resp.on_hover_text("Click to record global hotkey (Esc to cancel)")
            };
            if resp.clicked() {
                action = HotkeyRowAction::StartRecord;
            }
        });
    });

    if let Some(err) = error {
        ui.label(RichText::new(err).color(ALERT_RED).size(10.5));
    }

    action
}

/// Captures the next non-modifier key pressed in `egui` (using `physical_key` when available
/// so hotkey capture works identically on Persian and English keyboard layouts).
/// Returns `Some(None)` if cancelled with Escape, `Some(Some(binding))` if captured, or `None` while waiting.
pub fn capture_egui_hotkey(ctx: &egui::Context) -> Option<Option<HotkeyBinding>> {
    ctx.input(|i| {
        for ev in &i.events {
            if let egui::Event::Key {
                key,
                physical_key,
                pressed: true,
                repeat: false,
                modifiers,
            } = ev
            {
                if *key == egui::Key::Escape {
                    return Some(None);
                }
                let src_key = physical_key.unwrap_or(*key);
                if let Some(name) = egui_key_to_name(src_key) {
                    return Some(Some(HotkeyBinding {
                        ctrl: modifiers.ctrl || modifiers.command,
                        alt: modifiers.alt,
                        shift: modifiers.shift,
                        key: name.to_string(),
                    }));
                }
            }
        }
        None
    })
}

fn egui_key_to_name(key: egui::Key) -> Option<&'static str> {
    use egui::Key;
    let name = match key {
        Key::F1 => "F1",
        Key::F2 => "F2",
        Key::F3 => "F3",
        Key::F4 => "F4",
        Key::F5 => "F5",
        Key::F6 => "F6",
        Key::F7 => "F7",
        Key::F8 => "F8",
        Key::F9 => "F9",
        Key::F10 => "F10",
        Key::F11 => "F11",
        Key::F12 => "F12",
        Key::A => "A",
        Key::B => "B",
        Key::C => "C",
        Key::D => "D",
        Key::E => "E",
        Key::F => "F",
        Key::G => "G",
        Key::H => "H",
        Key::I => "I",
        Key::J => "J",
        Key::K => "K",
        Key::L => "L",
        Key::M => "M",
        Key::N => "N",
        Key::O => "O",
        Key::P => "P",
        Key::Q => "Q",
        Key::R => "R",
        Key::S => "S",
        Key::T => "T",
        Key::U => "U",
        Key::V => "V",
        Key::W => "W",
        Key::X => "X",
        Key::Y => "Y",
        Key::Z => "Z",
        Key::Num0 => "0",
        Key::Num1 => "1",
        Key::Num2 => "2",
        Key::Num3 => "3",
        Key::Num4 => "4",
        Key::Num5 => "5",
        Key::Num6 => "6",
        Key::Num7 => "7",
        Key::Num8 => "8",
        Key::Num9 => "9",
        Key::Space => "Space",
        Key::Insert => "Insert",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "PageUp",
        Key::PageDown => "PageDown",
        Key::Backtick => "Backquote",
        Key::Minus => "Minus",
        Key::Equals => "Equals",
        Key::OpenBracket => "LeftBracket",
        Key::CloseBracket => "RightBracket",
        Key::Backslash => "Backslash",
        Key::Semicolon => "Semicolon",
        Key::Quote => "Quote",
        Key::Comma => "Comma",
        Key::Period => "Period",
        Key::Slash => "Slash",
        _ => return None,
    };
    Some(name)
}

fn format_mm_ss(secs: f32) -> String {
    let total = secs.max(0.0).floor() as u32;
    let m = total / 60;
    let s = total % 60;
    format!("{m:02}:{s:02}")
}

/// Compact top-bar Hot Record toggle pill with elapsed timer when recording.
pub fn hot_record_top_button(
    ui: &mut Ui,
    recording: bool,
    elapsed_secs: f32,
    hotkey_label: &str,
) -> Response {
    let hk = if hotkey_label.is_empty() {
        "F10"
    } else {
        hotkey_label
    };
    let r = CornerRadius::same(RADIUS_CONTROL);
    if recording {
        let label = format!("● HOT {}", format_mm_ss(elapsed_secs));
        let tip = format!("Stop Hot Recording raw System 1 feed (hotkey: {hk})");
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
                Button::new(
                    RichText::new(label)
                        .font(FontId::monospace(11.5))
                        .color(Color32::WHITE)
                        .strong(),
                )
                .corner_radius(r)
                .min_size(vec2(0.0, 26.0)),
            )
            .on_hover_text(tip)
        })
        .inner
    } else {
        let tip = format!("Record raw System 1 video + audio & transcribe (hotkey: {hk})");
        ui.add(
            Button::new(RichText::new("● Hot").color(ALERT_RED).size(12.0).strong())
                .fill(BG_RAISED)
                .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
                .corner_radius(r)
                .min_size(vec2(0.0, 26.0)),
        )
        .on_hover_text(tip)
    }
}

/// Compact top-bar Full Background Recording toggle pill (amber theme, visually distinct from Hot Record).
pub fn full_record_top_button(ui: &mut Ui, recording: bool, elapsed_secs: f32) -> Response {
    let r = CornerRadius::same(RADIUS_CONTROL);
    if recording {
        let label = format!("● FULL {}", format_mm_ss(elapsed_secs));
        let tip = "Stop full background recording (composited video + overlays + all audio)";
        ui.scope(|ui| {
            let w = &mut ui.visuals_mut().widgets;
            w.inactive.bg_fill = WARN_AMBER;
            w.inactive.weak_bg_fill = WARN_AMBER;
            w.inactive.bg_stroke = Stroke::new(1.0_f32, WARN_AMBER);
            w.inactive.fg_stroke = Stroke::new(1.0_f32, PRIMARY_INK);
            w.inactive.corner_radius = r;
            let hover = Color32::from_rgb(0xF0, 0xB8, 0x4E);
            let active = Color32::from_rgb(0xCC, 0x94, 0x2F);
            w.hovered.bg_fill = hover;
            w.hovered.weak_bg_fill = hover;
            w.hovered.bg_stroke = Stroke::new(1.0_f32, hover);
            w.hovered.fg_stroke = Stroke::new(1.0_f32, PRIMARY_INK);
            w.hovered.corner_radius = r;
            w.active.bg_fill = active;
            w.active.weak_bg_fill = active;
            w.active.bg_stroke = Stroke::new(1.0_f32, active);
            w.active.fg_stroke = Stroke::new(1.0_f32, PRIMARY_INK);
            w.active.corner_radius = r;
            ui.add(
                Button::new(
                    RichText::new(label)
                        .font(FontId::monospace(11.5))
                        .color(PRIMARY_INK)
                        .strong(),
                )
                .corner_radius(r)
                .min_size(vec2(0.0, 26.0)),
            )
            .on_hover_text(tip)
        })
        .inner
    } else {
        let tip = "Start full background recording (composited video + overlays + System 1 & live talkback audio)";
        ui.add(
            Button::new(RichText::new("● Full").color(WARN_AMBER).size(12.0).strong())
                .fill(BG_RAISED)
                .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
                .corner_radius(r)
                .min_size(vec2(0.0, 26.0)),
        )
        .on_hover_text(tip)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum HotRecordUiAction {
    None,
    ToggleRecord,
    ToggleFullRecord,
    SetAutoFullRecord(bool),
    UpdateConfig {
        model_id: String,
        custom_model_path: Option<String>,
        language: String,
        use_cuda: bool,
        auto_transcribe: bool,
    },
    SetRecordAudioInput(Option<String>),
    DownloadModel(String),
    DownloadRuntime {
        cuda: bool,
    },
    BrowseLocalModel,
    CopyText(String),
    AddTextOverlay(String),
    ClearHistory,
}

/// Shared Recording (Full Background + Hot Raw) & Offline Whisper Large card for both `studio-node` and `operator-desk`.
pub fn hot_record_whisper_card(
    ui: &mut Ui,
    state: &HotRecordState,
    audio_inputs: &[AudioDeviceInfo],
    record_audio_input: Option<&str>,
    hotkey_label: &str,
    allow_local_browse: bool,
) -> HotRecordUiAction {
    let mut action = HotRecordUiAction::None;
    let hk = if hotkey_label.is_empty() {
        "F10"
    } else {
        hotkey_label
    };

    let (badge_state, badge_label) = if state.recording && state.full_recording {
        (TallyState::Alert, "HOT + FULL".to_string())
    } else if state.recording {
        (
            TallyState::Alert,
            format!("HOT {}", format_mm_ss(state.recording_elapsed_secs)),
        )
    } else if state.full_recording {
        (
            TallyState::Standby,
            format!("FULL {}", format_mm_ss(state.full_recording_elapsed_secs)),
        )
    } else if state.transcribing {
        (TallyState::Standby, "Whisper…".to_string())
    } else if state.downloading {
        (
            TallyState::Standby,
            format!("{:.0}%", state.download_progress * 100.0),
        )
    } else if state.cuda_runtime_installed || state.cpu_runtime_installed {
        (
            TallyState::Live,
            if state.active_backend.is_empty() || state.active_backend == "Idle" {
                "Ready".to_string()
            } else {
                state.active_backend.clone()
            },
        )
    } else {
        (TallyState::Offline, "Setup".to_string())
    };

    section_card(
        ui,
        "Recording & Whisper",
        |ui| {
            tally_badge(ui, badge_state, &badge_label);
        },
        |ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            let full_w = ui.available_width();

            // 1. Full Background Recording (Composited video + overlays + System 1 & live talkback audio)
            ui.label(
                RichText::new("Full background record (Video + Overlays + Audio)")
                    .color(TEXT_MUTED)
                    .size(11.0),
            );
            let full_rec_resp = if state.full_recording {
                ui.scope(|ui| {
                    let r = CornerRadius::same(RADIUS_CONTROL);
                    let w = &mut ui.visuals_mut().widgets;
                    w.inactive.bg_fill = WARN_AMBER;
                    w.inactive.weak_bg_fill = WARN_AMBER;
                    w.inactive.bg_stroke = Stroke::new(1.0_f32, WARN_AMBER);
                    w.inactive.fg_stroke = Stroke::new(1.0_f32, PRIMARY_INK);
                    w.inactive.corner_radius = r;
                    let hover = Color32::from_rgb(0xF0, 0xB8, 0x4E);
                    let active = Color32::from_rgb(0xCC, 0x94, 0x2F);
                    w.hovered.bg_fill = hover;
                    w.hovered.weak_bg_fill = hover;
                    w.hovered.bg_stroke = Stroke::new(1.0_f32, hover);
                    w.hovered.fg_stroke = Stroke::new(1.0_f32, PRIMARY_INK);
                    w.hovered.corner_radius = r;
                    w.active.bg_fill = active;
                    w.active.weak_bg_fill = active;
                    w.active.bg_stroke = Stroke::new(1.0_f32, active);
                    w.active.fg_stroke = Stroke::new(1.0_f32, PRIMARY_INK);
                    w.active.corner_radius = r;
                    ui.add_sized(
                        vec2(full_w, 30.0),
                        Button::new(
                            RichText::new(format!(
                                "■ Stop full record ({})",
                                format_mm_ss(state.full_recording_elapsed_secs)
                            ))
                            .color(PRIMARY_INK)
                            .size(12.0)
                            .strong(),
                        )
                        .corner_radius(r),
                    )
                })
                .inner
                .on_hover_text("Stop full background recording and finalize MP4")
            } else {
                ui.add_sized(
                    vec2(full_w, 30.0),
                    Button::new(
                        RichText::new("● Start full background record")
                            .color(WARN_AMBER)
                            .size(12.0)
                            .strong(),
                    )
                    .fill(BG_RAISED)
                    .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
                    .corner_radius(CornerRadius::same(RADIUS_CONTROL)),
                )
                .on_hover_text(
                    "Record full composited scene (overlays + System 1 audio + live talkback) to recordings/full_*.mp4",
                )
            };
            if full_rec_resp.clicked() {
                action = HotRecordUiAction::ToggleFullRecord;
            }
            let mut auto_full = state.auto_full_record;
            if ui
                .checkbox(&mut auto_full, "Auto-start on launch")
                .changed()
            {
                action = HotRecordUiAction::SetAutoFullRecord(auto_full);
            }
            if !state.full_recording_status.is_empty() {
                ui.label(
                    RichText::new(&state.full_recording_status)
                        .color(
                            if state.full_recording_status.contains("failed")
                                || state.full_recording_status.contains("unavailable")
                            {
                                ALERT_RED
                            } else {
                                TEXT_MUTED
                            },
                        )
                        .size(10.5),
                );
            }

            ui.add_space(2.0);
            ui.separator();
            ui.add_space(2.0);

            // 2. Hot Record (Raw System 1 + Whisper Large)
            ui.label(
                RichText::new("Hot record (Raw System 1 + Whisper)")
                    .color(TEXT_MUTED)
                    .size(11.0),
            );
            let rec_resp = if state.recording {
                ui.scope(|ui| {
                    let r = CornerRadius::same(RADIUS_CONTROL);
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
                    ui.add_sized(
                        vec2(full_w, 32.0),
                        Button::new(
                            RichText::new(format!(
                                "■ Stop & transcribe ({})",
                                format_mm_ss(state.recording_elapsed_secs)
                            ))
                            .color(Color32::WHITE)
                            .size(12.0)
                            .strong(),
                        )
                        .corner_radius(r),
                    )
                })
                .inner
                .on_hover_text(format!("Stop recording raw System 1 feed (hotkey: {hk})"))
            } else {
                ui.add_sized(
                    vec2(full_w, 32.0),
                    Button::new(
                        RichText::new("● Start hot record (Raw)")
                            .color(TEXT_PRIMARY)
                            .size(12.0)
                            .strong(),
                    )
                    .fill(BG_RAISED)
                    .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
                    .corner_radius(CornerRadius::same(RADIUS_CONTROL)),
                )
                .on_hover_text(format!(
                    "Record raw System 1 video + audio without overlays/talkback (hotkey: {hk})"
                ))
            };
            if rec_resp.clicked() {
                action = HotRecordUiAction::ToggleRecord;
            }

            // Record audio input selector (defaults to System 1 capture input)
            ui.label(
                RichText::new("Record audio (Input)")
                    .color(TEXT_MUTED)
                    .size(11.0),
            );
            let rec_in_label = record_audio_input.unwrap_or("Same as System 1 input");
            studio_combo_box(
                ui,
                "hr_record_audio_in",
                rec_in_label,
                (full_w - 2.0).max(120.0),
                |ui| {
                    if combo_selectable_item(
                        ui,
                        record_audio_input.is_none(),
                        "Same as System 1 input",
                        None,
                    )
                    .clicked()
                    {
                        action = HotRecordUiAction::SetRecordAudioInput(None);
                    }
                    for d in audio_inputs {
                        if combo_selectable_item(
                            ui,
                            record_audio_input == Some(&d.name),
                            &d.name,
                            Some(d.name.as_str()),
                        )
                        .clicked()
                        {
                            action = HotRecordUiAction::SetRecordAudioInput(Some(d.name.clone()));
                        }
                    }
                },
            );

            // Runtime download pills (CUDA + CPU)
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let half = ((full_w - 5.0) * 0.5).max(60.0);
                let cuda_text = if state.cuda_runtime_installed {
                    "CUDA ✓"
                } else {
                    "Get CUDA"
                };
                if ui
                    .add_enabled(
                        !state.downloading,
                        Button::new(
                            RichText::new(cuda_text)
                                .size(11.0)
                                .color(if state.cuda_runtime_installed {
                                    LIVE_GREEN
                                } else {
                                    TEXT_PRIMARY
                                }),
                        )
                        .fill(BG_RAISED)
                        .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
                        .corner_radius(CornerRadius::same(4))
                        .min_size(vec2(half, 24.0)),
                    )
                    .on_hover_text("Download Whisper CUDA 12 runtime (~690 MB) from repo mirror")
                    .clicked()
                {
                    action = HotRecordUiAction::DownloadRuntime { cuda: true };
                }

                let cpu_text = if state.cpu_runtime_installed {
                    "CPU ✓"
                } else {
                    "Get CPU"
                };
                if ui
                    .add_enabled(
                        !state.downloading,
                        Button::new(
                            RichText::new(cpu_text)
                                .size(11.0)
                                .color(if state.cpu_runtime_installed {
                                    LIVE_GREEN
                                } else {
                                    TEXT_PRIMARY
                                }),
                        )
                        .fill(BG_RAISED)
                        .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
                        .corner_radius(CornerRadius::same(4))
                        .min_size(vec2(half, 24.0)),
                    )
                    .on_hover_text("Download Whisper CPU runtime (~4 MB) from repo mirror")
                    .clicked()
                {
                    action = HotRecordUiAction::DownloadRuntime { cuda: false };
                }
            });

            // Model selector
            let mut next_model = state.selected_model_id.clone();
            let mut next_custom = state.custom_model_path.clone();
            let mut next_lang = if state.whisper_language.is_empty() {
                "fa".to_string()
            } else {
                state.whisper_language.clone()
            };
            let mut next_cuda = state.whisper_use_cuda;
            let mut next_auto = state.auto_transcribe;
            let mut cfg_changed = false;

            let selected_info = state.models.iter().find(|m| m.id == next_model);
            let selected_label = if let Some(ref custom) = next_custom {
                format!("Custom: {}", custom.rsplit(['\\', '/']).next().unwrap_or(custom))
            } else if let Some(m) = selected_info {
                format!("{} ({} MB){}", m.label, m.size_mb, if m.installed { " ✓" } else { "" })
            } else {
                "Select model...".to_string()
            };

            studio_combo_box(
                ui,
                "whisper_model_sel",
                selected_label,
                (full_w - 2.0).max(120.0),
                |ui| {
                    for m in &state.models {
                        let txt = format!(
                            "{} ({} MB){}",
                            m.label,
                            m.size_mb,
                            if m.installed { " ✓" } else { "" }
                        );
                        let active = next_custom.is_none() && next_model == m.id;
                        if combo_selectable_item(ui, active, &txt, Some(txt.as_str())).clicked() {
                            next_model = m.id.clone();
                            next_custom = None;
                            cfg_changed = true;
                        }
                    }
                },
            );

            // Model download + optional local .bin browse
            let model_installed = next_custom.is_some()
                || selected_info.is_some_and(|m| m.installed);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let dl_w = if allow_local_browse {
                    ((full_w - 5.0) * 0.62).max(80.0)
                } else {
                    full_w
                };
                let dl_label = if model_installed {
                    "Re-download model"
                } else {
                    "Download model"
                };
                if ui
                    .add_enabled(
                        !state.downloading && !next_model.is_empty(),
                        Button::new(RichText::new(dl_label).size(11.0).color(TEXT_PRIMARY))
                            .fill(BG_RAISED)
                            .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
                            .corner_radius(CornerRadius::same(4))
                            .min_size(vec2(dl_w, 24.0)),
                    )
                    .on_hover_text("Download from GitHub repo mirror (auto-fallback to HuggingFace)")
                    .clicked()
                {
                    action = HotRecordUiAction::DownloadModel(next_model.clone());
                }
                if allow_local_browse {
                    let b_w = (full_w - dl_w - 5.0).max(52.0);
                    if ui
                        .add(
                            Button::new(RichText::new("Browse…").size(11.0).color(TEXT_SECONDARY))
                                .fill(BG_RAISED)
                                .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                .corner_radius(CornerRadius::same(4))
                                .min_size(vec2(b_w, 24.0)),
                        )
                        .on_hover_text("Use an already downloaded local .bin GGML model file")
                        .clicked()
                    {
                        action = HotRecordUiAction::BrowseLocalModel;
                    }
                }
            });

            if state.downloading {
                ui.add(
                    egui::ProgressBar::new(state.download_progress.clamp(0.0, 1.0))
                        .show_percentage()
                        .text(state.download_label.as_str()),
                );
            }

            // Language selector (FA / Auto / EN)
            ui.horizontal(|ui| {
                ui.label(RichText::new("Lang").color(TEXT_MUTED).size(11.0));
                let gap = 4.0_f32;
                let bw = ((ui.available_width() - gap * 2.0) / 3.0).max(36.0);
                ui.spacing_mut().item_spacing.x = gap;
                for (code, lbl) in [("fa", "FA"), ("auto", "Auto"), ("en", "EN")] {
                    let active = next_lang == code;
                    if ui
                        .add(
                            Button::new(
                                RichText::new(lbl)
                                    .size(11.0)
                                    .color(if active { TEXT_PRIMARY } else { TEXT_SECONDARY }),
                            )
                            .fill(if active { BG_HOVER } else { BG_RAISED })
                            .stroke(Stroke::new(
                                1.0_f32,
                                if active { ACCENT } else { HAIRLINE },
                            ))
                            .corner_radius(CornerRadius::same(4))
                            .min_size(vec2(bw, 22.0)),
                        )
                        .clicked()
                    {
                        next_lang = code.to_string();
                        cfg_changed = true;
                    }
                }
            });

            ui.horizontal(|ui| {
                if ui
                    .checkbox(&mut next_cuda, "CUDA + CPU fallback")
                    .changed()
                {
                    cfg_changed = true;
                }
                if ui.checkbox(&mut next_auto, "Auto").changed() {
                    cfg_changed = true;
                }
            });

            if cfg_changed && matches!(action, HotRecordUiAction::None) {
                action = HotRecordUiAction::UpdateConfig {
                    model_id: next_model,
                    custom_model_path: next_custom,
                    language: next_lang,
                    use_cuda: next_cuda,
                    auto_transcribe: next_auto,
                };
            }

            if !state.whisper_status.is_empty() {
                ui.label(
                    RichText::new(&state.whisper_status)
                        .color(if state.whisper_status.starts_with("Error") || state.whisper_status.contains("failed") {
                            ALERT_RED
                        } else if state.transcribing {
                            WARN_AMBER
                        } else {
                            TEXT_MUTED
                        })
                        .size(10.5),
                );
            }

            // Latest transcript box (RTL-shaped Persian + Copy + + Overlay)
            if let Some(ref latest) = state.latest_transcript {
                ui.add_space(2.0);
                let has_rtl = rtl::contains_rtl(&latest.text);
                let shaped = rtl::shape_for_egui(&latest.text);
                Frame::new()
                    .fill(BG_CHROME)
                    .stroke(Stroke::new(1.0_f32, HAIRLINE))
                    .corner_radius(CornerRadius::same(RADIUS_KEYCAP))
                    .inner_margin(Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let layout = if has_rtl {
                            Layout::top_down(Align::RIGHT)
                        } else {
                            Layout::top_down(Align::LEFT)
                        };
                        ui.with_layout(layout, |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(shaped.as_ref())
                                        .font(if has_rtl {
                                            FontId::new(12.5, rtl::persian_font_family())
                                        } else {
                                            FontId::proportional(12.0)
                                        })
                                        .color(TEXT_PRIMARY),
                                )
                                .wrap(),
                            );
                        });
                        ui.add_space(3.0);
                        ui.label(
                            RichText::new(format!(
                                "{} · {:.1}s · {}",
                                latest.backend_used, latest.duration_secs, latest.timestamp_label
                            ))
                            .font(FontId::monospace(9.5))
                            .color(TEXT_MUTED),
                        );
                    });

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    let half = ((full_w - 5.0) * 0.5).max(60.0);
                    if ui
                        .add(
                            Button::new(RichText::new("Copy text").size(11.0).color(TEXT_PRIMARY))
                                .fill(BG_RAISED)
                                .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
                                .corner_radius(CornerRadius::same(4))
                                .min_size(vec2(half, 24.0)),
                        )
                        .clicked()
                    {
                        action = HotRecordUiAction::CopyText(latest.text.clone());
                    }
                    if ui
                        .add(
                            Button::new(RichText::new("+ Text Overlay").size(11.0).color(TEXT_PRIMARY))
                                .fill(BG_RAISED)
                                .stroke(Stroke::new(1.0_f32, ACCENT))
                                .corner_radius(CornerRadius::same(4))
                                .min_size(vec2(half, 24.0)),
                        )
                        .clicked()
                    {
                        action = HotRecordUiAction::AddTextOverlay(latest.text.clone());
                    }
                });
            }

            // Collapsible recent transcripts list
            if state.recent_transcripts.len() > 1 {
                ui.collapsing(
                    format!("Recent clips ({})", state.recent_transcripts.len()),
                    |ui| {
                        for entry in &state.recent_transcripts {
                            let preview: String = entry.text.chars().take(48).collect();
                            let suffix = if entry.text.chars().count() > 48 {
                                "…"
                            } else {
                                ""
                            };
                            Frame::new()
                                .fill(BG_CHROME)
                                .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(Margin::symmetric(6, 4))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        rtl::ui_rich_text(
                                            &format!("{preview}{suffix}"),
                                            11.0,
                                            TEXT_SECONDARY,
                                        ),
                                    );
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!("{:.1}s", entry.duration_secs))
                                                .font(FontId::monospace(9.5))
                                                .color(TEXT_MUTED),
                                        );
                                        if ui
                                            .small_button("Copy")
                                            .clicked()
                                        {
                                            action = HotRecordUiAction::CopyText(entry.text.clone());
                                        }
                                        if ui
                                            .small_button("+ Overlay")
                                            .clicked()
                                        {
                                            action = HotRecordUiAction::AddTextOverlay(entry.text.clone());
                                        }
                                    });
                                });
                            ui.add_space(3.0);
                        }
                        if ui.small_button("Clear history").clicked() {
                            action = HotRecordUiAction::ClearHistory;
                        }
                    },
                );
            }
        },
    );

    action
}

/// Compact top-bar clean screenshot button (captures raw capture-card frame without overlays).
pub fn screenshot_top_button(ui: &mut Ui) -> Response {
    let r = CornerRadius::same(RADIUS_CONTROL);
    ui.add(
        Button::new(
            RichText::new("Shot")
                .color(TEXT_PRIMARY)
                .size(12.0)
                .strong(),
        )
        .fill(BG_RAISED)
        .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
        .corner_radius(r)
        .min_size(vec2(0.0, 26.0)),
    )
    .on_hover_text("Save clean capture-card screenshot (no overlays) to folder & clipboard")
}

/// Compact top-bar Settings button with a subtle dot when an update is available or ready.
pub fn settings_top_button(ui: &mut Ui, has_update_badge: bool) -> Response {
    let r = CornerRadius::same(RADIUS_CONTROL);
    let label = if has_update_badge {
        "Settings •"
    } else {
        "Settings"
    };
    let text_color = if has_update_badge {
        WARN_AMBER
    } else {
        TEXT_SECONDARY
    };
    let stroke_color = if has_update_badge {
        WARN_AMBER
    } else {
        HAIRLINE_STRONG
    };
    ui.add(
        Button::new(RichText::new(label).color(text_color).size(12.0))
            .fill(BG_RAISED)
            .stroke(Stroke::new(1.0_f32, stroke_color))
            .corner_radius(r)
            .min_size(vec2(0.0, 26.0)),
    )
    .on_hover_text(if has_update_badge {
        "Open Settings (storage paths & app update available)"
    } else {
        "Open Settings (storage paths & app updates)"
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreenshotUiAction {
    None,
    TakeScreenshot,
    CopyScreenshot(Uuid),
    AddAsOverlay(Uuid),
    OpenFolder,
    ClearHistory,
}

/// Shared clean capture-card Screenshots card with latest thumbnail preview and history list.
pub fn screenshots_card(
    ui: &mut Ui,
    screenshots: &[ScreenshotEntry],
    latest_thumb: Option<(egui::TextureId, u32, u32)>,
    allow_open_folder: bool,
) -> ScreenshotUiAction {
    let mut action = ScreenshotUiAction::None;
    let count = screenshots.len();

    section_card(
        ui,
        "Screenshots",
        |ui| {
            let label = if count == 0 {
                "0".to_string()
            } else {
                format!("{count}")
            };
            ui.label(
                RichText::new(label)
                    .font(FontId::monospace(10.5))
                    .color(TEXT_MUTED),
            );
        },
        |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            let full_w = ui.available_width();

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let shot_w = if allow_open_folder {
                    ((full_w - 5.0) * 0.68).max(90.0)
                } else {
                    full_w
                };
                if ui
                    .add(
                        Button::new(
                            RichText::new("Take clean screenshot")
                                .size(11.5)
                                .color(TEXT_PRIMARY)
                                .strong(),
                        )
                        .fill(BG_RAISED)
                        .stroke(Stroke::new(1.0_f32, ACCENT))
                        .corner_radius(CornerRadius::same(RADIUS_CONTROL))
                        .min_size(vec2(shot_w, 28.0)),
                    )
                    .on_hover_text("Capture raw pre-overlay frame → clipboard & screenshots folder")
                    .clicked()
                {
                    action = ScreenshotUiAction::TakeScreenshot;
                }
                if allow_open_folder {
                    let fw = (full_w - shot_w - 5.0).max(52.0);
                    if ui
                        .add(
                            Button::new(RichText::new("Folder").size(11.0).color(TEXT_SECONDARY))
                                .fill(BG_RAISED)
                                .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                .corner_radius(CornerRadius::same(RADIUS_CONTROL))
                                .min_size(vec2(fw, 28.0)),
                        )
                        .on_hover_text("Open configured screenshots folder in Explorer")
                        .clicked()
                    {
                        action = ScreenshotUiAction::OpenFolder;
                    }
                }
            });

            if let Some((tex_id, tw, th)) = latest_thumb {
                let ar = if tw > 0 && th > 0 {
                    (tw as f32 / th as f32).clamp(0.5, 3.0)
                } else {
                    16.0 / 9.0
                };
                let draw_w = full_w.max(100.0);
                let draw_h = (draw_w / ar).clamp(56.0, 140.0);
                let (rect, _) = ui.allocate_exact_size(vec2(draw_w, draw_h), Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(rect, CornerRadius::same(4), BG_CHROME);
                painter.image(
                    tex_id,
                    rect,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                painter.rect_stroke(
                    rect,
                    CornerRadius::same(4),
                    Stroke::new(1.0_f32, HAIRLINE),
                    StrokeKind::Inside,
                );
            }

            if screenshots.is_empty() {
                ui.label(
                    RichText::new("No screenshots yet (raw capture feed, zero overlays)")
                        .color(TEXT_MUTED)
                        .size(10.5),
                );
            } else {
                let show_count = screenshots.len().min(3);
                for entry in &screenshots[..show_count] {
                    Frame::new()
                        .fill(BG_CHROME)
                        .stroke(Stroke::new(1.0_f32, HAIRLINE))
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(Margin::symmetric(6, 5))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(&entry.filename)
                                        .font(FontId::monospace(10.0))
                                        .color(TEXT_PRIMARY),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "{}×{} · {}",
                                        entry.width, entry.height, entry.timestamp_label
                                    ))
                                    .font(FontId::monospace(9.5))
                                    .color(TEXT_MUTED),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                if ui.small_button("Copy").clicked() {
                                    action = ScreenshotUiAction::CopyScreenshot(entry.id);
                                }
                                if ui.small_button("+ Overlay").clicked() {
                                    action = ScreenshotUiAction::AddAsOverlay(entry.id);
                                }
                            });
                        });
                }

                if screenshots.len() > 3 {
                    ui.collapsing(format!("Older screenshots ({})", screenshots.len() - 3), |ui| {
                        for entry in &screenshots[3..] {
                            Frame::new()
                                .fill(BG_CHROME)
                                .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(Margin::symmetric(6, 4))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        RichText::new(&entry.filename)
                                            .font(FontId::monospace(10.0))
                                            .color(TEXT_SECONDARY),
                                    );
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!("{}×{}", entry.width, entry.height))
                                                .font(FontId::monospace(9.5))
                                                .color(TEXT_MUTED),
                                        );
                                        if ui.small_button("Copy").clicked() {
                                            action = ScreenshotUiAction::CopyScreenshot(entry.id);
                                        }
                                        if ui.small_button("+ Overlay").clicked() {
                                            action = ScreenshotUiAction::AddAsOverlay(entry.id);
                                        }
                                    });
                                });
                            ui.add_space(2.0);
                        }
                    });
                }

                ui.horizontal(|ui| {
                    if ui.small_button("Clear list").clicked() {
                        action = ScreenshotUiAction::ClearHistory;
                    }
                });
            }
        },
    );

    action
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsPathField {
    Recordings,
    Screenshots,
    Whisper,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsUiAction {
    None,
    BrowsePath(SettingsPathField),
    OpenFolder(SettingsPathField),
    AutoCommitPaths,
    SavePaths,
    ResetPaths,
    SaveConfigNow,
    RestoreBackup(String),
    OpenBackupsFolder,
    CheckUpdates,
    InstallUpdate,
    RestartApp,
}

#[derive(Debug, Clone, Copy)]
pub struct ConfigBackupItem<'a> {
    pub path: &'a str,
    pub label: &'a str,
    pub size_bytes: u64,
}

pub struct ConfigBackupView<'a> {
    pub config_filename: &'a str,
    pub last_saved_label: &'a str,
    pub status_note: &'a str,
    pub backups: &'a [ConfigBackupItem<'a>],
    pub selected_idx: &'a mut usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UpdaterStatusView<'a> {
    Idle,
    Checking,
    UpToDate { checked_version: &'a str },
    UpdateAvailable {
        version: &'a str,
        release_notes: &'a str,
        asset_size_bytes: u64,
    },
    Downloading { version: &'a str, progress: f32 },
    Installing { version: &'a str },
    ReadyToRestart { version: &'a str },
    Error(&'a str),
}

pub struct UpdaterView<'a> {
    pub current_version: &'a str,
    pub status: UpdaterStatusView<'a>,
}

/// Shared modal Settings window covering Storage Paths, Config & Backups, and In-App Updater.
pub fn settings_window(
    ctx: &egui::Context,
    open: &mut bool,
    paths_draft: &mut StoragePaths,
    can_edit_paths: bool,
    allow_local_browse: bool,
    backup_view: ConfigBackupView<'_>,
    updater: UpdaterView<'_>,
) -> SettingsUiAction {
    let mut action = SettingsUiAction::None;
    let mut is_open = *open;

    if is_open
        && !ctx.wants_keyboard_input()
        && !ctx.memory(|m| m.any_popup_open())
        && ctx.input(|i| i.key_pressed(egui::Key::Escape))
    {
        is_open = false;
    }

    let screen = ctx.screen_rect();
    let win_w = (screen.width() - 48.0).clamp(360.0, 560.0);
    let max_body_h = (screen.height() - 120.0).clamp(220.0, 600.0);
    let default_pos = pos2(
        (screen.center().x - win_w * 0.5).max(screen.left() + 16.0),
        (screen.top() + 56.0).min((screen.bottom() - 220.0).max(screen.top() + 16.0)),
    );

    egui::Window::new("Settings")
        .open(&mut is_open)
        .collapsible(false)
        .resizable(false)
        .movable(true)
        .constrain(true)
        .default_pos(default_pos)
        .default_width(win_w)
        .min_width(win_w)
        .max_width(win_w)
        .frame(
            Frame::new()
                .fill(BG_CARD)
                .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
                .corner_radius(CornerRadius::same(RADIUS_CARD))
                .inner_margin(Margin::same(12)),
        )
        .show(ctx, |ui| {
            let content_w = (win_w - 24.0).max(320.0);
            ui.set_min_width(content_w);
            ui.set_max_width(content_w);

            egui::ScrollArea::vertical()
                .id_salt("settings_modal_scroll")
                .max_height(max_body_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let row_w = (content_w - 10.0).max(280.0);
                    ui.set_max_width(row_w);
                    ui.spacing_mut().item_spacing.y = 8.0;

                    // Section 1: Storage Paths
                    ui.label(
                        RichText::new("Storage Paths")
                            .color(TEXT_PRIMARY)
                            .size(13.5)
                            .strong(),
                    );
                    if !can_edit_paths {
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    "Connect to Studio Node to view or change storage paths.",
                                )
                                .color(TEXT_MUTED)
                                .size(11.0),
                            )
                            .wrap(),
                        );
                    }

                    ui.add_enabled_ui(can_edit_paths, |ui| {
                        let rows: [(&str, SettingsPathField, &mut String); 3] = [
                            (
                                "Recordings folder (Full & Hot MP4 / WAV / TXT)",
                                SettingsPathField::Recordings,
                                &mut paths_draft.recordings_dir,
                            ),
                            (
                                "Screenshots folder (Clean PNG captures)",
                                SettingsPathField::Screenshots,
                                &mut paths_draft.screenshots_dir,
                            ),
                            (
                                "Whisper folder (models & CUDA/CPU runtime)",
                                SettingsPathField::Whisper,
                                &mut paths_draft.whisper_dir,
                            ),
                        ];

                        for (label, field, value) in rows {
                            ui.label(RichText::new(label).color(TEXT_SECONDARY).size(11.0));
                            ui.horizontal(|ui| {
                                let browse_w = 68.0_f32;
                                let open_w = 50.0_f32;
                                let gap = 5.0_f32;
                                ui.spacing_mut().item_spacing.x = gap;
                                let edit_box_w = if allow_local_browse {
                                    (row_w - browse_w - open_w - gap * 2.0).max(120.0)
                                } else {
                                    row_w
                                };
                                let resp = ui
                                    .allocate_ui_with_layout(
                                        vec2(edit_box_w, 24.0),
                                        Layout::left_to_right(Align::Center),
                                        |ui| {
                                            ui.set_min_width(edit_box_w);
                                            ui.set_max_width(edit_box_w);
                                            ui.add(
                                                egui::TextEdit::singleline(value)
                                                    .desired_width((edit_box_w - 10.0).max(80.0))
                                                    .font(FontId::monospace(11.5)),
                                            )
                                        },
                                    )
                                    .inner;
                                if (resp.lost_focus()
                                    || (resp.has_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter))))
                                    && action == SettingsUiAction::None
                                {
                                    action = SettingsUiAction::AutoCommitPaths;
                                }
                                if allow_local_browse {
                                    if ui
                                        .add_sized(
                                            vec2(browse_w, 24.0),
                                            Button::new(
                                                RichText::new("Browse…")
                                                    .size(11.0)
                                                    .color(TEXT_PRIMARY),
                                            )
                                            .fill(BG_RAISED)
                                            .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
                                            .corner_radius(CornerRadius::same(4)),
                                        )
                                        .clicked()
                                    {
                                        action = SettingsUiAction::BrowsePath(field);
                                    }
                                    if ui
                                        .add_sized(
                                            vec2(open_w, 24.0),
                                            Button::new(
                                                RichText::new("Open")
                                                    .size(11.0)
                                                    .color(TEXT_SECONDARY),
                                            )
                                            .fill(BG_RAISED)
                                            .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                            .corner_radius(CornerRadius::same(4)),
                                        )
                                        .clicked()
                                    {
                                        action = SettingsUiAction::OpenFolder(field);
                                    }
                                }
                            });
                        }

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if primary_button(ui, "Save paths", None).clicked() {
                                action = SettingsUiAction::SavePaths;
                            }
                            if secondary_button(ui, "Reset defaults").clicked() {
                                action = SettingsUiAction::ResetPaths;
                            }
                        });
                    });

                    ui.add_space(4.0);
                    ui.separator();
                    ui.add_space(4.0);

                    // Section 2: Config & Backups
                    ui.label(
                        RichText::new("Config & Backups")
                            .color(TEXT_PRIMARY)
                            .size(13.5)
                            .strong(),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "Auto-save active · {} · {} backups",
                                backup_view.config_filename,
                                backup_view.backups.len()
                            ))
                            .color(TEXT_MUTED)
                            .size(11.0),
                        )
                        .wrap(),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("Last saved: {}", backup_view.last_saved_label))
                                .font(FontId::monospace(10.5))
                                .color(TEXT_SECONDARY),
                        )
                        .wrap(),
                    );
                    if !backup_view.status_note.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(backup_view.status_note)
                                    .color(WARN_AMBER)
                                    .size(10.5),
                            )
                            .wrap(),
                        );
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if primary_button(ui, "Save & Backup Now", None).clicked() {
                            action = SettingsUiAction::SaveConfigNow;
                        }
                        if secondary_button(ui, "Open Backups").clicked() {
                            action = SettingsUiAction::OpenBackupsFolder;
                        }
                    });
                    if !backup_view.backups.is_empty() {
                        let max_idx = backup_view.backups.len() - 1;
                        if *backup_view.selected_idx > max_idx {
                            *backup_view.selected_idx = 0;
                        }
                        let sel = backup_view.backups[*backup_view.selected_idx];
                        let sel_text = format!("{} ({} B)", sel.label, sel.size_bytes);
                        ui.horizontal(|ui| {
                            let restore_w = 72.0_f32;
                            let gap = 6.0_f32;
                            ui.spacing_mut().item_spacing.x = gap;
                            let combo_w = (row_w - restore_w - gap).max(140.0);
                            studio_combo_box(ui, "cfg_backup_select", sel_text, combo_w, |ui| {
                                for (i, item) in backup_view.backups.iter().enumerate() {
                                    let txt = format!("{} ({} B)", item.label, item.size_bytes);
                                    ui.push_id(i, |ui| {
                                        if combo_selectable_item(
                                            ui,
                                            *backup_view.selected_idx == i,
                                            &txt,
                                            Some(txt.as_str()),
                                        )
                                        .clicked()
                                        {
                                            *backup_view.selected_idx = i;
                                        }
                                    });
                                }
                            });
                            if ui
                                .add_sized(
                                    vec2(restore_w, 26.0),
                                    Button::new(
                                        RichText::new("Restore").color(TEXT_PRIMARY).size(12.0),
                                    )
                                    .fill(BG_RAISED)
                                    .stroke(Stroke::new(1.0_f32, HAIRLINE_STRONG))
                                    .corner_radius(CornerRadius::same(RADIUS_CONTROL)),
                                )
                                .clicked()
                            {
                                let chosen = backup_view.backups[*backup_view.selected_idx];
                                action = SettingsUiAction::RestoreBackup(chosen.path.to_string());
                            }
                        });
                    }

                    ui.add_space(4.0);
                    ui.separator();
                    ui.add_space(4.0);

                    // Section 3: Application Updates
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("App Updates")
                                .color(TEXT_PRIMARY)
                                .size(13.5)
                                .strong(),
                        );
                        ui.label(
                            RichText::new(format!("v{}", updater.current_version))
                                .font(FontId::monospace(11.0))
                                .color(TEXT_MUTED),
                        );
                    });

                    match updater.status {
                        UpdaterStatusView::Idle => {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(
                                        "Check GitHub Releases for a newer version of studio-rs.",
                                    )
                                    .color(TEXT_MUTED)
                                    .size(11.0),
                                )
                                .wrap(),
                            );
                            if secondary_button(ui, "Check for updates").clicked() {
                                action = SettingsUiAction::CheckUpdates;
                            }
                        }
                        UpdaterStatusView::Checking => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(
                                    RichText::new("Checking GitHub Releases…")
                                        .color(TEXT_SECONDARY)
                                        .size(11.5),
                                );
                            });
                        }
                        UpdaterStatusView::UpToDate { checked_version } => {
                            ui.horizontal(|ui| {
                                tally_badge(
                                    ui,
                                    TallyState::Live,
                                    &format!("Up to date (v{checked_version})"),
                                );
                                if secondary_button(ui, "Check again").clicked() {
                                    action = SettingsUiAction::CheckUpdates;
                                }
                            });
                        }
                        UpdaterStatusView::UpdateAvailable {
                            version,
                            release_notes,
                            asset_size_bytes,
                        } => {
                            let size_mb = asset_size_bytes as f64 / (1024.0 * 1024.0);
                            ui.horizontal(|ui| {
                                tally_badge(
                                    ui,
                                    TallyState::Standby,
                                    &format!("v{version} available"),
                                );
                                if asset_size_bytes > 0 {
                                    ui.label(
                                        RichText::new(format!("{size_mb:.1} MB"))
                                            .font(FontId::monospace(10.5))
                                            .color(TEXT_MUTED),
                                    );
                                }
                            });
                            if !release_notes.is_empty() {
                                let notes_w = (row_w - 22.0).max(200.0);
                                Frame::new()
                                    .fill(BG_CHROME)
                                    .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                    .corner_radius(CornerRadius::same(RADIUS_KEYCAP))
                                    .inner_margin(Margin::symmetric(10, 8))
                                    .show(ui, |ui| {
                                        ui.set_max_width(notes_w);
                                        egui::ScrollArea::vertical()
                                            .id_salt("update_changelog_scroll")
                                            .max_height(140.0)
                                            .show(ui, |ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(release_notes)
                                                            .color(TEXT_SECONDARY)
                                                            .size(11.0),
                                                    )
                                                    .wrap(),
                                                );
                                            });
                                    });
                            }
                            ui.horizontal(|ui| {
                                if primary_button(ui, "Download & install", None).clicked() {
                                    action = SettingsUiAction::InstallUpdate;
                                }
                                if secondary_button(ui, "Check again").clicked() {
                                    action = SettingsUiAction::CheckUpdates;
                                }
                            });
                        }
                        UpdaterStatusView::Downloading { version, progress } => {
                            ui.label(
                                RichText::new(format!("Downloading v{version}…"))
                                    .color(TEXT_SECONDARY)
                                    .size(11.5),
                            );
                            ui.add(
                                egui::ProgressBar::new(progress.clamp(0.0, 1.0))
                                    .show_percentage(),
                            );
                        }
                        UpdaterStatusView::Installing { version } => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(
                                    RichText::new(format!("Installing v{version}…"))
                                        .color(TEXT_SECONDARY)
                                        .size(11.5),
                                );
                            });
                        }
                        UpdaterStatusView::ReadyToRestart { version } => {
                            tally_badge(
                                ui,
                                TallyState::Live,
                                &format!("v{version} installed — restart to finish"),
                            );
                            ui.horizontal(|ui| {
                                if primary_button(ui, "Restart now", None).clicked() {
                                    action = SettingsUiAction::RestartApp;
                                }
                            });
                        }
                        UpdaterStatusView::Error(msg) => {
                            ui.add(
                                egui::Label::new(RichText::new(msg).color(ALERT_RED).size(11.0))
                                    .wrap(),
                            );
                            if secondary_button(ui, "Retry check").clicked() {
                                action = SettingsUiAction::CheckUpdates;
                            }
                        }
                    }
                });
        });

    *open = is_open;
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw_input(screen: Rect, events: Vec<egui::Event>) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        }
    }

    fn pointer_click_events(pos: egui::Pos2) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    fn run_settings_frames(
        ctx: &egui::Context,
        screen: Rect,
        frames: usize,
    ) -> Rect {
        let mut open = true;
        let mut paths = StoragePaths {
            recordings_dir: r"C:\VeryLongDirectoryName\BroadcastStudio\SubFolder\Recordings\Production2026".into(),
            screenshots_dir: r"C:\VeryLongDirectoryName\BroadcastStudio\SubFolder\Screenshots\CleanFeed".into(),
            whisper_dir: r"C:\VeryLongDirectoryName\BroadcastStudio\SubFolder\Whisper\ModelsAndRuntimes".into(),
        };
        let backups = [
            ConfigBackupItem {
                path: "config_backups/config_20261231_120001.json",
                label: "2026-12-31 12:00:01 UTC (Auto backup snapshot with extra text)",
                size_bytes: 1842,
            },
            ConfigBackupItem {
                path: "config_backups/config_20261231_115000.json",
                label: "2026-12-31 11:50:00 UTC",
                size_bytes: 1810,
            },
            ConfigBackupItem {
                path: "config_backups/config_20261231_114000.json",
                label: "2026-12-31 11:40:00 UTC",
                size_bytes: 1795,
            },
            ConfigBackupItem {
                path: "config_backups/config_20261231_113000.json",
                label: "2026-12-31 11:30:00 UTC",
                size_bytes: 1780,
            },
            ConfigBackupItem {
                path: "config.json.bak",
                label: "Latest .bak mirror",
                size_bytes: 1842,
            },
        ];
        let mut selected_idx = 0usize;
        let long_notes = "Release v0.5.2 — ".repeat(24) + "\nLine 2\nLine 3\nLine 4\nLine 5";
        let win_id = egui::Id::new("Settings");

        for _ in 0..frames {
            let _ = ctx.run(raw_input(screen, Vec::new()), |ctx| {
                settings_window(
                    ctx,
                    &mut open,
                    &mut paths,
                    true,
                    true,
                    ConfigBackupView {
                        config_filename: "config.json",
                        last_saved_label: "2026-12-31 12:00:01 UTC",
                        status_note: "Recovered config.json from backup (config.json.bak) with extra diagnostic details",
                        backups: &backups,
                        selected_idx: &mut selected_idx,
                    },
                    UpdaterView {
                        current_version: "0.5.1",
                        status: UpdaterStatusView::UpdateAvailable {
                            version: "0.5.2",
                            release_notes: long_notes.as_str(),
                            asset_size_bytes: 11_358_960,
                        },
                    },
                );
            });
        }

        ctx.memory(|m| {
            m.area_rect(win_id)
                .expect("Settings window area should exist")
        })
    }

    #[test]
    fn settings_window_width_is_stable_and_fits_viewport() {
        let ctx_lg = egui::Context::default();
        crate::theme::apply_studio_theme(&ctx_lg);
        let screen_lg = Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 720.0));
        let r3 = run_settings_frames(&ctx_lg, screen_lg, 3);
        let r20 = run_settings_frames(&ctx_lg, screen_lg, 17);
        assert!(
            (r20.width() - r3.width()).abs() < 1.0,
            "Settings width drifted: frame3={} frame20={}",
            r3.width(),
            r20.width()
        );
        assert!(r20.left() >= 0.0, "left clipped: {}", r20.left());
        assert!(r20.right() <= screen_lg.right(), "right clipped: {}", r20.right());
        assert!(r20.top() >= 0.0, "top clipped: {}", r20.top());
        assert!(r20.bottom() <= screen_lg.bottom(), "bottom clipped: {}", r20.bottom());

        let ctx_sm = egui::Context::default();
        crate::theme::apply_studio_theme(&ctx_sm);
        let screen_sm = Rect::from_min_size(pos2(0.0, 0.0), vec2(960.0, 560.0));
        let rs3 = run_settings_frames(&ctx_sm, screen_sm, 3);
        let rs10 = run_settings_frames(&ctx_sm, screen_sm, 7);
        assert!(
            (rs10.width() - rs3.width()).abs() < 1.0,
            "Small viewport Settings width drifted: frame3={} frame10={}",
            rs3.width(),
            rs10.width()
        );
        assert!(rs10.left() >= 0.0 && rs10.right() <= screen_sm.right());
        assert!(rs10.top() >= 0.0 && rs10.bottom() <= screen_sm.bottom());
    }

    #[test]
    fn studio_combo_box_respects_width_and_selects_item() {
        let ctx = egui::Context::default();
        crate::theme::apply_studio_theme(&ctx);
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        let long_item = |i: usize| format!("Item {i} - {}", "VeryLongAudioOrWindowDeviceName".repeat(4));
        let items: Vec<String> = (0..5).map(long_item).collect();
        let mut selected = 0usize;
        let render = |events: Vec<egui::Event>, selected: &mut usize| {
            let mut combo_rect = Rect::NOTHING;
            let mut row_rect = Rect::NOTHING;
            let mut item2_rect = Rect::NOTHING;
            let mut popup_id = egui::Id::NULL;
            let _ = ctx.run(raw_input(screen, events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.set_max_width(236.0);
                    let row = ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let cb = studio_combo_box(
                            ui,
                            "test_bounded_combo",
                            items[*selected].as_str(),
                            158.0,
                            |ui| {
                                for (i, label) in items.iter().enumerate() {
                                    let r = combo_selectable_item(
                                        ui,
                                        *selected == i,
                                        label.as_str(),
                                        Some(label.as_str()),
                                    );
                                    if i == 2 {
                                        item2_rect = r.rect;
                                    }
                                    if r.clicked() {
                                        *selected = i;
                                    }
                                }
                            },
                        );
                        combo_rect = cb.response.rect;
                        popup_id = cb.response.id.with("popup");
                        let _ = ui.add_sized(vec2(72.0, 26.0), Button::new("Refresh"));
                    });
                    row_rect = row.response.rect;
                });
            });
            (combo_rect, row_rect, item2_rect, popup_id)
        };

        let (combo_rect, row_rect, _, popup_id) = render(Vec::new(), &mut selected);
        assert!(
            combo_rect.width() <= 158.5,
            "ComboBox exceeded width: {}",
            combo_rect.width()
        );
        assert!(
            row_rect.width() <= 236.5,
            "Row exceeded container width: {}",
            row_rect.width()
        );

        // Open popup by clicking the combo button
        let click_combo = pointer_click_events(combo_rect.center());
        let _ = render(click_combo, &mut selected);
        let _ = render(Vec::new(), &mut selected);
        let (_, _, item2_rect, _) = render(Vec::new(), &mut selected);

        assert!(
            ctx.memory(|m| m.is_popup_open(popup_id)),
            "ComboBox popup should be open after click"
        );
        let popup_rect = ctx.memory(|m| {
            m.area_rect(popup_id)
                .expect("Popup area should exist")
        });
        assert!(
            popup_rect.width() <= 162.0,
            "Popup exploded horizontally: {}",
            popup_rect.width()
        );

        // Select item #2 and verify selection updates and popup closes
        let click_item2 = pointer_click_events(item2_rect.center());
        let _ = render(click_item2, &mut selected);
        let _ = render(Vec::new(), &mut selected);
        assert_eq!(selected, 2, "Expected item #2 to be selected");
        assert!(
            !ctx.memory(|m| m.is_popup_open(popup_id)),
            "ComboBox popup should close after selection"
        );
    }
}
