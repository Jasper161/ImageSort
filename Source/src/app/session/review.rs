use std::time::Duration;

use eframe::egui::{self, Color32, Rect, Sense};

use crate::app::photo_actions::PhotoAction;
use crate::browse::OriginalFile;
use crate::catalog::{Kind, Pairing, PhotoId};
use crate::language::Language;
use crate::preferences::Preferences;
use crate::shortcuts::{Action, Binding, Shortcuts};
use crate::ui::{self as chrome, ButtonKind};

use super::Session;

// Resume even if a release event is delayed or the selection reaches an end.
const ARROW_SETTLE: Duration = Duration::from_millis(90);
const ICON_WIDTH: f32 = 32.0;
const GROUP_SPACING: f32 = 4.0;
const FIT_WIDTH: f32 = 82.0;
const ZOOM_WIDTH: f32 = 62.0;
const POSITION_WIDTH: f32 = 88.0;
const KEEP_WIDTH: f32 = 112.0;

#[derive(Default)]
struct ReviewActions {
    accept: bool,
    skip: bool,
    undo_skip: bool,
    offset: isize,
    keyboard_navigation: bool,
    toggle_open: bool,
    repeated_arrow: Option<egui::Key>,
    fit: bool,
    native: bool,
}

pub(in crate::app) enum ReviewAction {
    Keep,
    Skip(isize),
    UndoSkip,
    Choose,
    File(PhotoAction, OriginalFile),
}

struct ReviewControls {
    enabled: bool,
    can_accept: bool,
    can_skip: bool,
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
    ) -> Option<ReviewAction> {
        let controls_enabled = controls_enabled && (self.gallery || !self.search_open);
        let mut actions = self.keyboard_actions(ctx, controls_enabled);
        let reviewed = status.is_some();
        let saving = self.is_saving();
        let controls = ReviewControls {
            enabled: controls_enabled,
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
            (offset != 0 && undecided && controls.can_skip && !actions.accept && !actions.undo_skip)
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
        let controls_enabled =
            controls_enabled && !actions.accept && skip_offset.is_none() && !actions.undo_skip;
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
            self.show_viewport(ctx, controls_enabled, repeating)
                .or(filmstrip_action)
        };
        if actions.undo_skip {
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
            let shortcuts = Shortcuts::current(ctx);
            let browse_only = Preferences::browse_only(ctx);
            ctx.input_mut(|input| {
                if !self.gallery {
                    actions.undo_skip = shortcuts.consume(input, Action::UndoSkip, false);
                }
                if self.source_grid || !unfocused || actions.undo_skip {
                    return;
                }
                for event in &input.events {
                    let Some(binding) = Binding::from_event(event, true) else {
                        continue;
                    };
                    for (action, offset, decides) in [
                        (Action::Previous, -1, true),
                        (Action::Next, 1, true),
                        (Action::BrowsePrevious, -1, false),
                        (Action::BrowseNext, 1, false),
                    ] {
                        if shortcuts.get(action) == binding {
                            actions.offset = offset;
                            actions.keyboard_navigation = decides && !browse_only;
                            actions.repeated_arrow =
                                matches!(event, egui::Event::Key { repeat: true, .. })
                                    .then_some(binding.key);
                            break;
                        }
                    }
                }
                if self.current.is_some() {
                    if !self.gallery {
                        actions.accept = shortcuts.consume(input, Action::Keep, false);
                        actions.skip = shortcuts.consume(input, Action::Skip, false);
                    }
                    actions.fit = shortcuts.consume(input, Action::Fit, false);
                    actions.native = shortcuts.consume(input, Action::NativeZoom, false);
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
                let frame = chrome::surface(ctx, colors.inset, 3, 3);
                let padding = frame.total_margin().sum();
                let compact = chrome::compact(ctx);
                let position_width = if compact { 64.0 } else { POSITION_WIDTH };
                let keep_width = if compact { 100.0 } else { KEEP_WIDTH };
                let group_height = chrome::CONTROL_HEIGHT + padding.y;
                let navigation_width =
                    position_width + 2.0 * ICON_WIDTH + 2.0 * GROUP_SPACING + padding.x;
                let skip_width = match (language, compact) {
                    (Language::German, true) => 96.0,
                    (Language::German, false) => 112.0,
                    (Language::English, _) => 72.0,
                };
                let decision_width = if self.gallery {
                    0.0
                } else {
                    ICON_WIDTH + skip_width + keep_width + 2.0 * GROUP_SPACING + padding.x
                };
                let (row, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), group_height),
                    Sense::hover(),
                );
                let edge = row.left_top() - egui::vec2(14.0, 8.0);
                chrome::edge(ui, edge, egui::pos2(row.right() + 14.0, edge.y));

                let decision_left = row.right() - decision_width;
                let navigation_limit = if self.gallery {
                    row.right()
                } else {
                    decision_left - 8.0
                };
                let last_navigation_left = navigation_limit - navigation_width;
                let status_capacity = (last_navigation_left - row.left() - 8.0).max(0.0);
                let status_reserve = status_capacity.min(if self.gallery { 80.0 } else { 320.0 });
                let navigation_left = (row.center().x - navigation_width / 2.0)
                    .max(row.left() + status_reserve + 8.0)
                    .min(last_navigation_left);
                let status =
                    Rect::from_min_max(row.min, egui::pos2(navigation_left - 8.0, row.bottom()));
                chrome::slot(ui, "review-status", status, |ui| {
                    ui.set_clip_rect(ui.clip_rect().intersect(status));
                    self.show_review_status(ui, controls, actions);
                });
                let navigation = Rect::from_min_size(
                    egui::pos2(navigation_left, row.top()),
                    egui::vec2(navigation_width, group_height),
                );
                toolbar_group(ui, "browse", navigation, frame, |ui| {
                    self.show_browse_controls(ui, controls.enabled, actions, position_width);
                });

                if !self.gallery {
                    let decision = Rect::from_min_size(
                        egui::pos2(decision_left, row.top()),
                        egui::vec2(decision_width, group_height),
                    );
                    toolbar_group(ui, "cull", decision, frame, |ui| {
                        if compact {
                            ui.spacing_mut().button_padding.x = 7.0;
                        }
                        self.show_decision_controls(ui, controls, actions, skip_width, keep_width);
                    });
                }
            });
    }

    fn show_zoom_overlay(
        &mut self,
        ui: &mut egui::Ui,
        viewport: Rect,
        enabled: bool,
    ) -> Option<Rect> {
        const MARGIN: f32 = 8.0;
        let oriented = self.preview.as_ref()?.oriented;
        let colors = chrome::palette(ui.ctx());
        let frame = chrome::surface(ui.ctx(), chrome::translucent(colors.histogram, 240), 3, 3);
        let size = egui::vec2(
            FIT_WIDTH + ZOOM_WIDTH + 2.0 * ICON_WIDTH + 3.0 * GROUP_SPACING,
            chrome::CONTROL_HEIGHT,
        ) + frame.total_margin().sum();
        if viewport.width() < size.x + 2.0 * MARGIN || viewport.height() < size.y + 2.0 * MARGIN {
            return None;
        }
        let bounds = Rect::from_min_size(
            viewport.left_bottom() + egui::vec2(MARGIN, -size.y - MARGIN),
            size,
        );
        ui.interact(
            bounds,
            ui.make_persistent_id("zoom-overlay"),
            Sense::click_and_drag(),
        );
        let language = Language::current(ui.ctx());
        let pixels_per_point = ui.ctx().pixels_per_point();
        let shortcuts = Shortcuts::current(ui.ctx());
        let percent = self
            .viewer
            .zoom_percent(viewport.size(), oriented, pixels_per_point);
        let (fit, native, steps) = toolbar_group(ui, "view", bounds, frame, |ui| {
            let fit = chrome::button(
                ui,
                enabled,
                ButtonKind::Toggle(self.viewer.is_fit()),
                language.text("Fit", "Einpassen"),
                FIT_WIDTH,
                &shortcuts.hint(
                    Action::Fit,
                    language,
                    language.text("Fit photo to viewer", "Foto an die Ansicht anpassen"),
                ),
            );
            let zoom_out = chrome::button(
                ui,
                enabled,
                ButtonKind::Quiet,
                "−",
                ICON_WIDTH,
                language.text("Zoom out", "Verkleinern"),
            );
            let native = chrome::button(
                ui,
                enabled,
                ButtonKind::Toggle(self.viewer.is_native()),
                &format!("{percent} %"),
                ZOOM_WIDTH,
                &shortcuts.hint(
                    Action::NativeZoom,
                    language,
                    language.text("View at original pixel size", "In Originalgröße anzeigen"),
                ),
            );
            let zoom_in = chrome::button(
                ui,
                enabled,
                ButtonKind::Quiet,
                "+",
                ICON_WIDTH,
                language.text("Zoom in", "Vergrößern"),
            );
            for button in [&fit, &zoom_out, &native, &zoom_in] {
                if button.clicked_by(egui::PointerButton::Primary) {
                    button.surrender_focus();
                }
            }
            (
                fit.clicked(),
                native.clicked(),
                i8::from(zoom_in.clicked()) - i8::from(zoom_out.clicked()),
            )
        });
        if fit {
            self.zoom_to_fit();
        } else if native {
            self.viewer.native();
        } else if steps != 0 {
            self.viewer
                .step_zoom(viewport.size(), oriented, pixels_per_point, steps);
        }
        if fit || native || steps != 0 {
            ui.ctx().request_repaint();
        }
        Some(bounds)
    }

    fn show_browse_controls(
        &self,
        ui: &mut egui::Ui,
        enabled: bool,
        actions: &mut ReviewActions,
        position_width: f32,
    ) {
        let language = Language::current(ui.ctx());
        let shortcuts = Shortcuts::current(ui.ctx());
        let index = self.current.and_then(|id| self.visible_position(id.0));
        let strip_row = index.map(|index| self.strip_position(index));
        let previous = toolbar_icon_button(
            ui,
            enabled && strip_row.is_some_and(|row| row > 0),
            ToolbarIcon::Previous,
            "",
            ICON_WIDTH,
            &shortcuts.hint(Action::Previous, language, Action::Previous.label(language)),
        );
        let position = index.map_or_else(
            || format!("– / {}", self.visible_count()),
            |index| format!("{} / {}", index + 1, self.visible_count()),
        );
        ui.allocate_ui_with_layout(
            egui::vec2(position_width, chrome::CONTROL_HEIGHT),
            egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
            |ui| {
                ui.add(
                    egui::Label::new(egui::RichText::new(&position).monospace().size(12.0))
                        .truncate(),
                )
                .on_hover_text(&position)
            },
        );
        let next = toolbar_icon_button(
            ui,
            enabled && strip_row.is_some_and(|row| row + 1 < self.visible_count()),
            ToolbarIcon::Next,
            "",
            ICON_WIDTH,
            &shortcuts.hint(Action::Next, language, Action::Next.label(language)),
        );
        if previous.clicked() || next.clicked() {
            actions.offset = if previous.clicked() { -1 } else { 1 };
            actions.keyboard_navigation = false;
            actions.repeated_arrow = None;
        }
    }

    fn show_decision_controls(
        &self,
        ui: &mut egui::Ui,
        controls: &ReviewControls,
        actions: &mut ReviewActions,
        skip_width: f32,
        keep_width: f32,
    ) {
        let language = Language::current(ui.ctx());
        let shortcuts = Shortcuts::current(ui.ctx());
        let undo_skip = toolbar_icon_button(
            ui,
            controls.can_undo_skip,
            ToolbarIcon::UndoSkip,
            "",
            ICON_WIDTH,
            &shortcuts.hint(
                Action::UndoSkip,
                language,
                language.text(
                    "Undo the last skip",
                    "Letztes Überspringen rückgängig machen",
                ),
            ),
        );
        if undo_skip.clicked() {
            actions.undo_skip = true;
            if undo_skip.clicked_by(egui::PointerButton::Primary) {
                undo_skip.surrender_focus();
            }
        }
        let skip = chrome::button(
            ui,
            controls.can_skip,
            ButtonKind::Outline,
            language.text("Skip", "Überspringen"),
            skip_width,
            &shortcuts.hint(Action::Skip, language, Action::Skip.label(language)),
        );
        let keep = toolbar_icon_button(
            ui,
            controls.can_accept,
            ToolbarIcon::Keep,
            language.text("Keep", "Behalten"),
            keep_width,
            &shortcuts.hint(
                Action::Keep,
                language,
                language.text(
                    "Accept photo and queue it for import",
                    "Foto für den Import vormerken",
                ),
            ),
        );
        // Focused egui buttons also receive Enter/Space independently of app shortcuts.
        let activation_is_repeat = ui.input(|input| {
            let mut keys = input
                .events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::Key {
                        key: egui::Key::Enter | egui::Key::Space,
                        pressed: true,
                        repeat,
                        ..
                    } => Some(*repeat),
                    _ => None,
                })
                .peekable();
            keys.peek().is_some() && keys.all(|repeat| repeat)
        });
        actions.skip |= skip.clicked()
            && (!activation_is_repeat || skip.clicked_by(egui::PointerButton::Primary));
        actions.accept |= keep.clicked()
            && (!activation_is_repeat || keep.clicked_by(egui::PointerButton::Primary));
    }

    fn show_review_status(
        &self,
        ui: &mut egui::Ui,
        controls: &ReviewControls,
        actions: &mut ReviewActions,
    ) {
        let colors = chrome::palette(ui.ctx());
        let language = Language::current(ui.ctx());
        let width = ui.available_width();
        let compact = width < 300.0;
        let filter_icon = width < 195.0;
        let total = self.format_count();
        let (kept, skipped) = self.decision_counts();
        let decided = kept + skipped;
        let show_progress = self.saved_session.is_some() && total != 0;
        let mut details = Vec::new();
        let mut progress = String::new();
        let mut viewed_hint = String::new();
        if show_progress {
            let percent = decided.saturating_mul(100) / total;
            progress = match language {
                Language::English => format!("{percent}%"),
                Language::German => format!("{percent} %"),
            };
            let viewed = self.visible_viewed_count();
            viewed_hint = match language {
                Language::English => format!("{viewed} of {total} photos viewed"),
                Language::German => format!("{viewed} von {total} Fotos angesehen"),
            };
            let summary = match language {
                Language::English => {
                    format!("{decided} of {total} decided · {kept} kept · {skipped} skipped")
                }
                Language::German => format!(
                    "{decided} von {total} entschieden · {kept} behalten · {skipped} übersprungen"
                ),
            };
            details.push((summary, colors.muted));
        }
        let status = if controls.saving {
            Some((
                language.text("Saving decision…", "Entscheidung wird gespeichert…"),
                colors.muted,
            ))
        } else if let Some(status) = controls.status {
            Some((status, colors.success))
        } else if self
            .current
            .is_some_and(|photo| self.skipped.contains(&photo))
        {
            Some((language.text("Skipped", "Übersprungen"), colors.muted))
        } else {
            None
        };
        if let Some((status, color)) = status {
            details.push((status.into(), color));
        }
        if !self.gallery
            && let Some(kind) = self.filtered_kind()
        {
            let format = match kind {
                Kind::Jpeg => language.text("JPEG only", "Nur JPEG"),
                Kind::Raw => language.text("RAW only", "Nur RAW"),
            };
            details.push((format.into(), colors.muted));
        }
        if self.snapshot {
            details.push((
                language
                    .text("Saved snapshot", "Gespeicherter Schnappschuss")
                    .into(),
                colors.muted,
            ));
        }
        if self.scanning {
            let scanning = if self.gallery {
                language.text(
                    "Loading imported photos…",
                    "Importierte Fotos werden geladen…",
                )
            } else if self.checking_photo_mode() {
                language.text("Checking photo formats…", "Bildformate werden geprüft…")
            } else {
                language.text("Scanning…", "Wird gescannt…")
            };
            details.push((scanning.into(), colors.muted));
        }
        if self.viewer.pending {
            details.push((
                language
                    .text("Loading detail…", "Details werden geladen…")
                    .into(),
                colors.muted,
            ));
        }
        if let Some(error) = &self.viewer.detail_error {
            details.push((error.clone(), colors.warning));
        }
        let has_warnings = self.warning_count > 0 || (self.gallery && !self.warnings.is_empty());

        if compact {
            ui.spacing_mut().button_padding.x = 5.0;
            if !details.is_empty() || has_warnings {
                let label = if has_warnings {
                    "!"
                } else if show_progress {
                    &progress
                } else {
                    "…"
                };
                self.show_review_details(ui, controls.enabled, label, 44.0, &details, &viewed_hint);
            }
        } else if show_progress {
            ui.add(
                egui::ProgressBar::new(decided as f32 / total as f32)
                    .desired_width(94.0)
                    .text(progress),
            )
            .on_hover_text(&viewed_hint);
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
            let label = format!("{label} · {count}");
            let enabled = controls.enabled && !controls.saving && total > 0;
            let tooltip = if filter_icon {
                format!("{label}\n{hint}")
            } else {
                hint.into()
            };
            let filter = chrome::button(
                ui,
                enabled,
                ButtonKind::Toggle(open_only),
                if filter_icon { "" } else { &label },
                if filter_icon { ICON_WIDTH } else { 0.0 },
                &tooltip,
            );
            if filter_icon {
                filter.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::SelectableLabel,
                        enabled,
                        open_only,
                        &label,
                    )
                });
                let color = if !enabled {
                    colors.muted
                } else if open_only {
                    colors.accent
                } else {
                    colors.text
                };
                let center = filter.rect.center();
                let points = [
                    (-6.0, -4.5),
                    (6.0, -4.5),
                    (2.0, 0.0),
                    (2.0, 3.5),
                    (-2.0, 5.0),
                    (-2.0, 0.0),
                    (-6.0, -4.5),
                ];
                ui.painter().add(egui::Shape::line(
                    points
                        .into_iter()
                        .map(|(x, y)| center + egui::vec2(x, y))
                        .collect(),
                    egui::Stroke::new(1.25_f32, color),
                ));
            }
            if filter.clicked() {
                actions.toggle_open = true;
                if filter.clicked_by(egui::PointerButton::Primary) {
                    filter.surrender_focus();
                }
            }
        }

        if !compact {
            let font = egui::TextStyle::Body.resolve(ui.style());
            let mut line = egui::text::LayoutJob::default();
            for (index, (text, color)) in details.iter().enumerate() {
                if index > 0 {
                    line.append(
                        " · ",
                        0.0,
                        egui::TextFormat::simple(font.clone(), colors.muted),
                    );
                }
                line.append(text, 0.0, egui::TextFormat::simple(font.clone(), *color));
            }
            if has_warnings || ui.painter().layout_job(line.clone()).size().x > ui.available_width()
            {
                self.show_review_details(
                    ui,
                    controls.enabled,
                    if has_warnings { "!" } else { "…" },
                    ICON_WIDTH,
                    &details,
                    &viewed_hint,
                );
            }
            if !details.is_empty() && ui.available_width() >= 24.0 {
                ui.add(egui::Label::new(line).truncate());
            }
        }
    }

    fn show_review_details(
        &self,
        ui: &mut egui::Ui,
        enabled: bool,
        label: &str,
        width: f32,
        details: &[(String, Color32)],
        viewed_hint: &str,
    ) {
        let language = Language::current(ui.ctx());
        let title = language.text("Review details", "Sichtungsdetails");
        let button = chrome::button(ui, enabled, ButtonKind::Secondary, label, width, title);
        button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, title));
        if button.clicked_by(egui::PointerButton::Primary) {
            button.surrender_focus();
        }
        egui::Popup::menu(&button)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_max_width(340.0);
                for (detail, color) in details {
                    ui.colored_label(*color, detail);
                }
                if !viewed_hint.is_empty() {
                    ui.weak(viewed_hint);
                }
                self.show_scan_warnings(ui);
            });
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
                let zoom_overlay = self.show_zoom_overlay(ui, rect, controls);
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
                        let previous = row > 0 && viewport_arrow(ui, rect, image, zoom_overlay, -1);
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

fn toolbar_group<R>(
    ui: &mut egui::Ui,
    id: &str,
    rect: Rect,
    frame: egui::Frame,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    chrome::slot(ui, id, rect, |ui| {
        frame
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = GROUP_SPACING;
                contents(ui)
            })
            .inner
    })
}

enum ToolbarIcon {
    Previous,
    Next,
    UndoSkip,
    Keep,
}

fn toolbar_icon_button(
    ui: &mut egui::Ui,
    enabled: bool,
    icon: ToolbarIcon,
    label: &str,
    width: f32,
    hint: &str,
) -> egui::Response {
    let keep = matches!(icon, ToolbarIcon::Keep);
    let kind = if keep {
        ButtonKind::Keep
    } else {
        ButtonKind::Quiet
    };
    let response = chrome::button(ui, enabled, kind, label, width, hint);
    if label.is_empty() {
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, hint));
    }
    let colors = chrome::palette(ui.ctx());
    let color = match (enabled, keep) {
        (true, true) => Color32::WHITE,
        (true, false) => colors.text,
        (false, _) => colors.muted,
    };
    let center = if keep {
        egui::pos2(response.rect.left() + 18.0, response.rect.center().y)
    } else {
        response.rect.center()
    };
    let points: &[(f32, f32)] = match icon {
        ToolbarIcon::Previous => &[(2.0, -4.0), (-2.0, 0.0), (2.0, 4.0)],
        ToolbarIcon::Next => &[(-2.0, -4.0), (2.0, 0.0), (-2.0, 4.0)],
        ToolbarIcon::UndoSkip => &[
            (-3.0, -4.0),
            (-6.0, -1.0),
            (-3.0, 2.0),
            (-6.0, -1.0),
            (2.0, -1.0),
            (5.0, 1.0),
            (5.0, 4.0),
        ],
        ToolbarIcon::Keep => &[(-4.0, 0.0), (-1.0, 3.0), (5.0, -3.0)],
    };
    ui.painter().add(egui::Shape::line(
        points
            .iter()
            .map(|&(x, y)| center + egui::vec2(x, y))
            .collect(),
        egui::Stroke::new(1.5_f32, color),
    ));
    response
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
        let y = if offset < 0 {
            (panel.top() - INSET).max(viewport.top() + INSET)
        } else {
            (panel.bottom() + INSET).min(viewport.bottom() - INSET)
        };
        bounds = Rect::from_center_size(egui::pos2(x, y), button_size);
        if panel.intersects(bounds) {
            return false;
        }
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
