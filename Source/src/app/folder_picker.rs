use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::thread;

use crossbeam_channel::{Receiver, Sender, TryRecvError, unbounded};
use eframe::egui;

use crate::import::FolderKind;
use crate::language::Language;
use crate::shortcuts::{Action, Shortcuts};
use crate::ui::{self as chrome, ButtonKind};

const ROW_HEIGHT: f32 = 26.0;

pub(super) struct Dialog {
    pub(super) kind: FolderKind,
    requests: Sender<Request>,
    replies: Receiver<Reply>,
    sequence: u64,
    pending: Option<Pending>,
    directory: Option<Directory>,
    history: Vec<PathBuf>,
    history_index: usize,
    home: Option<PathBuf>,
    drives: Vec<Drive>,
    drive_scan: Option<Receiver<Drive>>,
    recent: [Option<PathBuf>; 2],
    path: String,
    filter: String,
    selected: Option<usize>,
    reset_scroll: bool,
    new_folder: Option<String>,
    error: Option<(bool, String)>,
}

struct Request {
    sequence: u64,
    path: PathBuf,
    create: bool,
}

struct Reply {
    sequence: u64,
    result: io::Result<Directory>,
}

struct Pending {
    history_index: Option<usize>,
    create: bool,
}

struct Directory {
    path: PathBuf,
    folders: Vec<Folder>,
}

struct Folder {
    path: PathBuf,
    name: String,
    folded_name: String,
}

struct Drive {
    path: PathBuf,
    kind: DriveKind,
}

impl Drive {
    fn is_openable(&self) -> bool {
        fs::read_dir(&self.path).is_ok()
    }
}

#[derive(Clone, Copy)]
enum DriveKind {
    Local,
    Removable,
    Network,
    Optical,
}

impl DriveKind {
    fn label(self, language: Language) -> &'static str {
        match self {
            Self::Local => language.text("Local drive", "Lokales Laufwerk"),
            Self::Removable => language.text("Removable drive", "Wechseldatenträger"),
            Self::Network => language.text("Network drive", "Netzlaufwerk"),
            Self::Optical => language.text("Optical drive", "Optisches Laufwerk"),
        }
    }
}

#[derive(Clone, Copy)]
enum EntryIcon {
    Home,
    Drive(DriveKind),
    Recent,
    Folder,
}

impl Dialog {
    pub(super) fn new(
        ctx: &egui::Context,
        kind: FolderKind,
        initial: Option<&Path>,
        last_source: Option<&Path>,
        last_destination: Option<&Path>,
    ) -> io::Result<Self> {
        let (send_request, requests) = unbounded();
        let (send_reply, replies) = unbounded();
        let worker_ctx = ctx.clone();
        thread::Builder::new()
            .name("folder-picker".into())
            .spawn(move || browse(requests, send_reply, worker_ctx))?;

        let home = std::env::home_dir();
        let start = initial
            .or(home.as_deref())
            .unwrap_or(Path::new("."))
            .to_owned();
        let mut dialog = Self {
            kind,
            requests: send_request,
            replies,
            sequence: 0,
            pending: None,
            directory: None,
            history: Vec::new(),
            history_index: 0,
            home,
            drives: Vec::new(),
            drive_scan: None,
            recent: [
                last_source.map(Path::to_owned),
                last_destination.map(Path::to_owned),
            ],
            path: String::new(),
            filter: String::new(),
            selected: None,
            reset_scroll: false,
            new_folder: None,
            error: None,
        };
        dialog.refresh_drives(ctx);
        dialog.request(start, None, false);
        Ok(dialog)
    }

    fn request(&mut self, path: PathBuf, history_index: Option<usize>, create: bool) {
        self.sequence += 1;
        if !create {
            self.path = path.to_string_lossy().into_owned();
        }
        self.selected = None;
        self.error = None;
        self.pending = self
            .requests
            .send(Request {
                sequence: self.sequence,
                path,
                create,
            })
            .ok()
            .map(|()| Pending {
                history_index,
                create,
            });
        if self.pending.is_none() {
            self.error = Some((create, String::new()));
        }
    }

    fn refresh_drives(&mut self, ctx: &egui::Context) {
        if self.drive_scan.is_some() {
            return;
        }
        let (send_drive, drives_found) = unbounded();
        let ctx = ctx.clone();
        if thread::Builder::new()
            .name("folder-picker-drives".into())
            .spawn(move || {
                let mut candidates = drives();
                // Publish readable local drives before probing any network mounts.
                candidates.sort_by_key(|drive| matches!(drive.kind, DriveKind::Network));
                for drive in candidates.into_iter().filter(Drive::is_openable) {
                    if send_drive.send(drive).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
                drop(send_drive);
                ctx.request_repaint();
            })
            .is_ok()
        {
            self.drives.clear();
            self.drive_scan = Some(drives_found);
        }
    }

    fn poll(&mut self) {
        if let Some(scan) = &self.drive_scan {
            loop {
                match scan.try_recv() {
                    Ok(drive) => {
                        let index = self
                            .drives
                            .partition_point(|listed| listed.path < drive.path);
                        self.drives.insert(index, drive);
                    }
                    Err(TryRecvError::Disconnected) => {
                        self.drive_scan = None;
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }
        }
        loop {
            match self.replies.try_recv() {
                Ok(Reply { sequence, result }) if sequence == self.sequence => {
                    let Some(pending) = self.pending.take() else {
                        continue;
                    };
                    match result {
                        Ok(directory) => {
                            if let Some(index) = pending.history_index {
                                self.history_index = index;
                            } else if self.history.get(self.history_index) != Some(&directory.path)
                            {
                                self.history.truncate(self.history_index + 1);
                                self.history.push(directory.path.clone());
                                self.history_index = self.history.len() - 1;
                            }
                            if self.directory.as_ref().map(|old| &old.path) != Some(&directory.path)
                            {
                                self.filter.clear();
                            }
                            self.path = directory.path.to_string_lossy().into_owned();
                            self.directory = Some(directory);
                            self.reset_scroll = true;
                        }
                        Err(error) => self.error = Some((pending.create, error.to_string())),
                    }
                }
                Ok(_) => {}
                Err(TryRecvError::Disconnected) => {
                    if let Some(pending) = self.pending.take() {
                        self.error = Some((pending.create, String::new()));
                    }
                    break;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
    }

    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        language: Language,
    ) -> egui::ModalResponse<Option<PathBuf>> {
        self.poll();
        let title = if self.kind == FolderKind::Destination {
            language.text("Choose import destination", "Importziel wählen")
        } else {
            language.text("Choose photo source", "Fotoquelle wählen")
        };
        let screen = ctx.screen_rect().size();
        let width = (screen.x - 42.0).clamp(280.0, 850.0);
        let height = (screen.y
            - if self.new_folder.is_some() {
                211.0
            } else {
                173.0
            })
        .clamp(100.0, 462.0);
        let colors = chrome::palette(ctx);
        egui::Modal::new(egui::Id::new("folder-picker"))
            .frame(chrome::dialog_frame(ctx, 14))
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.heading(title);
                ui.separator();
                self.toolbar(ui, language, width);
                ui.horizontal_top(|ui| {
                    let sidebar_width = (width * 0.24).clamp(132.0, 186.0);
                    chrome::surface(ctx, colors.panel, 6, 6).show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width(sidebar_width);
                            self.sidebar(ui, language, height);
                        });
                    });
                    chrome::surface(ctx, colors.inset, 6, 6).show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width(ui.available_width());
                            self.folder_list(ui, language, height);
                        });
                    });
                });
                if self.new_folder.is_some() {
                    self.create_row(ui, language);
                }
                ui.separator();
                self.footer(ui, language, title)
            })
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, language: Language, width: f32) {
        let shortcuts = Shortcuts::current(ui.ctx());
        let creating = self.pending.as_ref().is_some_and(|pending| pending.create);
        let current = self
            .directory
            .as_ref()
            .map(|directory| directory.path.as_path());
        let parent = current.and_then(Path::parent);
        let mut navigation = None;
        let mut submit_path = false;
        let mut refresh = false;
        ui.horizontal(|ui| {
            for (symbol, hint, index) in [
                (
                    "←",
                    language.text("Go back", "Zurück"),
                    self.history_index.checked_sub(1),
                ),
                (
                    "→",
                    language.text("Go forward", "Vorwärts"),
                    Some(self.history_index + 1),
                ),
            ] {
                let target =
                    index.and_then(|index| self.history.get(index).map(|path| (path, index)));
                if nav_button(ui, !creating && target.is_some(), symbol, hint)
                    && let Some((path, index)) = target
                {
                    navigation = Some((path.clone(), Some(index)));
                }
            }
            if nav_button(
                ui,
                !creating && parent.is_some(),
                "↑",
                language.text("Parent folder", "Übergeordneter Ordner"),
            ) && let Some(parent) = parent
            {
                navigation = Some((parent.to_owned(), None));
            }
            if nav_button(
                ui,
                !creating,
                "↻",
                language.text(
                    "Refresh folder and drives",
                    "Ordner und Laufwerke aktualisieren",
                ),
            ) {
                submit_path = true;
                refresh = true;
            }

            let filter_width = (width * 0.23).clamp(92.0, 184.0);
            let path_id = ui.make_persistent_id("folder-path");
            if !creating
                && ui.input_mut(|input| shortcuts.consume(input, Action::FocusFolderPath, false))
            {
                ui.memory_mut(|memory| memory.request_focus(path_id));
            }
            let path_label = language.text("Folder path", "Ordnerpfad");
            let response = ui
                .add_enabled(
                    !creating,
                    egui::TextEdit::singleline(&mut self.path)
                        .id(path_id)
                        .return_key(None)
                        .hint_text(path_label)
                        .vertical_align(egui::Align::Center)
                        .desired_width(
                            (ui.available_width() - filter_width - ui.spacing().item_spacing.x)
                                .max(56.0),
                        )
                        .min_size(egui::vec2(0.0, chrome::CONTROL_HEIGHT)),
                )
                .on_hover_text(shortcuts.hint(Action::FocusFolderPath, language, path_label));
            if !creating
                && response.has_focus()
                && ui.input_mut(|input| shortcuts.consume(input, Action::SubmitFolderPath, false))
            {
                response.surrender_focus();
                submit_path = true;
            }
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .hint_text(language.text("Filter folders", "Ordner filtern"))
                        .vertical_align(egui::Align::Center)
                        .desired_width(filter_width)
                        .min_size(egui::vec2(0.0, chrome::CONTROL_HEIGHT)),
                )
                .changed()
            {
                self.selected = None;
                self.reset_scroll = true;
            }
        });
        if submit_path {
            // Match the native path when the displayed spelling has not been edited.
            let typed = Path::new(&self.path);
            let path = match current {
                Some(current) if current.to_string_lossy() == self.path => current.to_owned(),
                Some(current) if !typed.has_root() && !typed.as_os_str().is_empty() => {
                    current.join(typed)
                }
                _ => typed.to_owned(),
            };
            self.request(path, None, false);
        } else if let Some((path, index)) = navigation {
            self.request(path, index, false);
        }
        if refresh {
            self.refresh_drives(ui.ctx());
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, language: Language, height: f32) {
        let current = self
            .directory
            .as_ref()
            .map(|directory| directory.path.as_path());
        let mut target = None;
        let creating = self.pending.as_ref().is_some_and(|pending| pending.create);
        ui.set_min_height(height);
        egui::ScrollArea::vertical()
            .id_salt("places")
            .max_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_enabled_ui(!creating, |ui| {
                    ui.weak(language.text("Locations", "Orte"));
                    if let Some(home) = &self.home
                        && entry_row(
                            ui,
                            language.text("Home", "Benutzerordner"),
                            EntryIcon::Home,
                            current == Some(home),
                            false,
                        )
                        .on_hover_text(home.to_string_lossy())
                        .clicked()
                    {
                        target = Some(home.clone());
                    }
                    if !self.drives.is_empty() {
                        ui.separator();
                        ui.weak(language.text("Drives", "Laufwerke"));
                        for drive in &self.drives {
                            let path = drive.path.as_path();
                            let label = path
                                .file_name()
                                .unwrap_or(path.as_os_str())
                                .to_string_lossy();
                            let hint =
                                format!("{} · {}", drive.kind.label(language), path.display());
                            if entry_row(
                                ui,
                                &label,
                                EntryIcon::Drive(drive.kind),
                                current == Some(path),
                                false,
                            )
                            .on_hover_text(hint)
                            .clicked()
                            {
                                target = Some(drive.path.clone());
                            }
                        }
                    }
                    if self.recent.iter().any(Option::is_some) {
                        ui.separator();
                        ui.weak(language.text("Recent", "Zuletzt verwendet"));
                        for (path, label) in self.recent.iter().zip([
                            language.text("Last source", "Letzte Quelle"),
                            language.text("Last destination", "Letztes Ziel"),
                        ]) {
                            if let Some(path) = path
                                && entry_row(
                                    ui,
                                    label,
                                    EntryIcon::Recent,
                                    current == Some(path),
                                    false,
                                )
                                .on_hover_text(path.to_string_lossy())
                                .clicked()
                            {
                                target = Some(path.clone());
                            }
                        }
                    }
                });
            });
        if let Some(path) = target {
            self.request(path, None, false);
        }
    }

    fn folder_list(&mut self, ui: &mut egui::Ui, language: Language, height: f32) {
        ui.set_min_height(height);
        if let Some(pending) = &self.pending {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.weak(if pending.create {
                    language.text("Creating folder…", "Ordner wird erstellt…")
                } else {
                    language.text("Loading folders…", "Ordner werden geladen…")
                });
            });
            return;
        }
        let Some(directory) = &self.directory else {
            return;
        };
        let filter = self.filter.trim().to_lowercase();
        let visible: Vec<_> = directory
            .folders
            .iter()
            .enumerate()
            .filter(|(_, folder)| folder.folded_name.contains(&filter))
            .collect();
        if visible.is_empty() {
            ui.weak(if filter.is_empty() {
                language.text("No subfolders", "Keine Unterordner")
            } else {
                language.text("No matching folders", "Keine passenden Ordner")
            });
            return;
        }
        let mut open = None;
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("folders")
            .max_height(height)
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.reset_scroll) {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show_rows(ui, ROW_HEIGHT, visible.len(), |ui, range| {
            for &(index, folder) in &visible[range] {
                let selected = self.selected == Some(index);
                let response = entry_row(ui, &folder.name, EntryIcon::Folder, selected, true)
                    .on_hover_text(&folder.name);
                if response.double_clicked() {
                    open = Some(folder.path.clone());
                } else if response.clicked() {
                    self.selected = Some(index);
                    self.path = directory.path.to_string_lossy().into_owned();
                    self.error = None;
                }
            }
        });
        if let Some(path) = open {
            self.request(path, None, false);
        }
    }

    fn create_row(&mut self, ui: &mut egui::Ui, language: Language) {
        let shortcuts = Shortcuts::current(ui.ctx());
        let can_create = self.current_directory().is_some();
        let Some(name) = &mut self.new_folder else {
            return;
        };
        let mut create = false;
        ui.horizontal(|ui| {
            let field = ui.add(
                egui::TextEdit::singleline(name)
                    .return_key(None)
                    .hint_text(language.text("New folder name", "Name des neuen Ordners"))
                    .vertical_align(egui::Align::Center)
                    .desired_width((ui.available_width() - 102.0).max(60.0))
                    .min_size(egui::vec2(0.0, chrome::CONTROL_HEIGHT)),
            );
            let valid = can_create && valid_folder_name(name);
            if field.has_focus()
                && ui.input_mut(|input| shortcuts.consume(input, Action::CreateFolder, false))
            {
                field.surrender_focus();
                create = valid;
            }
            create |= chrome::button(
                ui,
                valid,
                ButtonKind::Secondary,
                language.text("Create", "Erstellen"),
                94.0,
                "",
            )
            .clicked();
        });
        if create && let Some(directory) = &self.directory {
            let path = directory.path.join(name);
            self.new_folder = None;
            self.request(path, None, true);
        }
    }

    fn current_directory(&self) -> Option<&Directory> {
        self.directory.as_ref().filter(|directory| {
            self.pending.is_none() && self.path == directory.path.to_string_lossy()
        })
    }

    fn footer(&mut self, ui: &mut egui::Ui, language: Language, title: &str) -> Option<PathBuf> {
        let can_choose = self.current_directory().is_some();
        let mut choice = None;
        ui.horizontal(|ui| {
            if self.kind == FolderKind::Destination
                && chrome::button(
                    ui,
                    can_choose || self.new_folder.is_some(),
                    ButtonKind::Toggle(self.new_folder.is_some()),
                    language.text("New folder", "Neuer Ordner"),
                    108.0,
                    "",
                )
                .clicked()
            {
                self.new_folder = if self.new_folder.is_some() {
                    None
                } else {
                    Some(String::new())
                };
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if chrome::button(
                    ui,
                    can_choose && self.new_folder.is_none(),
                    ButtonKind::Primary,
                    title,
                    154.0,
                    "",
                )
                .clicked()
                {
                    choice = self.directory.as_ref().map(|directory| {
                        self.selected
                            .and_then(|index| directory.folders.get(index))
                            .map_or(&directory.path, |folder| &folder.path)
                            .clone()
                    });
                }
                if chrome::button(
                    ui,
                    true,
                    ButtonKind::Secondary,
                    language.text("Cancel", "Abbrechen"),
                    86.0,
                    "",
                )
                .clicked()
                {
                    ui.close();
                }
                if let Some((create, error)) = &self.error {
                    let message = if *create {
                        language.text(
                            "Could not create folder.",
                            "Ordner konnte nicht erstellt werden.",
                        )
                    } else {
                        language.text(
                            "Could not open folder.",
                            "Ordner konnte nicht geöffnet werden.",
                        )
                    };
                    let detail = format!("{message} {error}");
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&detail).color(ui.visuals().error_fg_color),
                        )
                        .truncate(),
                    )
                    .on_hover_text(detail);
                }
            });
        });
        choice
    }
}

fn nav_button(ui: &mut egui::Ui, enabled: bool, icon: &str, label: &str) -> bool {
    let direction = match icon {
        "←" => Some(egui::vec2(-1.0, 0.0)),
        "→" => Some(egui::vec2(1.0, 0.0)),
        "↑" => Some(egui::vec2(0.0, -1.0)),
        _ => None,
    };
    let response = chrome::button(
        ui,
        enabled,
        ButtonKind::Secondary,
        if direction.is_some() { "" } else { icon },
        32.0,
        label,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    if let Some(direction) = direction {
        let colors = chrome::palette(ui.ctx());
        let stroke = egui::Stroke::new(1.5_f32, if enabled { colors.text } else { colors.muted });
        let center = response.rect.center();
        let tip = center + direction * 5.0;
        let wing = center + direction;
        let across = direction.rot90() * 4.0;
        ui.painter()
            .line_segment([center - direction * 5.0, tip], stroke);
        ui.painter().add(egui::Shape::line(
            vec![wing - across, tip, wing + across],
            stroke,
        ));
    }
    response.clicked()
}

fn entry_row(
    ui: &mut egui::Ui,
    label: &str,
    icon: EntryIcon,
    selected: bool,
    chevron: bool,
) -> egui::Response {
    let icon_id = egui::Id::new("folder-picker-entry-icon");
    let space = egui::Atom::custom(icon_id, egui::Vec2::splat(14.0));
    let button = if chevron {
        egui::Button::selectable(selected, (space, label)).right_text("›")
    } else {
        egui::Button::selectable(selected, (space, label, egui::Atom::grow()))
    };
    ui.add_sized([ui.available_width(), ROW_HEIGHT], |ui: &mut egui::Ui| {
        let rendered = button.truncate().small().atom_ui(ui);
        if let Some(rect) = rendered.rect(icon_id) {
            paint_entry_icon(ui, rect.min, icon, selected);
        }
        rendered.response
    })
}

fn paint_entry_icon(ui: &egui::Ui, origin: egui::Pos2, icon: EntryIcon, selected: bool) {
    let colors = chrome::palette(ui.ctx());
    let accent =
        ui.is_enabled() && (selected || matches!(icon, EntryIcon::Drive(DriveKind::Removable)));
    let stroke = egui::Stroke::new(1.25_f32, if accent { colors.accent } else { colors.muted });
    let point = |(x, y)| origin + egui::vec2(x, y);
    let painter = ui.painter();
    let line = |points: &[(f32, f32)]| {
        painter.add(egui::Shape::line(
            points.iter().copied().map(point).collect(),
            stroke,
        ));
    };
    let box_outline = |min, max, radius: u8| {
        painter.rect_stroke(
            egui::Rect::from_min_max(point(min), point(max)),
            radius,
            stroke,
            egui::StrokeKind::Middle,
        );
    };
    match icon {
        EntryIcon::Home => {
            line(&[(0.5, 6.5), (7.0, 1.0), (13.5, 6.5)]);
            line(&[
                (2.0, 5.5),
                (2.0, 12.5),
                (5.5, 12.5),
                (5.5, 8.5),
                (8.5, 8.5),
                (8.5, 12.5),
                (12.0, 12.5),
                (12.0, 5.5),
            ]);
        }
        EntryIcon::Drive(DriveKind::Local) => {
            box_outline((0.5, 2.5), (13.5, 11.5), 2);
            line(&[(1.0, 7.0), (13.0, 7.0)]);
            painter.circle_filled(point((10.5, 9.25)), 0.85, stroke.color);
        }
        EntryIcon::Drive(DriveKind::Removable) => {
            line(&[
                (2.5, 0.75),
                (8.5, 0.75),
                (11.5, 3.75),
                (11.5, 13.25),
                (2.5, 13.25),
                (2.5, 0.75),
            ]);
            for x in [5.0, 7.0, 9.0] {
                line(&[(x, 4.0), (x, 6.5)]);
            }
        }
        EntryIcon::Drive(DriveKind::Network) => {
            box_outline((4.75, 0.75), (9.25, 4.25), 1);
            box_outline((0.5, 9.75), (5.0, 13.25), 1);
            box_outline((9.0, 9.75), (13.5, 13.25), 1);
            line(&[(7.0, 4.25), (7.0, 7.0)]);
            line(&[(2.75, 9.75), (2.75, 7.0), (11.25, 7.0), (11.25, 9.75)]);
        }
        EntryIcon::Drive(DriveKind::Optical) => {
            painter.circle_stroke(point((7.0, 7.0)), 6.0, stroke);
            painter.circle_stroke(point((7.0, 7.0)), 1.8, stroke);
        }
        EntryIcon::Recent => {
            painter.circle_stroke(point((7.0, 7.0)), 6.0, stroke);
            line(&[(7.0, 3.75), (7.0, 7.0), (9.5, 8.5)]);
        }
        EntryIcon::Folder => {
            line(&[
                (0.5, 1.5),
                (5.0, 1.5),
                (7.0, 3.5),
                (13.5, 3.5),
                (13.5, 12.5),
                (0.5, 12.5),
                (0.5, 1.5),
            ]);
        }
    }
}

fn valid_folder_name(name: &str) -> bool {
    matches!(Path::new(name).components().next(), Some(Component::Normal(part)) if part == OsStr::new(name))
}

fn browse(requests: Receiver<Request>, replies: Sender<Reply>, ctx: egui::Context) {
    while let Ok(mut request) = requests.recv() {
        // Keep only the latest navigation if the user moved on during a slow listing.
        while let Ok(newer) = requests.try_recv() {
            request = newer;
        }
        let result = read_directory(&request.path, request.create);
        if replies
            .send(Reply {
                sequence: request.sequence,
                result,
            })
            .is_err()
        {
            break;
        }
        ctx.request_repaint();
    }
}

fn read_directory(path: &Path, create: bool) -> io::Result<Directory> {
    let path = std::path::absolute(path)?;
    if create {
        fs::create_dir(&path)?;
    }
    let mut folders: Vec<_> = fs::read_dir(&path)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let kind = entry.file_type().ok()?;
            let path = entry.path();
            if !kind.is_dir() && !(kind.is_symlink() && path.is_dir()) {
                return None;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let folded_name = name.to_lowercase();
            Some(Folder {
                path,
                name,
                folded_name,
            })
        })
        .collect();
    folders.sort_unstable_by(|a, b| {
        a.folded_name
            .cmp(&b.folded_name)
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(Directory { path, folders })
}

#[cfg(windows)]
fn drives() -> Vec<Drive> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    use windows_sys::Win32::System::WindowsProgramming::{
        DRIVE_CDROM, DRIVE_REMOTE, DRIVE_REMOVABLE,
    };

    // GetLogicalDrives takes no pointers and returns a drive-letter bitmask.
    let mask = unsafe { GetLogicalDrives() };
    (b'A'..=b'Z')
        .filter(|letter| mask & (1 << (letter - b'A')) != 0)
        .map(|letter| {
            let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
            // The root is a NUL-terminated drive letter with a trailing backslash.
            let kind = match unsafe { GetDriveTypeW(root.as_ptr()) } {
                DRIVE_REMOVABLE => DriveKind::Removable,
                DRIVE_REMOTE => DriveKind::Network,
                DRIVE_CDROM => DriveKind::Optical,
                _ => DriveKind::Local,
            };
            Drive {
                path: PathBuf::from(format!("{}:\\", char::from(letter))),
                kind,
            }
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn drives() -> Vec<Drive> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let mut drives = vec![Drive {
        path: PathBuf::from("/"),
        kind: DriveKind::Local,
    }];
    if let Ok(mounts) = fs::read("/proc/self/mountinfo") {
        for line in mounts.split(|&byte| byte == b'\n') {
            let mut fields = line.split(|&byte| byte == b' ');
            let Some(mount) = fields.nth(4) else { continue };
            let mut filesystem = fields.skip_while(|&field| field != b"-").skip(1);
            let filesystem_type = filesystem.next().unwrap_or_default();
            let device = filesystem.next().unwrap_or_default();
            if !device.starts_with(b"/dev/")
                && ![b"/media/".as_slice(), b"/run/media/", b"/mnt/"]
                    .iter()
                    .any(|prefix| mount.starts_with(prefix))
            {
                continue;
            }
            let mut path = Vec::new();
            let mut bytes = mount.iter().copied();
            while let Some(byte) = bytes.next() {
                if byte == b'\\' {
                    let digits: Vec<_> = bytes.by_ref().take(3).collect();
                    if let Ok(octal) = std::str::from_utf8(&digits)
                        && let Ok(decoded) = u8::from_str_radix(octal, 8)
                    {
                        path.push(decoded);
                    }
                } else {
                    path.push(byte);
                }
            }
            let kind = match filesystem_type {
                b"nfs" | b"nfs4" | b"cifs" | b"smb3" | b"fuse.sshfs" => DriveKind::Network,
                _ if device.starts_with(b"/dev/mmcblk") => DriveKind::Removable,
                _ if device.starts_with(b"/dev/sr") => DriveKind::Optical,
                _ => DriveKind::Local,
            };
            drives.push(Drive {
                path: OsString::from_vec(path).into(),
                kind,
            });
        }
    }
    drives.sort_unstable_by(|first, second| first.path.cmp(&second.path));
    drives.dedup_by(|first, second| first.path == second.path);
    drives
}

#[cfg(target_os = "macos")]
fn drives() -> Vec<Drive> {
    let mut drives = vec![Drive {
        path: PathBuf::from("/"),
        kind: DriveKind::Local,
    }];
    if let Ok(entries) = fs::read_dir("/Volumes") {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                drives.push(Drive {
                    path: entry.path(),
                    kind: DriveKind::Local,
                });
            }
        }
    }
    drives.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    drives
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_for_listing(dialog: &mut Dialog) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while dialog.pending.is_some() && Instant::now() < deadline {
            dialog.poll();
            thread::sleep(Duration::from_millis(1));
        }
        assert!(dialog.pending.is_none(), "directory listing did not finish");
    }

    #[test]
    fn drive_availability_accepts_empty_directories_and_rejects_unopenable_paths() {
        let temp = tempfile::tempdir().unwrap();
        let empty = temp.path().join("empty");
        let file = temp.path().join("file");
        fs::create_dir(&empty).unwrap();
        fs::write(&file, []).unwrap();

        let openable = |path| {
            Drive {
                path,
                kind: DriveKind::Removable,
            }
            .is_openable()
        };
        assert!(openable(empty));
        assert!(!openable(file));
        assert!(!openable(temp.path().join("missing")));
    }

    #[test]
    fn latest_navigation_wins_and_unreadable_paths_do_not_replace_history() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let first = root.join("Alpha");
        let second = root.join("bravo");
        fs::create_dir(&second).unwrap();
        fs::create_dir(&first).unwrap();
        fs::write(root.join("photo.jpg"), []).unwrap();
        let ctx = egui::Context::default();
        let mut dialog = Dialog::new(&ctx, FolderKind::Source, Some(root), None, None).unwrap();
        wait_for_listing(&mut dialog);
        let folders = &dialog.current_directory().unwrap().folders;
        assert_eq!(
            folders
                .iter()
                .map(|folder| folder.name.as_str())
                .collect::<Vec<_>>(),
            ["Alpha", "bravo"]
        );

        dialog.request(first, None, false);
        dialog.request(second.clone(), None, false);
        wait_for_listing(&mut dialog);
        assert_eq!(dialog.current_directory().unwrap().path, second);
        assert_eq!(dialog.history, [root.to_owned(), second.clone()]);

        dialog.request(root.join("photo.jpg"), None, false);
        wait_for_listing(&mut dialog);
        assert!(dialog.error.is_some());
        assert!(dialog.current_directory().is_none());
        assert_eq!(dialog.history, [root.to_owned(), second.clone()]);

        dialog.request(root.to_owned(), Some(0), false);
        wait_for_listing(&mut dialog);
        assert_eq!(dialog.current_directory().unwrap().path, root);
        assert_eq!(dialog.history, [root.to_owned(), second]);
        assert_eq!(dialog.history_index, 0);
    }

    #[test]
    fn creating_a_destination_child_keeps_existing_directories_and_enters_the_new_one() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let destination = root.join("Bilder 01");
        assert!(valid_folder_name("Bilder 01"));
        for invalid in ["", ".", "..", "../other", "parent/child", "folder/"] {
            assert!(!valid_folder_name(invalid));
        }

        let ctx = egui::Context::default();
        let mut dialog =
            Dialog::new(&ctx, FolderKind::Destination, Some(root), None, None).unwrap();
        wait_for_listing(&mut dialog);
        dialog.request(destination.clone(), None, true);
        wait_for_listing(&mut dialog);
        assert_eq!(dialog.current_directory().unwrap().path, destination);
        assert!(destination.is_dir());
        assert!(read_directory(&destination, true).is_err());
        assert!(destination.is_dir());
    }

    #[test]
    fn the_folder_list_stays_vertical_and_fits_the_minimum_window() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("Alpha")).unwrap();
        fs::create_dir(temp.path().join("Bravo")).unwrap();
        let ctx = egui::Context::default();
        chrome::install(&ctx);
        let mut dialog =
            Dialog::new(&ctx, FolderKind::Destination, Some(temp.path()), None, None).unwrap();
        wait_for_listing(&mut dialog);
        dialog.new_folder = Some(String::new());
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(520.0, 360.0));
        let mut render = || {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| {
                    dialog.show(ctx, Language::German);
                },
            )
        };
        render();
        let output = render();
        let position = |label| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == label => {
                        Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {label}"))
        };
        let first = position("Alpha");
        let second = position("Bravo");
        assert_eq!(first.left(), second.left());
        assert!(first.bottom() < second.top());
        for label in [
            "Benutzerordner",
            "Alpha",
            "Bravo",
            "Abbrechen",
            "Erstellen",
            "Importziel wählen",
        ] {
            assert!(
                screen.contains_rect(position(label)),
                "{label} is outside the window"
            );
        }
    }
}
