use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, OnceLock, Weak,
    atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
};
use std::thread;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded, select_biased};
use eframe::egui;

use crate::cache::Cache;
use crate::catalog::{Kind, SourceFile};
use crate::file_depth;
use crate::memory::{self, available_memory};
use crate::preview::{self, FitHistogram, Preview, Representation};
use crate::preview_disk::{self, DiskCache};
use crate::source::{FileIdentity, Root, file_identity, validate};
use crate::source_io::{SourceAccess, speculative, with_permit};

static VISIBLE_DECODER: Mutex<()> = Mutex::new(());
static SPECULATIVE_DECODER: Mutex<()> = Mutex::new(());
pub const MAX_LOOKAHEAD: usize = 256;
const THUMBNAIL_CACHE_BYTES: usize = 16 << 20;
const ORIGINAL_CACHE_BYTES: usize = 48 << 20;
const WORKER_POLL_INTERVAL: Duration = Duration::from_millis(20);

fn fit_cache_budget(available: Option<u64>) -> usize {
    // Keep most available RAM free for decode scratch space and other applications.
    let mib = match available.map(|bytes| bytes >> 20) {
        Some(8192..) => 1024,
        Some(4096..) => 512,
        Some(2048..) | None => 256,
        Some(1024..) => 128,
        Some(_) => 64,
    };
    mib << 20
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Key {
    pub file: SourceFile,
    pub representation: Representation,
}

pub type Pixels = Result<Arc<Preview>, String>;

pub struct ResultFrame {
    pub generation: u64,
    pub key: Key,
    pub pixels: Pixels,
    pub snapshot: bool,
}

pub struct Browser {
    source_root: PathBuf,
    fit_budget: usize,
    disk_cache: Option<Arc<DiskCache>>,
    foreground: Latest<(u64, Key, bool)>,
    histograms: Latest<Weak<FitHistogram>>,
    requested_histogram: Option<Weak<FitHistogram>>,
    background: Latest<(u64, Arc<[Key]>)>,
    details: Latest<(u64, Vec<SourceFile>)>,
    pub results: Receiver<ResultFrame>,
    state: Arc<State>,
}

#[derive(Clone)]
struct Binding {
    path: PathBuf,
    expected: Option<FileIdentity>,
    access: Arc<SourceAccess>,
}

impl Binding {
    fn open_file(&self, file: &SourceFile) -> io::Result<File> {
        let root = Root::open(&self.path)?;
        if let Some(expected) = self.expected
            && file_identity(root.handle())? != expected
        {
            return Err(io::Error::other(
                "Source identity changed. Rescan the folder.",
            ));
        }
        let input = root.open_file(&file.relative)?;
        validate(&input, file)?;
        Ok(input)
    }
}

pub struct OriginalFile {
    binding: Binding,
    pub file: SourceFile,
    cached: Option<Arc<Vec<u8>>>,
}

impl OriginalFile {
    pub fn root(&self) -> &Path {
        &self.binding.path
    }

    pub fn verified_path(&self) -> io::Result<PathBuf> {
        let access = &self.binding.access;
        let _lease = access.lease()?;
        read_slot(access, true, &|| true, || {
            self.binding.open_file(&self.file).map(drop)
        })?;
        Ok(self.binding.path.join(&self.file.relative))
    }

    pub fn write_to(&self, mut output: impl Write) -> io::Result<()> {
        let access = &self.binding.access;
        if let Some(bytes) = &self.cached {
            if access.is_open() {
                self.verified_path()?;
            }
            return output.write_all(bytes);
        }
        let _lease = access.lease()?;
        let mut input = read_slot(access, true, &|| true, || {
            self.binding.open_file(&self.file)
        })?;
        let mut buffer = vec![0; 512 * 1024];
        let mut remaining = self.file.len;
        while remaining != 0 {
            let length = remaining.min(buffer.len() as u64) as usize;
            let chunk = &mut buffer[..length];
            read_slot(access, true, &|| true, || input.read_exact(chunk))?;
            output.write_all(chunk)?;
            remaining -= length as u64;
        }
        read_slot(access, true, &|| true, || validate(&input, &self.file))
    }
}

struct State {
    binding: Mutex<Binding>,
    session: OnceLock<String>,
    cancelled: AtomicBool,
    ram_saving: AtomicBool,
    generation: AtomicU64,
    prefetch: Mutex<Prefetch>,
    result: Mutex<Latest<ResultFrame>>,
    selection: AtomicU64,
    previews: Mutex<Cache<Key, Pixels>>,
    thumbnails: Mutex<Cache<Key, Pixels>>,
    compressed: Mutex<Cache<SourceFile, Arc<Vec<u8>>>>,
    raw_detail: Mutex<Option<(SourceFile, Arc<preview::RawImage>)>>,
    depths: Mutex<Cache<SourceFile, Option<u8>>>,
}

#[derive(Default)]
struct Prefetch {
    revision: u64,
    active: Option<ActivePrefetch>,
    selected: Option<Key>,
    keys: Arc<[Key]>,
}

struct ActivePrefetch {
    key: Key,
    cancelled: bool,
    generation: Option<u64>,
}

impl Prefetch {
    fn replace(&mut self, selected: Option<Key>, keys: Arc<[Key]>) -> u64 {
        self.revision += 1;
        if let Some(active) = &mut self.active
            && active.generation.is_none()
            && !(matches!(active.key.representation, Representation::Fit(_))
                && keys.contains(&active.key))
        {
            active.cancelled = true;
        }
        self.selected = selected;
        self.keys = keys;
        self.revision
    }
}

impl State {
    fn is_current(&self, generation: u64) -> bool {
        !self.cancelled.load(Relaxed) && self.generation.load(Relaxed) == generation
    }

    fn publish(
        &self,
        generation: u64,
        key: Key,
        pixels: Pixels,
        snapshot: bool,
        repaint: &egui::Context,
    ) {
        let results = self.result.lock().unwrap();
        if self.is_current(generation) {
            results.replace(ResultFrame {
                generation,
                key,
                pixels,
                snapshot,
            });
            drop(results);
            repaint.request_repaint();
        }
    }

    fn preview_cache(&self, representation: Representation) -> &Mutex<Cache<Key, Pixels>> {
        if matches!(representation, Representation::Thumbnail) {
            &self.thumbnails
        } else {
            &self.previews
        }
    }

    fn cached(&self, key: &Key) -> Option<Pixels> {
        self.preview_cache(key.representation)
            .lock()
            .unwrap()
            .get(key)
            .cloned()
    }

    fn store(&self, key: &Key, pixels: &Pixels, keep: impl Fn(&Key) -> bool) -> bool {
        let bytes = pixels.as_ref().map_or(0, |preview| preview.byte_size());
        self.preview_cache(key.representation)
            .lock()
            .unwrap()
            .insert_protected(key.clone(), pixels.clone(), bytes, keep)
    }

    fn store_prefetched(&self, key: &Key, pixels: &Pixels) -> bool {
        let prefetch = self.prefetch.lock().unwrap();
        let active = prefetch.active.as_ref().unwrap();
        if active.cancelled {
            return false;
        }
        if active.generation.is_some() || !matches!(key.representation, Representation::Fit(_)) {
            return self.store(key, pixels, |_| false);
        }

        // Keep the selection and all earlier previews in the latest plan, even if
        // a more distant photo would fit after evicting one of them.
        let earlier: HashSet<_> = prefetch
            .keys
            .iter()
            .take_while(|earlier| *earlier != key)
            .filter(|key| matches!(key.representation, Representation::Fit(_)))
            .collect();
        self.store(key, pixels, |cached| {
            Some(cached) == prefetch.selected.as_ref() || earlier.contains(cached)
        })
    }
}

impl Browser {
    pub fn has_original(&self, file: &SourceFile) -> bool {
        self.state.compressed.lock().unwrap().get(file).is_some()
    }

    pub fn original(&self, file: SourceFile) -> OriginalFile {
        OriginalFile {
            binding: self.state.binding.lock().unwrap().clone(),
            cached: self.state.compressed.lock().unwrap().get(&file).cloned(),
            file,
        }
    }

    #[cfg(test)]
    pub fn start(
        path: PathBuf,
        expected: Option<FileIdentity>,
        ctx: egui::Context,
        disk_cache: Option<Arc<DiskCache>>,
    ) -> io::Result<Self> {
        Self::start_inner(
            path,
            expected,
            ctx,
            fit_cache_budget(available_memory()),
            disk_cache,
            Arc::new(SourceAccess::default()),
        )
    }

    #[cfg(test)]
    pub(crate) fn start_with_fit_budget(
        path: PathBuf,
        expected: Option<FileIdentity>,
        ctx: egui::Context,
        fit_budget: usize,
    ) -> io::Result<Self> {
        Self::start_inner(
            path,
            expected,
            ctx,
            fit_budget,
            None,
            Arc::new(SourceAccess::default()),
        )
    }

    pub fn start_bound(
        path: PathBuf,
        expected: Option<FileIdentity>,
        ctx: egui::Context,
        disk_cache: Option<Arc<DiskCache>>,
        access: Arc<SourceAccess>,
    ) -> io::Result<Self> {
        Self::start_inner(
            path,
            expected,
            ctx,
            fit_cache_budget(available_memory()),
            disk_cache,
            access,
        )
    }

    fn start_inner(
        path: PathBuf,
        expected: Option<FileIdentity>,
        ctx: egui::Context,
        fit_budget: usize,
        disk_cache: Option<Arc<DiskCache>>,
        access: Arc<SourceAccess>,
    ) -> io::Result<Self> {
        let (foreground, foreground_rx) = Latest::channel();
        let (histograms, histogram_rx) = Latest::channel();
        let (background, background_rx) = Latest::channel();
        let (details, details_rx) = Latest::channel();
        let (result_tx, results) = Latest::channel();
        let state = Arc::new(State {
            binding: Mutex::new(Binding {
                path: path.clone(),
                expected,
                access,
            }),
            session: OnceLock::new(),
            cancelled: false.into(),
            ram_saving: false.into(),
            generation: 0.into(),
            prefetch: Mutex::default(),
            result: Mutex::new(result_tx),
            selection: 0.into(),
            previews: Mutex::new(Cache::new(fit_budget, 1024)),
            thumbnails: Mutex::new(Cache::new(THUMBNAIL_CACHE_BYTES, 1024)),
            compressed: Mutex::new(Cache::new(ORIGINAL_CACHE_BYTES, 128)),
            raw_detail: Mutex::default(),
            depths: Mutex::new(Cache::new(4096, 1024)),
        });
        let browser = Self {
            source_root: path,
            fit_budget,
            disk_cache: disk_cache.clone(),
            foreground,
            histograms,
            requested_histogram: None,
            background,
            details,
            results,
            state: state.clone(),
        };
        let cache = disk_cache.as_ref().map(Arc::downgrade);
        let visible = Decoder::new(cache.clone(), state.clone());
        let visible_ctx = ctx.clone();
        thread::Builder::new()
            .name("visible-jpeg".into())
            .spawn(move || visible.run_visible(foreground_rx, histogram_rx, visible_ctx))?;

        let prefetch = Decoder::new(cache, state.clone());
        let prefetch_ctx = ctx.clone();
        thread::Builder::new()
            .name("speculative-jpeg".into())
            .spawn(move || prefetch.run_prefetch(background_rx, prefetch_ctx))?;

        let inspection = Decoder::new(None, state);
        thread::Builder::new()
            .name("file-bit-depth".into())
            .spawn(move || inspection.run_inspection(details_rx, ctx))?;

        Ok(browser)
    }

    pub fn set_ram_saving(&self, enabled: bool) {
        self.state.ram_saving.store(enabled, Relaxed);
        self.cancel_prefetch();
        let (fit, thumbnails, jpeg) = if enabled {
            (
                self.fit_budget.min(memory::SAVING_PREVIEW_CACHE_BYTES),
                memory::SAVING_THUMBNAIL_CACHE_BYTES,
                memory::SAVING_ORIGINAL_CACHE_BYTES,
            )
        } else {
            (self.fit_budget, THUMBNAIL_CACHE_BYTES, ORIGINAL_CACHE_BYTES)
        };
        let mut previews = self.state.previews.lock().unwrap();
        previews.retain(|pixels| pixels.is_ok());
        previews.set_budget(fit);
        drop(previews);
        let mut thumbnails_cache = self.state.thumbnails.lock().unwrap();
        thumbnails_cache.retain(|pixels| pixels.is_ok());
        thumbnails_cache.set_budget(thumbnails);
        drop(thumbnails_cache);
        self.state.compressed.lock().unwrap().set_budget(jpeg);
    }

    pub fn rebind(&mut self, path: PathBuf, expected: FileIdentity, access: Arc<SourceAccess>) {
        self.source_root.clone_from(&path);
        *self.state.binding.lock().unwrap() = Binding {
            path,
            expected: Some(expected),
            access,
        };
    }

    pub fn disconnect(&self, generation: u64) {
        self.invalidate(generation);
        self.release_raw_detail();
        self.state.selection.fetch_add(1, Relaxed);
        self.foreground.clear();
        self.background.clear();
        self.details.clear();
        self.state.result.lock().unwrap().clear();
    }

    pub fn invalidate(&self, generation: u64) {
        self.invalidate_visible(generation);
        self.cancel_prefetch();
    }

    pub fn release_raw_detail(&self) {
        *self.state.raw_detail.lock().unwrap() = None;
    }

    pub fn invalidate_visible(&self, generation: u64) {
        self.state.generation.store(generation, Relaxed);
        if let Some(active) = &mut self.state.prefetch.lock().unwrap().active
            && active.generation.is_some()
        {
            active.cancelled = true;
        }
    }

    pub fn cancel_prefetch(&self) {
        self.state
            .prefetch
            .lock()
            .unwrap()
            .replace(None, Arc::default());
    }

    pub fn request(&self, generation: u64, key: Key) {
        self.state.generation.store(generation, Relaxed);
        {
            let mut prefetch = self.state.prefetch.lock().unwrap();
            if let Some(active) = &mut prefetch.active {
                if !active.cancelled
                    && active.key == key
                    && matches!(key.representation, Representation::Fit(_))
                {
                    // Let the worker finish this preview and give its remaining reads priority.
                    active.generation = Some(generation);
                    prefetch.revision += 1;
                    return;
                }
                active.cancelled = true;
            }
            prefetch.revision += 1;
        }
        self.foreground.replace((generation, key, false));
    }

    pub fn set_session(&self, session: String) {
        let _ = self.state.session.set(session);
    }

    pub fn request_snapshot(&self, generation: u64, key: Key) -> bool {
        if self.disk_cache.is_none() || self.state.session.get().is_none() {
            return false;
        }
        self.state.generation.store(generation, Relaxed);
        self.foreground.replace((generation, key, true));
        true
    }

    pub fn local_versions(&self, session: &str) -> HashSet<String> {
        let mut versions: HashSet<_> = self
            .disk_cache
            .as_ref()
            .into_iter()
            .flat_map(|cache| cache.snapshot_versions())
            .collect();
        for cache in [&self.state.previews, &self.state.thumbnails] {
            let cache = cache.lock().unwrap();
            versions.extend(
                cache
                    .entries()
                    .filter(|(_, pixels)| pixels.is_ok())
                    .map(|(key, _)| preview_disk::snapshot_version(session, &key.file)),
            );
        }
        versions
    }

    pub fn prefetch(&self, selected: Option<Key>, keys: Vec<Key>) {
        let keys: Arc<[Key]> = keys.into();
        let plan = self
            .state
            .prefetch
            .lock()
            .unwrap()
            .replace(selected, keys.clone());
        self.background.replace((plan, keys));
    }

    pub fn cached(&self, key: &Key) -> Option<Pixels> {
        self.state.cached(key)
    }

    #[cfg(test)]
    pub fn prefetch_active(&self) -> bool {
        self.state.prefetch.lock().unwrap().active.is_some()
    }

    pub fn fit_for(&self, file: &SourceFile) -> Option<(Key, Arc<Preview>)> {
        self.state
            .previews
            .lock()
            .unwrap()
            .entries()
            .filter(|(key, _)| &key.file == file)
            .filter_map(|(key, pixels)| Some((key, pixels.as_ref().ok()?)))
            .max_by_key(|(_, preview)| preview.byte_size())
            .map(|(key, preview)| (key.clone(), preview.clone()))
    }

    pub fn remember_fit(&self, key: &Key, preview: &Arc<Preview>) {
        if let Some(cache) = &self.disk_cache {
            cache.remember(
                &self.source_root,
                self.state.session.get().map(String::as_str),
                key,
                preview,
            );
        }
    }

    pub fn remember_cached_fit(&self, key: &Key) {
        if self.disk_cache.is_some()
            && let Some(Ok(preview)) = self.cached(key)
        {
            self.remember_fit(key, &preview);
        }
    }

    pub fn request_histogram(&mut self, histogram: Option<&Arc<FitHistogram>>) {
        if let Some(histogram) = histogram {
            let identity = Arc::downgrade(histogram);
            if self
                .requested_histogram
                .as_ref()
                .is_some_and(|last| last.ptr_eq(&identity))
            {
                return;
            }
            self.requested_histogram = Some(identity.clone());
            if histogram.get().is_none() {
                self.histograms.replace(identity);
                return;
            }
        } else if self.requested_histogram.take().is_none() {
            return;
        }
        self.histograms.clear();
    }

    pub fn inspect(&self, files: Vec<SourceFile>) {
        let selection = self.state.selection.fetch_add(1, Relaxed) + 1;
        self.details.replace((selection, files));
    }

    pub fn bit_depth(&self, file: &SourceFile) -> Option<Option<u8>> {
        self.state.depths.lock().unwrap().get(file).copied()
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.state.cancelled.store(true, Relaxed);
    }
}

struct Decoder {
    binding: Binding,
    disk_cache: Option<Weak<DiskCache>>,
    state: Arc<State>,
}

enum PreviewInput {
    Complete(Arc<Vec<u8>>),
    Thumbnail(Arc<Preview>),
}

impl Decoder {
    fn new(disk_cache: Option<Weak<DiskCache>>, state: Arc<State>) -> Self {
        let binding = state.binding.lock().unwrap().clone();
        Self {
            binding,
            disk_cache,
            state,
        }
    }

    fn run_visible(
        mut self,
        requests: Receiver<(u64, Key, bool)>,
        histograms: Receiver<Weak<FitHistogram>>,
        ctx: egui::Context,
    ) {
        let state = self.state.clone();
        while !state.cancelled.load(Relaxed) {
            select_biased! {
                recv(requests) -> request => {
                    let Ok((generation, key, snapshot)) = request else { break };
                    if snapshot {
                        if state.is_current(generation) {
                            if let Some((key, preview)) = self.disk_cache.as_ref()
                                .and_then(Weak::upgrade)
                                .zip(state.session.get())
                                .and_then(|(cache, session)| cache.snapshot(session, &key))
                            {
                                state.publish(generation, key, Ok(Arc::new(preview)), true, &ctx);
                            } else {
                                state.publish(generation, key, Err("Vorschau benötigt die Karte".into()), true, &ctx);
                            }
                        }
                        continue;
                    }
                    self.binding = state.binding.lock().unwrap().clone();
                    let access = self.binding.access.clone();
                    let current = || access.is_open() && state.is_current(generation);
                    if current() {
                        let pixels = self.decode(
                            &key,
                            &VISIBLE_DECODER,
                            || true,
                            current,
                            &ctx,
                            |pixels| state.store(&key, pixels, |_| false),
                        );
                        if current() {
                            state.publish(generation, key, pixels, false, &ctx);
                        }
                    }
                }
                recv(histograms) -> histogram => {
                    let Ok(histogram) = histogram else { break };
                    if let Some(histogram) = histogram.upgrade() {
                        histogram.prepare();
                        ctx.request_repaint();
                    }
                }
                default(WORKER_POLL_INTERVAL) => {}
            }
        }
    }

    fn run_prefetch(mut self, requests: Receiver<(u64, Arc<[Key]>)>, ctx: egui::Context) {
        while !self.state.cancelled.load(Relaxed) {
            if let Ok((revision, keys)) = requests.recv_timeout(WORKER_POLL_INTERVAL) {
                self.prefetch_plan(revision, &keys, &ctx);
            }
        }
    }

    fn prefetch_plan(&mut self, revision: u64, keys: &[Key], ctx: &egui::Context) {
        let state = self.state.clone();
        self.binding = state.binding.lock().unwrap().clone();
        let access = self.binding.access.clone();
        let mut fit_cache_full = false;
        for key in keys {
            let fit = matches!(key.representation, Representation::Fit(_));
            if fit_cache_full && fit {
                continue;
            }
            {
                let mut prefetch = state.prefetch.lock().unwrap();
                if !access.is_open()
                    || state.cancelled.load(Relaxed)
                    || prefetch.revision != revision
                {
                    break;
                }
                if self.cached(key).is_some() {
                    continue;
                }
                prefetch.active = Some(ActivePrefetch {
                    key: key.clone(),
                    cancelled: false,
                    generation: None,
                });
            }
            let current = || {
                access.is_open()
                    && !state.cancelled.load(Relaxed)
                    && !state
                        .prefetch
                        .lock()
                        .unwrap()
                        .active
                        .as_ref()
                        .unwrap()
                        .cancelled
            };
            let visible = || {
                state
                    .prefetch
                    .lock()
                    .unwrap()
                    .active
                    .as_ref()
                    .unwrap()
                    .generation
                    .is_some()
            };
            let pixels = self.decode(key, &SPECULATIVE_DECODER, visible, current, ctx, |pixels| {
                let stored = state.store_prefetched(key, pixels);
                fit_cache_full = fit && !stored;
                stored
            });
            let active = state.prefetch.lock().unwrap().active.take().unwrap();
            if active.cancelled || !access.is_open() {
                continue;
            }
            if let Some(generation) = active.generation {
                state.publish(generation, key.clone(), pixels, false, ctx);
            } else {
                ctx.request_repaint();
            }
        }
    }

    fn run_inspection(mut self, requests: Receiver<(u64, Vec<SourceFile>)>, ctx: egui::Context) {
        let state = self.state.clone();
        while !state.cancelled.load(Relaxed) {
            if let Ok((selection, files)) = requests.recv_timeout(WORKER_POLL_INTERVAL) {
                self.binding = state.binding.lock().unwrap().clone();
                let access = self.binding.access.clone();
                let current = || {
                    access.is_open()
                        && !state.cancelled.load(Relaxed)
                        && state.selection.load(Relaxed) == selection
                };
                for file in files {
                    if !current() {
                        break;
                    }
                    if state.depths.lock().unwrap().get(&file).is_some() {
                        continue;
                    }
                    let depth = self.bit_depth(&file, &current);
                    if current() {
                        state.depths.lock().unwrap().insert(file, depth, 1);
                        ctx.request_repaint();
                    }
                }
            }
        }
    }

    fn open_file(&self, file: &SourceFile) -> io::Result<File> {
        self.binding.open_file(file)
    }

    fn bit_depth(&mut self, file: &SourceFile, current: &impl Fn() -> bool) -> Option<u8> {
        let compressed = self.state.compressed.lock().unwrap().get(file).cloned();
        if let Some(bytes) = compressed {
            return file_depth::read(
                file.kind,
                &file.relative,
                bytes.len() as u64,
                |offset, out| {
                    let start = offset as usize;
                    out.copy_from_slice(&bytes[start..start + out.len()]);
                    true
                },
            );
        }
        let _lease = self.binding.access.lease().ok()?;
        let mut input = read_slot(&self.binding.access, false, current, || {
            self.open_file(file)
        })
        .ok()?;
        let depth = file_depth::read(file.kind, &file.relative, file.len, |offset, out| {
            read_slot(&self.binding.access, false, current, || {
                input.seek(SeekFrom::Start(offset))?;
                input.read_exact(out)
            })
            .is_ok()
        });
        read_slot(&self.binding.access, false, current, || {
            validate(&input, file)
        })
        .ok()?;
        depth
    }

    fn cached(&self, key: &Key) -> Option<Pixels> {
        self.state.cached(key)
    }

    fn decode(
        &mut self,
        key: &Key,
        decoder: &Mutex<()>,
        visible: impl Fn() -> bool,
        current: impl Fn() -> bool,
        repaint: &egui::Context,
        store: impl FnOnce(&Pixels) -> bool,
    ) -> Pixels {
        if let Some(cached) = self.cached(key) {
            return cached;
        }
        let raw_detail = key.file.kind == Kind::Raw && key.representation.is_detail();
        if raw_detail {
            let cached = self
                .state
                .raw_detail
                .lock()
                .unwrap()
                .as_ref()
                .filter(|(file, _)| *file == key.file)
                .map(|(_, image)| image.clone());
            if let Some(image) = cached {
                return image.render(key.representation, &current).map(Arc::new);
            }
        }
        let pixels = if let Some(preview) = self.disk_preview(key, &visible, &current)? {
            Ok(Arc::new(preview))
        } else {
            let bytes = match self
                .read_input(key, &visible, &current, repaint)
                .map_err(|err| err.to_string())?
            {
                PreviewInput::Complete(bytes) => bytes,
                PreviewInput::Thumbnail(preview) => return Ok(preview),
            };
            let ram_saving = self.state.ram_saving.load(Relaxed);
            // Share the foreground decode slot in saving mode so two scratch buffers cannot grow together.
            let decoder = if ram_saving || key.file.kind == Kind::Raw {
                &VISIBLE_DECODER
            } else {
                decoder
            };
            let _guard = decoder.lock().unwrap();
            if !current() {
                return Err("Preview request changed".into());
            }
            match key.file.kind {
                Kind::Jpeg => {
                    preview::decode_current(&bytes, key.representation, ram_saving, &current)
                }
                Kind::Raw if raw_detail => {
                    let image = Arc::new(preview::RawImage::load(
                        bytes,
                        &key.file.relative,
                        false,
                        &current,
                    )?);
                    {
                        let mut cached = self.state.raw_detail.lock().unwrap();
                        if !current() {
                            return Err("Preview request changed".into());
                        }
                        *cached = Some((key.file.clone(), image.clone()));
                    }
                    image.render(key.representation, &current)
                }
                Kind::Raw => {
                    preview::decode_raw(bytes, &key.file.relative, key.representation, &current)
                }
            }
            .map(Arc::new)
        };
        if !key.representation.is_detail()
            && current()
            && store(&pixels)
            && let Ok(preview) = &pixels
            && matches!(key.representation, Representation::Fit(_))
        {
            let thumbnail = Arc::new(preview.thumbnail());
            let size = thumbnail.byte_size();
            self.state.thumbnails.lock().unwrap().insert(
                Key {
                    file: key.file.clone(),
                    representation: Representation::Thumbnail,
                },
                Ok(thumbnail),
                size,
            );
        }
        pixels
    }

    fn disk_preview(
        &mut self,
        key: &Key,
        visible: &impl Fn() -> bool,
        current: &impl Fn() -> bool,
    ) -> Result<Option<Preview>, String> {
        let Some(entry) = self
            .disk_cache
            .as_ref()
            .and_then(Weak::upgrade)
            .and_then(|cache| {
                preview_disk::open_fit(
                    cache.directory(),
                    &self.binding.path,
                    self.state.session.get().map(String::as_str),
                    key,
                )
            })
        else {
            return Ok(None);
        };
        let _lease = self
            .binding
            .access
            .lease()
            .map_err(|error| error.to_string())?;
        let source = read_slot(&self.binding.access, visible(), current, || {
            self.open_file(&key.file)
        })
        .map_err(|error| error.to_string())?;
        let Some(preview) = entry.load() else {
            return Ok(None);
        };
        read_slot(&self.binding.access, visible(), current, || {
            validate(&source, &key.file)
        })
        .map_err(|error| error.to_string())?;
        Ok(Some(preview))
    }

    fn read_input(
        &mut self,
        key: &Key,
        visible: &impl Fn() -> bool,
        current: &impl Fn() -> bool,
        repaint: &egui::Context,
    ) -> io::Result<PreviewInput> {
        let file = &key.file;
        if let Some(bytes) = self.state.compressed.lock().unwrap().get(file).cloned() {
            return Ok(PreviewInput::Complete(bytes));
        }
        let limit_mib = match file.kind {
            Kind::Jpeg => 48,
            Kind::Raw => 256,
        };
        if file.len > limit_mib << 20 {
            return Err(io::Error::other(format!(
                "{} exceeds the {limit_mib} MiB preview input limit",
                file.kind.label()
            )));
        }
        let _lease = self.binding.access.lease()?;
        let mut input = read_slot(&self.binding.access, visible(), current, || {
            self.open_file(file)
        })?;
        let size = file.len as usize;
        let mut bytes = Vec::new();
        if file.kind == Kind::Jpeg
            && (matches!(key.representation, Representation::Thumbnail)
                || (visible() && matches!(key.representation, Representation::Fit(_))))
        {
            let thumbnail_key = Key {
                file: file.clone(),
                representation: Representation::Thumbnail,
            };
            if self.cached(&thumbnail_key).is_none() {
                bytes.resize(size.min(128 * 1024), 0);
                read_slot(&self.binding.access, visible(), current, || {
                    input.read_exact(&mut bytes)
                })?;
                if current()
                    && let Some(preview) = preview::embedded_thumbnail(&bytes)
                {
                    read_slot(&self.binding.access, visible(), current, || {
                        validate(&input, file)
                    })?;
                    let preview = Arc::new(preview);
                    self.state.thumbnails.lock().unwrap().insert(
                        thumbnail_key,
                        Ok(preview.clone()),
                        preview.byte_size(),
                    );
                    repaint.request_repaint();
                    if matches!(key.representation, Representation::Thumbnail) {
                        return Ok(PreviewInput::Thumbnail(preview));
                    }
                }
            }
        }
        let read = bytes.len();
        bytes.resize(size, 0);
        for chunk in bytes[read..].chunks_mut(512 * 1024) {
            read_slot(&self.binding.access, visible(), current, || {
                input.read_exact(chunk)
            })?;
        }
        read_slot(&self.binding.access, visible(), current, || {
            validate(&input, file)
        })?;
        let bytes = Arc::new(bytes);
        self.state
            .compressed
            .lock()
            .unwrap()
            .insert(file.clone(), bytes.clone(), bytes.len());
        Ok(PreviewInput::Complete(bytes))
    }
}

fn read_slot<T>(
    access: &SourceAccess,
    visible: bool,
    current: &impl Fn() -> bool,
    read: impl FnOnce() -> io::Result<T>,
) -> io::Result<T> {
    let checked = || {
        access.check()?;
        if current() {
            read().inspect_err(|_| access.report_fault())
        } else {
            Err(io::Error::other("Preview request changed"))
        }
    };
    if visible {
        with_permit(true, checked)
    } else {
        speculative(checked)
    }
}

struct Latest<T>(Sender<T>, Receiver<T>);

impl<T> Latest<T> {
    fn channel() -> (Self, Receiver<T>) {
        let (sender, receiver) = bounded(1);
        (Self(sender, receiver.clone()), receiver)
    }

    fn replace(&self, value: T) {
        if let Err(TrySendError::Full(value)) = self.0.try_send(value) {
            let _ = self.1.try_recv();
            let _ = self.0.try_send(value);
        }
    }

    fn clear(&self) {
        let _ = self.1.try_recv();
    }
}

#[cfg(test)]
mod tests;
