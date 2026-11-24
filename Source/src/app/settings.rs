use eframe::egui;

use crate::catalog::PhotoMode;
use crate::import::Settings;
use crate::language::Language;
use crate::theme::Theme;
use crate::ui::{self as chrome, ButtonKind};

pub(super) struct Dialog {
    pub draft: Settings,
    pub photo_mode: Option<PhotoMode>,
    pub error: Option<String>,
}

impl Dialog {
    pub fn new(applied: Settings) -> Self {
        Self {
            draft: applied,
            photo_mode: None,
            error: None,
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

pub(super) fn show(
    ctx: &egui::Context,
    dialog: &mut Dialog,
    applied: Settings,
    source_mode: Option<PhotoMode>,
    ram_saving: bool,
    can_edit: bool,
    saving: bool,
) -> egui::ModalResponse<Option<Settings>> {
    let language = applied.language;
    egui::Modal::new(egui::Id::new("settings-dialog"))
        .frame(egui::Frame::popup(&ctx.style()).inner_margin(20))
        .show(ctx, |ui| {
            ui.set_width(360.0);
            ui.heading(language.text("Settings", "Einstellungen"));
            ui.separator();

            let footer_space = if dialog.error.is_some() { 164.0 } else { 120.0 };
            let draft = &mut dialog.draft;
            egui::ScrollArea::vertical()
                .max_height((ctx.screen_rect().height() - footer_space).max(64.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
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
                    chrome::heading(ui, language.text("Theme", "Design"));
                    ui.add_enabled_ui(can_edit, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for option in Theme::ALL {
                                let (label, hint) = match option {
                                    Theme::Classic => (
                                        "ImageSort (Original)",
                                        language.text("Uses the original dark ImageSort theme.", "Verwendet das ursprüngliche dunkle ImageSort-Design."),
                                    ),
                                    Theme::Codex => (
                                        language.text("Codex Gray", "Codex-Grau"),
                                        language.text("Uses a neutral dark gray theme.", "Verwendet ein neutrales, dunkelgraues Design."),
                                    ),
                                    Theme::Light => (
                                        language.text("Light", "Hell"),
                                        language.text("Uses a light background and dark text.", "Verwendet einen hellen Hintergrund mit dunkler Schrift."),
                                    ),
                                };
                                ui.radio_value(&mut draft.theme, option, label).on_hover_text(hint);
                            }
                        });
                    });
                });

            if let Some(error) = &dialog.error {
                ui.add(egui::Label::new(
                    egui::RichText::new(error).color(ui.visuals().error_fg_color),
                ).truncate()).on_hover_text(error);
            }
            ui.separator();
            let dirty = *draft != applied || dialog.photo_mode.is_some();
            ui.horizontal(|ui| {
                let close = if dirty {
                    language.text("Cancel", "Abbrechen")
                } else {
                    language.text("Close", "Schließen")
                };
                if chrome::button(ui, !saving, ButtonKind::Secondary, close, 94.0, "").clicked() {
                    ui.close();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let apply = if saving {
                        language.text("Saving…", "Speichert…")
                    } else {
                        language.text("Apply", "Anwenden")
                    };
                    chrome::button(ui, can_edit && dirty, ButtonKind::Primary, apply, 110.0, "")
                        .clicked()
                        .then_some(*draft)
                }).inner
            }).inner
        })
}
