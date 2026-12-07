mod destination;
mod journal;
mod model;
mod review;
mod transfer;

#[cfg(test)]
mod tests;

pub(crate) use destination::{Destination, save_copy};
pub use model::{Folder, Job, State, native_path, system_time};
pub use review::{Decision, Review, ReviewLayout};
pub use transfer::UNDO_FOLDER;

use std::collections::HashSet;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, bounded, select_biased, tick};
use eframe::egui;

use crate::catalog::{Pairing, SourceFile};
use crate::language::Language;
use crate::preferences::Preferences;
use crate::shortcuts::Shortcuts;
use crate::source::{Root, validate};
use crate::source_io::{SourceAccess, with_permit};
use crate::theme::Theme;
use journal::Journal;

const SOURCE_RETRY_INTERVAL: Duration = Duration::from_secs(1);

#[cfg(any(target_os = "macos", windows))]
pub(crate) fn check_installation() -> io::Result<()> {
    let journal = Journal::open(&journal::location()?)?;
    journal.settings()?;
    journal.list()?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FolderKind {
    Source,
    SwitchSource,
    ReconnectSource,
    NewSource,
    Destination,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub language: Language,
    pub ram_saving: Option<bool>,
    pub theme: Theme,
    pub shortcuts: Shortcuts,
    pub preferences: Preferences,
}

pub enum Command {
    RestoreSource,
    SaveSettings(Settings),
    PauseSource,
    ResumeSource,
    Flush {
        ack: Sender<()>,
        window_size: Option<[u32; 2]>,
    },
    Folder(FolderKind, PathBuf),
    Accept {
        token: u64,
        files: Vec<SourceFile>,
    },
    SaveReview(Arc<ReviewWrite>, Sender<Result<(), String>>),
    Decide {
        token: u64,
        session: String,
        photo: String,
        decision: Decision,
    },
    Retry(String),
    Undo(String),
}

pub enum ReviewWrite {
    Catalog {
        session: String,
        records: Vec<Pairing>,
        complete: bool,
        seen: Option<HashSet<String>>,
    },
    ReviewProgress {
        session: String,
        cursor: Option<String>,
        viewed: Vec<String>,
        layout: Option<ReviewLayout>,
    },
}

pub enum Event {
    Initial {
        jobs: Vec<Job>,
        last_destination: Option<PathBuf>,
        destination: Option<Folder>,
        settings: Settings,
        window_size: Option<[u32; 2]>,
    },
    SettingsSaved(Result<Settings, String>),
    NoSavedSource,
    SourceUnchanged,
    ReviewOpened(Review, Option<Arc<SourceAccess>>),
    SourceConnected(Folder, Arc<SourceAccess>, bool),
    SourceDisconnected,
    SourcePaused,
    ReleaseReady(bool),
    Folder(FolderKind, Result<Folder, String>),
    DestinationCleared,
    Accepted(u64, Result<Job, String>),
    Decided(u64, Result<(), String>),
    Job(Job),
    Undone(String),
    Error(String),
}

pub struct Progress {
    pub id: String,
    pub attempt: u64,
    pub member: usize,
    pub bytes: u64,
}

pub struct Importer {
    pub commands: Sender<Command>,
    pub events: Receiver<Event>,
    progress: Arc<Mutex<Option<Progress>>>,
}

impl Importer {
    pub fn start(ctx: egui::Context) -> io::Result<Self> {
        let (commands, incoming) = bounded(32);
        let (outgoing, events) = bounded(32);
        let progress = Arc::new(Mutex::new(None));
        let ui_progress = progress.clone();
        thread::Builder::new()
            .name("import-journal".into())
            .spawn(move || {
                if let Err(error) = journal::location().and_then(|path| {
                    Coordinator::start(path, incoming, outgoing.clone(), progress, ctx.clone())
                }) {
                    let _ = outgoing.send(Event::Error(error.to_string()));
                    ctx.request_repaint();
                }
            })?;
        Ok(Self {
            commands,
            events,
            progress: ui_progress,
        })
    }

    pub fn take_progress(&self) -> Option<Progress> {
        self.progress.lock().unwrap().take()
    }
}

enum Update {
    Save(Box<Job>, Sender<io::Result<()>>),
    Finished(String, Result<(), transfer::Failure>),
    UndoFinished(String, io::Result<()>),
}

struct Active {
    id: String,
    volume: u64,
    access: Arc<SourceAccess>,
}

struct Coordinator {
    journal: Journal,
    language: Language,
    journal_folder: Folder,
    source: Option<Folder>,
    connected: bool,
    paused: bool,
    release_ready: bool,
    access: Arc<SourceAccess>,
    retired_access: Vec<(u64, Arc<SourceAccess>)>,
    destination: Option<Folder>,
    jobs: Vec<Job>,
    active: Option<Active>,
    outgoing: Sender<Event>,
    progress: Arc<Mutex<Option<Progress>>>,
    ctx: egui::Context,
}

impl Coordinator {
    fn start(
        path: PathBuf,
        commands: Receiver<Command>,
        outgoing: Sender<Event>,
        progress: Arc<Mutex<Option<Progress>>>,
        ctx: egui::Context,
    ) -> io::Result<()> {
        let existing = path
            .ancestors()
            .find(|ancestor| ancestor.is_dir())
            .ok_or_else(|| {
                io::Error::other("The local application state directory is unavailable")
            })?;
        if !destination::is_local(&Folder::read(existing)?)? {
            return Err(io::Error::other(
                "The import journal requires local storage",
            ));
        }
        let journal = Journal::open(&path)?;
        let journal_folder = Folder::read(&path)?;
        if !destination::is_local(&journal_folder)? {
            return Err(io::Error::other(
                "The import journal requires local storage",
            ));
        }
        let jobs = journal.list()?;
        let settings = journal.settings()?;
        let window_size = journal.window_size()?;
        // Older journals only recorded destinations on import jobs.
        let saved_destination = journal.last_destination()?;
        let last_destination = saved_destination
            .as_ref()
            .map(|folder| folder.path.clone())
            .or_else(|| jobs.last().map(|job| job.destination.path.clone()));
        let mut this = Self {
            journal,
            language: settings.language,
            journal_folder,
            source: None,
            connected: false,
            paused: false,
            release_ready: false,
            access: Arc::new(SourceAccess::default()),
            retired_access: Vec::new(),
            destination: saved_destination,
            jobs,
            active: None,
            outgoing,
            progress,
            ctx,
        };
        this.emit(Event::Initial {
            jobs: this.jobs.clone(),
            last_destination,
            destination: this.destination.clone(),
            settings,
            window_size,
        });
        let (updates, worker) = bounded(2);
        let reconnect = tick(Duration::from_millis(100));
        let mut last_check = Instant::now();
        loop {
            this.promote_intent()?;
            if this.active.is_none() {
                this.launch(updates.clone())?;
            }
            this.report_release();
            select_biased! {
                recv(commands) -> command => match command {
                    Ok(command) => this.command(command),
                    Err(_) => return Ok(()),
                },
                recv(reconnect) -> _ => {
                    let copy_fault = this.active.as_ref().is_some_and(|active| {
                        this.source.as_ref().is_some_and(|source| source.identity.0 == active.volume)
                            && active.access.take_fault()
                    });
                    if this.access.take_fault() || copy_fault || last_check.elapsed() >= SOURCE_RETRY_INTERVAL {
                        last_check = Instant::now();
                        if let Err(error) = this.check_source() {
                            this.emit(Event::Error(error.to_string()));
                        }
                    }
                },
                recv(worker) -> update => if let Ok(update) = update {
                    this.update(update);
                }
            }
        }
    }

    fn emit(&self, event: Event) {
        self.ctx.request_repaint();
        if self.outgoing.send(event).is_ok() {
            self.ctx.request_repaint();
        }
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::SaveSettings(settings) => {
                let result = self
                    .journal
                    .save_settings(settings)
                    .map(|()| {
                        self.language = settings.language;
                        settings
                    })
                    .map_err(|error| error.to_string());
                self.emit(Event::SettingsSaved(result));
            }
            Command::Flush { ack, window_size } => {
                if let Some(size) = window_size
                    && let Err(error) = self.journal.save_window_size(size)
                {
                    self.emit(Event::Error(error.to_string()));
                }
                let _ = ack.send(());
            }
            Command::PauseSource => {
                if self.connected
                    && let Some(folder) = &self.source
                    && !self.needs_originals(folder.identity.0)
                {
                    self.access.stop();
                    if let Some(active) = &self.active
                        && active.volume == folder.identity.0
                    {
                        active.access.stop();
                    }
                    self.connected = false;
                    self.paused = true;
                    self.emit(Event::SourcePaused);
                } else {
                    self.emit(Event::Error(self.language.text(
                        "Confirmed jobs still need originals, or the card is disconnected.",
                        "Bestätigte Aufträge benötigen noch Originale oder die Karte ist getrennt.",
                    ).into()));
                }
            }
            Command::ResumeSource => {
                self.paused = false;
                if let Err(error) = self.check_source() {
                    self.emit(Event::Error(error.to_string()));
                }
                if !self.connected {
                    self.emit(Event::SourceDisconnected);
                }
            }
            Command::RestoreSource => {
                if let Err(error) = self.restore_source() {
                    self.emit(Event::NoSavedSource);
                    self.emit(Event::Error(format!(
                        "Could not reopen the last session. {error}"
                    )));
                }
            }
            Command::Folder(kind, path) => {
                let chosen = with_permit(false, || Folder::read(&path)).and_then(|folder| {
                    match kind {
                        FolderKind::Destination => {
                            self.select_destination(&folder)?;
                            self.emit(Event::Folder(kind, Ok(folder)));
                            Ok(())
                        }
                        FolderKind::SwitchSource
                            if self.connected
                                && self.source.as_ref().is_some_and(|active| active.same_location(&folder)) =>
                        {
                            self.emit(Event::SourceUnchanged);
                            Ok(())
                        }
                        FolderKind::Source | FolderKind::SwitchSource | FolderKind::ReconnectSource
                            if self.source.is_some()
                                && (!self.connected || kind == FolderKind::ReconnectSource) =>
                        {
                            if !self.matches_source(self.source.as_ref().unwrap(), &folder, true)? {
                                return Err(io::Error::other(self.language.text(
                                    "This source does not match the saved session. Choose the original card or start a new session.",
                                    "Diese Quelle passt nicht zur gespeicherten Sitzung. Wähle die ursprüngliche Karte oder starte eine neue Sitzung.",
                                )));
                            }
                            self.reconnect(folder, true)
                        }
                        _ => self.open_source(folder),
                    }
                });
                if let Err(error) = chosen {
                    self.emit(Event::Folder(kind, Err(error.to_string())));
                }
            }
            Command::SaveReview(write, ack) => {
                let result = match write.as_ref() {
                    ReviewWrite::Catalog {
                        session,
                        records,
                        complete,
                        seen,
                    } => self
                        .journal
                        .catalog(session, records, *complete, seen.as_ref()),
                    ReviewWrite::ReviewProgress {
                        session,
                        cursor,
                        viewed,
                        layout,
                    } => self
                        .journal
                        .progress(session, cursor.as_deref(), viewed, *layout),
                };
                let _ = ack.try_send(result.map_err(|error| error.to_string()));
                self.ctx.request_repaint();
            }
            Command::Decide {
                token,
                session,
                photo,
                decision,
            } => {
                let result = self
                    .journal
                    .decision(&session, &photo, decision)
                    .map_err(|error| error.to_string());
                self.emit(Event::Decided(token, result));
            }
            Command::Accept { token, files } => {
                let result = self.accept(files).map_err(|error| error.to_string());
                self.emit(Event::Accepted(token, result));
            }
            Command::Retry(id) => {
                if let Err(error) = self.retry(&id) {
                    self.emit(Event::Error(error.to_string()));
                }
            }
            Command::Undo(id) => {
                if let Err(error) = self.request_undo(&id) {
                    self.emit(Event::Error(error.to_string()));
                }
            }
        }
    }

    fn restore_source(&mut self) -> io::Result<()> {
        let Some(saved) = self.journal.last_source()? else {
            self.emit(Event::NoSavedSource);
            return Ok(());
        };
        let observed = with_permit(false, || Folder::read(&saved.path)).ok();
        if let Some(folder) = observed
            && self.matches_source(&saved, &folder, false)?
        {
            self.open_source(folder)
        } else {
            let review = self.journal.open_review(&saved)?;
            self.source = Some(saved);
            self.access.stop();
            self.emit(Event::ReviewOpened(review, None));
            Ok(())
        }
    }

    fn check_source(&mut self) -> io::Result<()> {
        let Some(saved) = self.source.as_ref().filter(|_| !self.paused) else {
            return Ok(());
        };
        let observed = with_permit(false, || Folder::read(&saved.path))
            .ok()
            .filter(|folder| folder.session_key() == saved.session_key());
        match (self.connected, observed) {
            (true, observed)
                if observed
                    .as_ref()
                    .is_none_or(|folder| !saved.same_location(folder)) =>
            {
                self.access.stop();
                if let Some(active) = &self.active
                    && active.volume == saved.identity.0
                {
                    active.access.stop();
                }
                self.connected = false;
                self.emit(Event::SourceDisconnected);
            }
            (false, Some(folder))
                if self.drained(saved.identity.0)
                    && self.matches_source(saved, &folder, false)? =>
            {
                self.reconnect(folder, false)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn matches_source(&self, saved: &Folder, candidate: &Folder, manual: bool) -> io::Result<bool> {
        if saved.session_key() != candidate.session_key() {
            return Ok(false);
        }
        // A changed mount path or weak root identity needs corroboration from the catalog.
        if saved.path == candidate.path && saved.identity.0 != 0 && saved.identity.1 != 0 {
            return Ok(true);
        }
        let sample = self.journal.identity_sample(&saved.session_key())?;
        if sample.is_empty() {
            return Ok(manual && saved.identity.0 != 0 && saved.identity.1 != 0);
        }
        Ok(with_permit(false, || candidate.check()).is_ok_and(|root| {
            sample.iter().flat_map(Pairing::files).any(|file| {
                with_permit(false, || {
                    root.open_file(&file.relative)
                        .and_then(|input| validate(&input, file))
                })
                .is_ok()
            })
        }))
    }

    fn needs_originals(&self, volume: u64) -> bool {
        self.jobs
            .iter()
            .any(|job| job.source.identity.0 == volume && job.needs_source())
    }

    fn drained(&self, volume: u64) -> bool {
        self.access.drained()
            && self
                .active
                .as_ref()
                .is_none_or(|active| active.volume != volume || active.access.drained())
            && self
                .retired_access
                .iter()
                .all(|(old_volume, access)| *old_volume != volume || access.drained())
    }

    fn report_release(&mut self) {
        self.retired_access.retain(|(_, access)| !access.drained());
        let ready = self.paused
            && self.source.as_ref().is_some_and(|folder| {
                self.drained(folder.identity.0) && !self.needs_originals(folder.identity.0)
            });
        if ready != self.release_ready {
            self.release_ready = ready;
            self.emit(Event::ReleaseReady(ready));
        }
    }

    fn check_source_folder(&self, folder: &Folder) -> io::Result<()> {
        if folder.overlaps(&self.journal_folder) {
            return Err(io::Error::other(
                "The selected folder overlaps the local import journal",
            ));
        }
        if self
            .jobs
            .iter()
            .any(|job| job.state != State::Imported && folder.overlaps(&job.destination))
        {
            return Err(io::Error::other(
                "This folder overlaps the destination of an unfinished import",
            ));
        }
        Ok(())
    }

    fn open_source(&mut self, mut folder: Folder) -> io::Result<()> {
        self.check_source_folder(&folder)?;
        folder.fixed_source =
            with_permit(false, || destination::is_fixed(&folder)).unwrap_or(false);
        let review = self.journal.open_review(&folder)?;
        self.activate_source(folder);
        self.emit(Event::ReviewOpened(review, Some(self.access.clone())));
        self.resume_waiting()
    }

    fn reconnect(&mut self, mut folder: Folder, manual: bool) -> io::Result<()> {
        self.check_source_folder(&folder)?;
        if !self.drained(folder.identity.0) {
            return Err(io::Error::other(
                "Previous source reads are still finishing. Try again.",
            ));
        }
        folder.fixed_source =
            with_permit(false, || destination::is_fixed(&folder)).unwrap_or(false);
        // Update the verified location without changing the session key.
        self.journal.remember_location(&folder)?;
        self.activate_source(folder.clone());
        self.emit(Event::SourceConnected(folder, self.access.clone(), manual));
        self.resume_waiting()
    }

    fn activate_source(&mut self, folder: Folder) {
        if let Some(destination) = &self.destination
            && validate_pair(&folder, destination).is_err()
        {
            self.destination = None;
            self.emit(Event::DestinationCleared);
        }
        self.access.stop();
        if let Some(previous) = &self.source
            && !self.access.drained()
        {
            self.retired_access
                .push((previous.identity.0, self.access.clone()));
        }
        self.paused = false;
        self.access = Arc::new(SourceAccess::default());
        self.source = Some(folder);
        self.connected = true;
    }

    fn select_destination(&mut self, folder: &Folder) -> io::Result<()> {
        if folder.overlaps(&self.journal_folder) {
            return Err(io::Error::other(
                "The selected folder overlaps the local import journal",
            ));
        }
        if !destination::is_local(folder)? {
            return Err(io::Error::other("Choose a local destination volume"));
        }
        if let Some(source) = &self.source {
            validate_pair(source, folder)?;
        }
        self.journal.save_destination(folder)?;
        self.destination = Some(folder.clone());
        Ok(())
    }

    fn accept(&mut self, files: Vec<SourceFile>) -> io::Result<Job> {
        let source = self
            .source
            .as_ref()
            .ok_or_else(|| io::Error::other("Choose a source"))?;
        let destination = self
            .destination
            .as_ref()
            .ok_or_else(|| io::Error::other("Choose a destination"))?;
        validate_pair(source, destination)?;
        let mut job = Job::new(source.clone(), destination.clone(), files)?;
        job.state = State::Deferred;
        let job = self.journal.accept_review(&job, &source.session_key())?;
        if !self.jobs.iter().any(|existing| existing.id == job.id) {
            self.jobs.push(job.clone());
        }
        Ok(job)
    }

    fn promote_intent(&mut self) -> io::Result<()> {
        let Some(source) = self.source.as_ref().filter(|_| self.connected) else {
            return Ok(());
        };
        let Some(mut job) = self
            .jobs
            .iter()
            .find(|job| {
                job.state == State::Deferred && job.source.session_key() == source.session_key()
            })
            .cloned()
        else {
            return Ok(());
        };

        let root = match with_permit(false, || source.check()) {
            Ok(root) => root,
            Err(_) => {
                self.check_source()?;
                return Ok(());
            }
        };
        job.state = match verify_intent(&root, source, &job) {
            Ok(()) => {
                job.source = source.clone();
                job.error = None;
                State::Pending
            }
            Err(error) => {
                // Distinguish a changed or absent member from the volume disappearing mid-check.
                if with_permit(false, || source.check()).is_err() {
                    self.check_source()?;
                    return Ok(());
                }
                job.error = Some(error.to_string());
                State::SourceConflict
            }
        };
        // Promote the existing unique row in one commit. It is never copied into a second queue.
        self.persist(job)?;
        Ok(())
    }

    fn resume_waiting(&mut self) -> io::Result<()> {
        let Some(folder) = self.source.clone() else {
            return Ok(());
        };
        let waiting: Vec<_> = self
            .jobs
            .iter()
            .filter(|job| {
                job.state == State::WaitingForSource
                    && job.source.session_key() == folder.session_key()
            })
            .cloned()
            .collect();
        for mut job in waiting {
            job.source = folder.clone();
            job.state = State::Pending;
            job.error = None;
            self.persist(job)?;
        }
        Ok(())
    }

    fn retry(&mut self, id: &str) -> io::Result<()> {
        let Some(job) = self.jobs.iter().find(|job| job.id == id) else {
            return Ok(());
        };
        if !matches!(
            job.state,
            State::SourceConflict | State::NeedsAttention | State::WaitingForSource
        ) {
            return Ok(());
        }
        if self
            .source
            .as_ref()
            .is_some_and(|source| source.overlaps(&job.destination))
        {
            return Err(io::Error::other(
                "The import destination overlaps the current source",
            ));
        }
        let mut job = job.clone();
        if let Some(source) = &self.source
            && source.session_key() == job.source.session_key()
        {
            job.source = source.clone();
        }
        job.state = if job.state == State::SourceConflict {
            State::Deferred
        } else {
            State::Pending
        };
        job.disk_full = false;
        job.error = None;
        self.persist(job)
    }

    fn persist(&mut self, job: Job) -> io::Result<()> {
        self.journal.save(&job)?;
        let row = self
            .jobs
            .iter_mut()
            .find(|row| row.id == job.id)
            .ok_or_else(|| io::Error::other("Unknown job update"))?;
        *row = job.clone();
        self.emit(Event::Job(job));
        Ok(())
    }

    fn request_undo(&mut self, id: &str) -> io::Result<()> {
        let Some(mut job) = self.jobs.iter().find(|job| job.id == id).cloned() else {
            return Ok(());
        };
        if job.state != State::Undoing {
            self.check_undo_destination(&job)?;
            job.state = State::Undoing;
            job.error = None;
            job.disk_full = false;
            self.persist(job)?;
            if let Some(active) = &self.active
                && active.id == id
            {
                active.access.stop();
            }
        }
        Ok(())
    }

    fn check_undo_destination(&self, job: &Job) -> io::Result<()> {
        let source = match &self.source {
            Some(source) => Some(source.clone()),
            None => self.journal.last_source()?,
        };
        if source.is_some_and(|source| source.overlaps(&job.destination))
            && job.members.iter().any(|member| member.stage.is_some())
        {
            return Err(io::Error::other(self.language.text(
                "The import destination overlaps the current source.",
                "Das Importziel überschneidet sich mit der aktuellen Quelle.",
            )));
        }
        Ok(())
    }

    fn launch_undo(&mut self, job: Job, updates: Sender<Update>) -> io::Result<()> {
        if let Err(error) = self.check_undo_destination(&job) {
            return self.finish_undo(&job.id, Err(error));
        }
        let active = Active {
            id: job.id.clone(),
            volume: job.source.identity.0,
            access: Arc::new(SourceAccess::default()),
        };
        thread::Builder::new()
            .name("import-undo".into())
            .spawn(move || {
                let result = transfer::undo(&job);
                let _ = updates.send(Update::UndoFinished(job.id, result));
            })?;
        self.active = Some(active);
        Ok(())
    }

    fn finish_undo(&mut self, id: &str, result: io::Result<()>) -> io::Result<()> {
        let Some(index) = self.jobs.iter().position(|job| job.id == id) else {
            return Ok(());
        };
        match result.and_then(|()| self.journal.finish_undo(&self.jobs[index])) {
            Ok(()) => {
                self.jobs.remove(index);
                self.emit(Event::Undone(id.to_owned()));
                Ok(())
            }
            Err(error) => {
                let mut job = self.jobs[index].clone();
                job.state = State::UndoConflict;
                job.error = Some(error.to_string());
                self.persist(job)
            }
        }
    }

    fn launch(&mut self, updates: Sender<Update>) -> io::Result<()> {
        if let Some(job) = self
            .jobs
            .iter()
            .find(|job| job.state == State::Undoing)
            .cloned()
        {
            return self.launch_undo(job, updates);
        }
        let Some(mut job) = self
            .jobs
            .iter()
            .find(|job| {
                matches!(job.state, State::Pending | State::Copying)
                    && !(job.needs_source()
                        && self.source.as_ref().is_some_and(|source| {
                            !self.connected && source.identity.0 == job.source.identity.0
                        }))
                    && !self.jobs.iter().any(|blocker| {
                        blocker.disk_full
                            && blocker.destination.identity.0 == job.destination.identity.0
                    })
            })
            .cloned()
        else {
            return Ok(());
        };
        if self
            .source
            .as_ref()
            .is_some_and(|source| source.overlaps(&job.destination))
        {
            job.state = State::NeedsAttention;
            job.error = Some("The import destination overlaps the current source".into());
            self.persist(job)?;
            self.ctx.request_repaint();
            return Ok(());
        }
        job.attempt += 1;
        job.state = State::Copying;
        self.persist(job.clone())?;
        let progress = self.progress.clone();
        let ctx = self.ctx.clone();
        let access = Arc::new(SourceAccess::default());
        if !self.connected
            && self
                .source
                .as_ref()
                .is_some_and(|source| source.identity.0 == job.source.identity.0)
        {
            access.stop();
        }
        let active = Active {
            id: job.id.clone(),
            volume: job.source.identity.0,
            access: access.clone(),
        };
        let start = thread::Builder::new()
            .name("import-copy".into())
            .spawn(move || {
                let id = job.id.clone();
                let attempt = job.attempt;
                let mut last = None::<(usize, Instant)>;
                let result = transfer::run_with_access(
                    &mut job,
                    |job| {
                        let (ack, result) = bounded(1);
                        updates
                            .send(Update::Save(Box::new(job.clone()), ack))
                            .map_err(|_| io::Error::other("Import coordinator closed"))?;
                        result
                            .recv()
                            .map_err(|_| io::Error::other("Import coordinator closed"))?
                    },
                    |member, bytes| {
                        let now = Instant::now();
                        if last.is_none_or(|(previous, time)| {
                            previous != member
                                || now.duration_since(time) >= Duration::from_millis(75)
                        }) {
                            last = Some((member, now));
                            *progress.lock().unwrap() = Some(Progress {
                                id: id.clone(),
                                attempt,
                                member,
                                bytes,
                            });
                            ctx.request_repaint();
                        }
                    },
                    |_| Ok(()),
                    &access,
                );
                let _ = updates.send(Update::Finished(id, result));
            });
        start?;
        self.active = Some(active);
        Ok(())
    }

    fn update(&mut self, update: Update) {
        match update {
            Update::Save(mut job, ack) => {
                if self
                    .jobs
                    .iter()
                    .any(|row| row.state == State::Undoing && row.id == job.id)
                {
                    // Retain the undo request while the copy worker saves its final checkpoint.
                    job.state = State::Undoing;
                }
                let _ = ack.send(self.persist(*job));
            }
            Update::UndoFinished(id, result) => {
                self.active = None;
                if let Err(error) = self.finish_undo(&id, result) {
                    self.emit(Event::Error(error.to_string()));
                    // Leave the durable request for recovery on restart.
                    if let Some(row) = self.jobs.iter_mut().find(|row| row.id == id) {
                        row.state = State::UndoConflict;
                        row.error = Some(error.to_string());
                        let row = row.clone();
                        self.emit(Event::Job(row));
                    }
                }
            }
            Update::Finished(id, result) => {
                let attempt_access = self.active.take().map(|active| active.access);
                if let Err(failure) = result
                    && let Some(mut job) = self
                        .jobs
                        .iter()
                        .find(|job| job.id == id && job.state != State::Undoing)
                        .cloned()
                {
                    if failure.waiting
                        && attempt_access
                            .as_ref()
                            .is_some_and(|access| access.take_fault())
                        && let Err(error) = self.check_source()
                    {
                        self.emit(Event::Error(error.to_string()));
                    }
                    job.disk_full = failure.disk_full();
                    let returned = self.source.as_ref().filter(|source| {
                        self.connected && source.session_key() == job.source.session_key()
                    });
                    job.state = if failure.waiting {
                        if let Some(returned) = returned {
                            if attempt_access
                                .as_ref()
                                .is_some_and(|access| !access.is_open())
                            {
                                job.source = returned.clone();
                                State::Pending
                            } else {
                                State::NeedsAttention
                            }
                        } else {
                            State::WaitingForSource
                        }
                    } else {
                        State::NeedsAttention
                    };
                    job.error = (job.state != State::Pending).then(|| failure.error.to_string());
                    if let Err(error) = self.persist(job) {
                        self.emit(Event::Error(format!(
                            "Could not update the import journal. {error}"
                        )));
                        // Keep the durable checkpoint and avoid repeatedly launching the same job.
                        if let Some(row) = self.jobs.iter_mut().find(|job| job.id == id) {
                            row.state = State::NeedsAttention;
                            row.error = Some(error.to_string());
                            let row = row.clone();
                            self.emit(Event::Job(row));
                        }
                    }
                }
            }
        }
    }
}

fn validate_pair(source: &Folder, destination_folder: &Folder) -> io::Result<()> {
    if source.overlaps(destination_folder) {
        return Err(io::Error::other("Source and destination folders overlap"));
    }
    if !source.fixed_source && source.shares_volume_with_destination(destination_folder)? {
        return Err(io::Error::other(
            "Choose a different volume for a removable or unverified source",
        ));
    }
    Ok(())
}

fn verify_intent(root: &Root, source: &Folder, job: &Job) -> io::Result<()> {
    validate_pair(source, &job.destination)?;
    job.destination.check()?;
    if !destination::is_local(&job.destination)? {
        return Err(io::Error::other("Choose a local destination volume"));
    }
    for member in &job.members {
        let file = &member.source;
        with_permit(false, || {
            let input = root.open_file(&file.relative)?;
            validate(&input, file)
        })
        .map_err(|error| io::Error::other(format!("{} · {error}", file.relative.display())))?;
    }
    Ok(())
}
