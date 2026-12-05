use eframe::egui::{
    self, Color32, CursorIcon, PointerButton, Rect, Sense, Stroke, ViewportCommand,
};
use egui::viewport::ResizeDirection;

use crate::language::Language;
use crate::ui as chrome;

#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub(super) use windows::install_hit_test;

#[cfg(not(windows))]
pub(super) fn install_hit_test(_: &eframe::Frame, _: &egui::Context, _: bool) -> bool {
    false
}

const HEIGHT: f32 = 40.0;
const BUTTON_WIDTH: f32 = 36.0;
const BUTTON_HEIGHT: f32 = 28.0;
const BUTTON_INSET: f32 = 10.0;
const RESIZE_EDGE: f32 = 5.0;

#[derive(Clone, Copy)]
enum WindowButton {
    Minimize,
    Maximize,
    Restore,
    Close,
}

pub(super) fn show(ctx: &egui::Context, logo: &egui::TextureHandle) -> bool {
    let colors = chrome::palette(ctx);
    let (maximized, focused) =
        ctx.input(|input| (input.viewport().maximized.unwrap_or(false), input.focused));
    let maximize = if maximized {
        WindowButton::Restore
    } else {
        WindowButton::Maximize
    };
    egui::TopBottomPanel::top("window_title_bar")
        .frame(chrome::panel(colors.panel, 0, 0))
        .exact_height(HEIGHT)
        .show(ctx, |ui| {
            let (row, _) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), HEIGHT), Sense::hover());
            let controls = Rect::from_min_size(
                egui::pos2(controls_left(row), row.center().y - BUTTON_HEIGHT / 2.0),
                egui::vec2(3.0 * BUTTON_WIDTH, BUTTON_HEIGHT),
            );
            let drag = ui.interact(
                drag_region(row),
                ui.make_persistent_id("title_bar_drag"),
                Sense::click_and_drag(),
            );
            if title_double_clicked(&drag) {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
            } else if drag.drag_started_by(PointerButton::Primary) {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }

            paint_title(
                ui,
                row,
                logo,
                if focused { colors.text } else { colors.muted },
            );
            ui.painter()
                .rect_filled(controls.expand2(egui::vec2(3.0, 2.0)), 8, colors.inset);
            chrome::edge(
                ui,
                row.left_bottom() - egui::vec2(0.0, 0.5),
                row.right_bottom() - egui::vec2(0.0, 0.5),
            );
            let mut close = false;
            for action in [WindowButton::Minimize, maximize, WindowButton::Close] {
                if window_button(ui, row, action, focused) {
                    match action {
                        WindowButton::Minimize => {
                            ctx.send_viewport_cmd(ViewportCommand::Minimized(true))
                        }
                        WindowButton::Maximize | WindowButton::Restore => {
                            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized))
                        }
                        WindowButton::Close => close = true,
                    }
                }
            }
            close
        })
        .inner
}

fn controls_left(row: Rect) -> f32 {
    row.right() - BUTTON_INSET - 3.0 * BUTTON_WIDTH
}

fn title_row(bounds: Rect) -> Rect {
    Rect::from_min_size(bounds.min, egui::vec2(bounds.width(), HEIGHT))
}

fn button_rects(row: Rect, action: WindowButton) -> (Rect, Rect) {
    let offset = match action {
        WindowButton::Minimize => 0.0,
        WindowButton::Maximize | WindowButton::Restore => BUTTON_WIDTH,
        WindowButton::Close => 2.0 * BUTTON_WIDTH,
    };
    let visible = Rect::from_min_size(
        egui::pos2(
            controls_left(row) + offset,
            row.center().y - BUTTON_HEIGHT / 2.0,
        ),
        egui::vec2(BUTTON_WIDTH, BUTTON_HEIGHT),
    );
    let mut hit = visible;
    hit.min.y = row.top();
    hit.max.y = row.bottom();
    if matches!(action, WindowButton::Close) {
        hit.max.x = row.right();
    }
    (visible, hit)
}

fn hits_window_buttons(row: Rect, position: egui::Pos2) -> bool {
    row.contains(position) && position.x >= controls_left(row)
}

fn drag_region(row: Rect) -> Rect {
    Rect::from_min_max(
        row.min + egui::vec2(RESIZE_EDGE, RESIZE_EDGE),
        egui::pos2(controls_left(row) - 6.0, row.bottom()),
    )
}

fn title_double_clicked(response: &egui::Response) -> bool {
    let ctx = &response.ctx;
    let id = response.id.with("last_title_click");
    let primary = PointerButton::Primary;
    if !response.clicked_by(primary) {
        if response.drag_started_by(primary)
            || ctx.input(|input| input.pointer.button_clicked(primary))
        {
            ctx.data_mut(|data| data.remove::<(f64, egui::Pos2)>(id));
        }
        return false;
    }
    let Some(position) = response.interact_pointer_pos() else {
        return false;
    };
    let time = ctx.input(|input| input.time);
    let options = ctx.options(|options| options.input_options);
    ctx.data_mut(|data| {
        let pair = data
            .remove_temp::<(f64, egui::Pos2)>(id)
            .is_some_and(|(previous, origin)| {
                time - previous < options.max_double_click_delay
                    && position.distance(origin) <= options.max_click_dist
            });
        if !pair {
            data.insert_temp(id, (time, position));
        }
        pair
    })
}

fn paint_title(ui: &egui::Ui, row: Rect, logo: &egui::TextureHandle, text: Color32) {
    let center = row.center().y;
    let icon = Rect::from_center_size(
        egui::pos2(row.left() + 28.0, center),
        egui::Vec2::splat(26.0),
    );
    let painter = ui.painter();
    painter.image(
        logo.id(),
        icon,
        Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    painter.text(
        egui::pos2(icon.right() + 9.0, center),
        egui::Align2::LEFT_CENTER,
        "ImageSort",
        egui::FontId::proportional(14.0),
        text,
    );
}

fn window_button(ui: &mut egui::Ui, row: Rect, action: WindowButton, focused: bool) -> bool {
    let (rect, hit) = button_rects(row, action);
    let colors = chrome::palette(ui.ctx());
    let language = Language::current(ui.ctx());
    let title = match action {
        WindowButton::Minimize => language.text("Minimize window", "Fenster minimieren"),
        WindowButton::Maximize => language.text("Maximize window", "Fenster maximieren"),
        WindowButton::Restore => language.text("Restore window", "Fenster wiederherstellen"),
        WindowButton::Close => language.text("Close ImageSort", "ImageSort schließen"),
    };
    let response = ui.put(
        hit,
        egui::Button::new("")
            .small()
            .min_size(hit.size())
            .frame(false),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title));
    let painter = ui.painter();
    let active = response.is_pointer_button_down_on();
    let close_highlight = matches!(action, WindowButton::Close) && (response.hovered() || active);
    let fill = if close_highlight {
        Color32::from_rgb(181, 56, 67)
    } else if active {
        colors.button_active
    } else if response.hovered() {
        colors.button_hover
    } else {
        Color32::TRANSPARENT
    };
    let area = rect.shrink(2.0);
    painter.rect_filled(area, 6, fill);
    if response.has_focus() {
        painter.rect_stroke(
            area,
            6,
            Stroke::new(1.0_f32, colors.accent),
            egui::StrokeKind::Inside,
        );
    }
    let color = if close_highlight {
        Color32::WHITE
    } else if focused {
        colors.text
    } else {
        colors.muted
    };
    let stroke = Stroke::new(1.2_f32, color);
    let center = rect.center();
    let line = |from: egui::Vec2, to: egui::Vec2| {
        painter.line_segment([center + from, center + to], stroke)
    };
    match action {
        WindowButton::Minimize => {
            line(egui::vec2(-4.5, 2.5), egui::vec2(4.5, 2.5));
        }
        WindowButton::Maximize => {
            painter.rect_stroke(
                Rect::from_center_size(center, egui::Vec2::splat(9.0)),
                1,
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        WindowButton::Restore => {
            painter.add(egui::Shape::line(
                [
                    (-1.5, -2.0),
                    (-1.5, -4.5),
                    (4.5, -4.5),
                    (4.5, 1.5),
                    (2.0, 1.5),
                ]
                .into_iter()
                .map(|(x, y)| center + egui::vec2(x, y))
                .collect(),
                stroke,
            ));
            let front =
                Rect::from_center_size(center + egui::vec2(-1.5, 1.5), egui::Vec2::splat(6.5));
            painter.rect_stroke(front, 1, stroke, egui::StrokeKind::Inside);
        }
        WindowButton::Close => {
            line(egui::vec2(-4.0, -4.0), egui::vec2(4.0, 4.0));
            line(egui::vec2(-4.0, 4.0), egui::vec2(4.0, -4.0));
        }
    }
    response.on_hover_text(title).clicked()
}

pub(super) fn resize_edges(ctx: &egui::Context) {
    let Some((position, pressed)) = ctx.input(|input| {
        let pressed = input.pointer.button_pressed(PointerButton::Primary);
        (!input.viewport().maximized.unwrap_or(false) && (pressed || !input.pointer.any_down()))
            .then(|| (input.pointer.hover_pos(), pressed))
            .and_then(|(position, pressed)| position.map(|position| (position, pressed)))
    }) else {
        return;
    };
    let bounds = ctx.screen_rect();
    if hits_window_buttons(title_row(bounds), position) {
        return;
    }
    let Some((direction, cursor)) = resize_direction(bounds, position) else {
        return;
    };
    ctx.set_cursor_icon(cursor);
    if pressed {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
}

fn resize_direction(rect: Rect, position: egui::Pos2) -> Option<(ResizeDirection, CursorIcon)> {
    use ResizeDirection as D;

    if !rect.contains(position) {
        return None;
    }
    let left = position.x < rect.left() + RESIZE_EDGE;
    let right = position.x > rect.right() - RESIZE_EDGE;
    let top = position.y < rect.top() + RESIZE_EDGE;
    let bottom = position.y > rect.bottom() - RESIZE_EDGE;
    match (left, right, top, bottom) {
        (true, _, true, _) => Some((D::NorthWest, CursorIcon::ResizeNwSe)),
        (_, true, true, _) => Some((D::NorthEast, CursorIcon::ResizeNeSw)),
        (true, _, _, true) => Some((D::SouthWest, CursorIcon::ResizeNeSw)),
        (_, true, _, true) => Some((D::SouthEast, CursorIcon::ResizeNwSe)),
        (true, _, _, _) => Some((D::West, CursorIcon::ResizeHorizontal)),
        (_, true, _, _) => Some((D::East, CursorIcon::ResizeHorizontal)),
        (_, _, true, _) => Some((D::North, CursorIcon::ResizeVertical)),
        (_, _, _, true) => Some((D::South, CursorIcon::ResizeVertical)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_bar_buttons_move_resize_and_report_close() {
        let ctx = egui::Context::default();
        chrome::install(&ctx);
        let logo = ctx.load_texture(
            "title bar logo",
            egui::ColorImage::filled([1, 1], Color32::WHITE),
            egui::TextureOptions::LINEAR,
        );
        let screen = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(520.0, 360.0));
        let time = std::cell::Cell::new(0.0);
        let frame = |events, maximized| {
            time.set(time.get() + 0.0625);
            let mut input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                time: Some(time.get()),
                ..Default::default()
            };
            input
                .viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .maximized = Some(maximized);
            let mut close = false;
            let output = ctx.run(input, |ctx| {
                close = show(ctx, &logo);
                resize_edges(ctx);
            });
            (
                output.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .clone(),
                close,
            )
        };
        let pointer = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let click = |pos, maximized| {
            frame(vec![egui::Event::PointerMoved(pos)], maximized);
            frame(vec![pointer(pos, true)], maximized);
            frame(vec![pointer(pos, false)], maximized)
        };
        let control = |index: f32| {
            egui::pos2(
                screen.right() - BUTTON_INSET - (2.5 - index) * BUTTON_WIDTH,
                HEIGHT / 2.0,
            )
        };
        frame(vec![], false);
        assert_eq!(
            click(control(0.0), false),
            (vec![ViewportCommand::Minimized(true)], false)
        );
        assert_eq!(
            click(control(1.0), false),
            (vec![ViewportCommand::Maximized(true)], false)
        );
        assert_eq!(
            click(control(1.0), true),
            (vec![ViewportCommand::Maximized(false)], false)
        );
        assert_eq!(click(control(2.0), false), (vec![], true));
        let minimize_top = egui::pos2(control(0.0).x, screen.top());
        let maximize_top = egui::pos2(control(1.0).x, screen.top());
        let close_corner = screen.right_top() - egui::vec2(1.0, 0.0);
        for maximized in [false, true] {
            for (position, expected) in [
                (
                    minimize_top,
                    (vec![ViewportCommand::Minimized(true)], false),
                ),
                (
                    maximize_top,
                    (vec![ViewportCommand::Maximized(!maximized)], false),
                ),
                (close_corner, (vec![], true)),
            ] {
                frame(vec![egui::Event::PointerMoved(position)], maximized);
                assert_eq!(
                    frame(vec![pointer(position, true)], maximized),
                    (vec![], false)
                );
                assert_eq!(frame(vec![pointer(position, false)], maximized), expected);
            }
        }

        let title = egui::pos2(230.0, 20.0);
        assert_eq!(click(title, false), (vec![], false));
        assert_eq!(
            click(title, false),
            (vec![ViewportCommand::Maximized(true)], false)
        );
        frame(vec![pointer(title, true)], false);
        let moved = title + egui::vec2(20.0, 0.0);
        assert_eq!(
            frame(vec![egui::Event::PointerMoved(moved)], false).0,
            [ViewportCommand::StartDrag]
        );
        frame(vec![pointer(moved, false)], false);

        let corner = screen.right_bottom() - egui::Vec2::splat(1.0);
        assert_eq!(
            frame(
                vec![egui::Event::PointerMoved(corner), pointer(corner, true)],
                false
            )
            .0,
            [ViewportCommand::BeginResize(ResizeDirection::SouthEast)]
        );
        frame(vec![pointer(corner, false)], false);
        assert!(frame(vec![pointer(corner, true)], true).0.is_empty());
    }
}
