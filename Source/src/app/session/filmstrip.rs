use eframe::egui::{self, Color32, Rect, Sense};

use crate::catalog::{Pairing, PhotoId};
use crate::language::Language;
use crate::ui::{self as chrome, ButtonKind};

use super::{ReviewAction, Session};

impl Session {
    pub(super) fn filmstrip(
        &mut self,
        ctx: &egui::Context,
        controls: bool,
    ) -> Option<ReviewAction> {
        let colors = chrome::palette(ctx);
        let language = Language::current(ctx);
        const ROW: f32 = 77.0;
        let mut selected = None;
        let mut action = None;
        egui::SidePanel::left("filmstrip")
            .resizable(false)
            .exact_width(if chrome::compact(ctx) { 103.0 } else { 138.0 })
            .frame(chrome::panel(colors.panel, 8, 9))
            .show(ctx, |ui| {
                let rect = ui.max_rect().expand2(egui::vec2(8.0, 9.0));
                chrome::edge(ui, rect.right_top(), rect.right_bottom());
                let toggle_order = ui
                    .horizontal(|ui| {
                        let hint = if self.reverse_order {
                            language.text("Show first photo first", "Erstes Foto zuerst anzeigen")
                        } else {
                            language.text("Show last photo first", "Letztes Foto zuerst anzeigen")
                        };
                        let enabled = controls && self.visible_count() > 1;
                        let response =
                            chrome::button(ui, enabled, ButtonKind::Secondary, "", 30.0, hint);
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, hint)
                        });

                        let clicked = response.clicked();
                        if clicked {
                            self.reverse_order = !self.reverse_order;
                        }
                        let direction = if self.reverse_order { 1.0 } else { -1.0 };
                        let center = response.rect.center();
                        let tip = center + egui::vec2(0.0, 6.0 * direction);
                        let color = if enabled { colors.text } else { colors.muted };
                        let stroke = egui::Stroke::new(2.0_f32, color);
                        ui.painter()
                            .line_segment([center - egui::vec2(0.0, 6.0 * direction), tip], stroke);
                        ui.painter().add(egui::Shape::line(
                            vec![
                                tip + egui::vec2(-4.0, -4.0 * direction),
                                tip,
                                tip + egui::vec2(4.0, -4.0 * direction),
                            ],
                            stroke,
                        ));
                        chrome::heading(ui, language.text("Photos", "Fotos"));
                        clicked
                    })
                    .inner;
                ui.add_space(3.0);
                let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
                let scroll_to = self.scroll_to.take();
                if toggle_order {
                    self.direction = -self.direction;
                    self.arrow_repeat = None;
                    area = area.vertical_scroll_offset(0.0);
                    ctx.request_repaint();
                } else if let Some(row) = scroll_to.and_then(|index| self.filmstrip_row(index)) {
                    let stride = ROW + ui.spacing().item_spacing.y;
                    area = area.vertical_scroll_offset(
                        ((row as f32 + 0.5) * stride - ui.available_height() / 2.0).max(0.0),
                    );
                }
                let mut upload = true;
                area.show_rows(ui, ROW, self.visible_count(), |ui, rows| {
                    self.strip_rows = rows.clone();
                    for row in rows {
                        let index = self.filmstrip_index(row);
                        let (rect, response) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), ROW),
                            if controls {
                                Sense::click()
                            } else {
                                Sense::hover()
                            },
                        );
                        let current = self.current == Some(PhotoId(index));
                        let painter = ui.painter_at(rect);
                        let fill = if current {
                            ui.visuals().selection.bg_fill
                        } else if response.hovered() {
                            ui.visuals().widgets.hovered.bg_fill
                        } else {
                            ui.visuals().faint_bg_color
                        };
                        painter.rect_filled(rect, 6.0, fill);
                        let outline = if current || response.has_focus() {
                            colors.accent
                        } else {
                            colors.border
                        };
                        painter.rect_stroke(
                            rect,
                            6.0,
                            egui::Stroke::new(if current { 2.0_f32 } else { 1.0_f32 }, outline),
                            egui::StrokeKind::Inside,
                        );
                        let frame = Rect::from_min_max(
                            rect.min + egui::vec2(5.0, 5.0),
                            rect.max - egui::vec2(5.0, 22.0),
                        );
                        let key = self.thumbnail_key(index);
                        let texture = key.as_ref().and_then(|key| self.textures.get(key).cloned());
                        let local = self
                            .preview_versions
                            .get(index)
                            .and_then(Option::as_ref)
                            .is_some_and(|version| self.local_versions.contains(version));
                        let mut status = if let Some(key) = &key {
                            if local {
                                language.text("Available offline", "Offline verfügbar")
                            } else if !self.connected() {
                                language.text("Card needed", "Karte benötigt")
                            } else {
                                key.file.kind.label()
                            }
                        } else if matches!(self.records[index], Pairing::Ambiguous { .. }) {
                            language.text("Choose files", "Dateien wählen")
                        } else {
                            "RAW"
                        };
                        let texture = texture.or_else(|| {
                            let key = key?;
                            match self.workers.browser.cached(&key)? {
                                Ok(preview) if upload => {
                                    upload = false;
                                    Some(self.texture(ctx, key, &preview))
                                }
                                Ok(_) => {
                                    ctx.request_repaint();
                                    None
                                }
                                Err(_) if self.connected() && !local => {
                                    status = language.text("Preview unavailable", "Keine Vorschau");
                                    None
                                }
                                Err(_) => None,
                            }
                        });
                        if let Some(texture) = texture {
                            let size = texture.texture.size_vec2();
                            let image = Rect::from_center_size(
                                frame.center(),
                                size * (frame.width() / size.x).min(frame.height() / size.y),
                            );
                            painter.image(
                                texture.texture.id(),
                                image,
                                Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        } else {
                            let text = painter.layout(
                                status.into(),
                                egui::FontId::proportional(11.0),
                                colors.muted,
                                frame.width(),
                            );
                            painter.galley(frame.center() - text.size() / 2.0, text, colors.muted);
                        }
                        painter.text(
                            egui::pos2(rect.center().x, rect.bottom() - 11.0),
                            egui::Align2::CENTER_CENTER,
                            (self.visible_position(index).unwrap() + 1).to_string(),
                            egui::FontId::monospace(11.0),
                            if current { colors.text } else { colors.muted },
                        );
                        if response.clicked() && !current {
                            selected = Some(index);
                        }
                        if controls && let Some(chosen) = self.photo_menu(&response, PhotoId(index))
                        {
                            action = Some(chosen);
                        }
                    }
                });
            });
        if let Some(index) = selected {
            self.go_to(index);
        }
        action
    }
}
