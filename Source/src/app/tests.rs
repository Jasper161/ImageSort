use super::*;

#[test]
fn saved_window_size_respects_the_current_monitor_and_app_minimum() {
    let monitor = Some(egui::vec2(1280.0, 720.0));
    assert_eq!(
        window_size_on_monitor([1100, 620], monitor),
        egui::vec2(1100.0, 620.0)
    );
    assert_eq!(
        window_size_on_monitor([2000, 900], monitor),
        egui::vec2(1280.0, 720.0)
    );
    assert_eq!(
        window_size_on_monitor([0, 100], monitor),
        egui::Vec2::from(crate::MIN_WINDOW_SIZE)
    );
}

#[test]
fn settings_dialog_applies_all_drafts_on_confirmation_and_discards_cancelled_changes() {
    use crate::catalog::PhotoMode;
    use crate::theme::Theme;
    use std::cell::{Cell, RefCell};

    let ctx = egui::Context::default();
    chrome::install(&ctx);
    ctx.all_styles_mut(|style| {
        style.interaction.tooltip_delay = 0.0;
        style.interaction.show_tooltips_only_when_still = false;
    });
    let active = Cell::new(Settings::default());
    let active_mode = Cell::new(Some(PhotoMode::Hybrid));
    let dialog = RefCell::new(None);
    let requested = Cell::new(None);
    let time = Cell::new(0.0);
    let frame = |events| {
        time.set(time.get() + 0.125);
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 520.0),
                )),
                time: Some(time.get()),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let enabled = dialog.borrow().is_none();
                    if settings::button(ui, active.get().language, enabled, false, 110.0) {
                        *dialog.borrow_mut() = Some(settings::Dialog::new(active.get()));
                    }
                });
                let mut dialog = dialog.borrow_mut();
                if let Some(draft) = dialog.as_mut() {
                    let pending = requested.get().is_some();
                    let response = settings::show(
                        ctx,
                        draft,
                        settings::DialogContext {
                            applied: active.get(),
                            source_mode: active_mode.get(),
                            ram_saving: active.get().ram_saving.unwrap_or(false),
                            can_edit: !pending,
                            saving: pending,
                            cache_usage: None,
                        },
                    );
                    if let Some(settings) = response.apply {
                        requested.set(Some((settings, draft.photo_mode)));
                    }
                    if !pending && response.close {
                        *dialog = None;
                    }
                }
            },
        )
    };
    let find_label = |output: &egui::FullOutput, label: &str| {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == label => {
                Some(text.pos + text.galley.size() / 2.0)
            }
            _ => None,
        })
    };
    let label_position = |output: &egui::FullOutput, label: &str| {
        find_label(output, label).unwrap_or_else(|| panic!("missing {label}"))
    };
    let click = |pos| {
        frame(vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
    };
    let click_label = |label| {
        frame(vec![]);
        click(label_position(&frame(vec![]), label));
    };
    let settings_button = label_position(&frame(vec![]), "Einstellungen");
    frame(vec![egui::Event::PointerMoved(settings_button)]);
    assert!(find_label(&frame(vec![]), "Nur JPEG").is_none());
    assert!(dialog.borrow().is_none());

    click_label("Einstellungen");
    let footer = frame(vec![]);
    assert!(find_label(&footer, "Automatisch").is_none());
    assert!(label_position(&footer, "Schließen").x < label_position(&footer, "Anwenden").x);
    click_label("Anwenden");
    assert_eq!(requested.get(), None);
    click_label("Schließen");
    assert!(dialog.borrow().is_none());

    click_label("Einstellungen");
    click_label("Tastenkürzel");
    click_label("F");
    let press = |key| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    frame(vec![press(egui::Key::Escape)]);
    assert!(dialog.borrow().is_some(), "recording consumes Escape");
    assert!(find_label(&frame(vec![]), "Bereits belegt: Vollbild verlassen").is_some());
    frame(vec![press(egui::Key::F2)]);
    let draft = dialog.borrow().as_ref().unwrap().draft;
    assert_eq!(draft.shortcuts.get(Action::Fullscreen).key, egui::Key::F2);
    assert_eq!(active.get(), Settings::default());
    click_label("Allgemein");
    click_label("Tastenkürzel");
    assert!(find_label(&frame(vec![]), "F2").is_some());
    click_label("Anwenden");
    assert_eq!(requested.get(), Some((draft, None)));
    requested.set(None);
    click_label("Abbrechen");
    assert_eq!(active.get(), Settings::default());

    click_label("Einstellungen");
    frame(vec![]);
    for (tab, label, hint) in [
        ("Allgemein", "English", "Zeigt die Oberfläche auf Englisch."),
        (
            "Allgemein",
            "Nur JPEG",
            "Zeigt und importiert nur JPEG-Dateien.",
        ),
        (
            "Allgemein",
            "RAM-Sparmodus",
            "Verwendet kleinere Vorschau-Caches und lädt weniger Fotos vor.",
        ),
        (
            "Erscheinungsbild",
            "Hell",
            "Verwendet einen hellen Hintergrund mit dunkler Schrift.",
        ),
    ] {
        click_label(tab);
        frame(vec![egui::Event::PointerMoved(egui::pos2(10.0, 500.0))]);
        let unhovered = frame(vec![]);
        assert!(find_label(&unhovered, hint).is_none());
        let option = label_position(&unhovered, label);
        frame(vec![egui::Event::PointerMoved(option)]);
        frame(vec![]);
        assert!(
            find_label(&frame(vec![]), hint).is_some(),
            "missing tooltip for {label}"
        );
    }
    assert_eq!(dialog.borrow().as_ref().unwrap().draft, Settings::default());
    assert_eq!(dialog.borrow().as_ref().unwrap().photo_mode, None);
    assert_eq!(requested.get(), None);

    click_label("Allgemein");
    click_label("English");
    click_label("Nur JPEG");
    click_label("RAM-Sparmodus");
    click_label("Erscheinungsbild");
    click_label("Hell");
    let footer = frame(vec![]);
    assert!(label_position(&footer, "Abbrechen").x < label_position(&footer, "Anwenden").x);
    assert_eq!(requested.get(), None);
    assert_eq!(active.get(), Settings::default());
    assert_eq!(active_mode.get(), Some(PhotoMode::Hybrid));
    assert_eq!(Language::current(&ctx), Language::German);
    assert_eq!(Theme::current(&ctx), Theme::Classic);

    click_label("Anwenden");
    let (saved, mode) = requested.get().expect("Apply sends the draft");
    assert_eq!(
        saved,
        Settings {
            language: Language::English,
            ram_saving: Some(true),
            theme: Theme::Light,
            ..Settings::default()
        }
    );
    assert_eq!(mode, Some(PhotoMode::JpegOnly));
    assert!(dialog.borrow().is_some());
    click_label("Allgemein");
    click_label("Nur RAW");
    assert_eq!(dialog.borrow().as_ref().unwrap().draft, saved);
    assert_eq!(dialog.borrow().as_ref().unwrap().photo_mode, mode);
    requested.set(None);
    active.set(saved);
    active_mode.set(mode);
    saved.language.apply(&ctx);
    saved.theme.apply(&ctx);

    click_label("RAW only");
    assert_eq!(
        dialog.borrow().as_ref().unwrap().photo_mode,
        Some(PhotoMode::RawOnly)
    );
    click_label("Cancel");
    assert!(dialog.borrow().is_none());
    assert_eq!(requested.get(), None);
    assert_eq!(active.get(), saved);
    assert_eq!(active_mode.get(), Some(PhotoMode::JpegOnly));

    click_label("Settings");
    assert_eq!(dialog.borrow().as_ref().unwrap().draft, saved);
    click_label("Hybrid");
    frame(vec![egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: Some(egui::Key::Escape),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    assert!(dialog.borrow().is_none());
    assert_eq!(requested.get(), None);

    let mut customized = saved;
    customized.shortcuts = draft.shortcuts;
    active.set(customized);
    click_label("Settings");
    click_label("RAW only");
    click_label("Restore defaults");
    frame(vec![]);
    assert!(find_label(&frame(vec![]), "Restore default settings?").is_some());
    assert_eq!(requested.get(), None);
    click_label("Cancel");
    assert_eq!(dialog.borrow().as_ref().unwrap().draft, customized);
    assert_eq!(
        dialog.borrow().as_ref().unwrap().photo_mode,
        Some(PhotoMode::RawOnly)
    );
    assert_eq!(requested.get(), None);
    click_label("Restore defaults");
    click_label("Reset");
    assert_eq!(requested.get(), Some((Settings::default(), None)));
    assert!(dialog.borrow().as_ref().unwrap().reset_source_mode);
}
