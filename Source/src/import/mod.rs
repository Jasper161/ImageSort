mod coordinator;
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

use crossbeam_channel::{Receiver, Sender, bounded};
use eframe::egui;

use crate::catalog::{Pairing, SourceFile};
use crate::language::Language;
use crate::preferences::Preferences;
use crate::shortcuts::Shortcuts;
use crate::source_io::SourceAccess;
use crate::theme::Theme;

use coordinator::Coordinator;

#[cfg(any(target_os = "macos", windows))]
pub(crate) fn check_installation() -> io::Result<()> {
    let journal = journal::Journal::open(&journal::location()?)?;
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
