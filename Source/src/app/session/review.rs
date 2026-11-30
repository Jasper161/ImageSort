use std::time::Duration;

use eframe::egui::{self, Color32, Rect, Sense};

use crate::app::{photo_actions::PhotoAction, undo_button};
use crate::browse::OriginalFile;
use crate::catalog::{Kind, Pairing, PhotoId};
use crate::language::Language;
use crate::ui::{self as chrome, ButtonKind};

use super::Session;

// Resume even if a release event is delayed or the selection reaches an end.
const ARROW_SETTLE: Duration = Duration::from_millis(90);

#[derive(Default)]
struct ReviewActions {
    accept: bool,
    skip: bool,
    undo: bool,
    undo_skip: bool,
    offset: isize,
    keyboard_navigation: bool,
    toggle_open: bool,
    repeated_arrow: Option<egui::Key>,
    fit: bool,
    native: bool,
    zoom: i8,
}

pub(in crate::app) enum ReviewAction {
    Keep,
    Skip(isize),
    Undo(String),
    UndoSkip,
    Choose,
    File(PhotoAction, OriginalFile),
}

struct ReviewControls {
    enabled: bool,
    can_accept: bool,
    can_skip: bool,
    can_undo: bool,
    saving: bool,
    can_undo_skip: bool,
    status: Option<&'static str>,
}

impl Session {
    pub(in crate::app) fn show(
        &mut self,
        ctx: &egui::Context,
        controls_enabled: bool,
        can_accept: bool,
        status: Option<&'static str>,
        undo_job: Option<&str>,
    ) -> Option<ReviewAction> {
        let controls_enabled = controls_enabled && (self.gallery || !self.search_open);
        let mut actions = self.keyboard_actions(ctx, controls_enabled);
        let reviewed = status.is_some();
        let saving = self.is_saving();
        let controls = ReviewControls {
            enabled: controls_enabled,
            can_undo: controls_enabled && undo_job.is_some() && !saving,
            can_undo_skip: controls_enabled
                && !self.catalog_pending()
                && !saving
                && self.latest_skip().is_some(),
            can_skip: controls_enabled
                && self.saved_session.is_some()
                && !self.catalog_pending()
                && self.current.is_some()
                && !self.checking_photo_mode()
                && !reviewed
                && !saving,
            can_accept: !self.gallery
                && controls_enabled
                && can_accept
                && !self.catalog_pending()
                && !self.checking_photo_mode()
                && !reviewed
                && !saving
                && self.has_members(),
            saving,
            status,
        };
        actions.accept &= controls.can_accept;
        actions.skip &= controls.can_skip && !actions.accept;
        self.show_toolbar(ctx, &controls, &mut actions);
        actions.skip &= !actions.accept;
        actions.undo_skip &= controls.can_undo_skip;
        if actions.toggle_open {
            self.toggle_open_filter();
            ctx.request_repaint();
        }

        let skip_offset = if actions.skip {
            Some(1)
        } else if actions.keyboard_navigation && self.saved_session.is_some() {
            let offset = actions.offset;
            let undecided = !reviewed && self.current.is_some_and(|photo| !self.is_decided(photo));
            if saving || undecided {
                actions.offset = 0;
            }
            (offset != 0
                && undecided
                && controls.can_skip
                && !actions.accept
                && !actions.undo
                && !actions.undo_skip)
                .then_some(offset)
        } else {
            None
        };

        let repeating = self.apply_navigation(ctx, controls_enabled, &actions);
        if actions.fit {
            self.zoom_to_fit();
        } else if actions.native {
            self.viewer.native();
        }
        let controls_enabled = controls_enabled
            && !actions.accept
            && skip_offset.is_none()
            && !actions.undo
            && !actions.undo_skip;
        let view_action = if self.source_grid {
            let center = std::mem::take(&mut self.center_grid);
            let (open, action) = self.show_gallery_grid(ctx, controls_enabled, center);
            if open {
                self.toggle_source_grid(ctx);
            }
            action
        } else {
            let filmstrip_action = (self.visible_count() > 0)
                .then(|| self.filmstrip(ctx, controls_enabled))
                .flatten();
            self.poll_preview(ctx);
            self.show_metadata(ctx, controls_enabled);
            self.show_viewport(ctx, controls_enabled, repeating, actions.zoom)
                .or(filmstrip_action)
        };
        if actions.undo
            && let Some(id) = undo_job
        {
            Some(ReviewAction::Undo(id.to_owned()))
        } else if actions.undo_skip {
            Some(ReviewAction::UndoSkip)
        } else if actions.accept {
            Some(ReviewAction::Keep)
        } else if let Some(offset) = skip_offset {
            Some(ReviewAction::Skip(offset))
        } else if self.pending_choice.is_some() {
            Some(ReviewAction::Choose)
        } else {
            view_action
        }
    }

    pub(in crate::app) fn show_grid_toggle(&mut self, ui: &mut egui::Ui, controls: bool) {
        let enabled = controls && (self.source_grid || self.format_count() > 0);
        if chrome::grid_toggle(ui, enabled, self.source_grid) {
            self.toggle_source_grid(ui.ctx());
        }
    }

    fn toggle_source_grid(&mut self, ctx: &egui::Context) {
        self.source_grid = !self.source_grid;
        self.center_grid = self.source_grid;
        self.scroll_to = self.current.map(|photo| photo.0);
        self.invalidate_preview(false);
        self.layout_changed();
        ctx.request_repaint();
    }

    pub(super) fn photo_menu(
        &self,
        response: &egui::Response,
        photo: PhotoId,
    ) -> Option<ReviewAction> {
        let mut selected = None;
        response.context_menu(|ui| {
            let language = Language::current(ui.ctx());
            let online = self.connected();
            let preview_file = self.preview_file_at(photo);
            let readable =
                preview_file.filter(|file| online || self.workers.browser.has_original(file));
            let jpeg = preview_file.filter(|file| file.kind == Kind::Jpeg);
            let jpeg_hint = if jpeg.is_some() {
                language.text(
                    "This action needs the original JPEG.",
                    "Für diese Aktion wird das Original-JPEG benötigt.",
                )
            } else {
                language.text(
                    "No JPEG is selected for this photo.",
                    "Für dieses Bild ist kein JPEG ausgewählt.",
                )
            };
            let member = self.members(photo).into_iter().next();
            let location = preview_file.or(member.as_ref()).filter(|_| online);
            for (action, label, file, hint) in [
                (
                    PhotoAction::Copy,
                    language.text("Copy", "kopieren"),
                    readable.filter(|file| file.kind == Kind::Jpeg),
                    jpeg_hint,
                ),
                (
                    PhotoAction::Save,
                    language.text("Save as…", "Speichern unter…"),
                    readable,
                    language.text(
                        "This action needs the original file.",
                        "Für diese Aktion wird die Originaldatei benötigt.",
                    ),
                ),
                (
                    PhotoAction::Reveal,
                    language.text("Show file location", "Speicherort öffnen"),
                    location,
                    language.text(
                        "Connect the source and choose a file.",
                        "Verbinde die Quelle und wähle eine Datei aus.",
                    ),
                ),
            ] {
                let button = ui
                    .add_enabled(file.is_some(), egui::Button::new(label))
                    .on_disabled_hover_text(hint);
                if button.clicked()
                    && let Some(file) = file
                {
                    selected = Some(ReviewAction::File(
                        action,
                        self.workers.browser.original(file.clone()),
                    ));
                    ui.close();
                }
            }
        });
        selected
    }

    fn keyboard_actions(&self, ctx: &egui::Context, controls_enabled: bool) -> ReviewActions {
        let mut actions = ReviewActions::default();
        if controls_enabled
            && !egui::Popup::is_any_open(ctx)
            && (self.gallery || !self.search_active(ctx))
        {
            let unfocused = ctx.memory(|memory| memory.focused().is_none());
            ctx.input_mut(|input| {
                if !self.gallery {
                    actions.undo_skip = input.events.iter().any(|event| matches!(
                        event, egui::Event::Key { key: egui::Key::Z, pressed: true, repeat: false, modifiers, .. }
                        if modifiers.command && !modifiers.shift && !modifiers.alt
                    ));
                    if actions.undo_skip {
                        input.consume_key(egui::Modifiers::COMMAND, egui::Key::Z);
                    }
                }
                if self.source_grid || !unfocused || actions.undo_skip {
                    return;
                }
                for event in &input.events {
                    let egui::Event::Key { key, pressed: true, repeat, modifiers, .. } = event else { continue };
                    if *modifiers != egui::Modifiers::NONE && *modifiers != egui::Modifiers::SHIFT {
                        continue;
                    }
                    actions.offset = match key {
                        egui::Key::ArrowLeft => -1,
                        egui::Key::ArrowRight => 1,
                        _ => continue,
                    };
                    actions.keyboard_navigation = *modifiers == egui::Modifiers::NONE;
                    actions.repeated_arrow = repeat.then_some(*key);
                }
                if self.current.is_some() {
                    for event in &input.events {
                        if let egui::Event::Key {
                            key,
                            pressed: true,
                            repeat: false,
                            modifiers,
                            ..
                        } = event
                            && *modifiers == egui::Modifiers::NONE
                        {
                            actions.accept |= *key == egui::Key::Enter;
                            actions.skip |= *key == egui::Key::Space;
                            actions.fit |= *key == egui::Key::Num0;
                            actions.native |= *key == egui::Key::Num1;
                        }
                    }
                    input.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                    input.consume_key(egui::Modifiers::NONE, egui::Key::Space);
                }
            });
        }
        actions
    }

    fn show_toolbar(
        &self,
        ctx: &egui::Context,
        controls: &ReviewControls,
        actions: &mut ReviewActions,
    ) {
        let colors = chrome::palette(ctx);
        let language = Language::current(ctx);
        egui::TopBottomPanel::bottom("navigation")
            .frame(chrome::panel(colors.toolbar, 14, 8))
            .show(ctx, |ui| {
                let compact = chrome::compact(ctx);
                let (row, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), chrome::CONTROL_HEIGHT),
                    Sense::hover(),
                );
                let edge = row.left_top() - egui::vec2(14.0, 8.0);
                chrome::edge(ui, edge, egui::pos2(row.right() + 14.0, edge.y));

                let nav_button_width = if compact { 32.0 } else { 84.0 };
                let index_width = if compact { 50.0 } else { 88.0 };
                let gap = ui.spacing().item_spacing.x;
                let navigation_width = nav_button_width * 2.0 + index_width + gap * 2.0;
                let navigation = Rect::from_center_size(
                    row.center(),
                    egui::vec2(navigation_width, row.height()),
                );
                let viewing = self.preview.is_some() && controls.enabled;
                let view =
                    Rect::from_min_max(row.min, egui::pos2(navigation.left() - gap, row.bottom()));
                chrome::slot(ui, "view", view, |ui| {
                    if self.source_grid {
                        return;
                    }
                    if compact {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        ui.spacing_mut().button_padding.x = 7.0;
                    }
                    actions.fit |= chrome::button(
                        ui,
                        viewing,
                        ButtonKind::Toggle(self.viewer.is_fit()),
                        if compact {
                            language.text("Fit", "Ganz")
                        } else {
                            language.text("Fit", "Einpassen")
                        },
                        if compact { 40.0 } else { 75.0 },
                        language.text(
                            "Fit photo to viewer (0)",
                            "Foto an den Betrachter anpassen (0)",
                        ),
                    )
                    .clicked();
                    actions.native |= chrome::button(
                        ui,
                        viewing,
                        ButtonKind::Toggle(self.viewer.is_native()),
                        "100%",
                        44.0,
                        language.text(
                            "View at original pixel size (1)",
                            "In Originalgröße anzeigen (1)",
                        ),
                    )
                    .clicked();
                    actions.zoom -= i8::from(
                        chrome::button(
                            ui,
                            viewing,
                            ButtonKind::Quiet,
                            "−",
                            23.0,
                            language.text("Zoom out", "Verkleinern"),
                        )
                        .clicked(),
                    );
                    actions.zoom += i8::from(
                        chrome::button(
                            ui,
                            viewing,
                            ButtonKind::Quiet,
                            "+",
                            23.0,
                            language.text("Zoom in", "Vergrößern"),
                        )
                        .clicked(),
                    );
                });

                chrome::slot(ui, "browse", navigation, |ui| {
                    if compact {
                        ui.spacing_mut().button_padding.x = 7.0;
                    }
                    let index = self.current.and_then(|id| self.visible_position(id.0));
                    let strip_row = index.map(|index| self.strip_position(index));
                    if chrome::button(
                        ui,
                        controls.enabled && strip_row.is_some_and(|row| row > 0),
                        ButtonKind::Secondary,
                        if compact {
                            "<"
                        } else {
                            language.text("Previous", "Zurück")
                        },
                        nav_button_width,
                        language.text("Previous photo", "Vorheriges Foto"),
                    )
                    .clicked()
                    {
                        actions.offset = -1;
                        actions.keyboard_navigation = false;
                        actions.repeated_arrow = None;
                    }
                    let position = index.map_or_else(
                        || format!("– / {}", self.visible_count()),
                        |index| format!("{} / {}", index + 1, self.visible_count()),
                    );
                    ui.allocate_ui_with_layout(
                        egui::vec2(index_width, row.height()),
                        egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                        |ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&position).monospace().size(12.0),
                                )
                                .truncate(),
                            )
                            .on_hover_text(&position)
                        },
                    );
                    if chrome::button(
                        ui,
                        controls.enabled
                            && strip_row.is_some_and(|row| row + 1 < self.visible_count()),
                        ButtonKind::Secondary,
                        if compact {
                            ">"
                        } else {
                            language.text("Next", "Weiter")
                        },
                        nav_button_width,
                        language.text("Next photo", "Nächstes Foto"),
                    )
                    .clicked()
                    {
                        actions.offset = 1;
                        actions.keyboard_navigation = false;
                        actions.repeated_arrow = None;
                    }
                });

                if !self.gallery {
                    let (undo_width, skip_width, keep_width) = match (language, compact) {
                        (Language::German, true) => (92.0, 100.0, 76.0),
                        (Language::German, false) => (100.0, 112.0, 95.0),
                        (Language::English, true) => (58.0, 54.0, 63.0),
                        (Language::English, false) => (72.0, 70.0, 90.0),
                    };
                    let width = undo_width + skip_width + keep_width + 2.0 * gap;
                    let row = if row.right() - navigation.right() >= width + gap {
                        row
                    } else {
                        ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), chrome::CONTROL_HEIGHT),
                            Sense::hover(),
                        )
                        .0
                    };
                    let cull =
                        Rect::from_min_max(egui::pos2(row.right() - width, row.top()), row.max);
                    chrome::slot(ui, "cull", cull, |ui| {
                        actions.undo = undo_button(
                            ui,
                            controls.can_undo,
                            undo_width,
                            language.text(
                                "Undo the last import in this session",
                                "Letzte Übernahme dieser Sitzung rückgängig machen",
                            ),
                        );
                        actions.skip |= chrome::button(
                            ui,
                            controls.can_skip,
                            ButtonKind::Secondary,
                            language.text("Skip", "Überspringen"),
                            skip_width,
                            language.text("Skip photo (Space)", "Foto überspringen (Leertaste)"),
                        )
                        .clicked();
                        actions.accept |= chrome::button(
                            ui,
                            controls.can_accept,
                            ButtonKind::Primary,
                            language.text("Keep", "Behalten"),
                            keep_width,
                            language.text(
                                "Accept photo and queue it for import (Enter)",
                                "Foto für den Import vormerken (Enter)",
                            ),
                        )
                        .clicked();
                    });
                }

                self.show_review_status(ui, controls, actions);
            });
    }

    fn show_review_status(
        &self,
        ui: &mut egui::Ui,
        controls: &ReviewControls,
        actions: &mut ReviewActions,
    ) {
        let colors = chrome::palette(ui.ctx());
        let language = Language::current(ui.ctx());
        let status = if controls.saving {
            Some((
                language.text("Saving decision…", "Entscheidung wird gespeichert…"),
                colors.muted,
            ))
        } else if let Some(status) = controls.status {
            Some((status, colors.success))
        } else if self.current.is_some_and(|id| self.skipped.contains(&id)) {
            Some((language.text("Skipped", "Übersprungen"), colors.muted))
        } else {
            None
        };
        ui.horizontal_wrapped(|ui| {
            let total = self.format_count();
            let (kept, skipped) = self.decision_counts();
            let decided = kept + skipped;
            if self.saved_session.is_some() && total != 0 {
                let viewed = self.visible_viewed_count();
                let fraction = decided as f32 / total as f32;
                let percent = decided.saturating_mul(100) / total;
                let progress = match language {
                    Language::English => format!("{percent}%"),
                    Language::German => format!("{percent} %"),
                };
                let hint = match language {
                    Language::English => format!("{viewed} of {total} photos viewed"),
                    Language::German => {
                        format!("{viewed} von {total} Fotos angesehen")
                    }
                };
                ui.add(
                    egui::ProgressBar::new(fraction)
                        .desired_width(94.0)
                        .text(progress),
                )
                .on_hover_text(hint);
                ui.weak(match language {
                    Language::English => format!("{decided} of {total} decided · {kept} kept · {skipped} skipped"),
                    Language::German => format!("{decided} von {total} entschieden · {kept} behalten · {skipped} übersprungen"),
                });
            }
            if !self.gallery {
                let open_only = self.open_indices.is_some();
                let (label, count, hint) = if open_only {
                    (
                        language.text("All photos", "Alle Fotos"),
                        total,
                        language.text(
                            "Show all photos in this format mode",
                            "Alle Fotos in diesem Formatmodus anzeigen",
                        ),
                    )
                } else {
                    (
                        language.text("Open only", "Noch offen"),
                        total.saturating_sub(decided),
                        language.text(
                            "Show only photos without a decision",
                            "Nur Fotos ohne Entscheidung anzeigen",
                        ),
                    )
                };
                let filter = chrome::button(
                    ui,
                    controls.enabled && !controls.saving && total > 0,
                    ButtonKind::Toggle(open_only),
                    &format!("{label} · {count}"),
                    0.0,
                    hint,
                );
                if filter.clicked() {
                    actions.toggle_open = true;
                    if filter.clicked_by(egui::PointerButton::Primary) {
                        filter.surrender_focus();
                    }
                }
                let undo_skip = chrome::button(
                    ui,
                    controls.can_undo_skip,
                    ButtonKind::Secondary,
                    language.text("Undo skip", "Überspringen rückgängig"),
                    0.0,
                    language.text("Undo the last skip (Ctrl+Z)", "Letztes Überspringen rückgängig machen (Strg+Z)"),
                );
                if undo_skip.clicked() {
                    actions.undo_skip = true;
                    if undo_skip.clicked_by(egui::PointerButton::Primary) {
                        undo_skip.surrender_focus();
                    }
                }
                if let Some(kind) = self.filtered_kind() {
                    ui.weak(match kind {
                        Kind::Jpeg => language.text("JPEG only", "Nur JPEG"),
                        Kind::Raw => language.text("RAW only", "Nur RAW"),
                    });
                }
            }
            if let Some((status, color)) = status {
                ui.colored_label(color, status);
            }
            if self.snapshot {
                ui.weak(language.text("Saved snapshot", "Gespeicherter Schnappschuss"));
            }
            if self.scanning {
                ui.spinner();
                ui.weak(if self.gallery {
                    language.text(
                        "Loading imported photos…",
                        "Importierte Fotos werden geladen…",
                    )
                } else if self.checking_photo_mode() {
                    language.text("Checking photo formats…", "Bildformate werden geprüft…")
                } else {
                    language.text("Scanning…", "Wird gescannt…")
                });
            }
            if self.viewer.pending {
                ui.weak(language.text("Loading detail…", "Details werden geladen…"));
            }
            if let Some(error) = &self.viewer.detail_error {
                ui.add(
                    egui::Label::new(egui::RichText::new(error).color(colors.warning)).truncate(),
                )
                .on_hover_text(error);
            }
        });
        self.show_scan_warnings(ui);
    }

    pub(super) fn show_scan_warnings(&self, ui: &mut egui::Ui) {
        let language = Language::current(ui.ctx());
        if self.gallery {
            if let Some(warning) = self.warnings.first() {
                ui.weak(language.text(
                    "Could not open the destination folder.",
                    "Der Zielordner konnte nicht geöffnet werden.",
                ))
                .on_hover_text(warning);
            }
            return;
        }
        if self.warning_count > 0 {
            let warnings = language.text("Scan warnings", "Scan-Warnungen");
            ui.collapsing(format!("{warnings} ({})", self.warning_count), |ui| {
                egui::ScrollArea::vertical()
                    .max_height((ui.ctx().screen_rect().height() * 0.2).min(120.0))
                    .show(ui, |ui| {
                        for warning in &self.warnings {
                            ui.label(warning);
                        }
                        if self.warning_count > self.warnings.len() {
                            ui.label(format!(
                                "{} {}",
                                self.warning_count - self.warnings.len(),
                                language.text("more warnings", "weitere Warnungen"),
                            ));
                        }
                    });
            });
        }
    }

    fn apply_navigation(
        &mut self,
        ctx: &egui::Context,
        controls_enabled: bool,
        actions: &ReviewActions,
    ) -> bool {
        if !actions.accept && !actions.skip && !actions.undo_skip {
            let previous = self.current;
            self.select(actions.offset);
            if self.source_grid && self.current != previous {
                self.center_grid = true;
            }
            if self.current != previous
                && let Some(arrow) = actions.repeated_arrow
            {
                self.arrow_repeat = Some((
                    arrow,
                    ctx.input(|input| input.time) + ARROW_SETTLE.as_secs_f64(),
                ));
            }
        }
        let repeat_delay = self.arrow_repeat.and_then(|(arrow, until)| {
            ctx.input(|input| {
                (controls_enabled && input.key_down(arrow) && input.time < until)
                    .then(|| Duration::from_secs_f64(until - input.time))
            })
        });
        if let Some(delay) = repeat_delay {
            ctx.request_repaint_after(delay);
        } else {
            self.arrow_repeat = None;
        }
        repeat_delay.is_some()
    }

    fn show_viewport(
        &mut self,
        ctx: &egui::Context,
        controls_enabled: bool,
        repeating: bool,
        zoom: i8,
    ) -> Option<ReviewAction> {
        let colors = chrome::palette(ctx);
        egui::CentralPanel::default()
            .frame(chrome::panel(colors.viewer, 0, 0))
            .show(ctx, |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
                let painter = ui.painter_at(rect);
                self.request_preview(ctx, rect.size(), repeating);
                let action = if controls_enabled && let Some(photo) = self.current {
                    self.photo_menu(&response, photo)
                } else {
                    None
                };
                let controls = controls_enabled && !egui::Popup::is_any_open(ctx);
                if controls
                    && let Some(preview) = &self.preview
                    && let Some(pointer) = self.viewer.double_click_position(&response)
                {
                    if self.viewer.double_click_returns_to_fit(
                        rect.size(),
                        preview.oriented,
                        ctx.pixels_per_point(),
                    ) {
                        self.zoom_to_fit();
                    } else {
                        self.viewer.native_at(
                            rect,
                            preview.oriented,
                            ctx.pixels_per_point(),
                            pointer,
                        );
                    }
                }
                let image = if let Some(preview) = &self.preview {
                    if zoom != 0 {
                        self.viewer.step_zoom(
                            rect.size(),
                            preview.oriented,
                            ctx.pixels_per_point(),
                            zoom,
                        );
                    }
                    let (image, region) = self.viewer.paint(
                        ui,
                        &response,
                        &preview.texture,
                        preview.oriented,
                        controls,
                    );
                    if let Some(region) = region {
                        self.request_detail(region);
                    }
                    self.record_displayed_photo(ctx);
                    image
                } else if self.preview_error.is_none()
                    && let Some(thumbnail) = self.current_thumbnail(ctx)
                {
                    let texture = thumbnail.texture;
                    let size = texture.size_vec2();
                    let image = Rect::from_center_size(
                        rect.center(),
                        size * (rect.width() / size.x).min(rect.height() / size.y),
                    );
                    painter.image(
                        texture.id(),
                        image,
                        Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    self.record_displayed_photo(ctx);
                    image
                } else {
                    let color = colors.muted;
                    let text = painter.layout(
                        self.placeholder(Language::current(ctx)),
                        egui::FontId::proportional(15.0),
                        color,
                        (rect.width() - 24.0).max(1.0),
                    );
                    painter.galley(rect.center() - text.size() / 2.0, text, color);
                    rect
                };
                if let Some(photo) = self.current {
                    let histogram = self
                        .preview
                        .as_ref()
                        .and_then(|preview| preview.histogram.as_ref());
                    let overlay = self.histogram.show(
                        ui,
                        rect,
                        histogram.and_then(|histogram| histogram.get()),
                        controls,
                    );
                    self.workers.browser.request_histogram(
                        histogram.filter(|_| overlay.is_some() && self.histogram.is_open()),
                    );
                    if controls
                        && rect.width() >= 80.0
                        && rect.height() >= 48.0
                        && let Some(row) = self.filmstrip_row(photo.0)
                    {
                        let previous = row > 0 && viewport_arrow(ui, rect, image, overlay, -1);
                        let next = row + 1 < self.visible_count()
                            && viewport_arrow(ui, rect, image, overlay, 1);
                        let offset = isize::from(next) - isize::from(previous);
                        if offset != 0 {
                            self.select(offset);
                            ctx.request_repaint();
                        }
                    }
                }
                action
            })
            .inner
    }

    pub(super) fn placeholder(&self, language: Language) -> String {
        if let Some(error) = &self.preview_error {
            let title = if self
                .preview_file()
                .is_some_and(|file| file.kind == Kind::Raw)
            {
                language.text("RAW preview unavailable", "RAW-Vorschau nicht verfügbar")
            } else {
                language.text("JPEG preview unavailable", "JPEG-Vorschau nicht verfügbar")
            };
            return format!("{title}\n{error}");
        }
        match self.current.map(|id| &self.records[id.0]) {
            None if self.gallery && self.scanning => language.text(
                "Loading imported photos…",
                "Importierte Fotos werden geladen…",
            ),
            None if self.gallery => language.text(
                "No imported photos available in this folder.",
                "Keine importierten Fotos in diesem Ordner verfügbar.",
            ),
            None if self.scanning => language.text("Scanning for photos…", "Fotos werden gesucht…"),
            None if self.open_indices.is_some() && self.format_count() > 0 => {
                language.text("No open photos", "Keine offenen Fotos")
            }
            None if self.warning_count > 0 => language.text(
                "No photos found. Check scan warnings below.",
                "Keine Fotos gefunden. Prüfe die Scan-Warnungen unten.",
            ),
            None if self.filtered_kind() == Some(Kind::Jpeg) => {
                language.text("No JPEG files found.", "Keine JPEG-Dateien gefunden.")
            }
            None if self.filtered_kind() == Some(Kind::Raw) => language.text(
                "No supported RAW files found.",
                "Keine unterstützten RAW-Dateien gefunden.",
            ),
            None => language.text(
                "No JPEG or supported RAW files found.",
                "Keine JPEG- oder unterstützten RAW-Dateien gefunden.",
            ),
            Some(Pairing::Ambiguous { jpegs, .. })
                if self.preview_file().is_none()
                    && (self.filtered_kind() == Some(Kind::Raw) || jpegs.is_empty()) =>
            {
                language.text("Choose a RAW candidate.", "Wähle eine RAW-Datei.")
            }
            Some(Pairing::Ambiguous { .. }) if self.preview_file().is_none() => language.text(
                "Choose a JPEG candidate to preview it.",
                "Wähle ein JPEG für die Vorschau.",
            ),
            _ if !self.connected() && self.fit_pending => {
                language.text("Checking local preview…", "Lokale Vorschau wird geprüft…")
            }
            _ if !self.connected() => {
                language.text("Preview needs the card", "Vorschau benötigt die Karte")
            }
            _ if self
                .preview_file()
                .is_some_and(|file| file.kind == Kind::Raw) =>
            {
                language.text("Loading RAW preview…", "RAW-Vorschau wird geladen…")
            }
            _ => language.text("Loading JPEG preview…", "JPEG-Vorschau wird geladen…"),
        }
        .into()
    }
}

fn viewport_arrow(
    ui: &egui::Ui,
    viewport: Rect,
    image: Rect,
    overlay: Option<Rect>,
    offset: isize,
) -> bool {
    let colors = chrome::palette(ui.ctx());
    let language = Language::current(ui.ctx());
    const INSET: f32 = 24.0;
    const SIZE: f32 = 32.0;
    let (edge, gutter, label) = if offset < 0 {
        (
            viewport.left(),
            image.left() - viewport.left(),
            language.text("Previous photo", "Vorheriges Foto"),
        )
    } else {
        (
            viewport.right(),
            viewport.right() - image.right(),
            language.text("Next photo", "Nächstes Foto"),
        )
    };
    let direction = offset as f32;
    let width = gutter.max(2.0 * INSET).min(viewport.width() / 2.0);
    let hover_area = Rect::from_two_pos(
        egui::pos2(edge, viewport.top()),
        egui::pos2(edge - direction * width, viewport.bottom()),
    );
    let hover = ui.interact(
        hover_area,
        ui.make_persistent_id(("photo_edge", offset)),
        Sense::hover(),
    );
    let button_size = egui::Vec2::splat(SIZE);
    let x = edge - direction * INSET;
    let mut bounds = Rect::from_center_size(egui::pos2(x, viewport.center().y), button_size);
    if let Some(panel) = overlay.filter(|panel| panel.intersects(bounds)) {
        let y = (panel.bottom() + INSET).min(viewport.bottom() - INSET);
        bounds = Rect::from_center_size(egui::pos2(x, y), button_size);
    }
    let button = ui.interact(
        bounds,
        ui.make_persistent_id(("photo_arrow", offset)),
        Sense::click(),
    );
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let hovering_side = hover
        .hover_pos()
        .is_some_and(|pointer| overlay.is_none_or(|panel| !panel.contains(pointer)));
    if button.hovered() || button.has_focus() || hovering_side {
        let border = if button.has_focus() {
            colors.accent
        } else {
            colors.border
        };
        let fill = if button.hovered() {
            colors.toolbar
        } else {
            chrome::translucent(colors.toolbar, 210)
        };
        let painter = ui.painter_at(viewport);
        painter.rect(
            bounds,
            8.0,
            fill,
            egui::Stroke::new(1.0_f32, border),
            egui::StrokeKind::Inside,
        );
        let center = bounds.center();
        painter.add(egui::Shape::line(
            vec![
                center + egui::vec2(-2.5 * direction, -5.0),
                center + egui::vec2(2.5 * direction, 0.0),
                center + egui::vec2(-2.5 * direction, 5.0),
            ],
            egui::Stroke::new(1.8_f32, colors.text),
        ));
    }
    button
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}
