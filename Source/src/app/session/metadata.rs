use eframe::egui;

use crate::catalog::{Kind, Pairing, SourceFile};
use crate::language::Language;
use crate::ui as chrome;

use super::Session;

type MetadataField = (&'static str, &'static str, &'static str);

impl Session {
    pub(super) fn show_metadata(&mut self, ctx: &egui::Context, controls: bool) {
        let colors = chrome::palette(ctx);
        let language = Language::current(ctx);
        self.pending_choice = None;
        let open = self.metadata_open;
        let width = if !open {
            42.0
        } else if chrome::compact(ctx) {
            157.0
        } else {
            234.0
        };
        let surface = if open {
            chrome::surface(ctx, colors.panel, 9, 6).outer_margin(egui::Margin {
                left: 4,
                right: 8,
                top: 8,
                bottom: 8,
            })
        } else {
            chrome::surface(ctx, colors.panel, 0, 0).outer_margin(egui::Margin {
                left: 4,
                right: 6,
                top: 8,
                bottom: 0,
            })
        };
        egui::SidePanel::right("photo_metadata")
            .resizable(false)
            .exact_width(width)
            .frame(chrome::panel(colors.viewer, 0, 0))
            .show(ctx, |panel| {
                let mut surface = surface.begin(panel);
                let ui = &mut surface.content_ui;
                if open {
                    ui.set_min_height(ui.available_height());
                }
                let (header, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 32.0),
                    egui::Sense::hover(),
                );
                let hint = if open {
                    language.text("Collapse metadata", "Metadaten einklappen")
                } else {
                    language.text("Expand metadata", "Metadaten ausklappen")
                };
                let builder = egui::UiBuilder::new()
                    .id_salt("metadata-header")
                    .max_rect(header);
                let mut header_ui = ui.new_child(if controls {
                    builder
                } else {
                    builder.disabled()
                });
                let toggle = chrome::collapse_toggle(
                    &mut header_ui,
                    if open {
                        header.left_top() + egui::vec2(0.0, 4.0)
                    } else {
                        header.center() - egui::Vec2::splat(12.0)
                    },
                    open,
                    hint,
                );
                if toggle.clicked() {
                    self.metadata_open = !open;
                    self.layout_changed();
                    if toggle.clicked_by(egui::PointerButton::Primary) {
                        toggle.surrender_focus();
                    }
                    ctx.request_repaint();
                }
                if !open {
                    surface.end(panel);
                    return;
                }
                ui.painter().text(
                    egui::pos2(header.left() + 30.0, header.center().y),
                    egui::Align2::LEFT_CENTER,
                    language.text("Metadata", "Metadaten"),
                    egui::FontId::proportional(13.0),
                    colors.text,
                );
                ui.add_space(3.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let Some(id) = self.current else { return };
                        if let Pairing::Ambiguous { jpegs, raws } = &self.records[id.0]
                            && (self.filtered_kind().is_none_or(|kind| match kind {
                                Kind::Jpeg => jpegs.len() > 1,
                                Kind::Raw => raws.len() > 1,
                            }))
                        {
                            metadata_section(ui, language.text("File pairing", "Dateiauswahl"));
                            let previous = self.choices.get(&id).copied().unwrap_or_default();
                            let mut choice = previous;
                            ui.add_enabled_ui(
                                controls
                                    && !self.is_saving()
                                    && !self.catalog_pending()
                                    && self.saved_session.is_some(),
                                |ui| {
                                    if self.filtered_kind() != Some(Kind::Raw) {
                                        choose_member(ui, "JPEG", jpegs, &mut choice.jpeg);
                                    }
                                    if self.filtered_kind() != Some(Kind::Jpeg) {
                                        choose_member(ui, "RAW", raws, &mut choice.raw);
                                    }
                                },
                            );
                            if choice != previous {
                                self.pending_choice = Some((id, choice));
                            }
                        }

                        let selection = self.member_selection();
                        if selection != self.inspected_selection {
                            self.inspected_selection = selection;
                            let files = self.members(id);
                            if files != self.inspected_files {
                                if self.connected() {
                                    self.workers.browser.inspect(files.clone());
                                }
                                self.inspected_files = files;
                            }
                        }
                        for file in &self.inspected_files {
                            let (section, unit) = match file.kind {
                                Kind::Jpeg => (
                                    language.text("File · JPEG", "Datei · JPEG"),
                                    language.text("bits/channel", "Bit/Kanal"),
                                ),
                                Kind::Raw => ("RAW", language.text("bits/sample", "Bit/Sample")),
                            };
                            metadata_section(ui, section);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(file.name().to_string_lossy()).strong(),
                                )
                                .wrap(),
                            )
                            .on_hover_text(file.relative.display().to_string());
                            metadata_field(
                                ui,
                                language.text("Size", "Dateigröße"),
                                &format!("{:.2} MB", file.len as f64 / 1_000_000.0),
                            );
                            let bit_depth = match self.workers.browser.bit_depth(file) {
                                Some(Some(bits)) => format!("{bits} {unit}"),
                                Some(None) => {
                                    language.text("Unavailable", "Nicht verfügbar").into()
                                }
                                None => language.text("Reading…", "Wird gelesen…").into(),
                            };
                            metadata_field(ui, language.text("Bit depth", "Bittiefe"), &bit_depth);
                        }
                        if let Some(preview) = &self.preview {
                            let groups: [(&str, &[MetadataField]); 4] = [
                                (
                                    language.text("Camera", "Kamera"),
                                    &[
                                        ("Camera make", "Make", "Hersteller"),
                                        ("Camera model", "Model", "Modell"),
                                    ],
                                ),
                                (
                                    language.text("Lens", "Objektiv"),
                                    &[
                                        ("Lens make", "Make", "Hersteller"),
                                        ("Lens model", "Model", "Modell"),
                                        ("Focal length", "Focal length", "Brennweite"),
                                    ],
                                ),
                                (
                                    language.text("Exposure", "Belichtung"),
                                    &[
                                        ("Shutter speed", "Shutter", "Belichtungszeit"),
                                        ("Aperture", "Aperture", "Blende"),
                                        ("ISO", "ISO", "ISO"),
                                        ("Exposure compensation", "Compensation", "Korrektur"),
                                    ],
                                ),
                                (
                                    language.text("Capture", "Aufnahme"),
                                    &[
                                        ("Captured", "Captured", "Aufgenommen"),
                                        ("UTC offset", "UTC offset", "UTC-Abweichung"),
                                    ],
                                ),
                            ];
                            for (section, fields) in groups {
                                let mut rows = fields
                                    .iter()
                                    .filter_map(|(key, english, german)| {
                                        preview.metadata.iter().find(|(field, _)| field == key).map(
                                            |(_, value)| {
                                                (language.text(english, german), value.as_str())
                                            },
                                        )
                                    })
                                    .peekable();
                                if rows.peek().is_some() {
                                    metadata_section(ui, section);
                                    for (label, value) in rows {
                                        metadata_field(ui, label, value);
                                    }
                                }
                            }
                            metadata_section(ui, language.text("Resolution", "Auflösung"));
                            let [width, height] = preview.original;
                            metadata_field(
                                ui,
                                language.text("Dimensions", "Abmessungen"),
                                &format!("{width} × {height} px"),
                            );
                            if preview.metadata.is_empty() {
                                ui.weak(
                                    language.text("No EXIF metadata.", "Keine EXIF-Metadaten."),
                                );
                            }
                        } else if self.preview_file().is_some() && self.preview_error.is_none() {
                            ui.weak(
                                language.text(
                                    "Loading photo metadata…",
                                    "Bild-Metadaten werden geladen…",
                                ),
                            );
                        }
                    });
                surface.end(panel);
            });
    }
}

fn metadata_section(ui: &mut egui::Ui, title: &str) {
    let colors = chrome::palette(ui.ctx());
    ui.add_space(5.0);
    ui.separator();
    ui.label(egui::RichText::new(title).strong().color(colors.muted));
    ui.add_space(2.0);
}

fn metadata_field(ui: &mut egui::Ui, name: &str, value: &str) {
    let colors = chrome::palette(ui.ctx());
    if ui.available_width() < 150.0 {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.weak(egui::RichText::new(name).small());
            ui.add(egui::Label::new(value).wrap());
        });
        return;
    }

    ui.horizontal_top(|ui| {
        let label_width = (ui.available_width() * 0.43).min(84.0);
        ui.allocate_ui_with_layout(
            egui::vec2(label_width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(label_width);
                ui.add(egui::Label::new(egui::RichText::new(name).color(colors.muted)).wrap());
            },
        );
        ui.add(egui::Label::new(value).wrap());
    });
}

fn choose_member(
    ui: &mut egui::Ui,
    kind: &str,
    files: &[SourceFile],
    selected: &mut Option<usize>,
) {
    let language = Language::current(ui.ctx());
    let none = language.text("None selected", "Keine Auswahl");
    let text = selected.map_or_else(
        || none.into(),
        |index| files[index].name().to_string_lossy().into_owned(),
    );
    ui.horizontal(|ui| {
        ui.label(kind);
        if files.is_empty() {
            ui.weak(language.text("No candidates", "Keine Dateien"));
        } else {
            egui::ComboBox::from_id_salt(kind)
                .selected_text(text)
                .truncate()
                .show_ui(ui, |ui| {
                    ui.selectable_value(selected, None, none);
                    for (index, file) in files.iter().enumerate() {
                        ui.selectable_value(selected, Some(index), file.name().to_string_lossy());
                    }
                });
        }
    });
}
