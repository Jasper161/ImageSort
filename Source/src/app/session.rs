mod filmstrip;
mod gallery_grid;
mod histogram;
mod metadata;
mod preview;
mod review;
mod search;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::TryRecvError;
use eframe::egui;

use crate::browse::Key;
use crate::cache::Cache;
use crate::catalog::{Kind, Pairing, PhotoId, PhotoMode, SourceFile};
use crate::import::{Decision, Folder, Job, Review, ReviewLayout, ReviewWrite};
use crate::language::Language;
use crate::preview::FitHistogram;
use crate::source::FileIdentity;
use crate::viewer::Viewer;
use crate::workers::{ScanEvent, Workers};

use self::histogram::HistogramOverlay;
pub(super) use self::review::ReviewAction;

const TEXTURE_CACHE_BYTES: usize =
    (128 << 20) - crate::viewer::DETAIL_TEXTURE_BYTES - crate::preview::MAX_FIT_BYTES;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Members {
    jpeg: Option<usize>,
    raw: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct MemberSelection {
    photo: PhotoId,
    choice: Members,
}

struct ImportKey {
    selection: MemberSelection,
    source: FileIdentity,
    destination: FileIdentity,
    id: Option<String>,
}

struct FileFilter {
    kind: Kind,
    indices: Vec<usize>,
    viewed_count: usize,
    kept_count: usize,
    skipped_count: usize,
}

#[derive(PartialEq, Eq)]
struct PrefetchInputs {
    current: Option<PhotoId>,
    record_count: usize,
    preview_revision: u64,
    direction: isize,
    reverse_order: bool,
    transfer_pressure: bool,
    viewport: [usize; 2],
    strip_rows: Range<usize>,
}

#[derive(Clone)]
struct DisplayedPreview {
    texture: egui::TextureHandle,
    original: [usize; 2],
    oriented: [usize; 2],
    metadata: Vec<(&'static str, String)>,
    histogram: Option<Arc<FitHistogram>>,
}

pub(super) struct Session {
    path: PathBuf,
    workers: Workers,
    gallery: bool,
    ram_saving: bool,
    records: Vec<Pairing>,
    photo_mode_override: Option<PhotoMode>,
    file_filter: Option<FileFilter>,
    open_indices: Option<Vec<usize>>,
    metadata_open: bool,
    filmstrip_open: bool,
    source_grid: bool,
    center_grid: bool,
    layout_dirty: bool,
    search_open: bool,
    search_query: String,
    current: Option<PhotoId>,
    choices: HashMap<PhotoId, Members>,
    preview_revision: u64,
    import_key: Option<ImportKey>,
    scanning: bool,
    warning_count: usize,
    warnings: Vec<String>,
    generation: u64,
    requested_viewport: Option<[usize; 2]>,
    fit_pending: bool,
    preview: Option<DisplayedPreview>,
    raw_detail_ready: bool,
    snapshot: bool,
    preview_error: Option<String>,
    textures: Cache<Key, DisplayedPreview>,
    warm_textures_from_frame: u64,
    viewer: Viewer,
    histogram: HistogramOverlay,
    transfer_pressure: bool,
    direction: isize,
    arrow_repeat: Option<(egui::Key, f64)>,
    scroll_to: Option<usize>,
    reverse_order: bool,
    inspected_files: Vec<SourceFile>,
    inspected_selection: Option<MemberSelection>,
    strip_rows: Range<usize>,
    prefetch: Vec<Key>,
    prefetch_selection: Option<Key>,
    prefetch_inputs: Option<PrefetchInputs>,
    nearby_fits: [Option<Key>; 3],
    skipped: HashSet<PhotoId>,
    skip_history: Vec<String>,
    accepted: HashMap<PhotoId, String>,
    saving: Option<(u64, PhotoId)>,
    pending_choice: Option<(PhotoId, Members)>,
    decision: Option<(u64, PhotoId, Decision, Option<isize>)>,
    saved_session: Option<String>,
    photo_keys: Vec<String>,
    photos: HashMap<String, PhotoId>,
    catalog_delta: Vec<Pairing>,
    catalog_dirty: bool,
    pub(super) catalog_saving: bool,
    catalog_complete: bool,
    scan_seen: HashSet<String>,
    catalog_seen: Option<HashSet<String>>,
    progress_due: Option<Instant>,
    pub(super) review_progress_paused: bool,
    viewed: HashSet<String>,
    viewed_count: usize,
    pending_views: Vec<String>,
    preview_versions: Vec<Option<String>>,
    version_counts: HashMap<String, usize>,
    local_versions: HashSet<String>,
    local_count: usize,
    checked_local: Option<Instant>,
}

impl Session {
    pub(super) fn new(path: PathBuf, workers: Workers) -> Self {
        Self {
            path,
            workers,
            gallery: false,
            ram_saving: false,
            records: Vec::new(),
            photo_mode_override: None,
            file_filter: None,
            open_indices: None,
            metadata_open: true,
            filmstrip_open: true,
            source_grid: false,
            center_grid: false,
            layout_dirty: false,
            search_open: false,
            search_query: String::new(),
            current: None,
            choices: HashMap::new(),
            preview_revision: 0,
            import_key: None,
            scanning: true,
            warning_count: 0,
            warnings: Vec::new(),
            generation: 0,
            requested_viewport: None,
            fit_pending: false,
            preview: None,
            raw_detail_ready: false,
            snapshot: false,
            preview_error: None,
            textures: Cache::new(TEXTURE_CACHE_BYTES, 768),
            warm_textures_from_frame: 0,
            viewer: Viewer::default(),
            histogram: HistogramOverlay::default(),
            transfer_pressure: false,
            direction: 1,
            arrow_repeat: None,
            scroll_to: None,
            reverse_order: false,
            inspected_files: Vec::new(),
            inspected_selection: None,
            strip_rows: 0..0,
            prefetch: Vec::new(),
            prefetch_selection: None,
            prefetch_inputs: None,
            nearby_fits: [None, None, None],
            skipped: HashSet::new(),
            skip_history: Vec::new(),
            accepted: HashMap::new(),
            saving: None,
            pending_choice: None,
            decision: None,
            saved_session: None,
            photo_keys: Vec::new(),
            photos: HashMap::new(),
            catalog_delta: Vec::new(),
            catalog_dirty: false,
            catalog_saving: false,
            catalog_complete: false,
            scan_seen: HashSet::new(),
            catalog_seen: None,
            progress_due: None,
            review_progress_paused: false,
            viewed: HashSet::new(),
            viewed_count: 0,
            pending_views: Vec::new(),
            preview_versions: Vec::new(),
            version_counts: HashMap::new(),
            local_versions: HashSet::new(),
            local_count: 0,
            checked_local: None,
        }
    }

    pub(super) fn restore(review: Review, workers: Workers, scanning: bool) -> Self {
        let mut session = Self::new(review.folder.path.clone(), workers);
        session.saved_session = Some(review.folder.session_key());
        session
            .workers
            .browser
            .set_session(session.saved_session.clone().unwrap());
        session.catalog_complete = review.complete && !scanning;
        session.catalog_dirty = scanning;
        session.scanning = scanning;
        session.viewed = review.viewed;
        session.skip_history = review.skip_history;
        session.metadata_open = review.layout.metadata_open;
        session.filmstrip_open = review.layout.filmstrip_open;
        session.reverse_order = review.layout.reverse_order;
        session.direction = if session.reverse_order { -1 } else { 1 };
        session.source_grid = review.layout.grid;
        session.center_grid = session.source_grid;
        for record in review.records {
            let key = record.review_key();
            let id = PhotoId(session.records.len());
            session.photos.insert(key.clone(), id);
            if review.skipped.contains(&key) {
                session.skipped.insert(id);
            }
            if let Some(job) = review.accepted.get(&key) {
                session.accepted.insert(id, job.clone());
                session.skipped.remove(&id);
            }
            if let Some(files) = review.choices.get(&key) {
                session.choices.insert(id, choice_for_files(&record, files));
            }
            session.viewed_count += usize::from(session.viewed.contains(&key));
            session.photo_keys.push(key);
            session.records.push(record);
            session.preview_versions.push(None);
            session.update_preview_version(id);
        }
        session.current = review
            .cursor
            .as_ref()
            .and_then(|key| session.photos.get(key).copied())
            .or_else(|| (!session.records.is_empty()).then_some(PhotoId(0)));
        if review.layout.open_only {
            session.open_indices = Some(Vec::new());
            session.refresh_open_indices();
        }
        session.update_photo_mode();
        session.ensure_visible_selection();
        session.scroll_to = session.current.map(|id| id.0);
        session
    }

    pub(super) fn new_gallery(path: PathBuf, workers: Workers) -> Self {
        let mut session = Self::new(path, workers);
        session.gallery = true;
        session.scanning = false;
        session
    }

    pub(super) fn scanning(&self) -> bool {
        self.scanning
    }

    pub(super) fn set_photo_mode(&mut self, mode: PhotoMode) {
        self.photo_mode_override = Some(mode);
        self.update_photo_mode();
    }

    pub(super) fn reset_photo_mode(&mut self) {
        self.photo_mode_override = None;
        self.update_photo_mode();
    }

    pub(super) fn photo_mode(&self) -> PhotoMode {
        match self.filtered_kind() {
            Some(Kind::Jpeg) => PhotoMode::JpegOnly,
            Some(Kind::Raw) => PhotoMode::RawOnly,
            None => PhotoMode::Hybrid,
        }
    }

    fn filtered_kind(&self) -> Option<Kind> {
        self.file_filter.as_ref().map(|filter| filter.kind)
    }

    fn update_photo_mode(&mut self) {
        let mode = self.photo_mode_override.unwrap_or_else(|| {
            if self.catalog_complete && !self.gallery {
                PhotoMode::for_source(&self.records)
            } else {
                PhotoMode::Hybrid
            }
        });
        let kind = mode.file_filter();
        if kind == self.filtered_kind() {
            return;
        }
        self.file_filter = kind.map(|kind| FileFilter {
            kind,
            indices: Vec::new(),
            viewed_count: 0,
            kept_count: 0,
            skipped_count: 0,
        });
        self.rebuild_filtered_indices();
        self.refresh_open_indices();
        self.ensure_visible_selection();
        self.scroll_to = self.current.map(|id| id.0);
        self.center_grid = true;
        self.pending_choice = None;
        self.import_key = None;
        self.inspected_selection = None;
        self.checked_local = None;
        for index in 0..self.preview_versions.len() {
            self.update_preview_version(PhotoId(index));
        }
        self.invalidate_preview(false);
    }

    fn rebuild_filtered_indices(&mut self) {
        if let Some(filter) = &mut self.file_filter {
            filter.indices.clear();
            filter.indices.extend(
                self.records
                    .iter()
                    .enumerate()
                    .filter_map(|(index, record)| record.has_kind(filter.kind).then_some(index)),
            );
            filter.viewed_count = filter
                .indices
                .iter()
                .filter_map(|&index| self.photo_keys.get(index))
                .filter(|key| self.viewed.contains(*key))
                .count();
            filter.skipped_count = self
                .skipped
                .iter()
                .filter(|id| self.records[id.0].has_kind(filter.kind))
                .count();
            filter.kept_count = self
                .accepted
                .keys()
                .filter(|id| self.records[id.0].has_kind(filter.kind))
                .count();
        }
    }

    fn ensure_visible_selection(&mut self) {
        if let Some(indices) = self.visible_indices() {
            let previous = self.current.map_or(0, |id| id.0);
            let position = indices.partition_point(|&index| index < previous);
            self.current = indices
                .get(position)
                .or_else(|| indices.last())
                .copied()
                .map(PhotoId);
        } else if self.current.is_none() && !self.records.is_empty() {
            self.current = Some(PhotoId(0));
        }
    }

    fn visible_indices(&self) -> Option<&[usize]> {
        self.open_indices.as_deref().or_else(|| {
            self.file_filter
                .as_ref()
                .map(|filter| filter.indices.as_slice())
        })
    }

    fn is_decided(&self, photo: PhotoId) -> bool {
        self.skipped.contains(&photo) || self.accepted.contains_key(&photo)
    }

    fn matches_open_filter(&self, photo: PhotoId) -> bool {
        !self.is_decided(photo)
            && self
                .filtered_kind()
                .is_none_or(|kind| self.records[photo.0].has_kind(kind))
    }

    fn refresh_open_indices(&mut self) {
        if self.open_indices.is_some() {
            self.open_indices = Some(
                (0..self.records.len())
                    .filter(|&index| self.matches_open_filter(PhotoId(index)))
                    .collect(),
            );
        }
    }

    fn update_open_index(&mut self, photo: PhotoId) {
        if self.open_indices.is_none() {
            return;
        }
        let include = self.matches_open_filter(photo);
        let indices = self.open_indices.as_mut().unwrap();
        match (indices.binary_search(&photo.0), include) {
            (Ok(position), false) => {
                indices.remove(position);
            }
            (Err(position), true) => indices.insert(position, photo.0),
            _ => {}
        }
    }

    fn toggle_open_filter(&mut self) {
        if self.open_indices.is_some() {
            self.open_indices = None;
        } else {
            self.open_indices = Some(Vec::new());
            self.refresh_open_indices();
        }
        let previous = self.current;
        self.ensure_visible_selection();
        self.scroll_to = self.current.map(|id| id.0);
        self.center_grid = true;
        self.layout_changed();
        if self.current != previous {
            self.invalidate_preview(false);
        }
    }

    pub(super) fn checking_photo_mode(&self) -> bool {
        // Defer review decisions until the automatic mode knows which originals to import.
        !self.gallery && self.photo_mode_override.is_none() && self.scanning
    }

    fn visible_count(&self) -> usize {
        self.visible_indices()
            .map_or(self.records.len(), <[usize]>::len)
    }

    fn format_count(&self) -> usize {
        self.file_filter
            .as_ref()
            .map_or(self.records.len(), |filter| filter.indices.len())
    }

    fn visible_position(&self, index: usize) -> Option<usize> {
        match self.visible_indices() {
            Some(indices) => indices.binary_search(&index).ok(),
            None => (index < self.records.len()).then_some(index),
        }
    }

    fn visible_index(&self, position: usize) -> usize {
        self.visible_indices()
            .map_or(position, |indices| indices[position])
    }

    fn visible_viewed_count(&self) -> usize {
        self.file_filter
            .as_ref()
            .map_or(self.viewed_count, |filter| filter.viewed_count)
    }

    fn decision_counts(&self) -> (usize, usize) {
        self.file_filter.as_ref().map_or_else(
            || (self.accepted.len(), self.skipped.len()),
            |filter| (filter.kept_count, filter.skipped_count),
        )
    }

    fn update_decision_counts(&mut self, photo: PhotoId, kept: isize, skipped: isize) {
        if let Some(filter) = &mut self.file_filter
            && self.records[photo.0].has_kind(filter.kind)
        {
            filter.kept_count = filter
                .kept_count
                .checked_add_signed(kept)
                .expect("kept count");
            filter.skipped_count = filter
                .skipped_count
                .checked_add_signed(skipped)
                .expect("skipped count");
        }
    }

    pub(super) fn load_imports(
        &mut self,
        folder: Folder,
        jobs: Vec<Job>,
        ctx: &egui::Context,
    ) -> std::io::Result<()> {
        self.workers.load_imports(folder, jobs, ctx.clone())?;
        self.scanning = true;
        Ok(())
    }

    pub(super) fn suspend_browsing(&mut self) {
        self.workers.browser.cancel_prefetch();
        self.clear_prefetch();
        self.arrow_repeat = None;
    }

    pub(super) fn connected(&self) -> bool {
        self.workers.online()
    }

    fn update_preview_version(&mut self, id: PhotoId) {
        if let Some(session) = &self.saved_session {
            if let Some(old) = self.preview_versions[id.0].take()
                && let std::collections::hash_map::Entry::Occupied(mut entry) =
                    self.version_counts.entry(old)
            {
                *entry.get_mut() -= 1;
                if *entry.get() == 0 {
                    entry.remove();
                }
            }
            self.preview_versions[id.0] = self
                .preview_file_at(id)
                .map(|file| crate::preview_disk::snapshot_version(session, file));
            if let Some(version) = &self.preview_versions[id.0] {
                *self.version_counts.entry(version.clone()).or_default() += 1;
            }
            self.checked_local = None;
        }
    }

    pub(super) fn local_preview_count(&mut self, ctx: &egui::Context) -> usize {
        let Some(session) = &self.saved_session else {
            return 0;
        };
        let interval = Duration::from_millis(500);
        let now = Instant::now();
        if self
            .checked_local
            .is_none_or(|last| now.duration_since(last) >= interval)
        {
            self.checked_local = Some(now);
            self.local_versions = self.workers.browser.local_versions(session);
            self.local_versions.extend(
                self.textures
                    .entries()
                    .map(|(key, _)| crate::preview_disk::snapshot_version(session, &key.file)),
            );
            self.local_count = self
                .local_versions
                .iter()
                .filter_map(|version| self.version_counts.get(version))
                .sum();
        }
        ctx.request_repaint_after(interval);
        self.local_count
    }

    pub(super) fn disconnect(&mut self) {
        self.scanning = false;
        self.scan_seen.clear();
        self.generation += 1;
        self.workers.browser.disconnect(self.generation);
        self.fit_pending = false;
        self.requested_viewport = None;
        self.preview_error = None;
        self.viewer.pending = false;
        self.clear_prefetch();
    }

    pub(super) fn reconnect(
        &mut self,
        folder: &Folder,
        ctx: &egui::Context,
        access: Arc<crate::source_io::SourceAccess>,
    ) -> std::io::Result<()> {
        self.scanning = !self.catalog_complete;
        self.warning_count = 0;
        self.warnings.clear();
        self.path.clone_from(&folder.path);
        self.workers.reconnect(
            folder.path.clone(),
            folder.identity,
            ctx.clone(),
            access,
            self.scanning,
        )?;
        self.requested_viewport = None;
        self.generation += 1;
        self.workers.browser.disconnect(self.generation);
        self.fit_pending = false;
        self.preview_error = None;
        self.inspected_selection = None;
        self.inspected_files.clear();
        self.clear_prefetch();
        Ok(())
    }

    fn append_records(&mut self, batch: Vec<Pairing>) {
        let previous_len = self.records.len();
        let filtered_kind = self.filtered_kind();
        let mut rebuild_filter = false;
        if self.saved_session.is_none() {
            self.records.extend(batch);
        } else {
            for record in batch {
                let key = record.review_key();
                self.scan_seen.insert(key.clone());
                if let Some(&id) = self.photos.get(&key) {
                    if self.records[id.0] == record {
                        continue;
                    }
                    self.choices.remove(&id);
                    let was_skipped = self.skipped.remove(&id);
                    let was_accepted = self.accepted.remove(&id).is_some();
                    if was_skipped || was_accepted {
                        self.update_decision_counts(
                            id,
                            -(was_accepted as isize),
                            -(was_skipped as isize),
                        );
                        self.skip_history.retain(|entry| entry != &key);
                    }
                    if self.viewed.remove(&key) {
                        self.viewed_count -= 1;
                        self.pending_views.retain(|viewed| viewed != &key);
                        rebuild_filter |= filtered_kind.is_some();
                    }
                    rebuild_filter |= filtered_kind.is_some_and(|kind| {
                        self.records[id.0].has_kind(kind) != record.has_kind(kind)
                    });
                    self.records[id.0] = record.clone();
                    self.update_open_index(id);
                    self.update_preview_version(id);
                    self.preview_revision += 1;
                    if self
                        .import_key
                        .as_ref()
                        .is_some_and(|cached| cached.selection.photo == id)
                    {
                        self.import_key = None;
                    }
                    if self.current == Some(id) {
                        self.inspected_selection = None;
                        self.invalidate_preview(false);
                    }
                } else {
                    let id = PhotoId(self.records.len());
                    self.photos.insert(key.clone(), id);
                    self.viewed_count += usize::from(self.viewed.contains(&key));
                    self.photo_keys.push(key);
                    self.records.push(record.clone());
                    self.update_open_index(id);
                    self.preview_versions.push(None);
                    self.update_preview_version(id);
                }
                self.catalog_delta.push(record);
                self.catalog_dirty = true;
            }
        }
        if rebuild_filter {
            self.rebuild_filtered_indices();
        } else if let Some(filter) = &mut self.file_filter {
            for index in previous_len..self.records.len() {
                if !self.records[index].has_kind(filter.kind) {
                    continue;
                }
                filter.indices.push(index);
                if self
                    .photo_keys
                    .get(index)
                    .is_some_and(|key| self.viewed.contains(key))
                {
                    filter.viewed_count += 1;
                }
            }
        }
        let previous = self.current;
        self.ensure_visible_selection();
        if self.current != previous {
            self.scroll_to = self.current.map(|id| id.0);
            self.invalidate_preview(false);
        }
    }

    pub(super) fn catalog_command(&mut self) -> Option<ReviewWrite> {
        if !self.catalog_dirty {
            return None;
        }
        self.catalog_dirty = false;
        Some(ReviewWrite::Catalog {
            session: self.saved_session.clone()?,
            records: std::mem::take(&mut self.catalog_delta),
            complete: self.catalog_complete,
            seen: self.catalog_seen.take(),
        })
    }

    pub(super) fn catalog_pending(&self) -> bool {
        self.catalog_dirty || self.catalog_saving
    }

    fn finish_catalog(&mut self) {
        self.scanning = false;
        self.catalog_complete = self.warning_count == 0;
        self.catalog_dirty = self.saved_session.is_some();
        let seen = std::mem::take(&mut self.scan_seen);
        if self.catalog_complete && self.saved_session.is_some() {
            if seen.len() < self.records.len() {
                self.remove_unseen(&seen);
            }
            self.catalog_seen = Some(seen);
        }
        self.update_photo_mode();
    }

    fn remove_unseen(&mut self, seen: &HashSet<String>) {
        let mut positions = vec![None; self.records.len()];
        self.photos.clear();
        self.version_counts.clear();
        self.viewed.retain(|key| seen.contains(key));
        self.skip_history.retain(|key| seen.contains(key));
        self.pending_views.retain(|key| seen.contains(key));
        for (index, ((key, record), version)) in std::mem::take(&mut self.photo_keys)
            .into_iter()
            .zip(std::mem::take(&mut self.records))
            .zip(std::mem::take(&mut self.preview_versions))
            .enumerate()
        {
            if seen.contains(&key) {
                let id = PhotoId(self.records.len());
                positions[index] = Some(id);
                self.photos.insert(key.clone(), id);
                self.photo_keys.push(key);
                self.records.push(record);
                if let Some(version) = &version {
                    *self.version_counts.entry(version.clone()).or_default() += 1;
                }
                self.preview_versions.push(version);
            }
        }
        let remap = |id: PhotoId| positions[id.0];
        self.choices = std::mem::take(&mut self.choices)
            .into_iter()
            .filter_map(|(id, choice)| Some((remap(id)?, choice)))
            .collect();
        self.skipped = std::mem::take(&mut self.skipped)
            .into_iter()
            .filter_map(remap)
            .collect();
        self.accepted = std::mem::take(&mut self.accepted)
            .into_iter()
            .filter_map(|(id, job)| Some((remap(id)?, job)))
            .collect();
        self.import_key = None;
        self.inspected_selection = None;
        self.checked_local = None;
        self.viewed_count = self
            .photo_keys
            .iter()
            .filter(|key| self.viewed.contains(*key))
            .count();
        self.rebuild_filtered_indices();
        self.refresh_open_indices();
        if let Some(current) = self.current {
            self.current = remap(current);
            if self.current.is_none() {
                self.invalidate_preview(false);
                self.current = (!self.records.is_empty())
                    .then(|| PhotoId(current.0.min(self.records.len() - 1)));
                self.ensure_visible_selection();
                self.schedule_progress();
            }
        }
        self.scroll_to = self.current.map(|id| id.0);
    }

    fn schedule_progress(&mut self) {
        self.progress_due
            .get_or_insert_with(|| Instant::now() + Duration::from_millis(280));
    }

    fn layout_changed(&mut self) {
        if self.saved_session.is_some() {
            self.layout_dirty = true;
            self.schedule_progress();
        }
    }

    fn mark_viewed(&mut self, photo: PhotoId) -> Option<String> {
        let key = self.photo_keys.get(photo.0)?;
        if !self.viewed.insert(key.clone()) {
            return None;
        }
        self.viewed_count += 1;
        if let Some(filter) = &mut self.file_filter
            && self.records[photo.0].has_kind(filter.kind)
        {
            filter.viewed_count += 1;
        }
        Some(key.clone())
    }

    fn record_displayed_photo(&mut self, ctx: &egui::Context) {
        if !self.review_progress_paused
            && let Some(photo) = self.current
            && let Some(key) = self.mark_viewed(photo)
        {
            self.pending_views.push(key);
            self.schedule_progress();
            ctx.request_repaint();
        }
    }

    pub(super) fn take_progress(
        &mut self,
        ctx: &egui::Context,
        flush: bool,
    ) -> Option<ReviewWrite> {
        let deadline = self.progress_due?;
        let delay = deadline.saturating_duration_since(Instant::now());
        if !flush && !delay.is_zero() {
            ctx.request_repaint_after(delay);
            return None;
        }
        let session = self.saved_session.clone()?;
        self.progress_due = None;
        let layout = std::mem::take(&mut self.layout_dirty).then(|| ReviewLayout {
            open_only: self.open_indices.is_some(),
            reverse_order: self.reverse_order,
            metadata_open: self.metadata_open,
            filmstrip_open: self.filmstrip_open,
            grid: self.source_grid,
        });
        Some(ReviewWrite::ReviewProgress {
            session,
            cursor: self
                .current
                .and_then(|photo| self.photo_keys.get(photo.0))
                .cloned(),
            viewed: std::mem::take(&mut self.pending_views),
            layout,
        })
    }

    pub(super) fn has_pending_writes(&self) -> bool {
        self.catalog_pending() || self.progress_due.is_some() || self.is_saving()
    }

    pub(super) fn decision_command(
        &mut self,
        token: u64,
        skip: Option<isize>,
    ) -> Option<crate::import::Command> {
        let id = self.current?;
        if self.is_saving() || self.catalog_pending() {
            return None;
        }
        let decision = if skip.is_some() {
            if self.checking_photo_mode() || self.accepted.contains_key(&id) {
                return None;
            }
            Decision::Skip
        } else {
            let (photo, choice) = self.pending_choice.take()?;
            if id != photo {
                return None;
            }
            Decision::Choose(self.files_for_choice(id, choice))
        };
        self.queue_decision(token, id, decision, skip)
    }

    fn latest_skip(&self) -> Option<PhotoId> {
        self.skip_history.iter().rev().find_map(|key| {
            let photo = *self.photos.get(key)?;
            (self.skipped.contains(&photo)
                && self
                    .filtered_kind()
                    .is_none_or(|kind| self.records[photo.0].has_kind(kind)))
            .then_some(photo)
        })
    }

    pub(super) fn undo_skip_command(&mut self, token: u64) -> Option<crate::import::Command> {
        if self.is_saving() || self.catalog_pending() {
            return None;
        }
        self.queue_decision(token, self.latest_skip()?, Decision::Unskip, None)
    }

    fn queue_decision(
        &mut self,
        token: u64,
        id: PhotoId,
        decision: Decision,
        skip: Option<isize>,
    ) -> Option<crate::import::Command> {
        let command = crate::import::Command::Decide {
            token,
            session: self.saved_session.clone()?,
            photo: self.photo_keys.get(id.0)?.clone(),
            decision: decision.clone(),
        };
        self.decision = Some((token, id, decision, skip));
        Some(command)
    }

    pub(super) fn finish_decision(&mut self, token: u64, success: bool) {
        let Some((pending, ..)) = &self.decision else {
            return;
        };
        if *pending != token {
            return;
        }
        let (_, photo, decision, skip) = self.decision.take().unwrap();
        if !success {
            return;
        }
        match decision {
            Decision::Skip => {
                if self.skipped.insert(photo) {
                    self.update_decision_counts(photo, 0, 1);
                    if let Some(key) = self.photo_keys.get(photo.0) {
                        self.skip_history.push(key.clone());
                    }
                }
                let _ = self.mark_viewed(photo);
                self.advance_after_decision(photo, skip.unwrap_or(1));
            }
            Decision::Unskip => {
                if self.skipped.remove(&photo) {
                    self.update_decision_counts(photo, 0, -1);
                    let key = &self.photo_keys[photo.0];
                    self.skip_history.retain(|entry| entry != key);
                    self.update_open_index(photo);
                    self.go_to(photo.0);
                    self.center_grid = true;
                }
            }
            Decision::Choose(files) => {
                let choice = choice_for_files(&self.records[photo.0], &files);
                let previous = self.choices.insert(photo, choice).unwrap_or_default();
                if previous != choice {
                    self.update_preview_version(photo);
                    self.preview_revision += 1;
                    if self.current == Some(photo) {
                        self.invalidate_preview(false);
                    }
                }
            }
        }
    }

    pub(super) fn accepted_job(&self) -> Option<&str> {
        self.accepted.get(&self.current?).map(String::as_str)
    }

    pub(super) fn session_key(&self) -> Option<&str> {
        self.saved_session.as_deref()
    }

    pub(super) fn undo_acceptance(&mut self, job: &Job, show_photo: bool) {
        if self.session_key() != Some(&job.source.session_key()) {
            return;
        }
        let Some(photo) = self
            .photos
            .get(&job.members[0].source.review_key())
            .copied()
        else {
            return;
        };
        if self.accepted.get(&photo) == Some(&job.id) {
            self.accepted.remove(&photo);
            self.update_decision_counts(photo, -1, 0);
            self.update_open_index(photo);
            self.ensure_visible_selection();
        }
        if show_photo && !self.is_saving() && self.current != Some(photo) {
            self.go_to(photo.0);
        }
    }

    pub(super) fn poll(&mut self, ctx: &egui::Context) {
        if !self.scanning || !self.connected() || self.is_saving() {
            return;
        }
        for _ in 0..8 {
            match self.workers.scans.try_recv() {
                Ok(ScanEvent::Records(batch)) => self.append_records(batch),
                Ok(ScanEvent::Warning { relative, error }) => {
                    self.warning_count += 1;
                    if self.warnings.len() < 20 {
                        let path = if relative.as_os_str().is_empty() {
                            &self.path
                        } else {
                            &relative
                        };
                        self.warnings.push(format!("{}: {error}", path.display()));
                    }
                }
                Ok(ScanEvent::Finished) => {
                    self.finish_catalog();
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.scanning {
                        self.scanning = false;
                        self.warning_count += 1;
                        self.warnings.push(
                            Language::current(ctx)
                                .text(
                                    "The source scanner stopped unexpectedly.",
                                    "Die Quellsuche wurde unerwartet beendet.",
                                )
                                .into(),
                        );
                    }
                    break;
                }
            }
        }
        if !self.workers.scans.is_empty() {
            ctx.request_repaint();
        }
    }

    fn strip_position(&self, position: usize) -> usize {
        if self.reverse_order {
            self.visible_count() - 1 - position
        } else {
            position
        }
    }

    fn filmstrip_index(&self, row: usize) -> usize {
        self.visible_index(self.strip_position(row))
    }

    fn filmstrip_row(&self, index: usize) -> Option<usize> {
        self.visible_position(index)
            .map(|position| self.strip_position(position))
    }

    fn neighbor(&self, offset: isize) -> Option<usize> {
        let row = self.filmstrip_row(self.current?.0)?;
        let next = row.checked_add_signed(offset)?;
        (next != row && next < self.visible_count()).then(|| self.filmstrip_index(next))
    }

    fn select(&mut self, offset: isize) {
        if let Some(next) = self.neighbor(offset) {
            self.go_to(next);
        }
    }

    fn advance_after_decision(&mut self, photo: PhotoId, offset: isize) {
        let current = self.current == Some(photo);
        if current {
            let next = self.neighbor(offset).or_else(|| {
                self.open_indices.as_ref()?;
                self.neighbor(-offset)
            });
            if let Some(next) = next {
                self.go_to(next);
                self.center_grid = true;
            } else if self.open_indices.is_some() {
                self.current = None;
                self.scroll_to = None;
                self.invalidate_preview(false);
            }
        }
        self.update_open_index(photo);
    }

    pub(in crate::app) fn go_to(&mut self, index: usize) {
        let Some(position) = self.visible_position(index) else {
            return;
        };
        let mut keep_prefetch = false;
        if let Some(previous) = self.current.and_then(|id| self.visible_position(id.0)) {
            let direction = if position < previous { -1 } else { 1 };
            keep_prefetch = position.abs_diff(previous) == 1 && direction == self.direction;
            self.direction = direction;
        }
        self.scroll_to = Some(index);
        self.current = Some(PhotoId(index));
        if self.saved_session.is_some() {
            self.schedule_progress();
        }
        self.arrow_repeat = None;
        self.invalidate_preview(keep_prefetch);
    }

    fn preview_file(&self) -> Option<&SourceFile> {
        self.preview_file_at(self.current?)
    }

    fn preview_file_at(&self, id: PhotoId) -> Option<&SourceFile> {
        let record = &self.records[id.0];
        let kind = self.filtered_kind().unwrap_or_else(|| {
            if record.has_kind(Kind::Jpeg) {
                Kind::Jpeg
            } else {
                Kind::Raw
            }
        });
        match record.files_of_kind(kind) {
            [only] => Some(only),
            files => {
                let choice = self.choices.get(&id)?;
                let selected = match kind {
                    Kind::Jpeg => choice.jpeg,
                    Kind::Raw => choice.raw,
                };
                selected.and_then(|index| files.get(index))
            }
        }
    }

    pub(super) fn members(&self, id: PhotoId) -> Vec<SourceFile> {
        if self.file_filter.is_some() {
            return self.preview_file_at(id).cloned().into_iter().collect();
        }
        self.files_for_choice(id, self.choices.get(&id).copied().unwrap_or_default())
    }

    fn files_for_choice(&self, id: PhotoId, choice: Members) -> Vec<SourceFile> {
        match &self.records[id.0] {
            Pairing::Pair { jpeg, raw } => vec![jpeg.clone(), raw.clone()],
            Pairing::JpegOnly(file) | Pairing::RawOnly(file) => vec![file.clone()],
            Pairing::Ambiguous { jpegs, raws } => choice
                .jpeg
                .map(|index| jpegs[index].clone())
                .into_iter()
                .chain(choice.raw.map(|index| raws[index].clone()))
                .collect(),
        }
    }

    fn member_selection(&self) -> Option<MemberSelection> {
        let photo = self.current?;
        Some(MemberSelection {
            photo,
            choice: self.choices.get(&photo).copied().unwrap_or_default(),
        })
    }

    fn has_members(&self) -> bool {
        self.member_selection().is_some_and(|selection| {
            if self.file_filter.is_some() {
                return self.preview_file_at(selection.photo).is_some();
            }
            !matches!(self.records[selection.photo.0], Pairing::Ambiguous { .. })
                || selection.choice != Members::default()
        })
    }

    pub(super) fn import_job_id(&mut self, source: &Folder, destination: &Folder) -> Option<&str> {
        let selection = self.member_selection()?;
        if self.import_key.as_ref().is_none_or(|cached| {
            cached.selection != selection
                || cached.source != source.identity
                || cached.destination != destination.identity
        }) {
            self.import_key = Some(ImportKey {
                selection,
                source: source.identity,
                destination: destination.identity,
                id: Job::new(
                    source.clone(),
                    destination.clone(),
                    self.members(selection.photo),
                )
                .ok()
                .map(|job| job.id),
            });
        }
        self.import_key.as_ref()?.id.as_deref()
    }

    pub(super) fn current(&self) -> Option<PhotoId> {
        self.current
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn skipped_count(&self) -> usize {
        self.skipped.len()
    }

    pub(super) fn is_saving(&self) -> bool {
        self.saving.is_some() || self.decision.is_some()
    }

    pub(super) fn begin_acceptance(&mut self, token: u64, photo: PhotoId) {
        self.saving = Some((token, photo));
    }

    pub(super) fn cancel_acceptance(&mut self) {
        self.saving = None;
    }

    pub(super) fn finish_acceptance(&mut self, token: u64, job: Option<String>) {
        let Some((pending, photo)) = self.saving else {
            return;
        };
        if pending != token {
            return;
        }

        self.cancel_acceptance();
        if let Some(job) = job {
            let newly_accepted = self.accepted.insert(photo, job).is_none();
            let was_skipped = self.skipped.remove(&photo);
            self.update_decision_counts(photo, newly_accepted as isize, -(was_skipped as isize));
            if was_skipped {
                let key = &self.photo_keys[photo.0];
                self.skip_history.retain(|entry| entry != key);
            }
            let _ = self.mark_viewed(photo);
            self.advance_after_decision(photo, 1);
        }
    }
}

fn choice_for_files(record: &Pairing, files: &[SourceFile]) -> Members {
    match record {
        Pairing::Ambiguous { jpegs, raws } => Members {
            jpeg: jpegs.iter().position(|file| files.contains(file)),
            raw: raws.iter().position(|file| files.contains(file)),
        },
        _ => Members::default(),
    }
}
