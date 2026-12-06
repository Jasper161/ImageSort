use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

use crossbeam_channel::{Receiver, Sender, bounded, select_biased, unbounded};
use serde::{Deserialize, Serialize};

use crate::browse::Key;
use crate::catalog::SourceFile;
use crate::preferences::PreviewCacheLimit;
use crate::preview::{
    EXIF_FIELDS, MAX_FIT_BYTES, PixelRegion, Preview, Representation, opaque_jpeg_image,
};

const ENTRY_LIMIT: usize = 2048;
const HEADER_LIMIT: usize = 64 << 10;
// Bump the directory version when the fit output or on-disk format changes.
const DIRECTORY: &str = "preview-cache-v1";
const STAGING: &str = "writing.tmp";

pub struct DiskCache {
    directory: PathBuf,
    requests: Option<Sender<Save>>,
    limits: Sender<u64>,
    worker: Option<JoinHandle<()>>,
    index: Arc<Index>,
}

struct Save {
    name: String,
    preview: Arc<Preview>,
}

#[derive(Default)]
struct Index {
    entries: Mutex<Option<HashMap<String, SystemTime>>>,
    used_bytes: Mutex<Option<u64>>,
    ready: Condvar,
}

impl DiskCache {
    pub fn start_default(limit: PreviewCacheLimit) -> Option<Arc<Self>> {
        Self::start_with_limit(cache_directory()?, limit).ok()
    }

    #[cfg(test)]
    pub(crate) fn start(directory: PathBuf) -> io::Result<Arc<Self>> {
        Self::start_with_limit(directory, PreviewCacheLimit::default())
    }

    fn start_with_limit(directory: PathBuf, limit: PreviewCacheLimit) -> io::Result<Arc<Self>> {
        let (requests, receiver) = bounded(2);
        let (limits, limit_changes) = unbounded();
        let target = directory.clone();
        let index = Arc::new(Index::default());
        let lookup = index.clone();
        let worker = thread::Builder::new()
            .name("preview-cache-writer".into())
            .spawn(move || write_queue(&target, receiver, limit_changes, limit, &lookup))?;
        Ok(Arc::new(Self {
            directory,
            requests: Some(requests),
            limits,
            worker: Some(worker),
            index,
        }))
    }

    pub fn set_limit(&self, limit: PreviewCacheLimit) {
        let _ = self.limits.send(limit.bytes());
    }

    pub fn used_bytes(&self) -> Option<u64> {
        *self.index.used_bytes.lock().unwrap()
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn remember(&self, root: &Path, session: Option<&str>, key: &Key, preview: &Arc<Preview>) {
        if let Some(requests) = &self.requests
            && let Some(name) = entry_name(root, session, key)
        {
            let _ = requests.try_send(Save {
                name,
                preview: preview.clone(),
            });
        }
    }

    pub fn snapshot_versions(&self) -> Vec<String> {
        let entries = self.index.entries.lock().unwrap();
        entries
            .iter()
            .flat_map(|entries| entries.keys())
            .filter_map(|name| snapshot_name(name).map(|(version, _)| version.to_owned()))
            .collect()
    }

    pub fn snapshot(&self, session: &str, key: &Key) -> Option<(Key, Preview)> {
        let Representation::Fit(wanted) = key.representation else {
            return None;
        };
        let version = snapshot_version(session, &key.file);
        let mut variants = {
            let entries = self
                .index
                .ready
                .wait_while(self.index.entries.lock().unwrap(), |entries| {
                    entries.is_none()
                })
                .unwrap();
            entries
                .as_ref()?
                .iter()
                .filter_map(|(name, modified)| {
                    let (candidate, viewport) = snapshot_name(name)?;
                    (candidate == version).then(|| (name.clone(), viewport, *modified))
                })
                .collect::<Vec<_>>()
        };
        variants.sort_unstable_by_key(|(_, viewport, modified)| {
            (
                viewport[0]
                    .abs_diff(wanted[0])
                    .saturating_add(viewport[1].abs_diff(wanted[1])),
                std::cmp::Reverse(*modified),
            )
        });
        for (name, viewport, _) in variants {
            if let Some(preview) = open_entry(&self.directory, &name).and_then(CachedFile::load) {
                return Some((
                    Key {
                        file: key.file.clone(),
                        representation: Representation::Fit(viewport),
                    },
                    preview,
                ));
            }
            if let Some(entries) = self.index.entries.lock().unwrap().as_mut() {
                entries.remove(&name);
            }
        }
        None
    }
}

impl Drop for DiskCache {
    fn drop(&mut self) {
        drop(self.requests.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn cache_directory() -> Option<PathBuf> {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)?;
    #[cfg(target_os = "linux")]
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))?;
    #[cfg(target_os = "macos")]
    let base = PathBuf::from(std::env::var_os("HOME")?).join("Library/Caches");
    base.is_absolute()
        .then(|| base.join("ImageSort").join(DIRECTORY))
}

pub fn snapshot_version(session: &str, file: &SourceFile) -> String {
    let mut hash = blake3::Hasher::new();
    hash.update(session.as_bytes());
    hash.update(&serde_json::to_vec(file).expect("source version is serializable"));
    hash.finalize().to_hex().to_string()
}

fn snapshot_name(name: &str) -> Option<(&str, [usize; 2])> {
    let (version, size) = name.strip_suffix(".fit")?.split_once('.')?;
    if !is_digest(version) {
        return None;
    }
    let (width, height) = size.split_once('x')?;
    Some((version, [width.parse().ok()?, height.parse().ok()?]))
}

fn is_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn entry_name(root: &Path, session: Option<&str>, key: &Key) -> Option<String> {
    let Representation::Fit([width, height]) = key.representation else {
        return None;
    };
    if let Some(session) = session {
        let version = snapshot_version(session, &key.file);
        return Some(format!("{version}.{width}x{height}.fit"));
    }
    let mut hash = blake3::Hasher::new();
    let root = root.as_os_str().as_encoded_bytes();
    hash.update(&(root.len() as u64).to_le_bytes());
    hash.update(root);
    hash.update(&serde_json::to_vec(&(&key.file, [width, height])).ok()?);
    Some(format!("{}.fit", hash.finalize().to_hex()))
}

pub struct CachedFile {
    path: PathBuf,
    file: File,
}

#[cfg(test)]
pub fn open(directory: &Path, root: &Path, key: &Key) -> Option<CachedFile> {
    open_fit(directory, root, None, key)
}

pub fn open_fit(
    directory: &Path,
    root: &Path,
    session: Option<&str>,
    key: &Key,
) -> Option<CachedFile> {
    open_entry(directory, &entry_name(root, session, key)?).or_else(|| {
        session?;
        open_entry(directory, &entry_name(root, None, key)?)
    })
}

fn open_entry(directory: &Path, name: &str) -> Option<CachedFile> {
    let path = directory.join(name);
    let file = File::open(&path).ok()?;
    Some(CachedFile { path, file })
}

impl CachedFile {
    pub fn load(mut self) -> Option<Preview> {
        let preview = read_preview(&mut self.file);
        if preview.is_none() {
            // Incomplete or invalid entries are replaceable after decoding the source.
            drop(self.file);
            let _ = fs::remove_file(self.path);
        }
        preview
    }
}

#[derive(Serialize, Deserialize)]
struct Header {
    size: [usize; 2],
    original: [usize; 2],
    oriented: [usize; 2],
    metadata: Vec<(usize, String)>,
    digest: [u8; 32],
}

fn read_preview(file: &mut File) -> Option<Preview> {
    let info = file.metadata().ok()?;
    if !info.is_file() {
        return None;
    }
    let mut length = [0; 4];
    file.read_exact(&mut length).ok()?;
    let length = u32::from_le_bytes(length) as usize;
    if length > HEADER_LIMIT {
        return None;
    }
    let mut header = vec![0; length];
    file.read_exact(&mut header).ok()?;
    let header: Header = serde_json::from_slice(&header).ok()?;
    let [width, height] = header.size;
    let bytes = width.checked_mul(height)?.checked_mul(4)?;
    if bytes == 0
        || bytes > MAX_FIT_BYTES
        || info.len() != (4 + length + bytes) as u64
        || header.original.contains(&0)
        || header.oriented.contains(&0)
    {
        return None;
    }
    let metadata = header
        .metadata
        .into_iter()
        .map(|(index, value)| Some((EXIF_FIELDS.get(index)?.0, value)))
        .collect::<Option<_>>()?;
    let mut pixels = vec![0; bytes];
    file.read_exact(&mut pixels).ok()?;
    if *blake3::hash(&pixels).as_bytes() != header.digest {
        return None;
    }
    Some(Preview {
        image: opaque_jpeg_image(header.size, pixels),
        original: header.original,
        oriented: header.oriented,
        region: PixelRegion {
            origin: [0, 0],
            size: header.oriented,
        },
        divisor: 1,
        metadata,
        histogram: Default::default(),
    })
}

struct Entry {
    bytes: u64,
    modified: SystemTime,
}

struct Writer<'a> {
    directory: &'a Path,
    entries: HashMap<String, Entry>,
    bytes: u64,
    budget: u64,
    changes: Vec<(String, Option<SystemTime>)>,
    _lock: File,
}

fn write_queue(
    directory: &Path,
    receiver: Receiver<Save>,
    limits: Receiver<u64>,
    limit: PreviewCacheLimit,
    index: &Index,
) {
    let writer = Writer::open(directory, limit.bytes());
    let publish = |writer: Option<&Writer<'_>>| {
        *index.entries.lock().unwrap() = Some(
            writer
                .into_iter()
                .flat_map(|writer| writer.entries.iter())
                .map(|(name, entry)| (name.clone(), entry.modified))
                .collect(),
        );
        index.ready.notify_all();
        *index.used_bytes.lock().unwrap() = writer.map(|writer| writer.bytes);
    };
    publish(writer.as_ref().ok());
    let Ok(mut writer) = writer else {
        return;
    };
    writer.changes.clear();
    loop {
        select_biased! {
            recv(limits) -> limit => {
                let Ok(limit) = limit else { break };
                writer.budget = limit;
                let _ = writer.prune(0, 0);
            }
            recv(receiver) -> save => {
                let Ok(save) = save else { break };
                let _ = writer.save(save);
            }
        }
        if !writer.changes.is_empty() {
            let mut entries = index.entries.lock().unwrap();
            let entries = entries.as_mut().expect("published cache index");
            for (name, modified) in writer.changes.drain(..) {
                if let Some(modified) = modified {
                    entries.insert(name, modified);
                } else {
                    entries.remove(&name);
                }
            }
        }
        *index.used_bytes.lock().unwrap() = Some(writer.bytes);
    }
}

impl<'a> Writer<'a> {
    fn open(directory: &'a Path, budget: u64) -> io::Result<Self> {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(directory)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("cache.lock"))?;
        lock.try_lock()?;
        let _ = fs::remove_file(directory.join(STAGING));
        let mut entries = HashMap::new();
        for file in fs::read_dir(directory)? {
            let file = file?;
            let Ok(name) = file.file_name().into_string() else {
                continue;
            };
            if !(snapshot_name(&name).is_some() || name.strip_suffix(".fit").is_some_and(is_digest))
                || !file.file_type()?.is_file()
            {
                continue;
            }
            let info = file.metadata()?;
            entries.insert(
                name,
                Entry {
                    bytes: info.len(),
                    modified: info.modified().unwrap_or(UNIX_EPOCH),
                },
            );
        }
        let bytes = entries.values().map(|entry| entry.bytes).sum();
        let mut writer = Self {
            directory,
            entries,
            bytes,
            budget,
            changes: Vec::new(),
            _lock: lock,
        };
        writer.prune(0, 0)?;
        Ok(writer)
    }

    fn prune(&mut self, incoming_bytes: u64, incoming_entries: usize) -> io::Result<()> {
        while self.bytes + incoming_bytes > self.budget
            || self.entries.len() + incoming_entries > ENTRY_LIMIT
        {
            let name = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.modified)
                .map(|(name, _)| name.clone())
                .expect("cache contains entries to evict");
            match fs::remove_file(self.directory.join(&name)) {
                Ok(()) => (),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(error),
            }
            self.bytes -= self.entries.remove(&name).unwrap().bytes;
            self.changes.push((name, None));
        }
        Ok(())
    }

    fn save(&mut self, save: Save) -> io::Result<()> {
        let name = save.name;
        let path = self.directory.join(&name);
        let modified = SystemTime::now();
        if let Some(entry) = self.entries.get_mut(&name) {
            match OpenOptions::new().write(true).open(&path) {
                Ok(file) => {
                    if file.set_modified(modified).is_ok() {
                        entry.modified = modified;
                        self.changes.push((name, Some(modified)));
                    }
                    return Ok(());
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    self.bytes -= self.entries.remove(&name).unwrap().bytes;
                    self.changes.push((name.clone(), None));
                }
                Err(error) => return Err(error),
            }
        }

        let image = &save.preview.image;
        let pixels = bytemuck::cast_slice(&image.pixels);
        if pixels.len() > MAX_FIT_BYTES {
            return Ok(());
        }
        let header = serde_json::to_vec(&Header {
            size: image.size,
            original: save.preview.original,
            oriented: save.preview.oriented,
            metadata: save
                .preview
                .metadata
                .iter()
                .filter_map(|(label, value)| {
                    let index = EXIF_FIELDS.iter().position(|(name, _)| name == label)?;
                    Some((index, value.clone()))
                })
                .collect(),
            digest: *blake3::hash(pixels).as_bytes(),
        })?;
        if header.len() > HEADER_LIMIT {
            return Ok(());
        }
        let bytes = (4 + header.len() + pixels.len()) as u64;
        if bytes > self.budget {
            return Ok(());
        }
        self.prune(bytes, 1)?;
        let staging = self.directory.join(STAGING);
        let written = (|| {
            let mut options = OpenOptions::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.write(true).create_new(true).open(&staging)?;
            file.write_all(&(header.len() as u32).to_le_bytes())?;
            file.write_all(&header)?;
            file.write_all(pixels)?;
            drop(file);
            fs::rename(&staging, path)
        })();
        if written.is_err() {
            let _ = fs::remove_file(&staging);
        }
        written?;
        self.bytes += bytes;
        self.changes.push((name.clone(), Some(modified)));
        self.entries.insert(name, Entry { bytes, modified });
        Ok(())
    }
}

#[test]
fn disk_quota_evicts_the_oldest_entry_first() {
    use std::time::{Duration, Instant};

    let directory = tempfile::tempdir().unwrap();
    let old = directory.path().join(format!("{}.fit", "0".repeat(64)));
    let recent = directory.path().join(format!("{}.fit", "1".repeat(64)));
    for (path, age_in_seconds) in [(&old, 60), (&recent, 10)] {
        let mut file = File::create(path).unwrap();
        file.write_all(&[0; 10]).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(age_in_seconds))
            .unwrap();
    }
    let cache = DiskCache::start(directory.path().to_owned()).unwrap();
    let wait_for_bytes = |expected| {
        let deadline = Instant::now() + Duration::from_secs(3);
        while cache.used_bytes() != Some(expected) {
            assert!(
                Instant::now() < deadline,
                "cache never reported {expected} bytes"
            );
            thread::sleep(Duration::from_millis(5));
        }
    };
    wait_for_bytes(20);
    cache.limits.send(10).unwrap();
    wait_for_bytes(10);
    assert!(!old.exists());
    assert!(recent.is_file());
}
