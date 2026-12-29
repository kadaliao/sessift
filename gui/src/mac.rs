//! The macOS look: system colours for light and dark, text sizes from the Human Interface
//! Guidelines, and the few controls egui lacks in a native form (toolbar icon buttons,
//! pull-down buttons, segmented controls, search fields, a window drag area).

use eframe::egui::style::ScrollStyle;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontFamily, FontId, Frame, Margin, Rect, Response,
    RichText, Sense, Shadow, Stroke, TextEdit, TextStyle, Theme, Ui, Vec2, vec2,
};
use egui_phosphor::regular as icon;

use crate::fonts;

/// Height of the bar along the window's top, where the traffic lights sit.
pub const TOOLBAR: f32 = 52.0;
/// The title bar inside it: the traffic lights are centred in this.
pub const TITLEBAR: f32 = 28.0;
/// Room left of the traffic lights.
pub const TRAFFIC_LIGHTS: f32 = 78.0;

/// System colours, as NSColor gives them (blended onto the background where they have alpha).
#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    /// The reading area (textBackgroundColor).
    pub content: Color32,
    pub sidebar: Color32,
    pub text: Color32,
    pub secondary: Color32,
    pub tertiary: Color32,
    pub separator: Color32,
    /// Quiet backgrounds: tool rows, code (quaternary fill).
    pub fill: Color32,
    pub fill_hover: Color32,
    pub fill_press: Color32,
    pub control: Color32,
    pub control_stroke: Color32,
    pub accent: Color32,
    pub selection: Color32,
    pub user: Color32,
    pub code: Color32,
    pub red: Color32,
    pub red_fill: Color32,
    pub menu: Color32,
    /// Behind the words searched for, and their colour on it; then the same for the match the
    /// find bar is on.
    pub mark: Color32,
    pub mark_text: Color32,
    pub mark_current: Color32,
    pub mark_current_text: Color32,
}

impl Palette {
    pub fn light() -> Self {
        Self {
            dark: false,
            content: Color32::WHITE,
            sidebar: Color32::from_rgb(0xF0, 0xEF, 0xF1),
            text: Color32::from_rgb(0x26, 0x26, 0x26),
            secondary: Color32::from_rgb(0x80, 0x80, 0x80),
            tertiary: Color32::from_rgb(0xB4, 0xB4, 0xB4),
            separator: Color32::from_rgb(0xE3, 0xE3, 0xE3),
            fill: Color32::from_rgb(0xF5, 0xF5, 0xF6),
            fill_hover: Color32::from_black_alpha(14),
            fill_press: Color32::from_black_alpha(26),
            control: Color32::WHITE,
            control_stroke: Color32::from_black_alpha(38),
            accent: Color32::from_rgb(0x00, 0x7A, 0xFF),
            selection: Color32::from_rgb(0xB3, 0xD7, 0xFF),
            user: Color32::from_rgb(0xEE, 0xF5, 0xFF),
            code: Color32::from_rgb(0xF6, 0xF6, 0xF7),
            red: Color32::from_rgb(0xE5, 0x34, 0x2A),
            red_fill: Color32::from_rgb(0xFF, 0xF1, 0xF0),
            menu: Color32::from_rgb(0xF6, 0xF6, 0xF6),
            mark: Color32::from_rgb(0xFF, 0xEE, 0x99),
            mark_text: Color32::from_rgb(0x26, 0x26, 0x26),
            mark_current: Color32::from_rgb(0xFF, 0xB3, 0x2E),
            mark_current_text: Color32::BLACK,
        }
    }

    pub fn dark() -> Self {
        Self {
            dark: true,
            content: Color32::from_rgb(0x1E, 0x1E, 0x1E),
            sidebar: Color32::from_rgb(0x2A, 0x29, 0x2B),
            text: Color32::from_rgb(0xDF, 0xDF, 0xE0),
            secondary: Color32::from_rgb(0x98, 0x98, 0x9D),
            tertiary: Color32::from_rgb(0x5F, 0x5F, 0x63),
            separator: Color32::from_rgb(0x38, 0x38, 0x3A),
            fill: Color32::from_rgb(0x26, 0x26, 0x27),
            fill_hover: Color32::from_white_alpha(16),
            fill_press: Color32::from_white_alpha(28),
            control: Color32::from_rgb(0x46, 0x46, 0x48),
            control_stroke: Color32::TRANSPARENT,
            accent: Color32::from_rgb(0x0A, 0x84, 0xFF),
            selection: Color32::from_rgb(0x3F, 0x63, 0x8B),
            user: Color32::from_rgb(0x1C, 0x29, 0x3A),
            code: Color32::from_rgb(0x25, 0x25, 0x27),
            red: Color32::from_rgb(0xFF, 0x45, 0x3A),
            red_fill: Color32::from_rgb(0x3A, 0x22, 0x22),
            menu: Color32::from_rgb(0x2C, 0x2C, 0x2E),
            mark: Color32::from_rgb(0x6A, 0x58, 0x12),
            mark_text: Color32::from_rgb(0xF5, 0xF2, 0xE4),
            mark_current: Color32::from_rgb(0xFF, 0xB8, 0x2E),
            mark_current_text: Color32::BLACK,
        }
    }

    pub fn of(ui: &Ui) -> Self {
        if ui.visuals().dark_mode {
            Self::dark()
        } else {
            Self::light()
        }
    }

    /// Text on the accent colour (a selected list row).
    pub fn on_accent(&self) -> Color32 {
        Color32::WHITE
    }
}

/// Text sizes (points) and spacing for both themes, and the colours for each.
pub fn apply(ctx: &egui::Context) {
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Heading, FontId::new(17.0, fonts::semibold())),
            (TextStyle::Body, FontId::new(13.0, FontFamily::Proportional)),
            (
                TextStyle::Button,
                FontId::new(13.0, FontFamily::Proportional),
            ),
            (
                TextStyle::Small,
                FontId::new(11.0, FontFamily::Proportional),
            ),
            (
                TextStyle::Monospace,
                FontId::new(12.0, FontFamily::Monospace),
            ),
        ]
        .into();
        let spacing = &mut style.spacing;
        spacing.item_spacing = vec2(8.0, 6.0);
        spacing.button_padding = vec2(9.0, 3.0);
        spacing.interact_size.y = 22.0;
        spacing.menu_margin = Margin::same(5);
        spacing.window_margin = Margin::same(10);
        spacing.indent = 18.0;
        spacing.scroll = ScrollStyle {
            bar_width: 7.0,
            floating_width: 3.0,
            ..ScrollStyle::floating()
        };
        style.interaction.selectable_labels = true;
    });
    ctx.style_mut_of(Theme::Light, |style| {
        visuals(&mut style.visuals, &Palette::light())
    });
    ctx.style_mut_of(Theme::Dark, |style| {
        visuals(&mut style.visuals, &Palette::dark())
    });
}

fn visuals(v: &mut egui::Visuals, p: &Palette) {
    let radius = CornerRadius::same(6);
    v.override_text_color = None;
    v.weak_text_color = Some(p.secondary);
    v.hyperlink_color = p.accent;
    v.faint_bg_color = p.fill;
    v.extreme_bg_color = p.content;
    v.text_edit_bg_color = Some(p.content);
    v.code_bg_color = p.code;
    v.error_fg_color = p.red;
    v.warn_fg_color = Color32::from_rgb(0xFF, 0x9F, 0x0A);
    v.panel_fill = p.content;
    v.window_fill = p.menu;
    v.window_stroke = Stroke::new(
        0.5,
        if p.dark {
            Color32::from_white_alpha(30)
        } else {
            Color32::from_black_alpha(40)
        },
    );
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    let shadow = Shadow {
        offset: [0, 6],
        blur: 22,
        spread: 0,
        color: Color32::from_black_alpha(if p.dark { 110 } else { 46 }),
    };
    v.window_shadow = shadow;
    v.popup_shadow = shadow;
    v.window_highlight_topmost = false;
    v.indent_has_left_vline = false;
    v.collapsing_header_frame = false;
    v.interact_cursor = None;
    v.selection.bg_fill = p.selection;
    v.selection.stroke = Stroke::new(1.0, p.text);
    v.text_cursor.stroke = Stroke::new(1.5, p.accent);

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.content;
    w.noninteractive.weak_bg_fill = p.content;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.separator);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    w.noninteractive.corner_radius = radius;

    w.inactive.bg_fill = p.control;
    w.inactive.weak_bg_fill = p.control;
    w.inactive.bg_stroke = Stroke::new(0.5, p.control_stroke);
    w.inactive.fg_stroke = Stroke::new(1.0, p.text);
    w.inactive.corner_radius = radius;
    w.inactive.expansion = 0.0;

    let hover = if p.dark {
        Color32::from_rgb(0x52, 0x52, 0x54)
    } else {
        Color32::from_rgb(0xF7, 0xF7, 0xF7)
    };
    let press = if p.dark {
        Color32::from_rgb(0x5C, 0x5C, 0x5E)
    } else {
        Color32::from_rgb(0xE6, 0xE6, 0xE6)
    };
    for (state, fill) in [
        (&mut w.hovered, hover),
        (&mut w.active, press),
        (&mut w.open, press),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(0.5, p.control_stroke);
        state.fg_stroke = Stroke::new(1.0, p.text);
        state.corner_radius = radius;
        state.expansion = 0.0;
    }
}

/// The secondary text colour, for a `RichText`.
pub fn secondary(ui: &Ui) -> Color32 {
    Palette::of(ui).secondary
}

pub fn semibold(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).family(fonts::semibold()).size(size)
}

/// Empty top area of a pane: drags the window, and a double click zooms it, as a title bar
/// does.
pub fn drag_area(ui: &Ui, rect: Rect, id: &str) {
    let response = ui.interact(rect, ui.id().with(("drag", id)), Sense::click_and_drag());
    if response.drag_started() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    if response.double_clicked() {
        let zoomed = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
        ui.ctx()
            .send_viewport_cmd(egui::ViewportCommand::Maximized(!zoomed));
    }
}

/// A borderless toolbar button showing an icon; tinted when `on`.
pub fn icon_button(ui: &mut Ui, glyph: &str, tip: &str, on: bool) -> Response {
    let p = Palette::of(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(30.0, 26.0), Sense::click());
    let fill = if response.is_pointer_button_down_on() {
        p.fill_press
    } else if response.hovered() || on {
        p.fill_hover
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
    let color = if on { p.accent } else { p.secondary };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(16.0),
        color,
    );
    response.on_hover_text(tip)
}

/// A borderless pull-down button (`label ⌃⌄`) with a menu; says whether the choice changed.
pub fn pull_down<T: PartialEq + Clone>(
    ui: &mut Ui,
    key: &str,
    label: &str,
    value: &mut T,
    options: &[(T, String)],
) -> bool {
    let p = Palette::of(ui);
    let text = format!("{label} {}", icon::CARET_UP_DOWN);
    let galley = ui
        .painter()
        .layout_no_wrap(text, FontId::proportional(12.0), p.text);
    // Snug, so that four fit across the sidebar at its usual width.
    let size = galley.size() + vec2(10.0, 8.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let response = ui.interact(rect, egui::Id::new(("pull_down", key)), Sense::click());
    // Development screenshots can ask for a menu to be open (SESSIFT_GUI_MENU).
    let wanted = egui::Id::new("open_menu");
    if ui.ctx().data(|d| d.get_temp::<String>(wanted)).as_deref() == Some(key) {
        ui.ctx().data_mut(|d| d.remove::<String>(wanted));
        egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&response));
    }
    let fill = if response.is_pointer_button_down_on() {
        p.fill_press
    } else if response.hovered() {
        p.fill_hover
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(5), fill);
    ui.painter()
        .galley(rect.min + vec2(5.0, 4.0), galley, p.text);
    let mut changed = false;
    let width = options
        .iter()
        .map(|(_, name)| {
            ui.painter()
                .layout_no_wrap(name.clone(), FontId::proportional(13.0), p.text)
                .size()
                .x
        })
        .fold(120.0, f32::max)
        + 44.0;
    egui::Popup::menu(&response).show(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (option, name) in options {
            let selected = option == value;
            if menu_item(ui, name, selected, width).clicked() && !selected {
                *value = option.clone();
                changed = true;
            }
        }
    });
    changed
}

/// A menu item as macOS draws one: a check mark column, and the accent colour under the
/// pointer.
pub fn menu_item(ui: &mut Ui, text: &str, checked: bool, width: f32) -> Response {
    let p = Palette::of(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 22.0), Sense::click());
    let hovered = response.hovered();
    if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(4), p.accent);
    }
    let color = if hovered { p.on_accent() } else { p.text };
    if checked {
        ui.painter().text(
            rect.left_center() + vec2(11.0, 0.0),
            Align2::CENTER_CENTER,
            icon::CHECK,
            FontId::proportional(12.0),
            color,
        );
    }
    ui.painter().text(
        rect.left_center() + vec2(24.0, 0.0),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(13.0),
        color,
    );
    response
}

/// A segmented control; says whether the selection changed.
pub fn segmented(ui: &mut Ui, selected: &mut usize, labels: &[&str]) -> bool {
    let p = Palette::of(ui);
    let font = FontId::proportional(12.0);
    let widths: Vec<f32> = labels
        .iter()
        .map(|l| {
            ui.painter()
                .layout_no_wrap(l.to_string(), font.clone(), p.text)
                .size()
                .x
                + 20.0
        })
        .collect();
    let height = 24.0;
    let (rect, _) = ui.allocate_exact_size(
        vec2(widths.iter().sum::<f32>() + 4.0, height),
        Sense::hover(),
    );
    let track = if p.dark {
        Color32::from_white_alpha(18)
    } else {
        Color32::from_black_alpha(14)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(7), track);
    let mut changed = false;
    let mut x = rect.left() + 2.0;
    for (i, (label, width)) in labels.iter().zip(&widths).enumerate() {
        let seg = Rect::from_min_size(egui::pos2(x, rect.top() + 2.0), vec2(*width, height - 4.0));
        let response = ui.interact(seg, ui.id().with(("segment", label)), Sense::click());
        if i == *selected {
            let thumb = if p.dark {
                Color32::from_rgb(0x63, 0x63, 0x66)
            } else {
                Color32::WHITE
            };
            ui.painter().rect_filled(
                seg.translate(vec2(0.0, 0.5)),
                CornerRadius::same(5),
                Color32::from_black_alpha(if p.dark { 60 } else { 22 }),
            );
            ui.painter().rect_filled(seg, CornerRadius::same(5), thumb);
        } else if response.hovered() {
            ui.painter()
                .rect_filled(seg, CornerRadius::same(5), p.fill_hover);
        }
        ui.painter().text(
            seg.center(),
            Align2::CENTER_CENTER,
            *label,
            font.clone(),
            p.text,
        );
        if response.clicked() && i != *selected {
            *selected = i;
            changed = true;
        }
        x += width;
    }
    changed
}

/// A rounded search field with a magnifying glass, as in a toolbar or sidebar.
pub fn search_field(ui: &mut Ui, text: &mut String, hint: &str, id: &str) -> Response {
    let p = Palette::of(ui);
    let fill = if p.dark {
        Color32::from_white_alpha(18)
    } else {
        Color32::from_black_alpha(13)
    };
    let inner = Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin {
            left: 26,
            right: 22,
            top: 4,
            bottom: 4,
        })
        .show(ui, |ui| {
            ui.add(
                TextEdit::singleline(text)
                    .id_salt(id)
                    .hint_text(RichText::new(hint).color(p.secondary))
                    .frame(Frame::NONE)
                    .margin(Vec2::ZERO)
                    .desired_width(f32::INFINITY),
            )
        });
    let rect = inner.response.rect;
    let edit = inner.inner;
    if edit.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(1.5),
            CornerRadius::same(9),
            Stroke::new(3.0, p.accent.gamma_multiply(0.45)),
            egui::StrokeKind::Outside,
        );
    }
    ui.painter().text(
        egui::pos2(rect.left() + 14.0, rect.center().y),
        Align2::CENTER_CENTER,
        icon::MAGNIFYING_GLASS,
        FontId::proportional(13.0),
        p.secondary,
    );
    if !text.is_empty() {
        let clear = Rect::from_center_size(
            egui::pos2(rect.right() - 12.0, rect.center().y),
            vec2(16.0, 16.0),
        );
        let response = ui.interact(clear, ui.id().with(("clear", id)), Sense::click());
        ui.painter().text(
            clear.center(),
            Align2::CENTER_CENTER,
            icon::X_CIRCLE,
            FontId::proportional(14.0),
            if response.hovered() {
                p.text
            } else {
                p.tertiary
            },
        );
        if response.clicked() {
            text.clear();
            let mut edit = edit.clone();
            edit.mark_changed();
            return edit;
        }
    }
    edit
}

/// A small section title in a sidebar.
pub fn section(ui: &mut Ui, text: &str) {
    ui.label(semibold(text, 11.0).color(secondary(ui)));
}
