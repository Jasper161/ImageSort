use eframe::egui::{self, Color32, Rect, Sense};

use crate::catalog::{Pairing, PhotoId};
use crate::language::Language;
use crate::ui as chrome;

use super::{ReviewAction, Session};

#[derive(Clone, Copy)]
pub(super) enum PhotoStatus {
    Kept,
    Skipped,
    Viewed,
    Unviewed,
}

impl PhotoStatus {
    pub(super) fn label(self, language: Language) -> &'static str {
        match self {
            Self::Kept => language.text("Selected for import", "Für den Import ausgewählt"),
            Self::Skipped => language.text("Skipped", "Übersprungen"),
            Self::Viewed => language.text(
                "Viewed · no decision yet",
                "Angesehen · noch nicht entschieden",
            ),
            Self::Unviewed => language.text("Not viewed yet", "Noch nicht angesehen"),
        }
    }

    pub(super) fn paint(self, painter: &egui::Painter, rect: Rect) {
        let colors = chrome::palette(painter.ctx());
        let color = match self {
            Self::Kept => colors.success,
            Self::Skipped => colors.warning,
            Self::Viewed | Self::Unviewed => colors.muted,
        };
        let stroke = egui::Stroke::new(1.8_f32, color);
        let center = rect.center();
        match self {
            Self::Kept => {
                painter.add(egui::Shape::line(
                    vec![
                        center + egui::vec2(-5.0, 0.0),
                        center + egui::vec2(-1.5, 3.5),
                        center + egui::vec2(5.5, -4.0),
                    ],
                    stroke,
                ));
            }
            Self::Skipped => {
                for x in [-3.5, 2.5] {
                    painter.add(egui::Shape::line(
                        vec![
                            center + egui::vec2(x - 2.0, -4.0),
                            center + egui::vec2(x + 2.0, 0.0),
                            center + egui::vec2(x - 2.0, 4.0),
                        ],
                        stroke,
                    ));
                }
            }
            Self::Viewed => {
                painter.circle_filled(center, 3.0, color);
            }
            Self::Unviewed => {
                painter.circle_stroke(center, 4.0, stroke);
            }
        }
    }
}

impl Session {
    pub(super) fn photo_status(&self, photo: PhotoId) -> PhotoStatus {
        if self.accepted.contains_key(&photo) {
            PhotoStatus::Kept
        } else if self.skipped.contains(&photo) {
            PhotoStatus::Skipped
        } else if self
            .photo_keys
            .get(photo.0)
            .is_some_and(|key| self.viewed.contains(key))
        {
            PhotoStatus::Viewed
        } else {
            PhotoStatus::Unviewed
        }
    }

    pub(super) fn filmstrip(
        &mut self,
        ctx: &egui::Context,
        controls: bool,
    ) -> Option<ReviewAction> {
        let colors = chrome::palette(ctx);
        let language = Language::current(ctx);
        let mut selected = None;
        let mut action = None;
        let open = self.filmstrip_open;
        let margin = if open { 8 } else { 6 };
        let default_width = if chrome::compact(ctx) { 103.0 } else { 138.0 };
        let max_width = (ctx.screen_rect().width() * 0.43).clamp(default_width, 360.0);
        let panel_size = chrome::PanelSize::new("filmstrip-width", 103.0..=max_width);
        let width = if open {
            panel_size.custom(ctx).unwrap_or(default_width)
        } else {
            42.0
        };
        let row_height = (77.0 + (width - default_width) * 0.60).max(56.0);
        egui::SidePanel::left("filmstrip")
            .resizable(false)
            .exact_width(width)
            .frame(chrome::panel(colors.panel, margin, 8))
            .show(ctx, |ui| {
                let rect = ui.max_rect().expand2(egui::vec2(f32::from(margin), 8.0));
                panel_size.show_edge(
                    ui,
                    rect,
                    chrome::ResizeEdge::Right,
                    open.then_some(width),
                    controls,
                );
                let (header, _) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), Sense::hover());
                let hint = if open {
                    language.text("Collapse thumbnails", "Miniaturansichten einklappen")
                } else {
                    language.text("Expand thumbnails", "Miniaturansichten ausklappen")
                };
                let builder = egui::UiBuilder::new()
                    .id_salt("filmstrip-header")
                    .max_rect(header);
                let mut header_ui = ui.new_child(if controls {
                    builder
                } else {
                    builder.disabled()
                });
                let toggle = chrome::collapse_toggle(
                    &mut header_ui,
                    header.left_top() + egui::vec2(if open { 0.0 } else { 3.0 }, 4.0),
                    !open,
                    hint,
                );
                if toggle.clicked() {
                    self.filmstrip_open = !open;
                    self.layout_changed();
                    self.scroll_to = self.current.map(|photo| photo.0);
                    if toggle.clicked_by(egui::PointerButton::Primary) {
                        toggle.surrender_focus();
                    }
                    ctx.request_repaint();
                }
                if !self.filmstrip_open || !open {
                    self.strip_rows = 0..0;
                    return;
                }
                ui.painter().text(
                    header.center(),
                    egui::Align2::CENTER_CENTER,
                    language.text("Photos", "Fotos"),
                    egui::FontId::proportional(13.0),
                    colors.text,
                );
                let enabled = controls && self.visible_count() > 1;
                let toggle_order = header_ui
                    .add_enabled_ui(enabled, |ui| {
                        let hint = if self.reverse_order {
                            language.text("Show first photo first", "Erstes Foto zuerst anzeigen")
                        } else {
                            language.text("Show last photo first", "Letztes Foto zuerst anzeigen")
                        };
                        let response = ui
                            .put(
                                Rect::from_min_size(
                                    header.right_top() + egui::vec2(-24.0, 4.0),
                                    egui::Vec2::splat(24.0),
                                ),
                                egui::Button::new("").small(),
                            )
                            .on_hover_text(hint);
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, hint)
                        });

                        let clicked = response.clicked();
                        if clicked {
                            self.reverse_order = !self.reverse_order;
                            self.layout_changed();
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
                        clicked
                    })
                    .inner;
                if !self.gallery {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        for status in [
                            PhotoStatus::Kept,
                            PhotoStatus::Skipped,
                            PhotoStatus::Viewed,
                            PhotoStatus::Unviewed,
                        ] {
                            let (rect, response) =
                                ui.allocate_exact_size(egui::vec2(18.0, 18.0), Sense::hover());
                            status.paint(ui.painter(), rect);
                            response.on_hover_text(status.label(language));
                        }
                    });
                }
                ui.add_space(3.0);
                let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
                let scroll_to = self.scroll_to.take();
                if toggle_order {
                    self.direction = -self.direction;
                    self.arrow_repeat = None;
                    area = area.vertical_scroll_offset(0.0);
                    ctx.request_repaint();
                } else if let Some(row) = scroll_to.and_then(|index| self.filmstrip_row(index)) {
                    let stride = row_height + ui.spacing().item_spacing.y;
                    area = area.vertical_scroll_offset(
                        ((row as f32 + 0.5) * stride - ui.available_height() / 2.0).max(0.0),
                    );
                }
                let mut upload = true;
                area.show_rows(ui, row_height, self.visible_count(), |ui, rows| {
                    self.strip_rows = rows.clone();
                    for row in rows {
                        let index = self.filmstrip_index(row);
                        let (rect, response) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), row_height),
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
                        let caption = Rect::from_min_max(
                            egui::pos2(rect.left() + 5.0, rect.bottom() - 21.0),
                            rect.max - egui::vec2(5.0, 1.0),
                        );
                        let mut number_center = caption.center();
                        if !self.gallery {
                            let status = self.photo_status(PhotoId(index));
                            let badge = Rect::from_center_size(
                                egui::pos2(caption.right() - 9.0, caption.center().y),
                                egui::vec2(18.0, 18.0),
                            );
                            status.paint(&painter, badge);
                            number_center.x = (caption.left() + badge.left()) * 0.5;
                            let name = self.records[index]
                                .files()
                                .next()
                                .expect("photo with a member")
                                .relative
                                .display();
                            let label = format!("{name}\n{}", status.label(language));
                            response.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::SelectableLabel,
                                    controls,
                                    current,
                                    &label,
                                )
                            });
                            if response.hover_pos().is_some_and(|pos| badge.contains(pos)) {
                                response.clone().on_hover_text(status.label(language));
                            } else {
                                response.clone().on_hover_text(label);
                            }
                        }
                        painter.text(
                            number_center,
                            egui::Align2::CENTER_CENTER,
                            (self.visible_position(index).unwrap() + 1).to_string(),
                            egui::FontId::monospace(11.0),
                            if current { colors.text } else { colors.muted },
                        );
                        if response.clicked() && !current {
                            selected = Some(index);
                        }
                        if response.clicked_by(egui::PointerButton::Primary) {
                            response.surrender_focus();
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
