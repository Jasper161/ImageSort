use std::ops::RangeInclusive;

use eframe::egui::{self, Button, Color32, Frame, Margin, Rect, Response, RichText, Stroke};
use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};

use crate::language::Language;
use crate::shortcuts::{Action, Shortcuts};
use crate::theme::{Palette, Theme, widget};

pub const CONTROL_HEIGHT: f32 = 32.0;
pub const WORKFLOW_HEIGHT: f32 = 40.0;
pub const SURFACE_RADIUS: u8 = 8;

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

pub fn surface(ctx: &egui::Context, fill: Color32, x: i8, y: i8) -> Frame {
    panel(fill, x, y)
        .corner_radius(SURFACE_RADIUS)
        .stroke(Stroke::new(1.0_f32, palette(ctx).border))
}

pub fn dialog_frame(ctx: &egui::Context, margin: i8) -> Frame {
    Frame::window(&ctx.style())
        .corner_radius(12)
        .inner_margin(margin)
}

pub fn edge(ui: &egui::Ui, from: egui::Pos2, to: egui::Pos2) {
    ui.painter()
        .line_segment([from, to], Stroke::new(1.0_f32, palette(ui.ctx()).border));
}

#[derive(Clone, Copy)]
pub enum ResizeEdge {
    Right,
    Top,
}

pub struct PanelSize {
    id: egui::Id,
    limits: RangeInclusive<f32>,
}

impl PanelSize {
    pub fn new(id: &str, limits: RangeInclusive<f32>) -> Self {
        Self {
            id: egui::Id::new(id),
            limits,
        }
    }

    pub fn custom(&self, ctx: &egui::Context) -> Option<f32> {
        ctx.data(|data| data.get_temp::<f32>(self.id))
            .map(|size| size.clamp(*self.limits.start(), *self.limits.end()))
    }

    pub fn show_edge(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        side: ResizeEdge,
        size: Option<f32>,
        controls: bool,
    ) {
        let (from, to, hit, grip, cursor) = match side {
            ResizeEdge::Right => (
                rect.right_top(),
                rect.right_bottom(),
                egui::vec2(8.0, 0.0),
                egui::vec2(0.0, 13.0),
                egui::CursorIcon::ResizeHorizontal,
            ),
            ResizeEdge::Top => (
                rect.left_top(),
                rect.right_top(),
                egui::vec2(0.0, 8.0),
                egui::vec2(13.0, 0.0),
                egui::CursorIcon::ResizeVertical,
            ),
        };
        edge(ui, from, to);
        let Some(size) = size else {
            return;
        };

        let ctx = ui.ctx();
        let colors = palette(ctx);
        let mut color = colors.muted;
        if controls {
            let response = ui.interact(
                Rect::from_two_pos(from, to).expand2(hit),
                self.id.with("edge"),
                egui::Sense::click_and_drag() - egui::Sense::focusable_noninteractive(),
            );
            let primary = egui::PointerButton::Primary;
            let dragging = response.dragged_by(primary);
            if response.hovered() || dragging {
                ctx.set_cursor_icon(cursor);
                color = colors.accent;
            }
            if response.double_clicked_by(primary) {
                ctx.data_mut(|data| data.remove::<f32>(self.id));
                ctx.request_repaint();
            } else if dragging {
                let drag_start = self.id.with("drag-start");
                if response.drag_started_by(primary) {
                    ctx.data_mut(|data| data.insert_temp(drag_start, size));
                }
                if let Some((pointer, origin)) = response
                    .interact_pointer_pos()
                    .zip(ui.input(|input| input.pointer.press_origin()))
                    && let Some(start_size) = ctx.data(|data| data.get_temp::<f32>(drag_start))
                {
                    let delta = pointer - origin;
                    let size = start_size
                        + match side {
                            ResizeEdge::Right => delta.x,
                            ResizeEdge::Top => -delta.y,
                        };
                    let size = size.clamp(*self.limits.start(), *self.limits.end());
                    ctx.data_mut(|data| data.insert_temp(self.id, size));
                    ctx.request_repaint();
                }
            }
            response.on_hover_text(Language::current(ctx).text(
                "Drag to resize. Double-click to reset.",
                "Ziehen zum Vergrößern oder Verkleinern. Doppelklick zum Zurücksetzen.",
            ));
        }
        let center = from.lerp(to, 0.5) + egui::vec2(-hit.x, hit.y) * 0.75;
        ui.painter()
            .line_segment([center - grip, center + grip], Stroke::new(2.0_f32, color));
    }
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

pub fn workflow_tab(ui: &mut egui::Ui, enabled: bool, selected: bool, label: &str) -> bool {
    let colors = palette(ui.ctx());
    let color = match (enabled, selected) {
        (true, true) => colors.accent,
        _ => colors.muted,
    };
    let response = ui.add_enabled(
        enabled,
        Button::selectable(selected, RichText::new(label).color(color))
            .min_size(egui::vec2(104.0, WORKFLOW_HEIGHT))
            .stroke(Stroke::NONE),
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, enabled, selected, label)
    });
    if selected {
        let rect = response.rect;
        let line = Rect::from_min_max(
            rect.left_bottom() + egui::vec2(8.0, -3.0),
            rect.right_bottom() + egui::vec2(-8.0, -1.0),
        );
        ui.painter().rect_filled(line, 1, color);
    }
    if response.clicked_by(egui::PointerButton::Primary) {
        response.surrender_focus();
    } else if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.shrink(1.0),
            6.0,
            Stroke::new(1.0_f32, colors.accent),
            egui::StrokeKind::Inside,
        );
    }
    response.clicked()
}

#[derive(Clone, Copy)]
pub enum ButtonKind {
    Primary,
    Keep,
    Secondary,
    Outline,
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
        let theme = Theme::current(ui.ctx());
        let colors = theme.palette();
        let mut label = RichText::new(label);
        let visuals = ui.visuals_mut();
        match kind {
            ButtonKind::Primary if enabled && theme == Theme::Classic => {
                let widgets = &mut visuals.widgets;
                let text = Color32::WHITE;
                widgets.inactive = widget(
                    Color32::from_rgb(47, 91, 146),
                    Color32::from_rgb(85, 128, 181),
                    text,
                );
                widgets.hovered = widget(Color32::from_rgb(53, 104, 161), colors.accent, text);
                widgets.active = widget(Color32::from_rgb(37, 72, 117), colors.accent, text);
                label = label.strong().color(text);
            }
            ButtonKind::Primary | ButtonKind::Keep if enabled => {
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
            ButtonKind::Primary | ButtonKind::Keep => label = label.strong(),
            ButtonKind::Outline => visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT,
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
    let (label, action) = if fullscreen {
        (
            language.text("Exit fullscreen", "Vollbild verlassen"),
            Action::ExitFullscreen,
        )
    } else {
        (
            language.text("Enter fullscreen", "Vollbild öffnen"),
            Action::Fullscreen,
        )
    };
    let hint = Shortcuts::current(ui.ctx()).hint(action, language, label);
    let response = button(
        ui,
        enabled,
        ButtonKind::Toggle(fullscreen),
        "",
        width,
        &hint,
    );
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

#[test]
fn panel_edges_resize_on_their_own_axis_and_reset_on_double_click() {
    use std::cell::Cell;

    let start = 100.0;
    let screen = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(520.0, 360.0));
    for (side, delta, cursor) in [
        (
            ResizeEdge::Right,
            egui::vec2(50.0, 17.0),
            egui::CursorIcon::ResizeHorizontal,
        ),
        (
            ResizeEdge::Top,
            egui::vec2(17.0, -50.0),
            egui::CursorIcon::ResizeVertical,
        ),
    ] {
        let ctx = egui::Context::default();
        let panel = PanelSize::new("test-panel", 60.0..=180.0);
        let time = Cell::new(0.0);
        let frame = |events| {
            time.set(time.get() + 0.06);
            let size = panel.custom(&ctx).unwrap_or(start);
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    time: Some(time.get()),
                    ..Default::default()
                },
                |ctx| {
                    let show_edge = |ui: &mut egui::Ui| {
                        panel.show_edge(ui, ui.max_rect(), side, Some(size), true);
                    };
                    match side {
                        ResizeEdge::Right => {
                            egui::SidePanel::left("test")
                                .resizable(false)
                                .frame(Frame::NONE)
                                .exact_width(size)
                                .show(ctx, show_edge);
                        }
                        ResizeEdge::Top => {
                            egui::TopBottomPanel::bottom("test")
                                .frame(Frame::NONE)
                                .exact_height(size)
                                .show(ctx, show_edge);
                        }
                    }
                    egui::CentralPanel::default().show(ctx, |_| {});
                },
            )
        };
        let press = |pos, pressed| {
            frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        };
        let grip = |size| match side {
            ResizeEdge::Right => egui::pos2(size - 3.0, screen.center().y),
            ResizeEdge::Top => egui::pos2(screen.center().x, screen.bottom() - size + 3.0),
        };

        frame(vec![]);
        let position = grip(start);
        let hover = frame(vec![egui::Event::PointerMoved(position)]);
        assert_eq!(hover.platform_output.cursor_icon, cursor);
        press(position, true);
        frame(vec![egui::Event::PointerMoved(position + delta)]);
        assert_eq!(panel.custom(&ctx), Some(start + 50.0));
        frame(vec![egui::Event::PointerMoved(position + delta * 2.0)]);
        press(position + delta * 2.0, false);
        assert_eq!(panel.custom(&ctx), Some(180.0));

        time.set(time.get() + 0.5);
        let resized_grip = grip(180.0);
        frame(vec![egui::Event::PointerMoved(resized_grip)]);
        press(resized_grip, true);
        press(resized_grip, false);
        assert_eq!(panel.custom(&ctx), Some(180.0));
        press(resized_grip, true);
        press(resized_grip, false);
        assert_eq!(panel.custom(&ctx), None);
    }
}
