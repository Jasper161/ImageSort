use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, TryRecvError, bounded};
use eframe::egui::{self, Rect, Sense};

use crate::import::{
    Command, Event, Folder, FolderKind, Importer, Job, Progress, Review, ReviewWrite, Settings,
    State, UNDO_FOLDER,
};
use crate::language::Language;
use crate::preview_disk::DiskCache;
use crate::shortcuts::Action;
#[cfg(test)]
use crate::source::FileIdentity;
use crate::source_io::SourceAccess;
use crate::ui::{self as chrome, ButtonKind};
use crate::workers::Workers;

mod folder_drop;
mod folder_picker;
mod gallery;
mod photo_actions;
mod session;
mod settings;
mod title_bar;
mod welcome;

use self::gallery::Gallery;
use self::photo_actions::PhotoTask;
use self::session::{ReviewAction, Session};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Review,
    Imported,
}

#[derive(Default)]
struct TransferCounts {
    imported: usize,
    deferred: usize,
    pending: usize,
    copying: usize,
    attention: usize,
}

impl TransferCounts {
    fn count_mut(&mut self, state: State) -> &mut usize {
        match state {
            State::Imported => &mut self.imported,
            State::Deferred => &mut self.deferred,
            State::Pending | State::Undoing => &mut self.pending,
            State::Copying => &mut self.copying,
            State::SourceConflict
            | State::NeedsAttention
            | State::WaitingForSource
            | State::UndoConflict => &mut self.attention,
        }
    }
}

#[derive(Default)]
struct Transfers {
    // Sorted as before by journal key, with direct indexing for the scroll area.
    jobs: Vec<Job>,
    counts: TransferCounts,
    needs_originals: HashMap<u64, usize>,
}

impl Transfers {
    fn initial(mut jobs: Vec<Job>) -> Self {
        let mut counts = TransferCounts::default();
        let mut needs_originals = HashMap::new();
        for job in &jobs {
            *counts.count_mut(job.state) += 1;
            if job.needs_source() {
                *needs_originals.entry(job.source.identity.0).or_default() += 1;
            }
        }
        jobs.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        Self {
            jobs,
            counts,
            needs_originals,
        }
    }

    fn find(&self, id: &str) -> Result<usize, usize> {
        self.jobs.binary_search_by(|job| job.id.as_str().cmp(id))
    }

    fn update(&mut self, job: Job) {
        *self.counts.count_mut(job.state) += 1;
        if job.needs_source() {
            *self
                .needs_originals
                .entry(job.source.identity.0)
                .or_default() += 1;
        }
        match self.find(&job.id) {
            Ok(index) => {
                let previous = std::mem::replace(&mut self.jobs[index], job);
                self.subtract(&previous);
            }
            Err(index) => {
                self.jobs.insert(index, job);
            }
        }
    }

    fn subtract(&mut self, job: &Job) {
        *self.counts.count_mut(job.state) -= 1;
        if job.needs_source()
            && let Some(count) = self.needs_originals.get_mut(&job.source.identity.0)
        {
            *count -= 1;
        }
    }

    fn remove(&mut self, id: &str) -> Option<Job> {
        let job = self.jobs.remove(self.find(id).ok()?);
        self.subtract(&job);
        Some(job)
    }
}

pub struct ImageSort {
    maximize_on_start: bool,
    window_size: Option<[u32; 2]>,
    startup: welcome::Startup,
    settings: Settings,
    ram_saving: bool,
    settings_pending: bool,
    settings_dialog: Option<settings::Dialog>,
    undo_confirm: Option<String>,
    logo: egui::TextureHandle,
    picker: Option<folder_picker::Dialog>,
    folder_drop: folder_drop::FolderDrop,
    photo_task: Option<PhotoTask>,
    validating: bool,
    pending_folder: Option<(FolderKind, PathBuf)>,
    review_write: Option<PendingReviewWrite>,
    session: Option<Session>,
    tab: Tab,
    gallery: Gallery,
    disk_cache: Option<Arc<DiskCache>>,
    error: Option<String>,
    importer: Option<Importer>,
    source: Option<Folder>,
    source_paused: bool,
    release_ready: bool,
    closing: Option<Instant>,
    close_barrier: Option<Receiver<()>>,
    close_ready: bool,
    destination: Option<Folder>,
    last_destination: Option<PathBuf>,
    transfers: Transfers,
    progress: Option<Progress>,
    queue_open: bool,
    sequence: u64,
}

struct PendingReviewWrite {
    write: Arc<ReviewWrite>,
    ack: Option<Receiver<Result<(), String>>>,
    retry_at: Instant,
}

impl ImageSort {
    pub fn new(ctx: &egui::Context, icon: &egui::IconData) -> Self {
        chrome::install(ctx);
        let logo = ctx.load_texture(
            "ImageSort logo",
            egui::ColorImage::from_rgba_unmultiplied(
                [icon.width as usize, icon.height as usize],
                &icon.rgba,
            ),
            egui::TextureOptions::LINEAR,
        );
        let (importer, error) = match Importer::start(ctx.clone()) {
            Ok(importer) => (Some(importer), None),
            Err(error) => (None, Some(error.to_string())),
        };
        let fallback = importer.is_none();
        let mut app = Self {
            maximize_on_start: fallback,
            window_size: None,
            startup: welcome::Startup::Restoring,
            settings: Settings::default(),
            ram_saving: crate::memory::default_ram_saving(),
            settings_pending: false,
            settings_dialog: None,
            undo_confirm: None,
            logo,
            picker: None,
            folder_drop: folder_drop::FolderDrop::default(),
            photo_task: None,
            validating: false,
            pending_folder: None,
            review_write: None,
            session: None,
            tab: Tab::Review,
            gallery: Gallery::default(),
            disk_cache: if fallback {
                DiskCache::start_default(Default::default())
            } else {
                None
            },
            error,
            importer,
            source: None,
            source_paused: false,
            release_ready: false,
            closing: None,
            close_barrier: None,
            close_ready: false,
            destination: None,
            last_destination: None,
            transfers: Transfers::default(),
            progress: None,
            queue_open: false,
            sequence: 0,
        };
        app.validating = app.send(Command::RestoreSource);
        if !app.validating {
            app.startup.restored(false, false);
        }
        app
    }

    fn pick_source(&mut self, ctx: &egui::Context) {
        let kind = if self.session.as_ref().is_some_and(Session::connected) {
            FolderKind::SwitchSource
        } else if self.session.is_some() && self.importer.is_some() {
            FolderKind::ReconnectSource
        } else {
            FolderKind::Source
        };
        self.pick_folder(kind, ctx);
    }

    fn pick_folder(&mut self, kind: FolderKind, ctx: &egui::Context) {
        let source = self.session.as_ref();
        let initial = match kind {
            FolderKind::Destination => self
                .destination
                .as_ref()
                .map(|folder| folder.path.as_path()),
            FolderKind::Source | FolderKind::SwitchSource => source
                .filter(|session| session.connected())
                .map(Session::path),
            FolderKind::ReconnectSource | FolderKind::NewSource => None,
        };
        match folder_picker::Dialog::new(
            ctx,
            kind,
            initial,
            source.map(Session::path),
            self.last_destination.as_deref(),
        ) {
            Ok(dialog) => self.picker = Some(dialog),
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    fn poll_photo_task(&mut self, ctx: &egui::Context) {
        let Some(task) = &self.photo_task else { return };
        match task.result.try_recv() {
            Ok(Ok(Some(image))) => ctx.copy_image(image),
            Ok(Ok(None)) => (),
            Ok(Err(error)) => self.error = Some(error),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.error = Some(
                    self.settings
                        .language
                        .text(
                            "The file action was interrupted.",
                            "Die Dateiaktion wurde unterbrochen.",
                        )
                        .into(),
                )
            }
        }
        self.photo_task = None;
    }

    fn choose_folder(&mut self, kind: FolderKind, path: PathBuf, ctx: &egui::Context) {
        self.flush_review(ctx, true);
        if self.review_pending() {
            self.pending_folder = Some((kind, path));
            return;
        }
        self.open_folder(kind, path, ctx);
    }

    fn open_folder(&mut self, kind: FolderKind, path: PathBuf, ctx: &egui::Context) {
        if self.importer.is_none() && matches!(kind, FolderKind::Source | FolderKind::SwitchSource)
        {
            if kind == FolderKind::SwitchSource
                && self
                    .session
                    .as_ref()
                    .is_some_and(|session| session.connected() && session.path() == path)
            {
                return;
            }
            match Workers::start_bound(
                path.clone(),
                None,
                ctx.clone(),
                self.disk_cache.clone(),
                Arc::new(SourceAccess::default()),
                true,
            ) {
                Ok(workers) => {
                    let mut session = Session::new(path, workers);
                    session.set_ram_saving(self.ram_saving);
                    self.session = Some(session);
                }
                Err(error) => self.error = Some(error.to_string()),
            }
        } else if self.send(Command::Folder(kind, path)) {
            self.validating = true;
            self.error = None;
        }
    }

    fn open_review(
        &mut self,
        review: Review,
        access: Option<Arc<SourceAccess>>,
        ctx: &egui::Context,
    ) {
        let scanning = access.is_some();
        let access = access.unwrap_or_else(|| {
            let access = Arc::new(SourceAccess::default());
            access.stop();
            access
        });
        let folder = review.folder.clone();
        match Workers::start_bound(
            folder.path.clone(),
            Some(folder.identity),
            ctx.clone(),
            self.disk_cache.clone(),
            access,
            scanning,
        ) {
            Ok(workers) => {
                let mut session = Session::restore(review, workers, scanning);
                session.set_ram_saving(self.ram_saving);
                self.session = Some(session);
                self.source = Some(folder);
            }
            Err(error) => {
                self.error = Some(format!(
                    "{} {error}",
                    self.settings.language.text(
                        "Could not start source workers.",
                        "Die Hintergrundprozesse für die Quelle konnten nicht gestartet werden."
                    )
                ))
            }
        }
    }

    fn flush_review(&mut self, ctx: &egui::Context, flush_progress: bool) {
        let (Some(session), Some(importer)) = (&mut self.session, &self.importer) else {
            return;
        };
        let now = Instant::now();
        if let Some(pending) = &mut self.review_write
            && let Some(ack) = &pending.ack
        {
            match ack.try_recv() {
                Ok(Ok(())) => {
                    session.catalog_saving = false;
                    self.review_write = None;
                }
                Err(TryRecvError::Empty) => return,
                result => {
                    let error = match result {
                        Ok(Err(error)) => error,
                        _ => "Import worker disconnected".into(),
                    };
                    let message = self.settings.language.text(
                        "Could not save the review session.",
                        "Die Sichtung konnte nicht gespeichert werden.",
                    );
                    self.error = Some(format!("{message} {error}"));
                    pending.ack = None;
                    pending.retry_at = now + Duration::from_secs(1);
                    self.pending_folder = None;
                }
            }
        }
        if self.review_write.is_none() {
            let write = if let Some(catalog) = session.catalog_command() {
                session.catalog_saving = true;
                catalog
            } else if let Some(progress) = session.take_progress(ctx, flush_progress) {
                progress
            } else {
                return;
            };
            self.review_write = Some(PendingReviewWrite {
                write: Arc::new(write),
                ack: None,
                retry_at: now,
            });
        }
        let pending = self.review_write.as_mut().expect("pending review write");
        if now < pending.retry_at {
            ctx.request_repaint_after(pending.retry_at - now);
            return;
        }
        let (send, receive) = bounded(1);
        match importer
            .commands
            .try_send(Command::SaveReview(pending.write.clone(), send))
        {
            Ok(()) => pending.ack = Some(receive),
            Err(error) => {
                pending.retry_at = now + Duration::from_millis(100);
                if error.is_disconnected() {
                    self.error = Some(
                        self.settings
                            .language
                            .text(
                                "Review storage is unavailable.",
                                "Der Sichtungsspeicher ist nicht verfügbar.",
                            )
                            .into(),
                    );
                    self.pending_folder = None;
                }
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
    }

    fn review_pending(&self) -> bool {
        self.importer.is_some()
            && (self.review_write.is_some()
                || self
                    .session
                    .as_ref()
                    .is_some_and(Session::has_pending_writes))
    }

    fn send(&mut self, command: Command) -> bool {
        let Some(importer) = &self.importer else {
            return false;
        };
        match importer.commands.try_send(command) {
            Ok(()) => true,
            Err(error) => {
                self.error = Some(if error.is_full() {
                    self.settings
                        .language
                        .text(
                            "The import command queue is busy. Try again.",
                            "Die Warteschlange ist ausgelastet. Versuche es erneut.",
                        )
                        .into()
                } else {
                    self.settings
                        .language
                        .text(
                            "The import journal is unavailable.",
                            "Das Importjournal ist nicht verfügbar.",
                        )
                        .into()
                });
                false
            }
        }
    }

    fn finish_close(&mut self, ctx: &egui::Context, title_bar_close: bool) -> bool {
        let native_close = ctx.input(|input| input.viewport().close_requested());
        if native_close || title_bar_close {
            if !self.close_ready
                && (self.session.is_some()
                    || self.settings_pending
                    || self.settings.preferences.remember_window_size)
                && self.importer.is_some()
            {
                if native_close {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                }
                self.closing.get_or_insert_with(Instant::now);
            } else if title_bar_close {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return true;
            }
        }
        let Some(since) = self.closing else {
            return false;
        };
        self.flush_review(ctx, true);
        if since.elapsed() >= Duration::from_secs(3) && self.review_pending() {
            self.closing = None;
            self.close_barrier = None;
            self.error = Some(
                self.settings
                    .language
                    .text(
                        "Review changes are still waiting to be saved.",
                        "Änderungen an der Sichtung warten noch darauf, gespeichert zu werden.",
                    )
                    .into(),
            );
            ctx.request_repaint();
        } else if self.importer.is_none()
            || since.elapsed() >= Duration::from_secs(3)
            || self
                .close_barrier
                .as_ref()
                .is_some_and(|ack| ack.try_recv().is_ok())
        {
            self.close_ready = true;
            self.closing = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            if self.close_barrier.is_none()
                && !self.settings_pending
                && !self.review_pending()
                && let Some(importer) = &self.importer
            {
                let (ack, receiver) = bounded(1);
                let window_size = self
                    .window_size
                    .filter(|_| self.settings.preferences.remember_window_size);
                if importer
                    .commands
                    .try_send(Command::Flush { ack, window_size })
                    .is_ok()
                {
                    self.close_barrier = Some(receiver);
                }
            }
            ctx.request_repaint_after(Duration::from_millis(30));
        }
        true
    }

    fn poll_import(&mut self, ctx: &egui::Context) {
        for _ in 0..32 {
            let Some(importer) = &self.importer else {
                break;
            };
            match importer.events.try_recv() {
                Ok(event) => self.handle_import(event, ctx),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.importer = None;
                    self.validating = false;
                    self.settings_pending = false;
                    if self.startup == welcome::Startup::Restoring {
                        self.startup.restored(false, false);
                        self.restore_window(ctx, None);
                        if self.disk_cache.is_none() {
                            self.disk_cache =
                                DiskCache::start_default(self.settings.preferences.preview_cache);
                        }
                    }
                    if let Some(session) = &mut self.session {
                        session.cancel_acceptance();
                    }
                    if self.error.is_none() {
                        self.error = Some(
                            self.settings
                                .language
                                .text(
                                    "The import journal stopped.",
                                    "Das Importjournal wurde beendet.",
                                )
                                .into(),
                        );
                    }
                    break;
                }
            }
        }
        if let Some(importer) = &self.importer {
            if !importer.events.is_empty() {
                ctx.request_repaint();
            }
            if let Some(progress) = importer.take_progress() {
                self.progress = Some(progress);
            }
        }
    }

    fn handle_import(&mut self, event: Event, ctx: &egui::Context) {
        match event {
            Event::Initial {
                jobs,
                last_destination,
                destination,
                settings,
                window_size,
            } => {
                self.transfers = Transfers::initial(jobs);
                self.last_destination = last_destination;
                self.destination = destination;
                self.disk_cache = DiskCache::start_default(settings.preferences.preview_cache);
                self.apply_settings(settings, ctx);
                self.restore_window(ctx, window_size);
            }
            Event::SettingsSaved(result) => {
                self.settings_pending = false;
                match result {
                    Ok(settings) => {
                        self.apply_settings(settings, ctx);
                        self.apply_photo_mode();
                    }
                    Err(error) => {
                        let message = self.settings.language.text(
                            "Could not save the settings.",
                            "Die Einstellungen konnten nicht gespeichert werden.",
                        );
                        let error = format!("{message} {error}");
                        if let Some(dialog) = &mut self.settings_dialog {
                            dialog.error = Some(error);
                        } else {
                            self.error = Some(error);
                        }
                    }
                }
            }
            Event::NoSavedSource => {
                self.validating = false;
                self.startup.restored(
                    self.last_destination.is_some(),
                    self.settings.preferences.start_on_home,
                );
            }
            Event::SourceUnchanged => self.validating = false,
            Event::ReviewOpened(review, access) => {
                self.validating = false;
                self.startup
                    .restored(true, self.settings.preferences.start_on_home);
                self.source_paused = false;
                self.release_ready = false;
                self.open_review(review, access, ctx);
            }
            Event::SourceConnected(folder, access, manual) => {
                self.source_paused = false;
                self.release_ready = false;
                if manual {
                    self.validating = false;
                }
                if let Some(session) = &mut self.session {
                    match session.reconnect(&folder, ctx, access) {
                        Ok(()) => self.source = Some(folder),
                        Err(error) => self.error = Some(error.to_string()),
                    }
                }
            }
            Event::SourceDisconnected => {
                self.source_paused = false;
                self.release_ready = false;
                if let Some(session) = &mut self.session {
                    session.disconnect();
                }
            }
            Event::SourcePaused => {
                self.source_paused = true;
                self.release_ready = false;
                if let Some(session) = &mut self.session {
                    session.disconnect();
                }
            }
            Event::ReleaseReady(ready) => self.release_ready = ready,
            Event::Folder(kind, result) => {
                self.validating = false;
                match result {
                    Ok(folder) => {
                        self.last_destination = Some(folder.path.clone());
                        self.destination = Some(folder);
                    }
                    Err(error) => {
                        let message = if kind == FolderKind::Destination {
                            self.settings.language.text(
                                "Could not open the destination.",
                                "Das Ziel konnte nicht geöffnet werden.",
                            )
                        } else {
                            self.settings.language.text(
                                "Could not open the source.",
                                "Die Quelle konnte nicht geöffnet werden.",
                            )
                        };
                        self.error = Some(format!("{message} {error}"));
                    }
                }
            }
            Event::DestinationCleared => {
                self.destination = None;
                self.gallery = Gallery::default();
                self.error = Some(
                    self.settings
                        .language
                        .text(
                            "Choose a destination compatible with the new source.",
                            "Wähle ein Ziel, das zur neuen Quelle passt.",
                        )
                        .into(),
                );
            }
            Event::Job(job) => {
                if job.state == State::Undoing
                    && self
                        .transfers
                        .find(&job.id)
                        .is_ok_and(|index| self.transfers.jobs[index].state == State::Imported)
                {
                    self.gallery.invalidate_import(&job.id);
                } else if job.state == State::UndoConflict {
                    let message = job.state.label(self.settings.language);
                    self.error = Some(format!(
                        "{message}. {}",
                        job.error.as_deref().unwrap_or_default()
                    ));
                }
                self.transfers.update(job);
            }
            Event::Undone(id) => {
                if let Some(job) = self.transfers.remove(&id)
                    && let Some(session) = &mut self.session
                {
                    session.undo_acceptance(&job, self.tab == Tab::Review);
                }
            }
            Event::Accepted(token, result) => {
                let id = match result {
                    Ok(job) => {
                        let id = job.id.clone();
                        self.transfers.update(job);
                        Some(id)
                    }
                    Err(error) => {
                        self.error = Some(format!(
                            "{} {error}",
                            self.settings.language.text(
                                "Could not save acceptance.",
                                "Die Importvormerkung konnte nicht gespeichert werden."
                            )
                        ));
                        None
                    }
                };
                if let Some(session) = &mut self.session {
                    session.finish_acceptance(token, id);
                }
            }
            Event::Decided(token, result) => {
                let saved = result.is_ok();
                if let Err(error) = result {
                    self.error = Some(format!(
                        "{} {error}",
                        self.settings.language.text(
                            "Could not save review decision.",
                            "Die Sichtungsentscheidung konnte nicht gespeichert werden."
                        )
                    ));
                }
                if let Some(session) = &mut self.session {
                    session.finish_decision(token, saved);
                }
            }
            Event::Error(error) => self.error = Some(error),
        }
    }

    fn apply_settings(&mut self, settings: Settings, ctx: &egui::Context) {
        let previous = std::mem::replace(&mut self.settings, settings);
        settings.language.apply(ctx);
        settings.shortcuts.apply(ctx);
        settings.preferences.apply_navigation(ctx);
        if settings.preferences.preview_cache != previous.preferences.preview_cache
            && let Some(cache) = &self.disk_cache
        {
            cache.set_limit(settings.preferences.preview_cache);
        }
        if settings.theme != previous.theme {
            settings.theme.apply(ctx);
        }
        let ram_saving = settings
            .ram_saving
            .unwrap_or_else(crate::memory::default_ram_saving);
        if ram_saving != self.ram_saving {
            self.ram_saving = ram_saving;
            self.gallery.set_ram_saving(self.ram_saving);
            if let Some(session) = &mut self.session {
                session.set_ram_saving(self.ram_saving);
            }
        }
    }

    fn restore_window(&self, ctx: &egui::Context, saved_size: Option<[u32; 2]>) {
        if !self.settings.preferences.remember_window_size {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
        } else if let Some(size) = saved_size {
            let monitor = ctx.input(|input| input.viewport().monitor_size);
            let size = window_size_on_monitor(size, monitor);
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        }
    }

    fn apply_photo_mode(&mut self) {
        if let Some(dialog) = &mut self.settings_dialog {
            let reset = std::mem::take(&mut dialog.reset_source_mode);
            let mode = dialog.photo_mode.take();
            if let Some(session) = &mut self.session {
                if let Some(mode) = mode {
                    dialog.error = None;
                    session.set_photo_mode(mode);
                } else if reset {
                    dialog.error = None;
                    session.reset_photo_mode();
                }
            }
        }
    }

    fn accept(&mut self) {
        let Some(session) = &self.session else { return };
        if session.checking_photo_mode() {
            return;
        }
        let Some(photo) = session.current() else {
            return;
        };
        let files = session.members(photo);
        if files.is_empty() {
            return;
        }
        self.sequence += 1;
        let token = self.sequence;
        if self.send(Command::Accept { token, files }) {
            self.error = None;
            self.session
                .as_mut()
                .expect("current session")
                .begin_acceptance(token, photo);
        }
    }

    fn save_decision(&mut self, make_command: impl FnOnce(&mut Session, u64) -> Option<Command>) {
        self.sequence += 1;
        let token = self.sequence;
        let command = self
            .session
            .as_mut()
            .and_then(|session| make_command(session, token));
        if let Some(command) = command {
            if self.send(command) {
                self.error = None;
            } else if let Some(session) = &mut self.session {
                session.finish_decision(token, false);
            }
        }
    }

    fn show_card_status(&mut self, ui: &mut egui::Ui, controls: bool) {
        let colors = chrome::palette(ui.ctx());
        let language = self.settings.language;
        let Some(session) = &mut self.session else {
            return;
        };
        let Some(source) = &self.source else { return };
        let online = session.connected();
        let available = session.local_preview_count(ui.ctx());
        let needs_originals = self
            .transfers
            .needs_originals
            .get(&source.identity.0)
            .copied()
            .unwrap_or(0);
        let connection = if online {
            language.text("Card available", "Karte erreichbar")
        } else if self.source_paused {
            language.text("Card access paused", "Kartenzugriffe angehalten")
        } else {
            language.text("Card disconnected", "Karte getrennt")
        };
        ui.horizontal_wrapped(|ui| {
            let previews = language.text("previews available", "Vorschauen verfügbar");
            let originals = language.text("jobs need originals", "Aufträge benötigen Originale");
            ui.weak(format!("{connection} · {available} {previews} · {needs_originals} {originals}"));
            if self.source_paused {
                if self.release_ready && needs_originals == 0 && controls {
                    ui.colored_label(colors.success, language.text("ImageSort no longer needs the card", "ImageSort benötigt die Karte nicht mehr"))
                        .on_hover_text(language.text("You can now eject the card through the operating system.", "Die Karte kann über das Betriebssystem ausgeworfen werden."));
                } else if needs_originals == 0 {
                    ui.weak(language.text("Waiting for card reads to finish…", "Laufende Kartenzugriffe werden beendet…"));
                }
                if ui.add_enabled(controls, egui::Button::new(language.text("Resume card access", "Zugriffe fortsetzen"))).clicked() {
                    if self.send(Command::ResumeSource) {
                        self.release_ready = false;
                    }
                }
            } else if online {
                if ui.add_enabled(controls && needs_originals == 0, egui::Button::new(language.text("Release card", "Karte freigeben")))
                    .on_disabled_hover_text(language.text("Confirmed jobs still need originals.", "Bestätigte Aufträge benötigen noch Originale."))
                    .clicked()
                {
                    self.send(Command::PauseSource);
                }
            } else {
                ui.weak(language.text("Reconnect the original card or choose it under Source to resume.", "Zum Fortsetzen die ursprüngliche Karte anschließen oder unter Quelle auswählen."));
            }
        });
    }

    fn show_folders(&mut self, ctx: &egui::Context, picking: bool, fullscreen: bool) -> bool {
        let colors = chrome::palette(ctx);
        let language = self.settings.language;
        egui::TopBottomPanel::top("source")
            .frame(chrome::panel(colors.toolbar, 14, 9))
            .show(ctx, |ui| {
                let compact = chrome::compact(ctx);
                let rescan_width = 92.0;
                let online = self.session.as_ref().is_some_and(Session::connected);
                let gap = if compact { 8.0 } else { 12.0 };
                let (row, _) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), 50.0), Sense::hover());
                let button_top = row.bottom() - chrome::CONTROL_HEIGHT;
                let fullscreen_width = 36.0;
                let settings_width = if compact { 36.0 } else { 110.0 };
                let folder_width =
                    ((row.width() - rescan_width - fullscreen_width - settings_width - gap * 4.0)
                        / 2.0)
                        .clamp(0.0, 360.0);
                let source_rect =
                    Rect::from_min_size(row.min, egui::vec2(folder_width, row.height()));
                let destination_rect = source_rect.translate(egui::vec2(folder_width + gap, 0.0));
                let source = self.session.as_ref().map(Session::path);
                if folder_control(
                    ui,
                    language.text("Source", "Quelle"),
                    source,
                    source_rect,
                    !picking,
                ) {
                    self.pick_source(ctx);
                }
                let destination = self
                    .destination
                    .as_ref()
                    .map(|folder| folder.path.as_path());
                if folder_control(
                    ui,
                    language.text("Destination", "Ziel"),
                    destination,
                    destination_rect,
                    !picking && self.picker.is_none() && self.importer.is_some(),
                ) {
                    self.pick_folder(FolderKind::Destination, ctx);
                }
                let rescan_rect = Rect::from_min_size(
                    egui::pos2(destination_rect.right() + gap, button_top),
                    egui::vec2(rescan_width, chrome::CONTROL_HEIGHT),
                );
                chrome::slot(ui, "rescan", rescan_rect, |ui| {
                    if chrome::button(
                        ui,
                        !picking && self.picker.is_none() && self.session.is_some(),
                        ButtonKind::Secondary,
                        if online {
                            language.text("Rescan", "Neu scannen")
                        } else {
                            language.text("New session", "Neue Sitzung")
                        },
                        rescan_width,
                        if online {
                            language.text(
                                "Scan the current source again",
                                "Aktuelle Quelle erneut scannen",
                            )
                        } else {
                            language.text(
                                "Open a different card as a new session",
                                "Eine andere Karte als neue Sitzung öffnen",
                            )
                        },
                    )
                    .clicked()
                    {
                        if online {
                            if let Some(path) = self
                                .session
                                .as_ref()
                                .map(|session| session.path().to_owned())
                            {
                                self.choose_folder(FolderKind::Source, path, ctx);
                            }
                        } else {
                            self.pick_folder(FolderKind::NewSource, ctx);
                        }
                    }
                });
                let fullscreen_rect = Rect::from_min_size(
                    egui::pos2(row.right() - fullscreen_width, button_top),
                    egui::vec2(fullscreen_width, chrome::CONTROL_HEIGHT),
                );
                let settings_rect = Rect::from_min_size(
                    egui::pos2(fullscreen_rect.left() - gap - settings_width, button_top),
                    egui::vec2(settings_width, chrome::CONTROL_HEIGHT),
                );
                let enabled = !picking && self.picker.is_none();
                if chrome::slot(ui, "settings", settings_rect, |ui| {
                    settings::button(ui, language, enabled, compact, settings_width)
                }) {
                    self.settings_dialog = Some(settings::Dialog::new(self.settings));
                }
                let toggle_fullscreen = chrome::slot(ui, "fullscreen", fullscreen_rect, |ui| {
                    chrome::fullscreen_button(ui, enabled, fullscreen, fullscreen_width)
                });
                if self.validating {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.weak(language.text("Checking folder…", "Ordner wird geprüft…"));
                    });
                }
                self.show_card_status(ui, !picking);
                if let Some(error) = &self.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                let rect = ui.max_rect().expand2(egui::vec2(14.0, 9.0));
                chrome::edge(ui, rect.left_bottom(), rect.right_bottom());
                toggle_fullscreen
            })
            .inner
    }

    fn show_workflow(&mut self, ctx: &egui::Context, controls: bool) {
        let colors = chrome::palette(ctx);
        let language = self.settings.language;
        egui::TopBottomPanel::top("workflow")
            .frame(chrome::panel(colors.toolbar, 14, 4))
            .show(ctx, |ui| {
                ui.spacing_mut().interact_size.y = chrome::WORKFLOW_HEIGHT;
                ui.horizontal(|ui| {
                    if welcome::button(ui, language, controls) {
                        if let Some(session) = &mut self.session {
                            session.close_photo_search(ctx);
                        }
                        self.startup = welcome::Startup::Home;
                        ctx.request_repaint();
                    }
                    ui.separator();
                    let mut selected = self.tab;
                    for (tab, label) in [
                        (Tab::Review, language.text("Review", "Sichtung")),
                        (
                            Tab::Imported,
                            language.text("Imported Photos", "Importierte Fotos"),
                        ),
                    ] {
                        if chrome::workflow_tab(ui, controls, tab == self.tab, label) {
                            selected = tab;
                        }
                    }
                    self.switch_tab(ctx, selected);
                    self.show_workflow_tools(ui, controls);
                });
                let rect = ui.min_rect().expand2(egui::vec2(14.0, 4.0));
                chrome::edge(ui, rect.left_bottom(), rect.right_bottom());
            });
    }

    fn switch_tab(&mut self, ctx: &egui::Context, selected: Tab) {
        if selected == self.tab {
            return;
        }
        match self.tab {
            Tab::Review => {
                if let Some(session) = &mut self.session {
                    session.close_photo_search(ctx);
                    session.suspend_browsing();
                }
            }
            Tab::Imported => self.gallery.suspend(),
        }
        self.tab = selected;
        ctx.request_repaint();
    }

    fn show_workflow_tools(&mut self, ui: &mut egui::Ui, controls: bool) {
        if self.tab == Tab::Review && self.session.is_none() {
            return;
        }
        let colors = chrome::palette(ui.ctx());
        let frame = chrome::surface(ui.ctx(), colors.inset, 4, 3);
        ui.add_space(12.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().interact_size.y = chrome::CONTROL_HEIGHT;
            frame.show(ui, |ui| {
                if self.tab == Tab::Imported {
                    self.gallery.show_grid_toggle(ui, controls);
                } else if let Some(session) = &mut self.session {
                    session.show_grid_toggle(ui, controls);
                    session.show_photo_search(ui, controls);
                }
            });
        });
    }

    fn show_queue(&mut self, ctx: &egui::Context, controls: bool) -> bool {
        let colors = chrome::palette(ctx);
        let language = self.settings.language;
        let TransferCounts {
            imported,
            deferred,
            pending,
            copying,
            attention,
        } = self.transfers.counts;
        let jobs = &self.transfers.jobs;
        let mut action = None;
        let min_height = if jobs.is_empty() { 0.0 } else { 40.0 };
        // Keep part of the preview visible even when the transfer counters wrap.
        let available_height = ctx.available_rect().height() - 200.0;
        let max_height = (ctx.screen_rect().height() * 0.5)
            .min(available_height)
            .clamp(min_height, 560.0);
        let panel_size = chrome::PanelSize::new("transfer-height", min_height..=max_height);
        let panel = egui::TopBottomPanel::bottom("transfers")
            .frame(chrome::panel(colors.inset, 12, 3))
            .show(ctx, |ui| {
                let rect = ui.max_rect().expand2(egui::vec2(12.0, 3.0));
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 11.0;
                    if chrome::button(
                        ui,
                        controls,
                        ButtonKind::Toggle(self.queue_open),
                        language.text("Transfers", "Übertragungen"),
                        0.0,
                        if self.queue_open {
                            language.text("Hide transfer details", "Übertragungsdetails ausblenden")
                        } else {
                            language.text("Show transfer details", "Übertragungsdetails anzeigen")
                        },
                    )
                    .clicked()
                    {
                        self.queue_open = !self.queue_open;
                        ctx.request_repaint();
                    }
                    let skipped = self.session.as_ref().map_or(0, Session::skipped_count);
                    for (count, label, color) in [
                        (
                            jobs.len(),
                            language.text("accepted", "behalten"),
                            colors.muted,
                        ),
                        (
                            skipped,
                            language.text("skipped", "übersprungen"),
                            colors.muted,
                        ),
                        (
                            imported,
                            language.text("imported", "importiert"),
                            colors.muted,
                        ),
                        (
                            pending + copying,
                            language.text("pending", "ausstehend"),
                            colors.muted,
                        ),
                        (
                            attention,
                            language.text("need attention", "erfordern eine Aktion"),
                            if attention == 0 {
                                colors.muted
                            } else {
                                colors.warning
                            },
                        ),
                    ] {
                        ui.colored_label(
                            color,
                            egui::RichText::new(format!("{count} {label}")).size(12.0),
                        );
                    }
                });
                if deferred != 0 {
                    ui.weak(format!("{deferred} · {}", State::Deferred.label(language)));
                }
                let content_height = self.queue_open.then(|| {
                    let drawer = chrome::surface(ctx, colors.panel, 10, 7)
                        .outer_margin(egui::Margin::symmetric(0, 3));
                    let default_height = ((ctx.screen_rect().height() * 0.25).min(215.0)
                        - drawer.total_margin().sum().y)
                        .max(40.0);
                    let custom_height = panel_size.custom(ctx);
                    drawer
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            if let Some(height) = custom_height {
                                ui.set_min_height(height);
                            }
                            if jobs.is_empty() {
                                ui.weak(language.text(
                                    "Accepted photos appear here.",
                                    "Für den Import ausgewählte Fotos erscheinen hier.",
                                ));
                            } else {
                                let drawer_height = custom_height.unwrap_or(default_height);
                                let line_height =
                                    ui.text_style_height(&egui::TextStyle::Body).max(18.0);
                                let row_height = chrome::CONTROL_HEIGHT + 3.0 * line_height + 14.0;
                                egui::ScrollArea::vertical()
                                    .max_height(drawer_height)
                                    .min_scrolled_height(drawer_height)
                                    .show_rows(ui, row_height, jobs.len(), |ui, rows| {
                                        for job in &jobs[rows] {
                                            let (rect, _) = ui.allocate_exact_size(
                                                egui::vec2(ui.available_width(), row_height),
                                                Sense::hover(),
                                            );
                                            let mut row = ui.new_child(
                                                egui::UiBuilder::new()
                                                    .id_salt(&job.id)
                                                    .max_rect(rect),
                                            );
                                            row.set_clip_rect(row.clip_rect().intersect(rect));
                                            row.spacing_mut().item_spacing.y = 2.0;
                                            if let Some(command) = show_job(
                                                &mut row,
                                                job,
                                                self.progress.as_ref(),
                                                controls && self.importer.is_some(),
                                                line_height,
                                            ) {
                                                action = Some(command);
                                            }
                                        }
                                    });
                            }
                            ui.min_rect().height()
                        })
                        .inner
                });
                panel_size.show_edge(ui, rect, chrome::ResizeEdge::Top, content_height, controls);
                rect.height()
            });
        if (panel.inner - panel.response.rect.height()).abs() > 0.5 {
            ctx.request_repaint();
        }
        match action {
            Some(Command::Undo(id)) => self.undo_confirm = Some(id),
            Some(command) => {
                if self.send(command) {
                    self.error = None;
                }
            }
            None => {}
        }
        copying > 0
    }

    fn show_undo_confirmation(&mut self, ctx: &egui::Context) {
        let Some(id) = self.undo_confirm.as_ref() else {
            return;
        };
        let Some(job) = self
            .transfers
            .find(id)
            .ok()
            .map(|index| &self.transfers.jobs[index])
        else {
            self.undo_confirm = None;
            return;
        };
        let language = self.settings.language;
        let dialog = egui::Modal::new(egui::Id::new("confirm-undo-import"))
            .frame(chrome::dialog_frame(ctx, 20))
            .show(ctx, |ui| {
                ui.set_width(400.0);
                ui.heading(language.text("Undo import?", "Übernahme rückgängig machen?"));
                for member in &job.members {
                    let name = member.source.name().to_string_lossy();
                    ui.add(egui::Label::new(name.as_ref()).truncate()).on_hover_text(name);
                }
                ui.label(language.text(
                    "Any transferred copies will be moved to the ImageSort-Undo folder in the destination. You can review the photo again.",
                    "Bereits übertragene Kopien werden im Zielordner nach ImageSort-Undo verschoben. Du kannst das Foto danach erneut sichten.",
                ));
                if job.members.iter().any(|member| member.stage.is_some()) {
                    let path = job.destination.path.join(UNDO_FOLDER);
                    let path = path.to_string_lossy();
                    ui.add(egui::Label::new(path.as_ref()).truncate()).on_hover_text(path);
                }
                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let confirm = undo_button(ui, true, 0.0, "");
                    let cancel = chrome::button(
                        ui, true, ButtonKind::Secondary,
                        language.text("Cancel", "Abbrechen"), 0.0, "",
                    ).clicked();
                    if confirm || cancel {
                        ui.close();
                    }
                    confirm
                }).inner
            });
        if dialog.inner && self.send(Command::Undo(id.clone())) {
            self.error = None;
        }
        if dialog.should_close() {
            self.undo_confirm = None;
            ctx.request_repaint();
        }
    }
}

impl eframe::App for ImageSort {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // eframe applies viewport commands after showing the native window on
        // the first frame, when the startup size can no longer undo maximization.
        if std::mem::take(&mut self.maximize_on_start) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
        }
        self.poll_import(ctx);
        let screen_size = ctx.screen_rect().size();
        if let Some(size) = ctx.input(|input| {
            let viewport = input.viewport();
            (!viewport.maximized.unwrap_or(false)
                && !viewport.fullscreen.unwrap_or(false)
                && !viewport.minimized.unwrap_or(false))
            .then(|| viewport.inner_rect.map_or(screen_size, |rect| rect.size()))
        }) && size.x >= crate::MIN_WINDOW_SIZE[0]
            && size.y >= crate::MIN_WINDOW_SIZE[1]
        {
            self.window_size = Some([size.x.round() as u32, size.y.round() as u32]);
        }
        self.startup
            .folders_ready(self.session.is_some(), self.destination.is_some());
        let colors = chrome::palette(ctx);
        self.poll_photo_task(ctx);
        let fullscreen = ctx.input(|input| input.viewport().fullscreen.unwrap_or(false));
        let native_window_hit_test = title_bar::install_hit_test(frame, ctx, fullscreen);
        let title_bar_close = !fullscreen && title_bar::show(ctx, &self.logo);
        if self.finish_close(ctx, title_bar_close) {
            return;
        }
        let mut picking = self.picker.is_some()
            || self.validating
            || self.pending_folder.is_some()
            || self.photo_task.as_ref().is_some_and(|task| task.modal)
            || self.settings_dialog.is_some()
            || self.undo_confirm.is_some();
        if !picking {
            let (hovering, selection) = self.folder_drop.update(
                ctx,
                frame,
                [self.session.is_some(), self.destination.is_some()],
                self.importer.is_some(),
            );
            picking = hovering || selection.is_some();
            if let Some((kind, path)) = selection {
                let kind = if kind == FolderKind::Source && self.importer.is_some() {
                    FolderKind::NewSource
                } else {
                    kind
                };
                self.choose_folder(kind, path, ctx);
            }
        }
        let workspace = self.startup == welcome::Startup::Workspace;
        let toggle_fullscreen = workspace && self.show_folders(ctx, picking, fullscreen);
        let controls =
            !picking && self.picker.is_none() && !self.validating && self.settings_dialog.is_none();
        let searching = workspace
            && self.tab == Tab::Review
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.search_has_keyboard_priority(ctx));
        let next_fullscreen = toggle_fullscreen.then_some(!fullscreen).or_else(|| {
            if !controls || searching || egui::Popup::is_any_open(ctx) {
                return None;
            }
            let shortcuts = self.settings.shortcuts;
            ctx.input_mut(|input| {
                if fullscreen && shortcuts.consume(input, Action::ExitFullscreen, false) {
                    Some(false)
                } else if shortcuts.consume(input, Action::Fullscreen, false) {
                    Some(!fullscreen)
                } else {
                    None
                }
            })
        });
        if let Some(fullscreen) = next_fullscreen {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(fullscreen));
        }
        let copying = if workspace {
            self.show_workflow(ctx, controls);
            self.show_queue(ctx, controls)
        } else {
            false
        };
        let controls = controls && self.undo_confirm.is_none();
        if let Some(session) = &mut self.session {
            session.set_transfer_pressure(copying);
            if self.pending_folder.is_none() && !self.validating {
                session.poll(ctx);
            }
        }
        self.flush_review(ctx, self.pending_folder.is_some());
        if !self.review_pending()
            && let Some((kind, path)) = self.pending_folder.take()
        {
            self.open_folder(kind, path, ctx);
        }
        self.gallery.poll(ctx);
        let action = if self.startup == welcome::Startup::Restoring {
            egui::CentralPanel::default()
                .frame(chrome::panel(colors.viewer, 12, 12))
                .show(ctx, |ui| {
                    ui.centered_and_justified(|ui| {
                        ui.spinner();
                    });
                });
            None
        } else if !workspace {
            let screen = welcome::Screen {
                language: self.settings.language,
                source: self.session.as_ref().map(Session::path),
                destination: self
                    .destination
                    .as_ref()
                    .map(|folder| folder.path.as_path()),
                destination_enabled: self.importer.is_some(),
                controls,
                validating: self.validating,
                returning: self.startup == welcome::Startup::Home,
                error: self.error.as_deref(),
            };
            match screen.show(ctx) {
                Some(welcome::Action::Choose(FolderKind::Source)) => self.pick_source(ctx),
                Some(welcome::Action::Choose(kind)) => self.pick_folder(kind, ctx),
                Some(welcome::Action::Settings) => {
                    self.settings_dialog = Some(settings::Dialog::new(self.settings));
                }
                Some(welcome::Action::Workspace) => {
                    self.startup = welcome::Startup::Workspace;
                    ctx.request_repaint();
                }
                None => {}
            }
            None
        } else if self.tab == Tab::Imported {
            self.gallery.show(
                ctx,
                controls,
                &self.transfers.jobs,
                self.transfers.counts.imported,
                self.destination.as_ref(),
                self.ram_saving,
            )
        } else if let Some(session) = &mut self.session {
            session.review_progress_paused = self.pending_folder.is_some() || self.validating;
            let existing = session
                .accepted_job()
                .and_then(|id| self.transfers.find(id).ok())
                .or_else(|| {
                    self.source
                        .as_ref()
                        .zip(self.destination.as_ref())
                        .and_then(|(source, destination)| {
                            session.import_job_id(source, destination)
                        })
                        .and_then(|id| self.transfers.find(id).ok())
                });
            let status = existing.map(|index| {
                self.transfers.jobs[index]
                    .state
                    .label(self.settings.language)
            });
            let can_accept = self.destination.is_some() && self.importer.is_some();
            session.show(ctx, controls, can_accept, status)
        } else {
            egui::CentralPanel::default()
                .frame(chrome::panel(colors.viewer, 12, 12))
                .show(ctx, |ui| {
                    ui.centered_and_justified(|ui| {
                        ui.weak(self.settings.language.text("Choose a source folder or mounted camera card to review photos.", "Wähle einen Quellordner oder eine angeschlossene Speicherkarte, um Fotos zu sichten."));
                    });
                });
            None
        };
        match action {
            Some(ReviewAction::Keep) => self.accept(),
            Some(ReviewAction::Skip(offset)) => {
                self.save_decision(|session, token| session.decision_command(token, Some(offset)))
            }
            Some(ReviewAction::UndoSkip) => self.save_decision(Session::undo_skip_command),
            Some(ReviewAction::Choose) => {
                self.save_decision(|session, token| session.decision_command(token, None))
            }
            Some(ReviewAction::File(action, file)) => {
                if self.photo_task.is_some() {
                    self.error = Some(
                        self.settings
                            .language
                            .text(
                                "A file action is already running.",
                                "Eine Dateiaktion läuft bereits.",
                            )
                            .into(),
                    );
                } else {
                    match PhotoTask::start(
                        action,
                        file,
                        self.source.clone(),
                        self.settings.language,
                        self.ram_saving,
                        ctx.clone(),
                        frame,
                    ) {
                        Ok(task) => {
                            self.photo_task = Some(task);
                            self.error = None;
                        }
                        Err(error) => self.error = Some(error.to_string()),
                    }
                }
            }
            None => {}
        }
        if let Some(picker) = &mut self.picker {
            let dialog = picker.show(ctx, self.settings.language);
            if let Some(path) = dialog.inner {
                let kind = picker.kind;
                self.picker = None;
                self.choose_folder(kind, path, ctx);
                ctx.request_repaint();
            } else if dialog.should_close() {
                self.picker = None;
                ctx.request_repaint();
            }
        }
        let source_mode = self.session.as_ref().map(Session::photo_mode);
        if let Some(draft) = &mut self.settings_dialog {
            let dialog = settings::show(
                ctx,
                draft,
                self.settings,
                source_mode,
                self.ram_saving,
                self.importer.is_some() && !self.settings_pending,
                self.settings_pending,
                self.disk_cache
                    .as_ref()
                    .and_then(|cache| cache.used_bytes()),
            );
            if let Some(settings) = dialog.apply {
                if settings == self.settings {
                    if draft.reset_source_mode {
                        self.apply_settings(settings, ctx);
                    }
                    self.apply_photo_mode();
                } else {
                    let sent = self.send(Command::SaveSettings(settings));
                    self.settings_pending = sent;
                    if let Some(draft) = &mut self.settings_dialog {
                        draft.error = self.error.take().filter(|_| !sent);
                    }
                }
                ctx.request_repaint();
            }
            if !self.settings_pending && dialog.close {
                self.settings_dialog = None;
                ctx.request_repaint();
            }
        }
        self.show_undo_confirmation(ctx);
        if !fullscreen && !native_window_hit_test {
            title_bar::resize_edges(ctx);
        }
    }
}

fn window_size_on_monitor(size: [u32; 2], monitor: Option<egui::Vec2>) -> egui::Vec2 {
    let minimum = egui::Vec2::from(crate::MIN_WINDOW_SIZE);
    let size = egui::vec2(size[0] as f32, size[1] as f32).max(minimum);
    monitor.map_or(size, |monitor| size.min(monitor.max(minimum)))
}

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

fn folder_control(
    ui: &mut egui::Ui,
    role: &str,
    path: Option<&Path>,
    rect: Rect,
    enabled: bool,
) -> bool {
    let language = Language::current(ui.ctx());
    let mut folder = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(role)
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    folder.weak(egui::RichText::new(role).small());
    let button_rect = Rect::from_min_max(
        egui::pos2(rect.left(), rect.bottom() - chrome::CONTROL_HEIGHT),
        rect.max,
    );
    let name = path.map(|path| {
        path.file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
    });
    let hint = path.map(Path::to_string_lossy);
    chrome::slot(&mut folder, "choose", button_rect, |ui| {
        chrome::button(
            ui,
            enabled,
            ButtonKind::Secondary,
            name.as_deref()
                .unwrap_or(language.text("Choose folder…", "Ordner wählen…")),
            rect.width(),
            hint.as_deref().unwrap_or(role),
        )
        .clicked()
    })
}

fn show_job(
    ui: &mut egui::Ui,
    job: &Job,
    progress: Option<&Progress>,
    controls: bool,
    line_height: f32,
) -> Option<Command> {
    let language = Language::current(ui.ctx());
    let bytes = language.text("bytes", "Byte");
    let mut action = None;
    ui.separator();
    ui.horizontal(|ui| {
        ui.strong(job.state.label(language));
        if matches!(
            job.state,
            State::SourceConflict | State::NeedsAttention | State::WaitingForSource
        ) && chrome::button(
            ui,
            controls,
            ButtonKind::Secondary,
            language.text("Retry", "Erneut versuchen"),
            0.0,
            language.text("Retry this transfer", "Diese Übertragung erneut versuchen"),
        )
        .clicked()
        {
            action = Some(Command::Retry(job.id.clone()));
        }
        if undo_button(
            ui,
            controls && job.state != State::Undoing,
            0.0,
            language.text("Undo this import", "Diese Übernahme rückgängig machen"),
        ) {
            action = Some(Command::Undo(job.id.clone()));
        }
        let path = job.destination.path.to_string_lossy();
        ui.add(egui::Label::new(path.as_ref()).truncate())
            .on_hover_text(path);
    });
    let guidance = if job.disk_full {
        Some(language.text("Transfers to this volume are paused. Free space, then retry this job.", "Übertragungen auf dieses Laufwerk sind angehalten. Gib Speicherplatz frei und versuche es erneut."))
    } else if job.state == State::WaitingForSource {
        Some(language.text(
            "Reconnect or choose the original source folder, then retry.",
            "Verbinde oder wähle den ursprünglichen Quellordner und versuche es erneut.",
        ))
    } else {
        None
    };
    if let Some(message) = guidance.or(job.error.as_deref()) {
        let hint = match (guidance, job.error.as_deref()) {
            (Some(guidance), Some(error)) => format!("{guidance}\n{error}"),
            _ => message.to_owned(),
        };
        ui.add(
            egui::Label::new(egui::RichText::new(message).color(ui.visuals().error_fg_color))
                .truncate(),
        )
        .on_hover_text(hint);
    }
    for (index, member) in job.members.iter().enumerate() {
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), line_height),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                let stage = member.stage.as_ref();
                let path = stage.map_or_else(
                    || member.source.name().to_string_lossy(),
                    |stage| stage.output.to_string_lossy(),
                );
                if member.published {
                    ui.label(language.text("Published", "Übertragen"));
                } else if stage.is_some_and(|stage| stage.digest.is_some()) {
                    ui.label(language.text("Staged", "Zwischengespeichert"));
                } else if let Some(progress) = progress.filter(|progress| {
                    job.state == State::Copying
                        && progress.id == job.id
                        && progress.attempt == job.attempt
                        && progress.member == index
                }) {
                    let fraction = progress.bytes as f32 / member.source.len.max(1) as f32;
                    ui.add(
                        egui::ProgressBar::new(fraction)
                            .desired_width(ui.available_width().min(240.0))
                            .desired_height(line_height)
                            .text(format!(
                                "{} / {} {bytes}",
                                progress.bytes, member.source.len
                            )),
                    );
                } else {
                    ui.label(format!("{} {bytes}", member.source.len));
                }
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), line_height),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.add(egui::Label::new(path.as_ref()).truncate())
                            .on_hover_text(path);
                    },
                );
            },
        );
    }
    action
}

fn undo_button(ui: &mut egui::Ui, enabled: bool, width: f32, hint: &str) -> bool {
    let language = Language::current(ui.ctx());
    chrome::button(
        ui,
        enabled,
        ButtonKind::Secondary,
        language.text("Undo import", "Import rückgängig"),
        width,
        hint,
    )
    .clicked()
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
                        active.get(),
                        active_mode.get(),
                        active.get().ram_saving.unwrap_or(false),
                        !pending,
                        pending,
                        None,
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

#[test]
fn transfer_counts_follow_job_replacements_and_duplicate_events() {
    use crate::catalog::{Kind, SourceFile};

    let temp = tempfile::tempdir().unwrap();
    let folder = Folder::read(temp.path()).unwrap();
    let job = |name: &str| {
        Job::new(
            folder.clone(),
            folder.clone(),
            vec![SourceFile {
                relative: name.into(),
                kind: Kind::Raw,
                len: 1,
                modified: std::time::SystemTime::UNIX_EPOCH,
                identity: FileIdentity(1, 1),
            }],
        )
        .unwrap()
    };
    let mut active = job("active.nef");
    active.state = State::Copying;
    let mut transfers = Transfers::initial(vec![active.clone()]);
    transfers.update(job("queued.nef"));
    transfers.update(active.clone());
    assert_eq!(transfers.jobs.len(), 2);
    assert_eq!(transfers.counts.copying, 1);
    assert_eq!(transfers.counts.pending, 1);

    active.state = State::WaitingForSource;
    transfers.update(active.clone());
    assert_eq!(transfers.counts.copying, 0);
    assert_eq!(transfers.counts.attention, 1);

    active.state = State::Imported;
    let index = transfers.find(&active.id).unwrap();
    transfers.update(active);
    assert_eq!(transfers.jobs[index].state, State::Imported);
    assert_eq!(transfers.counts.imported, 1);
    assert_eq!(transfers.counts.attention, 0);
    assert_eq!(transfers.counts.pending, 1);
}
