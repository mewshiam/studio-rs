use std::sync::Arc;

use egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow,
    Stroke, TextStyle,
};

// Graphite Neutral Ramp (broadcast control-room dark palette)
pub const BG_MONITOR: Color32 = Color32::from_rgb(0x0B, 0x0B, 0x0C);
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(0x0F, 0x0F, 0x10);
pub const BG_CHROME: Color32 = Color32::from_rgb(0x14, 0x14, 0x15);
pub const BG_CARD: Color32 = Color32::from_rgb(0x19, 0x19, 0x1B);
pub const BG_RAISED: Color32 = Color32::from_rgb(0x23, 0x23, 0x25);
pub const BG_HOVER: Color32 = Color32::from_rgb(0x2C, 0x2C, 0x30);

pub const HAIRLINE: Color32 = Color32::from_rgb(0x27, 0x27, 0x2A);
pub const HAIRLINE_STRONG: Color32 = Color32::from_rgb(0x3A, 0x3A, 0x40);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xED, 0xED, 0xED);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0xA1, 0xA1, 0xA6);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x76, 0x76, 0x7E);

pub const ACCENT: Color32 = Color32::from_rgb(0x4C, 0x8D, 0xFF);
pub const PRIMARY_FILL: Color32 = Color32::from_rgb(0xED, 0xED, 0xED);
pub const PRIMARY_HOVER: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
pub const PRIMARY_ACTIVE: Color32 = Color32::from_rgb(0xD8, 0xDC, 0xE2);
pub const PRIMARY_INK: Color32 = Color32::from_rgb(0x0F, 0x0F, 0x10);

pub const LIVE_GREEN: Color32 = Color32::from_rgb(0x4C, 0xC3, 0x8A);
pub const WARN_AMBER: Color32 = Color32::from_rgb(0xE5, 0xA9, 0x3B);
pub const ALERT_RED: Color32 = Color32::from_rgb(0xE5, 0x48, 0x4D);
pub const ALERT_RED_HOVER: Color32 = Color32::from_rgb(0xF0, 0x5A, 0x5F);
pub const ALERT_RED_ACTIVE: Color32 = Color32::from_rgb(0xC9, 0x3B, 0x40);

pub const RADIUS_KEYCAP: u8 = 4;
pub const RADIUS_CONTROL: u8 = 6;
pub const RADIUS_CARD: u8 = 10;

/// Configures the shared broadcast-studio dark Graphite theme and loads native Windows fonts
/// (Segoe UI primary, Tahoma fallback for Persian/Arabic RTL input, Consolas for tabular figures).
pub fn apply_studio_theme(ctx: &Context) {
    install_system_fonts(ctx);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.window_margin = Margin::same(12);
    style.spacing.menu_margin = Margin::same(8);
    style.spacing.interact_size = egui::vec2(32.0, 22.0);
    style.spacing.slider_width = 104.0;
    style.spacing.combo_height = 240.0;
    style.spacing.scroll.bar_width = 6.0;
    style.spacing.scroll.floating = true;

    style.text_styles = [
        (TextStyle::Heading, FontId::proportional(16.0)),
        (TextStyle::Body, FontId::proportional(13.0)),
        (TextStyle::Button, FontId::proportional(12.5)),
        (TextStyle::Small, FontId::proportional(11.5)),
        (TextStyle::Monospace, FontId::monospace(12.0)),
    ]
    .into();

    let mut v = egui::Visuals::dark();
    v.panel_fill = BG_SIDEBAR;
    v.window_fill = BG_CARD;
    v.extreme_bg_color = BG_MONITOR;
    v.faint_bg_color = BG_CHROME;
    v.override_text_color = None;
    v.hyperlink_color = ACCENT;
    v.warn_fg_color = WARN_AMBER;
    v.error_fg_color = ALERT_RED;

    v.window_corner_radius = CornerRadius::same(RADIUS_CARD);
    v.menu_corner_radius = CornerRadius::same(RADIUS_CONTROL + 2);
    v.window_stroke = Stroke::new(1.0_f32, HAIRLINE_STRONG);
    v.window_shadow = Shadow::NONE;
    v.popup_shadow = Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(120),
    };

    v.selection.bg_fill = Color32::from_rgba_unmultiplied(0x4C, 0x8D, 0xFF, 52);
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT);

    let r = CornerRadius::same(RADIUS_CONTROL);

    v.widgets.noninteractive.bg_fill = BG_CHROME;
    v.widgets.noninteractive.weak_bg_fill = BG_CHROME;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, HAIRLINE);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_SECONDARY);
    v.widgets.noninteractive.corner_radius = r;

    v.widgets.inactive.bg_fill = BG_RAISED;
    v.widgets.inactive.weak_bg_fill = BG_RAISED;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, HAIRLINE_STRONG);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    v.widgets.inactive.corner_radius = r;

    v.widgets.hovered.bg_fill = BG_HOVER;
    v.widgets.hovered.weak_bg_fill = BG_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(0x4A, 0x4A, 0x52));
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, PRIMARY_HOVER);
    v.widgets.hovered.corner_radius = r;

    v.widgets.active.bg_fill = Color32::from_rgb(0x32, 0x32, 0x38);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(0x32, 0x32, 0x38);
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, PRIMARY_HOVER);
    v.widgets.active.corner_radius = r;

    v.widgets.open.bg_fill = BG_HOVER;
    v.widgets.open.weak_bg_fill = BG_HOVER;
    v.widgets.open.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    v.widgets.open.fg_stroke = Stroke::new(1.0_f32, PRIMARY_HOVER);
    v.widgets.open.corner_radius = r;

    v.clip_rect_margin = 2.0;
    v.striped = false;

    style.visuals = v;
    ctx.set_style(style);
}

fn install_system_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();

    let mut has_segoe = false;
    let mut has_tahoma = false;
    let mut has_arial = false;
    let mut has_dejavu = false;

    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        fonts
            .font_data
            .insert("segoe_ui".to_owned(), Arc::new(FontData::from_owned(bytes)));
        has_segoe = true;
    }
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\tahoma.ttf") {
        fonts
            .font_data
            .insert("tahoma".to_owned(), Arc::new(FontData::from_owned(bytes)));
        has_tahoma = true;
    }
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\arial.ttf") {
        fonts
            .font_data
            .insert("arial".to_owned(), Arc::new(FontData::from_owned(bytes)));
        has_arial = true;
    }
    if !has_tahoma && !has_arial {
        if let Ok(bytes) = std::fs::read("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf") {
            fonts
                .font_data
                .insert("dejavu_sans".to_owned(), Arc::new(FontData::from_owned(bytes)));
            has_dejavu = true;
        }
    }

    let mut prop_inserted = Vec::new();
    if has_segoe {
        prop_inserted.push("segoe_ui".to_owned());
    }
    if has_tahoma {
        prop_inserted.push("tahoma".to_owned());
    }
    if has_arial {
        prop_inserted.push("arial".to_owned());
    }
    if has_dejavu {
        prop_inserted.push("dejavu_sans".to_owned());
    }
    if !prop_inserted.is_empty() {
        if let Some(list) = fonts.families.get_mut(&FontFamily::Proportional) {
            for name in prop_inserted.into_iter().rev() {
                list.insert(0, name);
            }
        }
    }

    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\consola.ttf") {
        fonts
            .font_data
            .insert("consolas".to_owned(), Arc::new(FontData::from_owned(bytes)));
        if let Some(list) = fonts.families.get_mut(&FontFamily::Monospace) {
            list.insert(0, "consolas".to_owned());
        }
    }
    if let Some(list) = fonts.families.get_mut(&FontFamily::Monospace) {
        if has_tahoma {
            list.push("tahoma".to_owned());
        }
        if has_arial {
            list.push("arial".to_owned());
        }
        if has_dejavu {
            list.push("dejavu_sans".to_owned());
        }
    }

    let mut persian_chain = Vec::new();
    if has_tahoma {
        persian_chain.push("tahoma".to_owned());
    }
    if has_arial {
        persian_chain.push("arial".to_owned());
    }
    if has_segoe {
        persian_chain.push("segoe_ui".to_owned());
    }
    if has_dejavu {
        persian_chain.push("dejavu_sans".to_owned());
    }
    // Always append default proportional fallback so Latin symbols never disappear.
    if let Some(default_prop) = fonts.families.get(&FontFamily::Proportional) {
        for name in default_prop {
            if !persian_chain.contains(name) {
                persian_chain.push(name.clone());
            }
        }
    }
    fonts
        .families
        .insert(crate::rtl::persian_font_family(), persian_chain);

    ctx.set_fonts(fonts);
}

pub fn top_bar_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_CHROME)
        .inner_margin(Margin::symmetric(14, 6))
        .stroke(Stroke::NONE)
}

pub fn sidebar_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_SIDEBAR)
        .inner_margin(Margin::same(12))
        .stroke(Stroke::NONE)
}

pub fn left_sidebar_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_SIDEBAR)
        .inner_margin(Margin::same(12))
        .stroke(Stroke::NONE)
}

pub fn right_sidebar_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_SIDEBAR)
        .inner_margin(Margin::same(12))
        .stroke(Stroke::NONE)
}

pub fn monitor_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_MONITOR)
        .inner_margin(Margin::same(16))
        .stroke(Stroke::NONE)
}

/// Paints a crisp 1px horizontal bottom hairline across a panel rect on the Middle layer
/// (above panel backgrounds, below menus and tooltips).
pub fn paint_bottom_hairline(ctx: &egui::Context, rect: egui::Rect) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Middle,
        egui::Id::new("studio_chrome_hairlines"),
    ));
    let y = rect.bottom() - 0.5;
    painter.line_segment(
        [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
        Stroke::new(1.0_f32, HAIRLINE),
    );
}

/// Paints a crisp 1px vertical right hairline along a left sidebar rect.
pub fn paint_right_hairline(ctx: &egui::Context, rect: egui::Rect) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Middle,
        egui::Id::new("studio_chrome_hairlines"),
    ));
    let x = rect.right() - 0.5;
    painter.line_segment(
        [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
        Stroke::new(1.0_f32, HAIRLINE),
    );
}

/// Paints a crisp 1px vertical left hairline along a right sidebar rect.
pub fn paint_left_hairline(ctx: &egui::Context, rect: egui::Rect) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Middle,
        egui::Id::new("studio_chrome_hairlines"),
    ));
    let x = rect.left() + 0.5;
    painter.line_segment(
        [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
        Stroke::new(1.0_f32, HAIRLINE),
    );
}

/// Compact 16px vertical hairline divider for horizontal toolbars.
pub fn bar_divider(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(5.0, 18.0), egui::Sense::hover());
    let x = rect.center().x;
    ui.painter().line_segment(
        [egui::pos2(x, rect.top() + 1.0), egui::pos2(x, rect.bottom() - 1.0)],
        Stroke::new(1.0_f32, HAIRLINE_STRONG),
    );
}
