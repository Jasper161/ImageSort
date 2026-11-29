use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crossbeam_channel::{Receiver, SendTimeoutError, Sender, bounded};
use eframe::egui;

use crate::browse::Browser;
use crate::catalog::{Kind, Pairing, SourceFile, natural_name, pair_directory};
use crate::import::{Destination, Folder, Job, State};
use crate::preview_disk::DiskCache;
use crate::source::{Directory, Entry, Root};
use crate::source::{FileIdentity, file_identity};
use crate::source_io::{SourceAccess, with_permit};

const CHECK_INTERVAL: Duration = Duration::from_millis(20);

pub enum ScanEvent {
    Records(Vec<Pairing>),
    Warning { relative: PathBuf, error: io::Error },
    Finished,
}

pub struct Workers {
    pub scans: Receiver<ScanEvent>,
    pub browser: Browser,
    access: Arc<SourceAccess>,
}

impl Workers {
    #[cfg(test)]
    pub fn start(
        path: PathBuf,
        expected: Option<FileIdentity>,
        ctx: egui::Context,
    ) -> io::Result<Self> {
        Self::start_with_cache(path, expected, ctx, None)
    }

    #[cfg(test)]
    pub fn start_with_cache(
        path: PathBuf,
        expected: Option<FileIdentity>,
        ctx: egui::Context,
        disk_cache: Option<Arc<DiskCache>>,
    ) -> io::Result<Self> {
        Self::start_bound(
            path,
            expected,
            ctx,
            disk_cache,
            Arc::new(SourceAccess::default()),
            true,
        )
    }

    pub fn start_bound(
        path: PathBuf,
        expected: Option<FileIdentity>,
        ctx: egui::Context,
        disk_cache: Option<Arc<DiskCache>>,
        access: Arc<SourceAccess>,
        scan: bool,
    ) -> io::Result<Self> {
        let browser = Browser::start_bound(
            path.clone(),
            expected,
            ctx.clone(),
            disk_cache,
            access.clone(),
        )?;
        let scans = if scan {
            Scanner::start(path, expected, ctx, access.clone())?
        } else {
            crossbeam_channel::never()
        };
        Ok(Self {
            scans,
            browser,
            access,
        })
    }

    pub fn reconnect(
        &mut self,
        path: PathBuf,
        expected: FileIdentity,
        ctx: egui::Context,
        access: Arc<SourceAccess>,
        scan: bool,
    ) -> io::Result<()> {
        let scans = if scan {
            Scanner::start(path.clone(), Some(expected), ctx, access.clone())?
        } else {
            crossbeam_channel::never()
        };
        self.access = access.clone();
        self.scans = scans;
        self.browser.rebind(path, expected, access);
        Ok(())
    }

    pub fn online(&self) -> bool {
        self.access.is_open()
    }

    pub fn load_imports(
        &mut self,
        folder: Folder,
        jobs: Vec<Job>,
        ctx: egui::Context,
    ) -> io::Result<()> {
        self.scans = Scanner::spawn("import-gallery", ctx, self.access.clone(), |scanner| {
            scanner.run_imports(folder, jobs);
        })?;
        Ok(())
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        self.access.stop();
    }
}

struct Scanner {
    scan_tx: Sender<ScanEvent>,
    access: Arc<SourceAccess>,
    ctx: egui::Context,
}

enum ScanTask {
    Directory(PathBuf),
    Publish(Vec<SourceFile>),
}

impl Scanner {
    fn start(
        path: PathBuf,
        expected: Option<FileIdentity>,
        ctx: egui::Context,
        access: Arc<SourceAccess>,
    ) -> io::Result<Receiver<ScanEvent>> {
        Self::spawn("source-scanner", ctx, access, move |scanner| {
            scanner.run(&path, expected)
        })
    }

    fn spawn(
        name: &str,
        ctx: egui::Context,
        access: Arc<SourceAccess>,
        run: impl FnOnce(Self) + Send + 'static,
    ) -> io::Result<Receiver<ScanEvent>> {
        let (scan_tx, scans) = bounded(8);
        let scanner = Self {
            scan_tx,
            access,
            ctx,
        };
        thread::Builder::new()
            .name(name.into())
            .spawn(move || run(scanner))?;
        Ok(scans)
    }

    fn run_imports(&self, folder: Folder, mut jobs: Vec<Job>) {
        let Ok(_lease) = self.access.lease() else {
            return;
        };
        let destination = match self.read(|| Destination::open(&folder)) {
            Ok(destination) => destination,
            Err(error) => {
                self.warn(folder.path, error);
                self.emit(ScanEvent::Finished);
                return;
            }
        };
        jobs.retain(|job| job.state == State::Imported && !job.members.is_empty());
        jobs.sort_unstable_by(|a, b| {
            natural_name(a.members[0].source.name(), b.members[0].source.name())
                .then_with(|| a.id.cmp(&b.id))
        });
        let mut batch = Vec::with_capacity(24);
        for job in jobs {
            if !self.access.is_open() {
                return;
            }
            let mut jpeg = None;
            let mut raw = None;
            for member in &job.members {
                if let Ok(file) = self.read(|| destination.published_file(member)) {
                    match file.kind {
                        Kind::Jpeg => jpeg = Some(file),
                        Kind::Raw => raw = Some(file),
                    }
                }
            }
            match (jpeg, raw) {
                (Some(jpeg), Some(raw)) => batch.push(Pairing::Pair { jpeg, raw }),
                (Some(jpeg), None) => batch.push(Pairing::JpegOnly(jpeg)),
                (None, Some(raw)) => batch.push(Pairing::RawOnly(raw)),
                (None, None) => continue,
            }
            if batch.len() == 24 {
                self.emit(ScanEvent::Records(std::mem::replace(
                    &mut batch,
                    Vec::with_capacity(24),
                )));
            }
        }
        if !batch.is_empty() {
            self.emit(ScanEvent::Records(batch));
        }
        self.emit(ScanEvent::Finished);
    }

    fn read<T>(&self, read: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        with_permit(false, || {
            self.access.check()?;
            read().inspect_err(|_| self.access.report_fault())
        })
    }

    fn run(&self, path: &Path, expected: Option<FileIdentity>) {
        let Ok(_lease) = self.access.lease() else {
            return;
        };
        let root = match self.read(|| {
            let root = Root::open(path)?;
            if let Some(expected) = expected
                && file_identity(root.handle())? != expected
            {
                return Err(io::Error::other(
                    "The selected source changed. Choose it again.",
                ));
            }
            Ok(root)
        }) {
            Ok(root) => root,
            Err(error) => {
                self.emit(ScanEvent::Warning {
                    relative: PathBuf::new(),
                    error,
                });
                self.emit(ScanEvent::Finished);
                return;
            }
        };
        let mut pending = vec![ScanTask::Directory(PathBuf::new())];
        while let Some(task) = pending.pop() {
            if !self.access.is_open() {
                return;
            }
            match task {
                ScanTask::Directory(relative) => {
                    self.scan_directory(&root, &relative, &mut pending)
                }
                ScanTask::Publish(files) => self.publish(files),
            }
        }
        if let Err(error) = self.read(|| {
            let current = Root::open(path)?;
            if file_identity(current.handle())? != file_identity(root.handle())? {
                return Err(io::Error::other(
                    "The selected source changed during scanning",
                ));
            }
            Ok(())
        }) {
            self.warn(PathBuf::new(), error);
        }
        self.emit(ScanEvent::Finished);
    }

    fn scan_directory(&self, root: &Root, relative: &Path, pending: &mut Vec<ScanTask>) {
        let reader = self.read(|| -> io::Result<_> {
            let directory = root.directory(relative)?;
            let entries = directory.entries()?;
            Ok((directory, entries))
        });
        let (directory, entries) = match reader {
            Ok(reader) => reader,
            Err(error) => {
                self.warn(relative.to_owned(), error);
                return;
            }
        };

        let mut children = Vec::new();
        let mut files = Vec::new();
        let mut entries = entries;
        let mut unreadable_stems = std::collections::HashSet::new();
        loop {
            let entry = match self.read(|| entries.next().transpose()) {
                Ok(Some(entry)) => entry,
                Ok(None) => break,
                Err(error) => {
                    self.warn(relative.to_owned(), error);
                    return;
                }
            };
            let name = entry.file_name();
            if !self.inspect(&directory, relative, &name, &mut children, &mut files)
                && let Some(stem) = Path::new(&name).file_stem()
            {
                unreadable_stems.insert(stem.to_ascii_lowercase());
            }
        }

        children.sort_by(|left, right| natural_name(left, right));
        let (dcim, other): (Vec<_>, Vec<_>) = children.into_iter().partition(|name| {
            relative.as_os_str().is_empty() && name.as_encoded_bytes().eq_ignore_ascii_case(b"DCIM")
        });
        pending.extend(
            other
                .into_iter()
                .rev()
                .map(|name| ScanTask::Directory(relative.join(name))),
        );
        if !unreadable_stems.is_empty() {
            files.retain(|file| {
                Path::new(file.name())
                    .file_stem()
                    .is_none_or(|stem| !unreadable_stems.contains(&stem.to_ascii_lowercase()))
            });
        }
        pending.push(ScanTask::Publish(files));
        pending.extend(
            dcim.into_iter()
                .rev()
                .map(|name| ScanTask::Directory(relative.join(name))),
        );
    }

    fn inspect(
        &self,
        directory: &Directory,
        relative: &Path,
        name: &OsStr,
        children: &mut Vec<OsString>,
        files: &mut Vec<SourceFile>,
    ) -> bool {
        let name_path = Path::new(name);
        let kind = name_path.extension().and_then(Kind::from_extension);
        match self.read(|| directory.inspect(name, kind.is_some())) {
            Ok(Some(Entry::Directory)) => children.push(name.to_owned()),
            Ok(Some(Entry::File {
                len,
                modified,
                identity,
            })) => {
                if let Some(kind) = kind {
                    files.push(SourceFile {
                        relative: relative.join(name),
                        kind,
                        len,
                        modified,
                        identity,
                    });
                }
            }
            Ok(None) => (),
            Err(error) => {
                self.warn(relative.join(name), error);
                return false;
            }
        }
        true
    }

    fn publish(&self, files: Vec<SourceFile>) {
        let mut pairs = pair_directory(files).into_iter();
        loop {
            let batch: Vec<_> = pairs.by_ref().take(128).collect();
            if batch.is_empty() || !self.access.is_open() {
                break;
            }
            self.emit(ScanEvent::Records(batch));
        }
    }

    fn warn(&self, relative: PathBuf, error: io::Error) {
        self.emit(ScanEvent::Warning { relative, error });
    }

    fn emit(&self, mut event: ScanEvent) {
        while self.access.is_open() {
            match self.scan_tx.send_timeout(event, CHECK_INTERVAL) {
                Ok(()) => {
                    self.ctx.request_repaint();
                    return;
                }
                Err(SendTimeoutError::Timeout(pending)) => {
                    event = pending;
                }
                Err(SendTimeoutError::Disconnected(_)) => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn scans_dcim_first_and_pairs_only_exact_native_stems_in_each_directory() {
        let temp = tempfile::tempdir().unwrap();
        for (relative, names) in [
            (
                "DCIM/100APPLE",
                &[
                    "CAP10.JPG",
                    "CAP2.JPG",
                    "cap2.nEf",
                    "cap3.dng",
                    "cap3.cr2",
                    "Cap02.RAF",
                    "Ä.JPG",
                    "ä.NEF",
                    "IGNORE.TXT",
                ][..],
            ),
            (
                "DCIM/200APPLE",
                &["CAP10.RAW", "CAP10.ARW", "CAP3.JPG", "CAP3.jpeg"],
            ),
            ("", &["ROOT.JPG"]),
            ("backup", &["CAP2.CR3"]),
        ] {
            let dir = temp.path().join(relative);
            fs::create_dir_all(&dir).unwrap();
            for name in names {
                fs::write(dir.join(name), b"fixture").unwrap();
            }
        }
        let workers =
            Workers::start(temp.path().to_owned(), None, egui::Context::default()).unwrap();
        let batches = collect_batches(&workers);
        assert_eq!(
            batches.iter().map(Vec::len).collect::<Vec<_>>(),
            [6, 2, 1, 1]
        );
        assert!(
            matches!(&batches[0][0], Pairing::Pair { jpeg, raw } if jpeg.name() == "CAP2.JPG" && raw.name() == "cap2.nEf")
        );
        assert!(matches!(&batches[0][1], Pairing::RawOnly(raw) if raw.name() == "Cap02.RAF"));
        assert!(
            matches!(&batches[0][2], Pairing::Ambiguous { jpegs, raws } if jpegs.is_empty() && raws.len() == 2)
        );
        assert!(matches!(&batches[0][3], Pairing::JpegOnly(jpeg) if jpeg.name() == "CAP10.JPG"));
        assert!(matches!(&batches[0][4], Pairing::JpegOnly(jpeg) if jpeg.name() == "Ä.JPG"));
        assert!(matches!(&batches[0][5], Pairing::RawOnly(raw) if raw.name() == "ä.NEF"));
        assert!(
            matches!(&batches[1][0], Pairing::Ambiguous { jpegs, raws } if jpegs.len() == 2 && raws.is_empty())
        );
        assert!(matches!(&batches[2][0], Pairing::JpegOnly(jpeg) if jpeg.name() == "ROOT.JPG"));
        assert!(matches!(&batches[3][0], Pairing::RawOnly(raw) if raw.name() == "CAP2.CR3"));
    }

    #[test]
    fn decodes_current_record_and_rejects_a_replaced_source_file() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("image.jpg");
        let jpeg = crate::preview::tests::jpeg_fixture();
        fs::write(&source, &jpeg).unwrap();
        let workers =
            Workers::start(temp.path().to_owned(), None, egui::Context::default()).unwrap();
        let batches = collect_batches(&workers);
        let Pairing::JpegOnly(file) = &batches[0][0] else {
            panic!("expected a JPEG")
        };
        let request = crate::browse::Key {
            file: file.clone(),
            representation: crate::preview::Representation::Fit([160, 100]),
        };
        workers.browser.request(1, request.clone());
        let result = workers
            .browser
            .results
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        assert_eq!(result.generation, 1);
        assert_eq!(result.pixels.unwrap().image.size, [160, 80]);
        let region = crate::preview::PixelRegion {
            origin: [160, 51],
            size: [128, 74],
        };
        let detail = crate::browse::Key {
            file: file.clone(),
            representation: crate::preview::Representation::Region(crate::preview::DetailRequest {
                region,
                divisor: 1,
            }),
        };
        workers.browser.request(2, detail.clone());
        let result = workers
            .browser
            .results
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        assert_eq!(result.generation, 2);
        assert_eq!(result.key, detail);
        let pixels = result.pixels.unwrap();
        assert_eq!(pixels.region, region);
        assert_eq!(pixels.image.size, region.size);
        assert!(workers.browser.cached(&detail).is_none());
        assert_eq!(fs::read(&source).unwrap(), jpeg);

        fs::rename(&source, temp.path().join("old.jpg")).unwrap();
        fs::write(&source, jpeg).unwrap();
        let browser =
            Browser::start(temp.path().to_owned(), None, egui::Context::default(), None).unwrap();
        browser.request(2, request);
        let result = browser
            .results
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        assert_eq!(result.generation, 2);
        assert!(
            result
                .pixels
                .err()
                .unwrap()
                .contains("changed since scanning")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn skips_symlink_files_and_directories_and_keeps_native_basenames() {
        use std::os::unix::{ffi::OsStringExt, fs::symlink};

        let temp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let outside_file = outside.path().join("outside.jpg");
        fs::write(&outside_file, b"fixture").unwrap();
        symlink(&outside_file, temp.path().join("file-link.jpg")).unwrap();
        symlink(outside.path(), temp.path().join("dir-link")).unwrap();
        let basename = OsString::from_vec(b"p\xff.JPG".to_vec());
        fs::write(temp.path().join(&basename), b"fixture").unwrap();
        fs::write(
            temp.path().join(OsString::from_vec(b"P\xff.NEF".to_vec())),
            b"fixture",
        )
        .unwrap();
        let workers =
            Workers::start(temp.path().to_owned(), None, egui::Context::default()).unwrap();
        let batches = collect_batches(&workers);
        assert_eq!(batches.len(), 1);
        assert!(matches!(&batches[0][..], [Pairing::Pair { jpeg, .. }] if jpeg.name() == basename));
    }

    fn collect_batches(workers: &Workers) -> Vec<Vec<Pairing>> {
        let mut batches = Vec::new();
        loop {
            match workers.scans.recv_timeout(Duration::from_secs(10)).unwrap() {
                ScanEvent::Records(batch) => batches.push(batch),
                ScanEvent::Warning { relative, error } => {
                    panic!("scan warning at {relative:?}: {error}")
                }
                ScanEvent::Finished => return batches,
            }
        }
    }
}
