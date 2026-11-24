use super::*;

#[test]
fn sets_fit_cache_budget_from_available_memory() {
    assert_eq!(fit_cache_budget(None), 256 << 20);
    assert_eq!(fit_cache_budget(Some(768 << 20)), 64 << 20);
    assert_eq!(fit_cache_budget(Some(4 << 30)), 512 << 20);
    assert_eq!(fit_cache_budget(Some(8 << 30)), 1 << 30);
}

#[test]
fn ram_saving_trims_existing_previews_and_restores_the_normal_budget_when_disabled() {
    let temp = tempfile::tempdir().unwrap();
    let browser = Browser::start_with_fit_budget(
        temp.path().to_owned(),
        None,
        egui::Context::default(),
        512 << 20,
    )
    .unwrap();
    let key = |number| Key {
        representation: Representation::Fit([640, 320]),
        file: SourceFile {
            relative: PathBuf::from(format!("photo{number}.jpg")),
            kind: crate::catalog::Kind::Jpeg,
            len: 0,
            modified: std::time::SystemTime::UNIX_EPOCH,
            identity: FileIdentity(1, number),
        },
    };
    let pixels = Ok(Arc::new(
        preview::decode(&preview::tests::jpeg_fixture(), [640, 320]).unwrap(),
    ));
    {
        let mut previews = browser.state.previews.lock().unwrap();
        for number in 1..=3 {
            previews.insert(key(number), pixels.clone(), 64 << 20);
        }
        assert!(previews.get(&key(1)).is_some());
    }
    browser.set_ram_saving(true);
    assert!(browser.cached(&key(1)).is_some());
    assert!(browser.cached(&key(2)).is_none());
    assert!(browser.cached(&key(3)).is_some());
    browser
        .state
        .previews
        .lock()
        .unwrap()
        .insert(key(4), pixels.clone(), 192 << 20);
    assert!(browser.cached(&key(4)).is_none());
    browser.set_ram_saving(false);
    browser
        .state
        .previews
        .lock()
        .unwrap()
        .insert(key(4), pixels, 192 << 20);
    assert!(browser.cached(&key(4)).is_some());
}

#[test]
fn disk_preview_survives_reopen_and_checks_source_identity() {
    use crate::catalog::Kind;
    use std::fs;
    use std::io::{Seek, SeekFrom, Write};

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("photo.jpg");
    let directory = temp.path().join("cache");
    let jpeg = preview::tests::with_thumbnail(&preview::tests::jpeg_fixture(), 160, 80);
    fs::write(&path, jpeg).unwrap();
    let source = File::open(&path).unwrap();
    let key = Key {
        file: SourceFile {
            relative: "photo.jpg".into(),
            kind: Kind::Jpeg,
            len: source.metadata().unwrap().len(),
            modified: source.metadata().unwrap().modified().unwrap(),
            identity: file_identity(&source).unwrap(),
        },
        representation: Representation::Fit([640, 480]),
    };
    drop(source);
    let reopen = || {
        Browser::start(
            temp.path().to_owned(),
            None,
            egui::Context::default(),
            Some(DiskCache::start(directory.clone()).unwrap()),
        )
        .unwrap()
    };
    let request = |browser: &Browser, generation| {
        browser.request(generation, key.clone());
        let result = browser
            .results
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        assert_eq!(result.key, key);
        result.pixels
    };

    let browser = reopen();
    let preview = request(&browser, 1).unwrap();
    browser.remember_fit(&key, &preview);
    drop(browser);

    let warm = reopen();
    let cached = request(&warm, 1).unwrap();
    assert_eq!(preview.original, cached.original);
    assert_eq!(preview.oriented, cached.oriented);
    assert_eq!(preview.image, cached.image);
    assert_eq!(preview.metadata[0].0, "ISO");
    assert_eq!(preview.metadata, cached.metadata);
    assert!(
        warm.state
            .compressed
            .lock()
            .unwrap()
            .get(&key.file)
            .is_none()
    );
    drop(warm);

    let entry = fs::read_dir(&directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "fit"))
        .unwrap();
    let mut damaged = fs::OpenOptions::new().write(true).open(&entry).unwrap();
    damaged.seek(SeekFrom::End(-1)).unwrap();
    damaged.write_all(&[0]).unwrap();
    drop(damaged);
    let fallback = reopen();
    let decoded = request(&fallback, 1).unwrap();
    assert_eq!(preview.image, decoded.image);
    assert!(
        fallback
            .state
            .compressed
            .lock()
            .unwrap()
            .get(&key.file)
            .is_some()
    );
    fallback.remember_fit(&key, &decoded);
    drop(fallback);
    assert!(entry.is_file());

    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"changed")
        .unwrap();
    let changed = reopen();
    assert!(
        request(&changed, 1)
            .err()
            .unwrap()
            .contains("Source file changed")
    );
}

#[test]
fn in_flight_fit_survives_a_new_plan_and_becomes_visible() {
    use crate::catalog::Pairing;
    use crate::workers::{ScanEvent, Workers};
    use std::time::Instant;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().to_owned();
    std::fs::write(
        path.join("photo.jpg"),
        crate::preview::tests::jpeg_fixture(),
    )
    .unwrap();
    let workers = Workers::start(path, None, egui::Context::default()).unwrap();
    let file = loop {
        match workers.scans.recv_timeout(Duration::from_secs(5)).unwrap() {
            ScanEvent::Records(records) => {
                if let Some(Pairing::JpegOnly(file)) = records.into_iter().next() {
                    break file;
                }
            }
            ScanEvent::Finished => panic!("JPEG missing from scan"),
            ScanEvent::Warning { error, .. } => panic!("{error}"),
        }
    };
    let browser = &workers.browser;
    let key = Key {
        file,
        representation: Representation::Fit([640, 480]),
    };
    let guard = SPECULATIVE_DECODER.lock().unwrap();
    browser.prefetch(None, vec![key.clone()]);
    let started = Instant::now();
    while browser.state.prefetch.lock().unwrap().active.is_none() {
        assert!(started.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(1));
    }
    browser.invalidate_visible(1);
    browser.prefetch(None, vec![key.clone()]);
    browser.request(2, key.clone());
    browser.cancel_prefetch();
    {
        let prefetch = browser.state.prefetch.lock().unwrap();
        let active = prefetch.active.as_ref().unwrap();
        assert!(!active.cancelled);
        assert_eq!(active.generation, Some(2));
    }
    drop(guard);
    let result = browser
        .results
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    assert_eq!(result.generation, 2);
    assert_eq!(result.key, key);
    assert!(result.pixels.is_ok());
}
