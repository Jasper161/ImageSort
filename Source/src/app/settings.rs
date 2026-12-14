use eframe::egui;

use crate::catalog::PhotoMode;
use crate::import::Settings;
use crate::language::Language;
use crate::preferences::PreviewCacheLimit;
use crate::shortcuts::{Action, Binding, EditError};
use crate::theme::Theme;
use crate::ui::{self as chrome, ButtonKind};

pub(super) struct Dialog {
    pub draft: Settings,
    pub photo_mode: Option<PhotoMode>,
    pub reset_source_mode: bool,
    pub error: Option<String>,
    tab: Tab,
    recording: Option<Action>,
    shortcut_error: Option<String>,
    confirm_reset: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    General,
    Appearance,
    Review,
    Shortcuts,
}

impl Tab {
    fn id(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Appearance => "appearance",
            Self::Review => "review",
            Self::Shortcuts => "shortcuts",
        }
    }
}

impl Dialog {
    pub fn new(applied: Settings) -> Self {
        Self {
            draft: applied,
            photo_mode: None,
            reset_source_mode: false,
            error: None,
            tab: Tab::General,
            recording: None,
            shortcut_error: None,
            confirm_reset: false,
        }
    }

    fn capture_shortcut(&mut self, ctx: &egui::Context, language: Language) {
        let Some(action) = self.recording else { return };
        let binding = ctx.input_mut(|input| {
            let binding = input
                .events
                .iter()
                .find_map(|event| Binding::from_event(event, false));
            input
                .events
                .retain(|event| !matches!(event, egui::Event::Key { .. } | egui::Event::Text(_)));
            binding
        });
        if let Some(binding) = binding {
            match self.draft.shortcuts.set(action, binding) {
                Ok(()) => {
                    self.recording = None;
                    self.shortcut_error = None;
                }
                Err(error) => self.show_shortcut_error(language, error),
            }
        }
    }

    fn show_shortcut_error(&mut self, language: Language, error: EditError) {
        self.shortcut_error = Some(match error {
            EditError::Reserved => language
                .text(
                    "This combination is reserved for typing or navigation.",
                    "Diese Kombination ist für Texteingabe oder Navigation reserviert.",
                )
                .to_owned(),
            EditError::Conflict(other) => match language {
                Language::English => format!("Already assigned to: {}", other.label(language)),
                Language::German => format!("Bereits belegt: {}", other.label(language)),
            },
        });
    }

    fn show_shortcuts(&mut self, ui: &mut egui::Ui, language: Language, can_edit: bool) {
        for action in Action::ALL {
            ui.horizontal(|ui| {
                let binding = self.draft.shortcuts.get(action).label(language);
                let recording = self.recording == Some(action);
                let label = if recording {
                    language.text("Press keys…", "Eingabe…")
                } else {
                    &binding
                };
                let binding_hint = if recording {
                    language.text(
                        "Click again to stop recording",
                        "Zum Abbrechen erneut klicken",
                    )
                } else {
                    &binding
                };
                let binding_width = 106.0;
                let reset_width = 32.0;
                let label_width = (ui.available_width()
                    - binding_width
                    - reset_width
                    - 2.0 * ui.spacing().item_spacing.x)
                    .max(0.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(label_width, chrome::CONTROL_HEIGHT),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_width(label_width);
                        ui.add(egui::Label::new(action.label(language)).wrap());
                    },
                );
                let edit = ui
                    .allocate_ui_with_layout(
                        egui::vec2(binding_width, chrome::CONTROL_HEIGHT),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            chrome::button(
                                ui,
                                can_edit,
                                ButtonKind::Toggle(recording),
                                label,
                                binding_width,
                                binding_hint,
                            )
                        },
                    )
                    .inner;
                if edit.clicked() {
                    self.recording = (!recording).then_some(action);
                    self.shortcut_error = None;
                    edit.surrender_focus();
                }
                if self.draft.shortcuts.is_custom(action) {
                    let reset_hint = language.text("Restore default", "Standard wiederherstellen");
                    let reset = chrome::button(
                        ui,
                        can_edit && self.recording.is_none(),
                        ButtonKind::Quiet,
                        "↺",
                        reset_width,
                        reset_hint,
                    );
                    reset.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::WidgetType::Button,
                            reset.enabled(),
                            reset_hint,
                        )
                    });
                    if reset.clicked() {
                        self.shortcut_error = None;
                        if let Err(error) = self.draft.shortcuts.reset(action) {
                            self.show_shortcut_error(language, error);
                        }
                    }
                }
            });
        }
    }
}

fn photo_modes(language: Language) -> [(PhotoMode, &'static str, &'static str); 3] {
    [
        (
            PhotoMode::Hybrid,
            "Hybrid",
            language.text(
                "Shows the JPEG for pairs and the RAW preview for standalone RAW files. Imports both originals of a pair.",
                "Zeigt bei Paaren das JPEG und bei einzelnen RAW-Dateien deren Vorschau. Importiert beide Originale eines Paars.",
            ),
        ),
        (
            PhotoMode::RawOnly,
            language.text("RAW only", "Nur RAW"),
            language.text(
                "Shows and imports only RAW files.",
                "Zeigt und importiert nur RAW-Dateien.",
            ),
        ),
        (
            PhotoMode::JpegOnly,
            language.text("JPEG only", "Nur JPEG"),
            language.text(
                "Shows and imports only JPEG files.",
                "Zeigt und importiert nur JPEG-Dateien.",
            ),
        ),
    ]
}

fn show_appearance(ui: &mut egui::Ui, theme: &mut Theme, language: Language, can_edit: bool) {
    chrome::heading(ui, language.text("Theme", "Design"));
    ui.add_enabled_ui(can_edit, |ui| {
        for option in Theme::ALL {
            let (label, hint) = match option {
                Theme::Classic => (
                    "ImageSort (Original)",
                    language.text(
                        "Uses the original dark ImageSort theme.",
                        "Verwendet das ursprüngliche dunkle ImageSort-Design.",
                    ),
                ),
                Theme::Gray => (
                    language.text("Dark Gray", "Dunkelgrau"),
                    language.text(
                        "Uses a neutral dark gray theme.",
                        "Verwendet ein neutrales, dunkelgraues Design.",
                    ),
                ),
                Theme::BlackOrange => (
                    language.text("Black & Orange", "Schwarz & Orange"),
                    language.text(
                        "Uses near-black surfaces with warm orange accents.",
                        "Verwendet fast schwarze Flächen mit warmen orangefarbenen Akzenten.",
                    ),
                ),
                Theme::Light => (
                    language.text("Light", "Hell"),
                    language.text(
                        "Uses a light background and dark text.",
                        "Verwendet einen hellen Hintergrund mit dunkler Schrift.",
                    ),
                ),
            };
            ui.radio_value(theme, option, label).on_hover_text(hint);
        }
    });
}

pub(super) fn button(
    ui: &mut egui::Ui,
    language: Language,
    enabled: bool,
    compact: bool,
    width: f32,
) -> bool {
    let title = language.text("Settings", "Einstellungen");
    let button = chrome::button(
        ui,
        enabled,
        ButtonKind::Secondary,
        if compact { "⚙" } else { title },
        width,
        "",
    );
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, title));
    button.clicked()
}

pub(super) struct Response {
    pub apply: Option<Settings>,
    pub close: bool,
}

pub(super) struct DialogContext {
    pub applied: Settings,
    pub source_mode: Option<PhotoMode>,
    pub ram_saving: bool,
    pub can_edit: bool,
    pub saving: bool,
    pub cache_usage: Option<u64>,
}

pub(super) fn show(ctx: &egui::Context, dialog: &mut Dialog, context: DialogContext) -> Response {
    let DialogContext {
        applied,
        source_mode,
        ram_saving,
        can_edit,
        saving,
        cache_usage,
    } = context;
    let language = applied.language;
    let colors = chrome::palette(ctx);
    if can_edit {
        dialog.capture_shortcut(ctx, language);
    }
    let confirming = dialog.confirm_reset;
    let modal_id = if confirming {
        "settings-reset-confirmation"
    } else {
        "settings-dialog"
    };
    let modal = egui::Modal::new(egui::Id::new(modal_id))
        .frame(chrome::dialog_frame(ctx, 20))
        .show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 48.0).min(640.0));
            if confirming {
                ui.heading(language.text("Restore default settings?", "Standardwerte wiederherstellen?"));
                ui.label(language.text(
                    "This resets all settings and shortcuts. ImageSort will select the RAM mode automatically.",
                    "Alle Einstellungen und Tastenkürzel werden zurückgesetzt. ImageSort wählt den RAM-Modus erneut automatisch.",
                ));
                ui.separator();
                return ui.horizontal(|ui| {
                    if chrome::button(ui, true, ButtonKind::Secondary, language.text("Cancel", "Abbrechen"), 94.0, "").clicked() {
                        dialog.confirm_reset = false;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if chrome::button(ui, can_edit, ButtonKind::Primary, language.text("Reset", "Zurücksetzen"), 110.0, "").clicked() {
                            dialog.confirm_reset = false;
                            dialog.draft = Settings::default();
                            dialog.photo_mode = None;
                            dialog.reset_source_mode = true;
                            dialog.error = None;
                            dialog.shortcut_error = None;
                            Some(dialog.draft)
                        } else {
                            None
                        }
                    }).inner
                }).inner;
            }
            ui.heading(language.text("Settings", "Einstellungen"));

            let has_error = dialog.error.is_some() || (dialog.tab == Tab::Shortcuts && dialog.shortcut_error.is_some());
            let footer_space = if has_error { 164.0 } else { 120.0 };
            let frame = chrome::surface(ctx, colors.panel, 12, 8);
            let body_height = (ctx.screen_rect().height() - footer_space - frame.total_margin().sum().y).clamp(64.0, 420.0);
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    for (tab, label) in [
                        (Tab::General, language.text("General", "Allgemein")),
                        (Tab::Appearance, language.text("Appearance", "Erscheinungsbild")),
                        (Tab::Review, language.text("Review", "Sichtung")),
                        (Tab::Shortcuts, language.text("Shortcuts", "Tastenkürzel")),
                    ] {
                        if chrome::button(ui, true, ButtonKind::Toggle(dialog.tab == tab), label, 134.0, "").clicked() {
                            dialog.tab = tab;
                            dialog.recording = None;
                        }
                    }
                });
                frame.show(ui, |ui| ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical()
                        .id_salt(dialog.tab.id())
                        .max_height(body_height)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                    if dialog.tab == Tab::Shortcuts {
                        dialog.show_shortcuts(ui, language, can_edit);
                        return;
                    }
                    let draft = &mut dialog.draft;
                    if dialog.tab == Tab::Appearance {
                        show_appearance(ui, &mut draft.theme, language, can_edit);
                        return;
                    }
                    if dialog.tab == Tab::Review {
                        chrome::heading(ui, language.text("Photo navigation", "Fotonavigation"));
                        ui.add_enabled_ui(can_edit, |ui| {
                            ui.radio_value(&mut draft.preferences.browse_only, false, language.text(
                                "Skip open photos when moving on", "Offene Fotos beim Weiterblättern überspringen",
                            ));
                            ui.radio_value(&mut draft.preferences.browse_only, true, language.text(
                                "Browse without a decision", "Nur blättern",
                            ));
                        });
                        ui.weak(language.text(
                            "Applies to Previous and Next in the single-photo review.",
                            "Gilt für „Vorheriges Foto“ und „Nächstes Foto“ in der Sichtung.",
                        ));
                        return;
                    }
                    chrome::heading(ui, language.text("Language", "Sprache"));
                    ui.add_enabled_ui(can_edit, |ui| {
                        ui.radio_value(&mut draft.language, Language::German, "Deutsch")
                            .on_hover_text(language.text(
                                "Shows the interface in German.",
                                "Zeigt die Oberfläche auf Deutsch.",
                            ));
                        ui.radio_value(&mut draft.language, Language::English, "English")
                            .on_hover_text(language.text(
                                "Shows the interface in English.",
                                "Zeigt die Oberfläche auf Englisch.",
                            ));
                    });
                    ui.separator();
                    chrome::heading(ui, language.text("Source photo mode", "Bildmodus der Quelle"));
                    let mut mode = dialog.photo_mode.or(source_mode);
                    ui.add_enabled_ui(can_edit && source_mode.is_some(), |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for (option, label, hint) in photo_modes(language) {
                                ui.radio_value(&mut mode, Some(option), label).on_hover_text(hint);
                            }
                        });
                    });
                    dialog.photo_mode = mode.filter(|&mode| source_mode.is_some_and(|active| active != mode));
                    ui.separator();
                    chrome::heading(ui, language.text("Memory", "Arbeitsspeicher"));
                    let mut use_less_memory = draft.ram_saving.unwrap_or(ram_saving);
                    if ui
                        .add_enabled(
                            can_edit,
                            egui::Checkbox::new(
                                &mut use_less_memory,
                                language.text("RAM-saving mode", "RAM-Sparmodus"),
                            ),
                        )
                        .on_hover_text(language.text(
                            "Uses smaller preview caches and preloads fewer photos.",
                            "Verwendet kleinere Vorschau-Caches und lädt weniger Fotos vor.",
                        ))
                        .changed()
                    {
                        draft.ram_saving = if use_less_memory == ram_saving {
                            applied.ram_saving
                        } else {
                            Some(use_less_memory)
                        };
                    }
                    ui.separator();
                    chrome::heading(ui, language.text("Startup", "Programmstart"));
                    ui.add_enabled_ui(can_edit, |ui| {
                        ui.radio_value(&mut draft.preferences.start_on_home, false, language.text(
                            "Resume the last session", "Letzte Sitzung öffnen",
                        ));
                        ui.radio_value(&mut draft.preferences.start_on_home, true, language.text(
                            "Show Home", "Startbildschirm anzeigen",
                        ));
                        ui.checkbox(&mut draft.preferences.remember_window_size, language.text(
                            "Remember window size", "Fenstergröße merken",
                        )).on_hover_text(language.text(
                            "Reopen at the last windowed size.",
                            "Öffnet ImageSort in der letzten Fenstergröße außerhalb des Vollbilds.",
                        ));
                    });
                    ui.separator();
                    chrome::heading(ui, language.text("Disk preview cache", "Vorschau-Cache auf der Festplatte"));
                    ui.add_enabled_ui(can_edit, |ui| {
                        egui::ComboBox::from_id_salt("preview-cache-limit")
                            .selected_text(draft.preferences.preview_cache.label())
                            .show_ui(ui, |ui| {
                                for option in PreviewCacheLimit::ALL {
                                    ui.selectable_value(&mut draft.preferences.preview_cache, option, option.label());
                                }
                            });
                    });
                    if let Some(bytes) = cache_usage {
                        let mib = bytes as f64 / (1 << 20) as f64;
                        ui.weak(match language {
                            Language::English => format!("{mib:.1} MiB used"),
                            Language::German => format!("Belegt: {} MiB", format!("{mib:.1}").replace('.', ",")),
                        });
                    } else {
                        ui.weak(language.text("Cache usage unavailable", "Cache-Belegung nicht verfügbar"));
                    }
                    ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
                        });
                }));
            });

            let shortcut_error = dialog.shortcut_error.as_ref().filter(|_| dialog.tab == Tab::Shortcuts);
            if let Some(error) = shortcut_error.or(dialog.error.as_ref()) {
                ui.add(egui::Label::new(
                    egui::RichText::new(error).color(ui.visuals().error_fg_color),
                ).truncate()).on_hover_text(error);
            }
            ui.separator();
            let dirty = dialog.draft != applied || dialog.photo_mode.is_some() || dialog.reset_source_mode;
            ui.horizontal(|ui| {
                let close = if dirty {
                    language.text("Cancel", "Abbrechen")
                } else {
                    language.text("Close", "Schließen")
                };
                if chrome::button(ui, !saving, ButtonKind::Secondary, close, 94.0, "").clicked() {
                    ui.close();
                }
                let defaults = chrome::button(
                    ui, can_edit && dialog.recording.is_none(), ButtonKind::Secondary,
                    language.text("Restore defaults", "Standardwerte"), 138.0, "",
                );
                if defaults.clicked() {
                    defaults.surrender_focus();
                    dialog.confirm_reset = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let apply = if saving {
                        language.text("Saving…", "Speichert…")
                    } else {
                        language.text("Apply", "Anwenden")
                    };
                    chrome::button(ui, can_edit && dirty && dialog.recording.is_none(), ButtonKind::Primary, apply, 110.0, "")
                        .clicked()
                        .then_some(dialog.draft)
                }).inner
            }).inner
        });
    let close = !saving && modal.should_close();
    if close && confirming {
        dialog.confirm_reset = false;
    }
    Response {
        apply: modal.inner,
        close: close && !confirming,
    }
}

#[test]
fn settings_tabs_fit_the_minimum_window_in_every_theme_and_language() {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(520.0, 360.0));
    for theme in Theme::ALL {
        for language in [Language::German, Language::English] {
            let ctx = egui::Context::default();
            chrome::install(&ctx);
            theme.apply(&ctx);
            let applied = Settings {
                theme,
                language,
                ..Settings::default()
            };
            let mut dialog = Dialog::new(applied);
            for tab in [Tab::General, Tab::Appearance, Tab::Review, Tab::Shortcuts] {
                dialog.tab = tab;
                let mut render = || {
                    ctx.run(
                        egui::RawInput {
                            screen_rect: Some(screen),
                            ..Default::default()
                        },
                        |ctx| {
                            show(
                                ctx,
                                &mut dialog,
                                DialogContext {
                                    applied,
                                    source_mode: Some(PhotoMode::Hybrid),
                                    ram_saving: false,
                                    can_edit: true,
                                    saving: false,
                                    cache_usage: Some(0),
                                },
                            );
                        },
                    )
                };
                render();
                let output = render();
                for label in [
                    language.text("General", "Allgemein"),
                    language.text("Appearance", "Erscheinungsbild"),
                    language.text("Review", "Sichtung"),
                    language.text("Shortcuts", "Tastenkürzel"),
                    language.text("Close", "Schließen"),
                    language.text("Apply", "Anwenden"),
                    language.text("Restore defaults", "Standardwerte"),
                    match tab {
                        Tab::General => language.text("Language", "Sprache"),
                        Tab::Appearance => language.text("Theme", "Design"),
                        Tab::Review => language.text("Photo navigation", "Fotonavigation"),
                        Tab::Shortcuts => Action::Fullscreen.label(language),
                    },
                ] {
                    let visible = output.shapes.iter().any(|clipped| {
                        matches!(&clipped.shape, egui::Shape::Text(text)
                            if text.galley.job.text == label
                            && screen.contains_rect(egui::Rect::from_min_size(text.pos, text.galley.size()))
                            && clipped.clip_rect.contains(text.pos + text.galley.size() / 2.0))
                    });
                    assert!(visible, "{label} is clipped in {theme:?}/{language:?}");
                }
                if tab == Tab::Shortcuts {
                    let binding_x = |action| {
                        let label = applied.shortcuts.get(action).label(language);
                        output
                            .shapes
                            .iter()
                            .find_map(|clipped| match &clipped.shape {
                                egui::Shape::Text(text) if text.galley.job.text == label => {
                                    Some(text.pos.x + text.galley.size().x * 0.5)
                                }
                                _ => None,
                            })
                            .unwrap()
                    };
                    assert!(
                        (binding_x(Action::Fullscreen) - binding_x(Action::ExitFullscreen)).abs()
                            <= 1.0
                    );
                }
            }
        }
    }
}
