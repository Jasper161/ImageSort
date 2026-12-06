use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use eframe::egui;

use crate::import::{Folder, Job, State};
use crate::language::Language;
use crate::shortcuts::{Action, Shortcuts};
use crate::source_io::SourceAccess;
use crate::ui::{self as chrome, ButtonKind};
use crate::workers::Workers;

use super::session::{ReviewAction, Session};

struct Destination {
    folder: Folder,
    count: usize,
}

struct GalleryView {
    session: Session,
    loaded: HashSet<String>,
    large: bool,
    center_selection: bool,
}

impl GalleryView {
    fn back_to_grid(&mut self) {
        self.session.leave_gallery_photo();
        self.large = false;
        self.center_selection = true;
    }

    fn show(&mut self, ctx: &egui::Context, controls: bool) -> Option<ReviewAction> {
        let shortcuts = Shortcuts::current(ctx);
        if self.large
            && controls
            && !egui::Popup::is_any_open(ctx)
            && ctx.input_mut(|input| {
                input.viewport().fullscreen != Some(true)
                    && shortcuts.consume(input, Action::GalleryBack, false)
            })
        {
            self.back_to_grid();
            ctx.request_repaint();
        }
        if self.large {
            return self.session.show(ctx, controls, false, None);
        }
        let (open, action) = self.session.show_gallery_grid(
            ctx,
            controls,
            std::mem::take(&mut self.center_selection),
        );
        self.large = open;
        action
    }
}

#[derive(Default)]
pub(super) struct Gallery {
    destinations: Vec<Destination>,
    known_imports: Option<usize>,
    selected: usize,
    view: Option<GalleryView>,
    error: Option<String>,
}

impl Gallery {
    pub(super) fn show_grid_toggle(&mut self, ui: &mut egui::Ui, controls: bool) {
        let grid = self.view.as_ref().is_none_or(|view| !view.large);
        let enabled = controls
            && self
                .view
                .as_ref()
                .is_some_and(|view| view.large || view.session.current().is_some());
        if chrome::grid_toggle(ui, enabled, grid)
            && let Some(view) = &mut self.view
        {
            if view.large {
                view.back_to_grid();
            } else if let Some(photo) = view.session.current() {
                view.session.go_to(photo.0);
                view.large = true;
            }
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn invalidate_import(&mut self, id: &str) {
        self.known_imports = None;
        if self
            .view
            .as_ref()
            .is_some_and(|view| view.loaded.contains(id))
        {
            self.view = None;
            self.error = None;
        }
    }

    pub(super) fn poll(&mut self, ctx: &egui::Context) {
        if let Some(view) = &mut self.view {
            view.session.poll(ctx);
        }
    }

    pub(super) fn suspend(&mut self) {
        if let Some(view) = &mut self.view {
            if view.large {
                view.back_to_grid();
            } else {
                view.session.suspend_browsing();
            }
        }
    }

    pub(super) fn set_ram_saving(&mut self, enabled: bool) {
        if let Some(view) = &mut self.view {
            view.session.set_ram_saving(enabled);
        }
    }

    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        controls: bool,
        jobs: &[Job],
        imported: usize,
        preferred: Option<&Folder>,
        ram_saving: bool,
    ) -> Option<ReviewAction> {
        let colors = chrome::palette(ctx);
        let language = Language::current(ctx);
        self.update_destinations(jobs, imported, preferred);
        if !self.destinations.is_empty() {
            self.show_destination(ctx, language, controls);
            if self.error.is_none()
                && let Err(error) = self.load_new_imports(ctx, jobs, ram_saving)
            {
                self.error = Some(error.to_string());
                ctx.request_repaint();
            }
        }

        if let Some(view) = &mut self.view {
            return view.show(ctx, controls);
        }
        egui::CentralPanel::default()
            .frame(chrome::panel(colors.viewer, 12, 12))
            .show(ctx, |ui| {
                ui.centered_and_justified(|ui| {
                    if let Some(error) = &self.error {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    } else if preferred.is_none() {
                        ui.weak(language.text(
                            "Choose a destination folder to see imported photos.",
                            "Wähle einen Zielordner, um importierte Fotos zu sehen.",
                        ));
                    } else {
                        ui.weak(language.text(
                            "Finished imports will appear here.",
                            "Fertig importierte Fotos erscheinen hier.",
                        ));
                    }
                });
            });
        None
    }

    fn update_destinations(&mut self, jobs: &[Job], imported: usize, preferred: Option<&Folder>) {
        let Some(preferred) = preferred else {
            *self = Self::default();
            return;
        };
        if self.known_imports == Some(imported) {
            return;
        }
        self.known_imports = Some(imported);
        let previous = self
            .destinations
            .get(self.selected)
            .map(|entry| entry.folder.clone());
        let mut grouped = HashMap::new();
        for job in jobs.iter().filter(|job| job.state == State::Imported) {
            let entry = grouped
                .entry((&job.destination.path, job.destination.identity))
                .or_insert_with(|| Destination {
                    folder: job.destination.clone(),
                    count: 0,
                });
            entry.count += 1;
        }
        self.destinations = grouped.into_values().collect();
        self.destinations.sort_unstable_by(|a, b| {
            a.folder
                .path
                .cmp(&b.folder.path)
                .then_with(|| a.folder.identity.0.cmp(&b.folder.identity.0))
                .then_with(|| a.folder.identity.1.cmp(&b.folder.identity.1))
        });
        let position = |folder: &Folder| {
            self.destinations
                .iter()
                .position(|entry| same_destination(&entry.folder, folder))
        };
        if let Some(selected) = previous.as_ref().and_then(position) {
            self.selected = selected;
        } else {
            self.selected = position(preferred).unwrap_or(0);
            self.view = None;
            self.error = None;
        }
    }

    fn show_destination(&mut self, ctx: &egui::Context, language: Language, controls: bool) {
        let colors = chrome::palette(ctx);
        let previous = self.selected;
        let mut refresh = false;
        let mut back = false;
        egui::TopBottomPanel::top("imported-destination")
            .frame(chrome::panel(colors.panel, 14, 4))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if self.view.as_ref().is_some_and(|view| view.large) {
                        back = chrome::button(
                            ui,
                            controls,
                            ButtonKind::Secondary,
                            language.text("Back to grid", "Zurück zum Raster"),
                            0.0,
                            &Shortcuts::current(ctx).hint(
                                Action::GalleryBack,
                                language,
                                Action::GalleryBack.label(language),
                            ),
                        )
                        .clicked();
                    }
                    ui.weak(language.text("Destination folder", "Zielordner"));
                    let selected = &self.destinations[self.selected];
                    let path = selected.folder.path.to_string_lossy();
                    let refresh_label = language.text("Refresh", "Aktualisieren");
                    let path_width = (ui.available_width() - 135.0).clamp(72.0, 600.0);
                    if self.destinations.len() == 1 {
                        ui.add_sized(
                            [path_width, chrome::CONTROL_HEIGHT],
                            egui::Label::new(path.as_ref()).truncate(),
                        )
                        .on_hover_text(path.as_ref());
                    } else {
                        ui.add_enabled_ui(controls, |ui| {
                            egui::ComboBox::from_id_salt("import-gallery-destination")
                                .width(path_width)
                                .selected_text(path.as_ref())
                                .truncate()
                                .show_ui(ui, |ui| {
                                    for (index, destination) in self.destinations.iter().enumerate()
                                    {
                                        ui.selectable_value(
                                            &mut self.selected,
                                            index,
                                            destination.folder.path.to_string_lossy(),
                                        );
                                    }
                                });
                        })
                        .response
                        .on_hover_text(path.as_ref());
                    }
                    refresh =
                        chrome::button(ui, controls, ButtonKind::Secondary, refresh_label, 0.0, "")
                            .clicked();
                });
                if self.view.is_some()
                    && let Some(error) = &self.error
                {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
            });
        if refresh || self.selected != previous {
            self.view = None;
            self.error = None;
        } else if back && let Some(view) = &mut self.view {
            view.back_to_grid();
            ctx.request_repaint();
        }
    }

    fn load_new_imports(
        &mut self,
        ctx: &egui::Context,
        jobs: &[Job],
        ram_saving: bool,
    ) -> std::io::Result<()> {
        let destination = &self.destinations[self.selected];
        if let Some(view) = &self.view
            && (view.session.scanning() || view.loaded.len() == destination.count)
        {
            return Ok(());
        }
        if self.view.is_none() {
            let folder = &destination.folder;
            let workers = Workers::start_bound(
                folder.path.clone(),
                Some(folder.identity),
                ctx.clone(),
                None,
                Arc::new(SourceAccess::default()),
                false,
            )?;
            let mut session = Session::new_gallery(folder.path.clone(), workers);
            session.set_ram_saving(ram_saving);
            self.view = Some(GalleryView {
                session,
                loaded: HashSet::new(),
                large: false,
                center_selection: false,
            });
        }
        let view = self.view.as_mut().expect("gallery viewer");
        let pending: Vec<_> = jobs
            .iter()
            .filter(|job| {
                job.state == State::Imported
                    && same_destination(&job.destination, &destination.folder)
                    && !view.loaded.contains(&job.id)
            })
            .cloned()
            .collect();
        if !pending.is_empty() {
            let ids: Vec<_> = pending.iter().map(|job| job.id.clone()).collect();
            view.session
                .load_imports(destination.folder.clone(), pending, ctx)?;
            view.loaded.extend(ids);
        }
        Ok(())
    }
}

fn same_destination(left: &Folder, right: &Folder) -> bool {
    left.path == right.path && left.identity == right.identity
}

#[test]
fn the_gallery_groups_completed_imports_and_keeps_the_selected_destination() {
    use std::fs;

    let temp = tempfile::tempdir().unwrap();
    let folder = |name: &str| {
        let path = temp.path().join(name);
        fs::create_dir(&path).unwrap();
        Folder::read(&path).unwrap()
    };
    let a = folder("a");
    let b = folder("b");
    let pending = folder("pending");
    let job = |folder: &Folder, state| Job {
        id: String::new(),
        source: folder.clone(),
        destination: folder.clone(),
        members: Vec::new(),
        attempt: 0,
        state,
        error: None,
        disk_full: false,
    };
    let mut gallery = Gallery::default();
    let mut jobs = vec![job(&b, State::Imported), job(&pending, State::Pending)];
    gallery.update_destinations(&jobs, 1, None);
    assert!(gallery.destinations.is_empty());
    gallery.update_destinations(&jobs, 1, Some(&pending));
    assert_eq!(gallery.destinations.len(), 1);
    assert!(same_destination(
        &gallery.destinations[gallery.selected].folder,
        &b
    ));
    jobs.extend([job(&a, State::Imported), job(&b, State::Imported)]);
    gallery.update_destinations(&jobs, 3, Some(&a));
    assert_eq!(gallery.destinations.len(), 2);
    assert!(same_destination(
        &gallery.destinations[gallery.selected].folder,
        &b
    ));
    assert_eq!(gallery.destinations[gallery.selected].count, 2);
    gallery.update_destinations(&jobs, 3, None);
    assert!(gallery.destinations.is_empty());
    gallery.update_destinations(&jobs, 3, Some(&a));
    assert!(same_destination(
        &gallery.destinations[gallery.selected].folder,
        &a
    ));
}
