use std::collections::HashMap;

use eframe::egui::{self, Sense};

use crate::import::{Command, Job, Progress, State, UNDO_FOLDER};
use crate::language::Language;
use crate::ui::{self as chrome, ButtonKind};

use super::ImageSort;
use super::session::Session;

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
pub(super) struct Transfers {
    // Sorted as before by journal key, with direct indexing for the scroll area.
    jobs: Vec<Job>,
    counts: TransferCounts,
    needs_originals: HashMap<u64, usize>,
}

impl Transfers {
    pub(super) fn initial(mut jobs: Vec<Job>) -> Self {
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

    pub(super) fn jobs(&self) -> &[Job] {
        &self.jobs
    }

    pub(super) fn imported_count(&self) -> usize {
        self.counts.imported
    }

    pub(super) fn needs_originals(&self, volume: u64) -> usize {
        self.needs_originals.get(&volume).copied().unwrap_or(0)
    }

    pub(super) fn get(&self, id: &str) -> Option<&Job> {
        self.find(id).ok().map(|index| &self.jobs[index])
    }

    fn find(&self, id: &str) -> Result<usize, usize> {
        self.jobs.binary_search_by(|job| job.id.as_str().cmp(id))
    }

    pub(super) fn update(&mut self, job: Job) {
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

    pub(super) fn remove(&mut self, id: &str) -> Option<Job> {
        let job = self.jobs.remove(self.find(id).ok()?);
        self.subtract(&job);
        Some(job)
    }
}

impl ImageSort {
    pub(super) fn show_queue(&mut self, ctx: &egui::Context, controls: bool) -> bool {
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

    pub(super) fn show_undo_confirmation(&mut self, ctx: &egui::Context) {
        let Some(id) = self.undo_confirm.as_ref() else {
            return;
        };
        let Some(job) = self.transfers.get(id) else {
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
fn transfer_counts_follow_job_replacements_and_duplicate_events() {
    use crate::catalog::{Kind, SourceFile};
    use crate::import::Folder;
    use crate::source::FileIdentity;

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
