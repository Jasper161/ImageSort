use eframe::egui::{self, Event, Key, Modifiers};
use std::collections::BTreeMap;

use crate::language::Language;

const SOURCE_PHOTO: u16 = 1 << 0;
const GALLERY_PHOTO: u16 = 1 << 1;
const SOURCE_GRID: u16 = 1 << 2;
const GALLERY_GRID: u16 = 1 << 3;
const SEARCH: u16 = 1 << 4;
const FOLDER: u16 = 1 << 5;
const FOLDER_PATH: u16 = 1 << 6;
const FOLDER_NAME: u16 = 1 << 7;
const VIEWER: u16 = SOURCE_PHOTO | GALLERY_PHOTO;
const GRID: u16 = SOURCE_GRID | GALLERY_GRID;
const WORKSPACE: u16 = VIEWER | GRID;
const FOLDER_FIELDS: u16 = FOLDER_PATH | FOLDER_NAME;

macro_rules! actions {
    ($( $action:ident, $id:literal, $key:ident, $modifiers:ident, $scope:expr, $en:literal, $de:literal; )+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Action { $( $action, )+ }

        impl Action {
            pub const ALL: [Self; ACTION_COUNT] = [$( Self::$action, )+];

            fn id(self) -> &'static str {
                match self { $( Self::$action => $id, )+ }
            }

            pub fn label(self, language: Language) -> &'static str {
                match self { $( Self::$action => language.text($en, $de), )+ }
            }

            fn scope(self) -> u16 {
                match self { $( Self::$action => $scope, )+ }
            }

            fn standard(self) -> Binding {
                match self { $( Self::$action => Binding::new(Key::$key, Modifiers::$modifiers), )+ }
            }
        }

        const ACTION_COUNT: usize = [$( Action::$action, )+].len();
    };
}

actions! {
    Fullscreen, "fullscreen", F, NONE, WORKSPACE, "Toggle fullscreen", "Vollbild umschalten";
    ExitFullscreen, "exit_fullscreen", Escape, NONE, WORKSPACE, "Exit fullscreen", "Vollbild verlassen";
    Previous, "previous", ArrowLeft, NONE, VIEWER, "Previous photo", "Vorheriges Foto";
    Next, "next", ArrowRight, NONE, VIEWER, "Next photo", "Nächstes Foto";
    BrowsePrevious, "browse_previous", ArrowLeft, SHIFT, VIEWER, "Previous without decision", "Zurück ohne Entscheidung";
    BrowseNext, "browse_next", ArrowRight, SHIFT, VIEWER, "Next without decision", "Weiter ohne Entscheidung";
    Keep, "keep", Enter, NONE, SOURCE_PHOTO, "Keep photo", "Foto behalten";
    Skip, "skip", Space, NONE, SOURCE_PHOTO, "Skip photo", "Foto überspringen";
    UndoSkip, "undo_skip", Z, COMMAND, SOURCE_PHOTO | SOURCE_GRID, "Undo skip", "Überspringen rückgängig";
    Fit, "fit", Num0, NONE, VIEWER, "Fit photo", "Foto einpassen";
    NativeZoom, "native_zoom", Num1, NONE, VIEWER, "Original size", "Originalgröße";
    GridLeft, "grid_left", ArrowLeft, NONE, GRID, "Grid: select left", "Raster: links auswählen";
    GridRight, "grid_right", ArrowRight, NONE, GRID, "Grid: select right", "Raster: rechts auswählen";
    GridUp, "grid_up", ArrowUp, NONE, GRID, "Grid: select above", "Raster: oben auswählen";
    GridDown, "grid_down", ArrowDown, NONE, GRID, "Grid: select below", "Raster: unten auswählen";
    GridOpen, "grid_open", Enter, NONE, GRID, "Grid: open photo", "Raster: Foto öffnen";
    GalleryBack, "gallery_back", Escape, NONE, GALLERY_PHOTO, "Back to gallery grid", "Zurück zum Galerieraster";
    FocusSearch, "focus_search", F, COMMAND, SOURCE_PHOTO | SOURCE_GRID | SEARCH, "Focus photo search", "Fotosuche fokussieren";
    OpenSearchResult, "open_search_result", Enter, NONE, SEARCH, "Open first search result", "Ersten Suchtreffer öffnen";
    CloseSearch, "close_search", Escape, NONE, SEARCH, "Close photo search", "Fotosuche schließen";
    FocusFolderPath, "focus_folder_path", L, COMMAND, FOLDER | FOLDER_FIELDS, "Focus folder path", "Ordnerpfad fokussieren";
    SubmitFolderPath, "submit_folder_path", Enter, NONE, FOLDER_PATH, "Open typed folder path", "Eingegebenen Ordner öffnen";
    CreateFolder, "create_folder", Enter, NONE, FOLDER_NAME, "Create named folder", "Benannten Ordner erstellen";
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub key: Key,
    alt: bool,
    shift: bool,
    command: bool,
}

impl Binding {
    pub const fn new(key: Key, modifiers: Modifiers) -> Self {
        Self {
            key,
            alt: modifiers.alt,
            shift: modifiers.shift,
            command: modifiers.command || modifiers.ctrl || modifiers.mac_cmd,
        }
    }

    pub fn from_event(event: &Event, repeat_allowed: bool) -> Option<Self> {
        match event {
            Event::Key {
                key,
                modifiers,
                pressed: true,
                repeat,
                ..
            } if repeat_allowed || !repeat => Some(Self::new(*key, *modifiers)),
            _ => None,
        }
    }

    pub fn label(self, language: Language) -> String {
        let mut label = String::new();
        if self.command {
            label.push_str(language.text("Ctrl+", "Strg+"));
        }
        if self.alt {
            label.push_str("Alt+");
        }
        if self.shift {
            label.push_str(language.text("Shift+", "Umschalt+"));
        }
        label.push_str(match self.key {
            Key::Space => language.text("Space", "Leertaste"),
            Key::ArrowLeft => "←",
            Key::ArrowRight => "→",
            Key::ArrowUp => "↑",
            Key::ArrowDown => "↓",
            key => key.name(),
        });
        label
    }

    fn allowed_for(self, action: Action) -> bool {
        if matches!(self.key, Key::Tab | Key::Copy | Key::Cut | Key::Paste) {
            return false;
        }
        let scope = action.scope();
        if scope & (SEARCH | FOLDER_FIELDS) == 0 {
            return true;
        }
        if self.key == Key::Escape && scope & (FOLDER | FOLDER_FIELDS) != 0 {
            return false;
        }
        matches!(self.key, Key::Enter | Key::Escape)
            || (Key::F1..=Key::F35).contains(&self.key)
            || (self.command
                && !self.alt
                && !matches!(
                    self.key,
                    Key::A | Key::C | Key::V | Key::X | Key::Y | Key::Z
                ))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shortcuts {
    overrides: [Option<Binding>; ACTION_COUNT],
}

#[derive(Debug, PartialEq, Eq)]
pub enum EditError {
    Reserved,
    Conflict(Action),
}

impl Shortcuts {
    pub fn is_custom(self, action: Action) -> bool {
        self.overrides[action as usize].is_some()
    }

    pub fn get(self, action: Action) -> Binding {
        self.overrides[action as usize].unwrap_or_else(|| action.standard())
    }

    pub fn set(&mut self, action: Action, binding: Binding) -> Result<(), EditError> {
        if !binding.allowed_for(action) {
            return Err(EditError::Reserved);
        }
        if let Some(other) = Action::ALL.into_iter().find(|&other| {
            if matches!(
                (action, other),
                (Action::ExitFullscreen, Action::GalleryBack)
                    | (Action::GalleryBack, Action::ExitFullscreen)
            ) {
                return false;
            }
            action != other && action.scope() & other.scope() != 0 && self.get(other) == binding
        }) {
            return Err(EditError::Conflict(other));
        }
        self.overrides[action as usize] = (binding != action.standard()).then_some(binding);
        Ok(())
    }

    pub fn reset(&mut self, action: Action) -> Result<(), EditError> {
        self.set(action, action.standard())
    }

    pub fn consume(
        self,
        input: &mut egui::InputState,
        action: Action,
        repeat_allowed: bool,
    ) -> bool {
        let binding = self.get(action);
        let before = input.events.len();
        input
            .events
            .retain(|event| Binding::from_event(event, repeat_allowed) != Some(binding));
        before != input.events.len()
    }

    pub fn current(ctx: &egui::Context) -> Self {
        ctx.data(|data| {
            data.get_temp(egui::Id::new("active-shortcuts"))
                .unwrap_or_default()
        })
    }

    pub fn apply(self, ctx: &egui::Context) {
        ctx.data_mut(|data| data.insert_temp(egui::Id::new("active-shortcuts"), self));
    }

    pub fn encode(self) -> Result<String, serde_json::Error> {
        let overrides: BTreeMap<_, _> = Action::ALL
            .into_iter()
            .filter_map(|action| {
                let binding = self.overrides[action as usize]?;
                Some((
                    action.id(),
                    (
                        binding.key.name(),
                        binding.alt,
                        binding.shift,
                        binding.command,
                    ),
                ))
            })
            .collect();
        serde_json::to_string(&overrides)
    }

    pub fn decode(encoded: &str) -> Self {
        let Ok(overrides) = serde_json::from_str::<BTreeMap<String, serde_json::Value>>(encoded)
        else {
            return Self::default();
        };
        let mut shortcuts = Self::default();
        for action in Action::ALL {
            let Some(value) = overrides.get(action.id()) else {
                continue;
            };
            let Ok((key, alt, shift, command)) =
                serde_json::from_value::<(String, bool, bool, bool)>(value.clone())
            else {
                continue;
            };
            let Some(key) = Key::from_name(&key) else {
                continue;
            };
            let binding = Binding {
                key,
                alt,
                shift,
                command,
            };
            if binding.allowed_for(action) {
                shortcuts.overrides[action as usize] =
                    (binding != action.standard()).then_some(binding);
            }
        }
        // Check the final map so actions can use a default freed by another override.
        // If stored data contains a conflict, restore a complete, usable default set.
        if Action::ALL
            .into_iter()
            .any(|action| shortcuts.set(action, shortcuts.get(action)).is_err())
        {
            return Self::default();
        }
        shortcuts
    }

    pub fn hint(self, action: Action, language: Language, label: &str) -> String {
        format!("{label} ({})", self.get(action).label(language))
    }
}

#[test]
fn overrides_allow_distinct_contexts_but_reject_overlaps() {
    let mut shortcuts = Shortcuts::default();
    let plain = |key| Binding::new(key, Modifiers::NONE);
    for action in Action::ALL {
        shortcuts.reset(action).unwrap();
    }
    assert_eq!(
        shortcuts.set(Action::Keep, plain(Key::ArrowLeft)),
        Err(EditError::Conflict(Action::Previous))
    );
    assert_eq!(
        shortcuts.set(Action::SubmitFolderPath, plain(Key::A)),
        Err(EditError::Reserved)
    );
    shortcuts.set(Action::Keep, plain(Key::F2)).unwrap();
    shortcuts.set(Action::Skip, plain(Key::Enter)).unwrap();
    assert_eq!(
        shortcuts.reset(Action::Keep),
        Err(EditError::Conflict(Action::Skip))
    );
    let encoded = shortcuts.encode().unwrap();
    assert_eq!(Shortcuts::decode(&encoded), shortcuts);
    assert!(!encoded.contains("grid_open"));
    shortcuts.reset(Action::Skip).unwrap();
    shortcuts.reset(Action::Keep).unwrap();
    assert_eq!(shortcuts.encode().unwrap(), "{}");
}
