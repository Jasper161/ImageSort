use eframe::egui::{self, Color32, Rect, Sense, Stroke, Vec2, pos2, vec2};

use crate::language::Language;
use crate::preview::Histogram;
use crate::ui as chrome;

const CHANNELS: [(&str, &str, &str); 4] = [
    ("R", "Red", "Rot"),
    ("G", "Green", "Grün"),
    ("B", "Blue", "Blau"),
    ("H", "Overall brightness", "Gesamthelligkeit"),
];
const DARK_CHANNEL_COLORS: [Color32; CHANNELS.len()] = [
    Color32::from_rgb(255, 97, 104),
    Color32::from_rgb(104, 224, 128),
    Color32::from_rgb(100, 154, 255),
    Color32::WHITE,
];
const LIGHT_CHANNEL_COLORS: [Color32; CHANNELS.len()] = [
    Color32::from_rgb(166, 45, 51),
    Color32::from_rgb(25, 106, 49),
    Color32::from_rgb(33, 81, 171),
    Color32::from_gray(39),
];

pub(super) struct HistogramOverlay {
    open: bool,
    channels: [bool; CHANNELS.len()],
}

impl Default for HistogramOverlay {
    fn default() -> Self {
        Self {
            open: true,
            channels: [true; CHANNELS.len()],
        }
    }
}

impl HistogramOverlay {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        viewport: Rect,
        histogram: Option<&Histogram>,
        enabled: bool,
    ) -> Option<Rect> {
        const MARGIN: f32 = 8.0;
        const TOGGLE: f32 = 24.0;
        if viewport.width() < 96.0 || viewport.height() < 140.0 {
            return None;
        }
        let colors = chrome::palette(ui.ctx());
        let dark = ui.visuals().dark_mode;
        let channel_colors = if dark {
            &DARK_CHANNEL_COLORS
        } else {
            &LIGHT_CHANNEL_COLORS
        };
        let open = self.open;
        let size = if open {
            vec2(
                (viewport.width() - 2.0 * MARGIN).min(252.0),
                (viewport.height() - 2.0 * MARGIN).min(206.0),
            )
        } else {
            Vec2::splat(32.0)
        };
        let bounds =
            Rect::from_min_size(viewport.right_top() + vec2(-size.x - MARGIN, MARGIN), size);
        let mut panel = ui.new_child(egui::UiBuilder::new().id_salt("histogram").max_rect(bounds));
        panel.set_clip_rect(panel.clip_rect().intersect(viewport));
        panel.interact(bounds, panel.id(), Sense::CLICK | Sense::DRAG);
        let painter = panel.painter().clone();
        painter.rect(
            bounds,
            7.0,
            chrome::translucent(colors.histogram, 226),
            Stroke::new(1.0_f32, colors.border),
            egui::StrokeKind::Inside,
        );

        panel.add_enabled_ui(enabled, |ui| {
            let language = Language::current(ui.ctx());
            let hint = if open {
                language.text("Collapse histogram", "Histogramm einklappen")
            } else {
                language.text("Expand histogram", "Histogramm ausklappen")
            };
            let toggle = ui.put(
                Rect::from_min_size(bounds.min + vec2(4.0, 4.0), Vec2::splat(TOGGLE)),
                egui::Button::new("").small().frame_when_inactive(false),
            );
            toggle
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, hint));
            let center = toggle.rect.center();
            let direction = if open { 1.0 } else { -1.0 };
            let arrow_color = if enabled { colors.text } else { colors.muted };
            painter.add(egui::Shape::line(
                vec![
                    center + vec2(-2.0 * direction, -4.0),
                    center + vec2(2.0 * direction, 0.0),
                    center + vec2(-2.0 * direction, 4.0),
                ],
                Stroke::new(1.6_f32, arrow_color),
            ));
            if toggle.on_hover_text(hint).clicked() {
                self.open = !open;
                ui.ctx().request_repaint();
            }

            if !open {
                return;
            }
            painter.text(
                bounds.min + vec2(33.0, 16.0),
                egui::Align2::LEFT_CENTER,
                language.text("Histogram", "Histogramm"),
                egui::FontId::proportional(13.0),
                colors.text,
            );
            let plot =
                Rect::from_min_max(bounds.min + vec2(42.0, 34.0), bounds.max - vec2(10.0, 20.0));
            self.show_channels(ui, plot, bounds.left() + 8.0, channel_colors);
            let grid = if dark {
                Color32::from_white_alpha(28)
            } else {
                Color32::from_black_alpha(28)
            };
            self.paint_plot(
                &painter,
                plot,
                histogram,
                channel_colors,
                grid,
                colors.muted,
            );
        });
        Some(bounds)
    }

    fn show_channels(
        &mut self,
        ui: &mut egui::Ui,
        plot: Rect,
        left: f32,
        channel_colors: &[Color32; CHANNELS.len()],
    ) {
        let language = Language::current(ui.ctx());
        let colors = chrome::palette(ui.ctx());
        const GAP: f32 = 4.0;
        let height = (plot.height() / CHANNELS.len() as f32 - GAP).min(26.0);
        let stride = height + GAP;
        let top = plot.center().y - (stride * CHANNELS.len() as f32 - GAP) / 2.0;
        for (index, ((&(label, english, german), &color), active)) in CHANNELS
            .iter()
            .zip(channel_colors)
            .zip(&mut self.channels)
            .enumerate()
        {
            let name = language.text(english, german);
            let (text, border) = if *active {
                (color, color.gamma_multiply(0.7))
            } else {
                (colors.muted, colors.border)
            };
            let button = egui::Button::new(egui::RichText::new(label).strong().color(text))
                .small()
                .selected(*active)
                .stroke(Stroke::new(1.0_f32, border));
            let bounds =
                Rect::from_min_size(pos2(left, top + index as f32 * stride), vec2(26.0, height));
            let response = ui.put(bounds, button);
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::SelectableLabel,
                    ui.is_enabled(),
                    *active,
                    name,
                )
            });
            if response.on_hover_text(name).clicked() {
                *active = !*active;
                ui.ctx().request_repaint();
            }
        }
    }

    fn paint_plot(
        &self,
        painter: &egui::Painter,
        plot: Rect,
        histogram: Option<&Histogram>,
        channel_colors: &[Color32; CHANNELS.len()],
        grid: Color32,
        axis_color: Color32,
    ) {
        let grid = Stroke::new(1.0_f32, grid);
        for step in 0..=4 {
            let fraction = step as f32 / 4.0;
            let x = plot.left() + fraction * plot.width();
            let y = plot.top() + fraction * plot.height();
            painter.line_segment([pos2(x, plot.top()), pos2(x, plot.bottom())], grid);
            painter.line_segment([pos2(plot.left(), y), pos2(plot.right(), y)], grid);
        }
        let axis = egui::FontId::monospace(10.0);
        painter.text(
            plot.left_bottom() + vec2(0.0, 4.0),
            egui::Align2::LEFT_TOP,
            "0",
            axis.clone(),
            axis_color,
        );
        painter.text(
            plot.right_bottom() + vec2(0.0, 4.0),
            egui::Align2::RIGHT_TOP,
            "255",
            axis,
            axis_color,
        );
        let Some(histogram) = histogram.filter(|histogram| histogram.peak > 0) else {
            return;
        };
        let x_scale = plot.width() / (histogram.bins[0].len() - 1) as f32;
        let y_scale = plot.height() / histogram.peak as f32;
        for ((bins, &color), active) in histogram.bins.iter().zip(channel_colors).zip(self.channels)
        {
            if active {
                let points = bins
                    .iter()
                    .enumerate()
                    .map(|(value, &count)| {
                        pos2(
                            plot.left() + value as f32 * x_scale,
                            plot.bottom() - count as f32 * y_scale,
                        )
                    })
                    .collect();
                painter.add(egui::Shape::line(points, Stroke::new(1.4_f32, color)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bins_rgb_and_weighted_brightness_separately() {
        let histogram = Histogram::from_pixels(&[
            Color32::RED,
            Color32::GREEN,
            Color32::BLUE,
            Color32::WHITE,
            Color32::BLACK,
        ]);
        for bins in &histogram.bins[..3] {
            assert_eq!(bins[0], 3);
            assert_eq!(bins[255], 2);
        }
        for level in [0, 18, 54, 182, 255] {
            assert_eq!(histogram.bins[3][level], 1);
        }
        assert_eq!(histogram.bins[3].iter().sum::<u32>(), 5);
        assert_eq!(histogram.peak, 3);

        let large = Histogram::from_pixels(&vec![Color32::GRAY; Histogram::MAX_SAMPLES * 2]);
        assert_eq!(large.peak, Histogram::MAX_SAMPLES as u32);
    }

    #[test]
    fn overlay_toggles_channels_and_keeps_viewer_clicks_out() {
        let ctx = egui::Context::default();
        chrome::install(&ctx);
        let mut overlay = HistogramOverlay::default();
        let histogram = Histogram::from_pixels(&[Color32::RED, Color32::WHITE]);
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(500.0, 350.0));
        let frame = |overlay: &mut HistogramOverlay, events| {
            let mut viewer_hovered = false;
            let mut viewer_clicked = false;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            let (rect, response) = ui
                                .allocate_exact_size(ui.available_size(), Sense::click_and_drag());
                            overlay.show(ui, rect, Some(&histogram), true);
                            viewer_hovered = response.hovered();
                            viewer_clicked = response.clicked();
                        });
                },
            );
            (viewer_hovered, viewer_clicked)
        };
        let click = |overlay: &mut HistogramOverlay, pos| {
            frame(overlay, vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                let viewer = frame(
                    overlay,
                    vec![egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    }],
                );
                assert_eq!(viewer, (false, false));
            }
        };

        assert_eq!(overlay.channels, [true; 4]);
        frame(&mut overlay, vec![]);
        assert_eq!(
            frame(
                &mut overlay,
                vec![egui::Event::PointerMoved(pos2(350.0, 100.0))]
            ),
            (false, false)
        );
        click(&mut overlay, pos2(350.0, 100.0));
        for index in 0..4 {
            click(&mut overlay, pos2(261.0, 73.0 + index as f32 * 30.0));
            assert!(!overlay.channels[index]);
        }
        click(&mut overlay, pos2(256.0, 24.0));
        assert!(!overlay.open);
        frame(&mut overlay, vec![]);
        assert_eq!(
            frame(
                &mut overlay,
                vec![egui::Event::PointerMoved(pos2(350.0, 100.0))]
            ),
            (true, false)
        );
        click(&mut overlay, pos2(476.0, 24.0));
        assert!(overlay.open);
        assert_eq!(overlay.channels, [false; 4]);
        click(&mut overlay, pos2(261.0, 163.0));
        assert_eq!(overlay.channels, [false, false, false, true]);
    }
}
