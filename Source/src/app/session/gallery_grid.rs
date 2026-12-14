use eframe::egui::{self, Color32, Rect, Sense};

use crate::catalog::PhotoId;
use crate::language::Language;
use crate::shortcuts::{Action, Shortcuts};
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
        let shortcuts = Shortcuts::current(ctx);
        let mut selected = None;
        let mut open = false;
        let mut action = None;
        let mut thumbnails = Vec::new();
        egui::CentralPanel::default()
            .frame(chrome::panel(colors.viewer, 14, 12))
            .show(ctx, |ui| {
                if self.gallery {
                    self.show_scan_warnings(ui);
                }
                let count = self.visible_count();
                if count == 0 {
                    ui.centered_and_justified(|ui| ui.weak(self.placeholder(language)));
                    return;
                }

                ui.horizontal_wrapped(|ui| {
                    let label = if count == 1 {
                        language.text("photo", "Foto")
                    } else {
                        language.text("photos", "Fotos")
                    };
                    ui.weak(format!("{count} {label}"));
                    let directions = [
                        Action::GridLeft,
                        Action::GridRight,
                        Action::GridUp,
                        Action::GridDown,
                    ]
                    .map(|action| shortcuts.get(action).label(language))
                    .join(" / ");
                    let open = shortcuts.get(Action::GridOpen).label(language);
                    ui.weak(match language {
                        Language::English => {
                            format!("{directions} to select · {open} or double-click to open")
                        }
                        Language::German => format!(
                            "{directions} zum Auswählen · {open} oder Doppelklick zum Öffnen"
                        ),
                    });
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
                let rows = count.div_ceil(columns);
                let grid_id = ui.make_persistent_id(("photo-tile", self.gallery));
                let mut center_selection = center_selection;
                if controls && !egui::Popup::is_any_open(ctx) {
                    let focused = ctx.memory(|memory| memory.focused());
                    let current = self.current.map_or(0, |photo| photo.0);
                    if focused.is_none() || focused == Some(grid_id.with(current)) {
                        let (direction, enter) = ctx.input_mut(|input| {
                            let mut key = |action| shortcuts.consume(input, action, true);
                            let direction = if key(Action::GridLeft) {
                                Some(-1)
                            } else if key(Action::GridRight) {
                                Some(1)
                            } else if key(Action::GridUp) {
                                Some(-(columns as isize))
                            } else if key(Action::GridDown) {
                                Some(columns as isize)
                            } else {
                                None
                            };
                            (direction, shortcuts.consume(input, Action::GridOpen, false))
                        });
                        if let Some(direction) = direction {
                            let current = self.filmstrip_row(current).unwrap_or(0);
                            let last = count - 1;
                            let past_last_row = direction == columns as isize
                                && current / columns == last / columns;
                            let before_first_row =
                                direction == -(columns as isize) && current < columns;
                            let next = if past_last_row || before_first_row {
                                current
                            } else {
                                current.saturating_add_signed(direction).min(last)
                            };
                            let next_photo = self.filmstrip_index(next);
                            self.select_grid_photo(next_photo);
                            center_selection |= next != current;
                            if focused.is_some() {
                                ctx.memory_mut(|memory| {
                                    memory.request_focus(grid_id.with(next_photo))
                                });
                            }
                        }
                        if enter {
                            selected = self.current.map(|photo| photo.0);
                            open = selected.is_some();
                            if let Some(focused) = focused {
                                ctx.memory_mut(|memory| memory.surrender_focus(focused));
                            }
                        }
                    }
                }
                let mut scroll = egui::ScrollArea::vertical()
                    .id_salt(("photo-grid", self.gallery, &self.path))
                    .auto_shrink([false, false]);
                if center_selection
                    && let Some(position) =
                        self.current.and_then(|photo| self.filmstrip_row(photo.0))
                {
                    let row = position / columns;
                    let y = (row as f32 + 0.5) * (tile_height + spacing.y);
                    scroll =
                        scroll.vertical_scroll_offset((y - ui.available_height() * 0.5).max(0.0));
                }

                let mut uploads = 3;
                scroll.show_rows(ui, tile_height, rows, |ui, rows| {
                    for row in rows {
                        let first = row * columns;
                        let end = (first + columns).min(count);
                        ui.horizontal_top(|ui| {
                            for position in first..end {
                                let index = self.filmstrip_index(position);
                                let size = egui::vec2(tile_width, tile_height);
                                let sense = if controls {
                                    Sense::click()
                                } else {
                                    Sense::hover()
                                };
                                let (_, bounds) = ui.allocate_space(size);
                                let response = ui.interact(bounds, grid_id.with(index), sense);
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
                                response.widget_info(|| {
                                    egui::WidgetInfo::selected(
                                        egui::WidgetType::SelectableLabel,
                                        controls,
                                        current,
                                        file.name().to_string_lossy(),
                                    )
                                });
                                let status =
                                    (!self.gallery).then(|| self.photo_status(PhotoId(index)));
                                let caption = Rect::from_min_max(
                                    egui::pos2(rect.left() + 6.0, picture.bottom()),
                                    egui::pos2(
                                        rect.right() - if status.is_some() { 30.0 } else { 6.0 },
                                        rect.bottom(),
                                    ),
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
                                let mut hint = file.relative.display().to_string();
                                if let Some(status) = status {
                                    let badge = Rect::from_center_size(
                                        egui::pos2(rect.right() - 16.0, caption.center().y),
                                        egui::Vec2::splat(20.0),
                                    );
                                    status.paint(&painter, badge);
                                    let label = status.label(language);
                                    if response.hover_pos().is_some_and(|pos| badge.contains(pos)) {
                                        hint = label.to_owned();
                                    } else {
                                        hint = format!(
                                            "#{} · {hint}\n{label}",
                                            self.visible_position(index).unwrap() + 1
                                        );
                                    }
                                }
                                if controls {
                                    if response.double_clicked_by(egui::PointerButton::Primary) {
                                        selected = Some(index);
                                        open = true;
                                    } else if response.clicked_by(egui::PointerButton::Primary)
                                        || response.gained_focus()
                                    {
                                        selected = Some(index);
                                    }
                                    if let Some(chosen) = self.photo_menu(&response, PhotoId(index))
                                    {
                                        action = Some(chosen);
                                    }
                                }
                                response.on_hover_text(hint);
                            }
                        });
                    }
                });
            });
        if let Some(index) = selected {
            if open {
                self.go_to(index);
            } else {
                self.select_grid_photo(index);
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

    fn select_grid_photo(&mut self, index: usize) {
        let photo = PhotoId(index);
        if self.current != Some(photo) {
            self.current = Some(photo);
            self.scroll_to = Some(index);
            if self.saved_session.is_some() {
                self.schedule_progress();
            }
        }
    }

    pub(in crate::app) fn leave_gallery_photo(&mut self) {
        self.invalidate_preview(false);
    }
}
