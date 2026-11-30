use eframe::egui::{self, Button, Color32, Frame, Margin, Rect, Response, RichText, Stroke};
use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};

use crate::language::Language;
use crate::theme::{Palette, Theme, widget};

pub const CONTROL_HEIGHT: f32 = 32.0;

pub fn install(ctx: &egui::Context) {
    ctx.add_font(FontInsert::new(
        "Inter",
        egui::FontData::from_static(include_bytes!("../assets/inter/Inter-Regular.ttf")),
        vec![InsertFontFamily {
            family: egui::FontFamily::Proportional,
            priority: FontPriority::Highest,
        }],
    ));
    Theme::default().apply(ctx);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(6.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 6.0);
        style.spacing.interact_size.y = CONTROL_HEIGHT;
        style
            .text_styles
            .insert(egui::TextStyle::Body, egui::FontId::proportional(13.0));
        style
            .text_styles
            .insert(egui::TextStyle::Button, egui::FontId::proportional(13.0));
        style
            .text_styles
            .insert(egui::TextStyle::Small, egui::FontId::proportional(11.0));
    });
}

pub fn palette(ctx: &egui::Context) -> &'static Palette {
    Theme::current(ctx).palette()
}

pub fn panel(fill: Color32, x: i8, y: i8) -> Frame {
    Frame::new()
        .fill(fill)
        .inner_margin(Margin::symmetric(x, y))
}

pub fn edge(ui: &egui::Ui, from: egui::Pos2, to: egui::Pos2) {
    ui.painter()
        .line_segment([from, to], Stroke::new(1.0_f32, palette(ui.ctx()).border));
}

pub fn translucent(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

pub fn compact(ctx: &egui::Context) -> bool {
    ctx.screen_rect().width() < 760.0
}

pub fn heading(ui: &mut egui::Ui, label: &str) {
    ui.label(RichText::new(label).size(14.0).strong());
}

pub fn collapse_toggle(
    ui: &mut egui::Ui,
    position: egui::Pos2,
    points_right: bool,
    hint: &str,
) -> Response {
    let toggle = ui.put(
        Rect::from_min_size(position, egui::Vec2::splat(24.0)),
        Button::new("").small().frame_when_inactive(false),
    );
    let enabled = toggle.enabled();
    toggle.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, hint));
    let center = toggle.rect.center();
    let direction = if points_right { 1.0 } else { -1.0 };
    let colors = palette(ui.ctx());
    ui.painter().add(egui::Shape::line(
        vec![
            center + egui::vec2(-2.0 * direction, -4.0),
            center + egui::vec2(2.0 * direction, 0.0),
            center + egui::vec2(-2.0 * direction, 4.0),
        ],
        Stroke::new(1.6_f32, if enabled { colors.text } else { colors.muted }),
    ));
    toggle.on_hover_text(hint)
}

pub fn grid_toggle(ui: &mut egui::Ui, enabled: bool, grid: bool) -> bool {
    let language = Language::current(ui.ctx());
    let hint = if grid {
        language.text("Single photo", "Einzelansicht")
    } else {
        language.text("Show photo grid", "Fotoraster anzeigen")
    };
    let toggle = button(ui, enabled, ButtonKind::Toggle(grid), "", 32.0, hint);
    toggle.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, enabled, grid, hint)
    });
    let colors = palette(ui.ctx());
    let color = if !enabled {
        colors.muted
    } else if grid {
        colors.accent
    } else {
        colors.text
    };
    for y in [-5.0, 0.0, 5.0] {
        for x in [-5.0, 0.0, 5.0] {
            ui.painter().rect_filled(
                Rect::from_center_size(
                    toggle.rect.center() + egui::vec2(x, y),
                    egui::Vec2::splat(3.0),
                ),
                0.5,
                color,
            );
        }
    }
    if toggle.clicked_by(egui::PointerButton::Primary) {
        toggle.surrender_focus();
    }
    toggle.clicked()
}

#[derive(Clone, Copy)]
pub enum ButtonKind {
    Primary,
    Secondary,
    Quiet,
    Toggle(bool),
}

pub fn button(
    ui: &mut egui::Ui,
    enabled: bool,
    kind: ButtonKind,
    label: &str,
    width: f32,
    hint: &str,
) -> Response {
    ui.scope(|ui| {
        let colors = palette(ui.ctx());
        let mut label = RichText::new(label);
        let visuals = ui.visuals_mut();
        match kind {
            ButtonKind::Primary if enabled => {
                let widgets = &mut visuals.widgets;
                widgets.inactive = widget(
                    Color32::from_rgb(39, 115, 77),
                    Color32::from_rgb(72, 147, 105),
                    if visuals.dark_mode {
                        colors.text
                    } else {
                        Color32::WHITE
                    },
                );
                let primary_text = widgets.inactive.fg_stroke.color;
                let outline = Theme::Classic.palette().success;
                widgets.hovered = widget(Color32::from_rgb(45, 127, 87), outline, primary_text);
                widgets.active = widget(Color32::from_rgb(31, 94, 63), outline, primary_text);
                label = label.strong().color(Color32::WHITE);
            }
            ButtonKind::Primary => label = label.strong(),
            ButtonKind::Toggle(true) if enabled => {
                visuals.widgets.inactive =
                    widget(visuals.selection.bg_fill, colors.accent, colors.text);
                label = label.color(colors.accent);
            }
            _ => {}
        }
        let response = ui.add_enabled(
            enabled,
            Button::new(label)
                .truncate()
                .min_size(egui::vec2(width, CONTROL_HEIGHT))
                .frame_when_inactive(!matches!(kind, ButtonKind::Quiet)),
        );
        if response.has_focus() {
            ui.painter().rect_stroke(
                response.rect.expand(2.0),
                7.0,
                Stroke::new(1.0_f32, colors.accent),
                egui::StrokeKind::Outside,
            );
        }
        if hint.is_empty() {
            response
        } else if enabled {
            response.on_hover_text(hint)
        } else {
            response.on_disabled_hover_text(hint)
        }
    })
    .inner
}

pub fn fullscreen_button(ui: &mut egui::Ui, enabled: bool, fullscreen: bool, width: f32) -> bool {
    let language = Language::current(ui.ctx());
    let (label, hint) = if fullscreen {
        (
            language.text("Exit fullscreen", "Vollbild verlassen"),
            language.text("Exit fullscreen (Esc)", "Vollbild verlassen (Esc)"),
        )
    } else {
        (
            language.text("Enter fullscreen", "Vollbild öffnen"),
            language.text("Enter fullscreen (F)", "Vollbild öffnen (F)"),
        )
    };
    let response = button(ui, enabled, ButtonKind::Toggle(fullscreen), "", width, hint);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let colors = palette(ui.ctx());
    let color = match (enabled, fullscreen) {
        (false, _) => colors.muted,
        (true, true) => colors.accent,
        (true, false) => colors.text,
    };
    let stroke = Stroke::new(1.5_f32, color);
    let center = response.rect.center();
    let painter = ui.painter();
    for diagonal in [egui::vec2(1.0, -1.0), egui::vec2(-1.0, 1.0)] {
        let (tail, tip, direction) = if fullscreen {
            (7.0, 2.0, -diagonal)
        } else {
            (2.0, 7.0, diagonal)
        };
        let tip = center + diagonal * tip;
        painter.line_segment([center + diagonal * tail, tip], stroke);
        painter.line_segment([tip, tip - egui::vec2(direction.x * 5.0, 0.0)], stroke);
        painter.line_segment([tip, tip - egui::vec2(0.0, direction.y * 5.0)], stroke);
    }
    response.clicked()
}

// Place a group in a reserved toolbar slot without changing the other slots.
pub fn slot<R>(
    ui: &mut egui::Ui,
    id: &str,
    rect: Rect,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id)
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    contents(&mut child)
}
