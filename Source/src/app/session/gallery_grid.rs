use eframe::egui::{self, Color32, Rect, Sense};

use crate::catalog::PhotoId;
use crate::language::Language;
use crate::ui as chrome;

use super::{ReviewAction, Session};

impl Session {
    pub(in crate::app) fn show_gallery_grid(
        &mut self,
        ctx: &egui::Context,
        controls: bool,
        center_selection: bool,
    ) -> (bool, Option<ReviewAction>) {
        let colors = chrome::palette(ctx);
        self.poll_preview(ctx);
        let language = Language::current(ctx);
        let mut selected = None;
        let mut open = false;
        let mut action = None;
        let mut thumbnails = Vec::new();
        egui::CentralPanel::default()
            .frame(chrome::panel(colors.viewer, 14, 12))
            .show(ctx, |ui| {
                self.show_scan_warnings(ui);
                if self.records.is_empty() {
                    ui.centered_and_justified(|ui| ui.weak(self.placeholder(language)));
                    return;
                }

                ui.horizontal_wrapped(|ui| {
                    let count = self.records.len();
                    let label = if count == 1 {
                        language.text("photo", "Foto")
                    } else {
                        language.text("photos", "Fotos")
                    };
                    ui.weak(format!("{count} {label}"));
                    ui.weak(language.text("Double-click to open", "Zum Öffnen doppelklicken"));
                    if self.scanning {
                        ui.spinner();
                    }
                });
                ui.add_space(4.0);
                ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
                let spacing = ui.spacing().item_spacing;
                let width = (ui.available_width() - ui.spacing().scroll.allocated_width()).max(1.0);
                let columns = (((width + spacing.x) / (160.0 + spacing.x)).floor() as usize).max(1);
                let tile_width = (width + spacing.x) / columns as f32 - spacing.x;
                let tile_height = tile_width * 0.72 + 26.0;
                let rows = self.records.len().div_ceil(columns);
                let mut scroll = egui::ScrollArea::vertical()
                    .id_salt(("imported-photo-grid", &self.path))
                    .auto_shrink([false, false]);
                if center_selection && let Some(PhotoId(index)) = self.current {
                    let row = index / columns;
                    let y = (row as f32 + 0.5) * (tile_height + spacing.y);
                    scroll =
                        scroll.vertical_scroll_offset((y - ui.available_height() * 0.5).max(0.0));
                }

                let mut uploads = 3;
                scroll.show_rows(ui, tile_height, rows, |ui, rows| {
                    for row in rows {
                        let first = row * columns;
                        let end = (first + columns).min(self.records.len());
                        ui.horizontal_top(|ui| {
                            for index in first..end {
                                let size = egui::vec2(tile_width, tile_height);
                                let sense = if controls {
                                    Sense::click()
                                } else {
                                    Sense::hover()
                                };
                                let (_, response) = ui
                                    .push_id(index, |ui| ui.allocate_exact_size(size, sense))
                                    .inner;
                                let rect = response.rect;
                                let painter = ui.painter_at(rect);
                                let current = self.current == Some(PhotoId(index));
                                let fill = if current {
                                    ui.visuals().selection.bg_fill
                                } else if response.hovered() {
                                    colors.panel
                                } else {
                                    colors.inset
                                };
                                let border = if current || response.has_focus() {
                                    colors.accent
                                } else {
                                    colors.border
                                };
                                painter.rect(
                                    rect,
                                    6.0,
                                    fill,
                                    egui::Stroke::new(1.0_f32, border),
                                    egui::StrokeKind::Inside,
                                );

                                let picture = Rect::from_min_max(
                                    rect.min + egui::vec2(5.0, 5.0),
                                    rect.max - egui::vec2(5.0, 26.0),
                                );
                                let mut placeholder = "RAW";
                                let mut texture = None;
                                if let Some(key) = self.thumbnail_key(index) {
                                    placeholder = key.file.kind.label();
                                    texture = self.textures.get(&key).cloned();
                                    if texture.is_none() {
                                        match self.workers.browser.cached(&key) {
                                            Some(Ok(preview)) if uploads != 0 => {
                                                uploads -= 1;
                                                texture =
                                                    Some(self.texture(ctx, key.clone(), &preview));
                                            }
                                            Some(Ok(_)) => ctx.request_repaint(),
                                            Some(Err(_)) => {
                                                placeholder =
                                                    language.text("No preview", "Keine Vorschau")
                                            }
                                            None => {}
                                        }
                                    }
                                    thumbnails.push(key);
                                }
                                if let Some(texture) = texture {
                                    let size = texture.texture.size_vec2();
                                    let fitted = size
                                        * (picture.width() / size.x).min(picture.height() / size.y);
                                    painter.image(
                                        texture.texture.id(),
                                        Rect::from_center_size(picture.center(), fitted),
                                        Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                                        Color32::WHITE,
                                    );
                                } else {
                                    painter.text(
                                        picture.center(),
                                        egui::Align2::CENTER_CENTER,
                                        placeholder,
                                        egui::FontId::proportional(13.0),
                                        colors.muted,
                                    );
                                }
                                let file = self.records[index]
                                    .files()
                                    .next()
                                    .expect("photo with a member");
                                let caption = Rect::from_min_max(
                                    egui::pos2(rect.left() + 6.0, picture.bottom()),
                                    egui::pos2(rect.right() - 6.0, rect.bottom()),
                                );
                                let mut label = egui::text::LayoutJob::simple(
                                    file.name().to_string_lossy().into_owned(),
                                    egui::FontId::proportional(12.0),
                                    colors.text,
                                    caption.width(),
                                );
                                label.wrap.max_rows = 1;
                                let label = painter.layout_job(label);
                                painter.galley(
                                    caption.center() - label.size() / 2.0,
                                    label,
                                    colors.text,
                                );
                                if controls {
                                    if response.double_clicked_by(egui::PointerButton::Primary) {
                                        selected = Some(index);
                                        open = true;
                                    } else if response.clicked_by(egui::PointerButton::Primary) {
                                        selected = Some(index);
                                    }
                                    if let Some(chosen) = self.photo_menu(&response, PhotoId(index))
                                    {
                                        action = Some(chosen);
                                    }
                                }
                                response.on_hover_text(file.relative.display().to_string());
                            }
                        });
                    }
                });
            });
        if let Some(index) = selected {
            if open {
                self.go_to(index);
            } else {
                self.current = Some(PhotoId(index));
            }
            ctx.request_repaint();
        }
        if !open && (self.prefetch != thumbnails || self.prefetch_selection.is_some()) {
            self.prefetch_selection = None;
            self.prefetch = thumbnails;
            self.workers.browser.prefetch(None, self.prefetch.clone());
        }
        (open, action)
    }

    pub(in crate::app) fn leave_gallery_photo(&mut self) {
        self.invalidate_preview(false);
    }
}
