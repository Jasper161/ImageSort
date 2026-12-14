use std::time::Duration;

use eframe::egui::{Color32, Rect};

use crate::preview::Representation;
use crate::source::FileIdentity;
use crate::ui as chrome;

use super::*;

#[test]
fn raw_zoom_switches_to_sensor_dimensions_and_requests_native_tiles_in_ram_saving_mode() {
    use crate::preview::{DetailRequest, PixelRegion};

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().to_owned();
    std::fs::write(path.join("photo.dng"), crate::preview::dng_fixture(true)).unwrap();
    let ctx = egui::Context::default();
    let workers = Workers::start(path.clone(), None, ctx.clone()).unwrap();
    let mut session = Session::new(path, workers);
    session.set_ram_saving(true);
    let deadline = Instant::now() + Duration::from_secs(10);
    while session.scanning() {
        session.poll(&ctx);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }

    session.request_preview(&ctx, egui::vec2(640.0, 480.0), false);
    while session.fit_pending {
        session.poll_preview(&ctx);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(session.preview.as_ref().unwrap().oriented, [6, 8]);
    session.viewer.native();
    session.request_detail(DetailRequest {
        region: PixelRegion {
            origin: [0, 0],
            size: [6, 8],
        },
        divisor: 1,
    });
    let generation = session.generation;
    session.request_preview(&ctx, egui::vec2(900.0, 680.0), false);
    assert_eq!(session.generation, generation);
    while session.viewer.pending {
        session.poll_preview(&ctx);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(session.raw_detail_ready);
    assert!(session.viewer.is_native());
    assert_eq!(session.preview.as_ref().unwrap().oriented, [24, 32]);
    session.request_preview(&ctx, egui::vec2(900.0, 680.0), false);
    assert_eq!(session.preview.as_ref().unwrap().oriented, [24, 32]);

    let region = PixelRegion {
        origin: [10, 13],
        size: [6, 8],
    };
    session.request_detail(DetailRequest { region, divisor: 1 });
    let result = session
        .workers
        .browser
        .results
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    let tile = result.pixels.unwrap();
    assert_eq!(tile.region, region);
    assert_eq!(tile.image.size, region.size);
    assert_eq!(tile.divisor, 1);
}

#[test]
fn source_scan_chooses_raw_only_for_all_raw_cards() {
    for (raw_count, has_jpeg, expected) in [
        (1, false, PhotoMode::RawOnly),
        (100, true, PhotoMode::Hybrid),
        (0, true, PhotoMode::Hybrid),
        (0, false, PhotoMode::Hybrid),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let path = temp.path().to_owned();
        std::fs::write(path.join("note.txt"), b"Other card files").unwrap();
        for index in 0..raw_count {
            std::fs::write(path.join(format!("photo{index:02}.NEF")), b"RAW").unwrap();
        }
        if has_jpeg {
            std::fs::write(path.join("photo00.JPG"), b"JPEG").unwrap();
        }
        let workers = Workers::start(path.clone(), None, ctx.clone()).unwrap();
        let mut session = Session::new(path, workers);
        assert!(session.checking_photo_mode());
        let deadline = Instant::now() + Duration::from_secs(5);
        while session.scanning() {
            session.poll(&ctx);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(session.photo_mode(), expected);
        assert!(!session.checking_photo_mode());
        session.set_photo_mode(PhotoMode::JpegOnly);
        assert_eq!(session.photo_mode(), PhotoMode::JpegOnly);
        session.reset_photo_mode();
        assert_eq!(session.photo_mode(), expected);
    }
}

#[test]
fn manual_source_modes_filter_the_view_and_import_members() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let path = temp.path().to_owned();
    let raw_count = 4;
    for index in 1..=raw_count {
        std::fs::write(path.join(format!("photo{index:02}.NEF")), b"RAW").unwrap();
    }
    for name in ["photo00.JPG", "PHOTO02.jpeg"] {
        std::fs::write(path.join(name), b"JPEG").unwrap();
    }
    let workers = Workers::start(path.clone(), None, ctx.clone()).unwrap();
    let mut session = Session::new(path, workers);
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.scanning() {
        session.poll(&ctx);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }

    session.go_to(2);
    let pair = session.current().unwrap();
    assert_eq!(session.preview_file().unwrap().kind, Kind::Jpeg);
    assert_eq!(
        session
            .members(pair)
            .iter()
            .map(|file| file.kind)
            .collect::<Vec<_>>(),
        [Kind::Jpeg, Kind::Raw],
    );
    session.select(1);
    assert_eq!(session.preview_file().unwrap().kind, Kind::Raw);
    session.go_to(0);

    session.set_photo_mode(PhotoMode::RawOnly);
    assert_eq!(session.visible_count(), raw_count);
    assert!(session.members(PhotoId(0)).is_empty());
    assert!(session.preview_file_at(PhotoId(0)).is_none());
    assert_eq!(session.current(), Some(PhotoId(1)));
    session.select(1);
    assert_eq!(session.current(), Some(pair));
    assert_eq!(session.preview_file().unwrap().kind, Kind::Raw);
    assert_eq!(
        session.members(pair),
        [session.preview_file().unwrap().clone()]
    );
    session.reverse_order = true;
    assert_eq!(session.filmstrip_row(pair.0), Some(raw_count - 2));
    session.select(1);
    assert_eq!(session.current(), Some(PhotoId(1)));
    session.select(1);
    assert_eq!(session.current(), Some(PhotoId(1)));

    session.set_photo_mode(PhotoMode::JpegOnly);
    assert_eq!(session.filtered_kind(), Some(Kind::Jpeg));
    assert_eq!(session.visible_count(), 2);
    assert!(session.members(PhotoId(1)).is_empty());
    assert!(session.preview_file_at(PhotoId(1)).is_none());
    assert_eq!(session.current(), Some(pair));
    assert_eq!(session.filmstrip_index(0), pair.0);
    assert_eq!(session.preview_file().unwrap().kind, Kind::Jpeg);
    assert_eq!(
        session.members(pair),
        [session.preview_file().unwrap().clone()]
    );
    session.select(1);
    assert_eq!(session.current(), Some(PhotoId(0)));
    session.go_to(1);
    assert_eq!(session.current(), Some(PhotoId(0)));
}

#[test]
fn imported_grid_loads_thumbnails_and_opens_the_selected_photo_on_double_click() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    chrome::install(&ctx);
    let path = temp.path().to_owned();
    let data = crate::preview::tests::jpeg_fixture();
    let root = crate::source::Root::open(&path).unwrap();
    let workers = Workers::start(path.clone(), None, ctx.clone()).unwrap();
    let mut session = Session::new_gallery(path.clone(), workers);
    for name in ["one.jpg", "two.jpg", "three.jpg"] {
        std::fs::write(path.join(name), &data).unwrap();
        let relative = std::path::PathBuf::from(name);
        let file = root.open_file(&relative).unwrap();
        let meta = file.metadata().unwrap();
        session.records.push(Pairing::JpegOnly(SourceFile {
            relative,
            kind: crate::catalog::Kind::Jpeg,
            len: meta.len(),
            modified: meta.modified().unwrap(),
            identity: crate::source::file_identity(&file).unwrap(),
        }));
    }
    session.current = Some(PhotoId(0));

    let time = std::cell::Cell::new(0.0);
    let frame = |session: &mut Session, events| {
        let mut open = false;
        time.set(time.get() + 0.03);
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 640.0),
                )),
                time: Some(time.get()),
                events,
                ..Default::default()
            },
            |ctx| {
                open = session.show_gallery_grid(ctx, true, false).0;
            },
        );
        (open, output)
    };
    let (open, output) = frame(&mut session, vec![]);
    assert!(!open);
    assert_eq!(session.prefetch.len(), 3);
    assert!(
        session
            .prefetch
            .iter()
            .all(|key| key.representation == Representation::Thumbnail)
    );
    assert!(!session.fit_pending);
    let caption = |name: &str| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == name => {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                _ => None,
            })
            .expect("thumbnail caption")
    };
    let first = caption("one.jpg");
    let second = caption("two.jpg");
    assert!(second.x > first.x && (second.y - first.y).abs() < 1.0);
    let deadline = Instant::now() + Duration::from_secs(5);
    let thumbnail = session.thumbnail_key(1).unwrap();
    while !session
        .workers
        .browser
        .cached(&thumbnail)
        .is_some_and(|pixels| pixels.is_ok())
    {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    let click = |session: &mut Session| {
        frame(session, vec![egui::Event::PointerMoved(second)]);
        let event = |pressed| egui::Event::PointerButton {
            pos: second,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(session, vec![event(true)]);
        frame(session, vec![event(false)]).0
    };
    assert!(!click(&mut session));
    assert_eq!(session.current(), Some(PhotoId(1)));
    assert!(click(&mut session));
    assert_eq!(session.current(), Some(PhotoId(1)));
    session.leave_gallery_photo();
    assert!(!frame(&mut session, vec![]).0);
    assert_eq!(session.current(), Some(PhotoId(1)));
    let key = |key| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    // All three photos fit in one row. Neither vertical key should move the selection.
    for arrow in [egui::Key::ArrowUp, egui::Key::ArrowDown] {
        assert!(!frame(&mut session, vec![key(arrow)]).0);
        assert_eq!(session.current(), Some(PhotoId(1)));
    }
    assert!(!frame(&mut session, vec![key(egui::Key::ArrowRight)]).0);
    assert_eq!(session.current(), Some(PhotoId(2)));
    assert!(frame(&mut session, vec![key(egui::Key::Enter)]).0);
    assert_eq!(session.current(), Some(PhotoId(2)));
}

#[test]
fn restart_offline_displays_a_versioned_snapshot_and_rejects_corrupt_pixels() {
    use crate::preview_disk::DiskCache;
    use crate::source_io::SourceAccess;

    let temp = tempfile::tempdir().unwrap();
    let card = temp.path().join("card");
    let cache_dir = temp.path().join("cache");
    std::fs::create_dir(&card).unwrap();
    let data = crate::preview::tests::jpeg_fixture();
    std::fs::write(card.join("seen.jpg"), &data).unwrap();
    let folder = Folder::read(&card).unwrap();
    let ctx = egui::Context::default();
    let scanner = Workers::start(card.clone(), Some(folder.identity), ctx.clone()).unwrap();
    let record = match scanner.scans.recv_timeout(Duration::from_secs(5)).unwrap() {
        ScanEvent::Records(mut records) => records.remove(0),
        ScanEvent::Warning { error, .. } => panic!("{error}"),
        ScanEvent::Finished => panic!("missing test JPEG"),
    };
    drop(scanner);
    let key = Key {
        file: record.files().next().unwrap().clone(),
        representation: Representation::Fit([640, 384]),
    };
    let review = Review {
        folder,
        cursor: Some(record.review_key()),
        viewed: Default::default(),
        records: vec![record],
        skipped: Default::default(),
        skip_history: Vec::new(),
        choices: Default::default(),
        accepted: Default::default(),
        complete: true,
        layout: ReviewLayout::default(),
    };
    {
        let cache = DiskCache::start(cache_dir.clone()).unwrap();
        let preview =
            crate::preview::decode_current(&data, key.representation, false, || true).unwrap();
        cache.remember(
            &card,
            Some(&review.folder.session_key()),
            &key,
            &Arc::new(preview),
        );
    }
    std::fs::rename(&card, temp.path().join("unplugged")).unwrap();
    for corrupt in [false, true] {
        if corrupt {
            let entry = std::fs::read_dir(&cache_dir)
                .unwrap()
                .map(Result::unwrap)
                .find(|entry| entry.path().extension().is_some_and(|ext| ext == "fit"))
                .unwrap();
            let mut bytes = std::fs::read(entry.path()).unwrap();
            *bytes.last_mut().unwrap() ^= 1;
            std::fs::write(entry.path(), bytes).unwrap();
        }
        let access = Arc::new(SourceAccess::default());
        access.stop();
        // A different location with the same session identity still resolves the preview.
        let workers = Workers::start_bound(
            temp.path().join("different-letter"),
            Some(review.folder.identity),
            ctx.clone(),
            Some(DiskCache::start(cache_dir.clone()).unwrap()),
            access,
            false,
        )
        .unwrap();
        let mut session = Session::restore(review.clone(), workers, false);
        session.request_preview(&ctx, egui::vec2(1190.0, 720.0), false);
        let deadline = Instant::now() + Duration::from_secs(5);
        while session.fit_pending {
            session.poll_preview(&ctx);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(session.snapshot, !corrupt);
        assert_eq!(session.preview.is_some(), !corrupt);
        assert_eq!(session.local_preview_count(&ctx), usize::from(!corrupt));
        assert_eq!(session.viewed_count, 0);
        for _ in 0..2 {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                session.show(ctx, true, false, None);
            });
        }
        assert_eq!(session.viewed_count, usize::from(!corrupt));
        if !corrupt {
            let Some(ReviewWrite::ReviewProgress { viewed, .. }) =
                session.take_progress(&ctx, true)
            else {
                panic!("expected a saved view")
            };
            assert_eq!(viewed, vec![key.file.review_key()]);
        }
    }
}

#[test]
fn disconnect_during_prefetch_keeps_display_and_cached_neighbors_at_a_new_viewport() {
    use crate::source_io::SourceAccess;

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("card");
    std::fs::create_dir(&path).unwrap();
    let jpeg = crate::preview::tests::jpeg_fixture();
    for name in ["a.jpg", "b.jpg", "c.jpg"] {
        std::fs::write(path.join(name), &jpeg).unwrap();
    }
    let ctx = egui::Context::default();
    let access = Arc::new(SourceAccess::default());
    let workers =
        Workers::start_bound(path.clone(), None, ctx.clone(), None, access.clone(), true).unwrap();
    let mut session = Session::new(path.clone(), workers);
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.scanning {
        session.poll(&ctx);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    let a = session.preview_file_at(PhotoId(0)).unwrap().clone();
    let b = session.preview_file_at(PhotoId(1)).unwrap().clone();
    let c = session.preview_file_at(PhotoId(2)).unwrap().clone();
    let fit = |file| Key {
        file,
        representation: Representation::Fit([640, 512]),
    };
    for (generation, key) in [(1, fit(a)), (2, fit(b.clone()))] {
        session.workers.browser.request(generation, key);
        let result = session
            .workers
            .browser
            .results
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        assert!(result.pixels.is_ok());
        if generation == 1 {
            session.display_fit(&ctx, result.key, result.pixels);
        }
    }
    crate::source_io::with_permit(false, || {
        session.workers.browser.prefetch(None, vec![fit(c.clone())]);
        while !session.workers.browser.prefetch_active() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        access.stop();
        session.disconnect();
    });
    std::fs::rename(&path, temp.path().join("unplugged")).unwrap();
    session.request_preview(&ctx, egui::vec2(1280.0, 720.0), false);
    assert!(session.preview.is_some());
    session.go_to(1);
    session.request_preview(&ctx, egui::vec2(1280.0, 720.0), false);
    assert!(session.preview.is_some());
    session.go_to(2);
    session.request_preview(&ctx, egui::vec2(1280.0, 720.0), false);
    assert!(session.preview.is_none());
    assert!(session.workers.browser.fit_for(&c).is_none());
}

#[test]
fn startup_prefetches_more_than_ten_photos_without_navigation() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().to_owned();
    let jpeg = crate::preview::tests::jpeg_fixture();
    for number in 0..32 {
        std::fs::write(path.join(format!("photo{number:02}.jpg")), &jpeg).unwrap();
    }
    let ctx = egui::Context::default();
    chrome::install(&ctx);
    let workers = Workers::start(path.clone(), None, ctx.clone()).unwrap();
    let mut session = Session::new(path, workers);
    let started = std::time::Instant::now();
    loop {
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1920.0, 1080.0),
                )),
                time: Some(started.elapsed().as_secs_f64()),
                ..Default::default()
            },
            |ctx| {
                session.poll(ctx);
                session.show(ctx, true, false, None);
            },
        );
        let mut fits = session
            .prefetch
            .iter()
            .filter(|key| matches!(key.representation, Representation::Fit(_)));
        if !session.scanning
            && session.preview.is_some()
            && matches!(session.current, Some(PhotoId(0)))
            && fits.clone().count() == 31
            && fits.all(|key| {
                session
                    .workers
                    .browser
                    .cached(key)
                    .is_some_and(|p| p.is_ok())
            })
        {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn repeated_arrows_request_the_landing_photo_before_prefetching_neighbors() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let path = temp.path().to_owned();
    let jpeg = crate::preview::tests::jpeg_fixture();
    for number in 0..14 {
        std::fs::write(path.join(format!("photo{number}.jpg")), &jpeg).unwrap();
    }
    let workers = Workers::start(path.clone(), None, ctx.clone()).unwrap();
    let mut session = Session::new(path, workers);
    loop {
        match session
            .workers
            .scans
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
        {
            ScanEvent::Records(records) => session.records.extend(records),
            ScanEvent::Finished => break,
            ScanEvent::Warning { error, .. } => panic!("{error}"),
        }
    }
    session.current = Some(PhotoId(0));
    let frame = |session: &mut Session, time, pressed| {
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1080.0, 760.0),
                )),
                time: Some(time),
                events: vec![egui::Event::Key {
                    key: egui::Key::ArrowRight,
                    physical_key: Some(egui::Key::ArrowRight),
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| {
                session.show(ctx, true, false, None);
            },
        );
    };
    frame(&mut session, 1.0, true);
    assert_eq!(session.current, Some(PhotoId(1)));
    assert!(session.fit_pending);
    assert!(session.prefetch.is_empty());
    frame(&mut session, 1.3, true);
    assert_eq!(session.current, Some(PhotoId(2)));
    assert!(session.requested_viewport.is_none());
    frame(&mut session, 1.33, true);
    assert_eq!(session.current, Some(PhotoId(3)));
    assert!(session.requested_viewport.is_none());
    frame(&mut session, 1.34, false);
    assert_eq!(session.current, Some(PhotoId(3)));
    assert!(session.fit_pending);
    assert!(session.prefetch.is_empty());

    let results = &session.workers.browser.results;
    let result = loop {
        let result = results.recv_timeout(Duration::from_secs(10)).unwrap();
        if result.generation == session.generation {
            break result;
        }
    };
    assert_eq!(result.key.file, *session.preview_file().unwrap());
    assert!(result.pixels.is_ok());
    session.display_fit(&ctx, result.key, result.pixels);
    frame(&mut session, 1.35, false);
    for (key, index) in session.prefetch.iter().zip([4, 5, 2]) {
        assert_eq!(&key.file, session.preview_file_at(PhotoId(index)).unwrap());
        assert!(matches!(key.representation, Representation::Fit(_)));
    }
    let behind = session.prefetch[2].clone();
    let ahead: Vec<_> = (4..14)
        .map(|index| {
            session
                .prefetch
                .iter()
                .find(|key| {
                    matches!(key.representation, Representation::Fit(_))
                        && &key.file == session.preview_file_at(PhotoId(index)).unwrap()
                })
                .unwrap()
                .clone()
        })
        .collect();
    let browser = &session.workers.browser;
    let started = std::time::Instant::now();
    while browser.cached(&ahead[9]).is_none() {
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        ahead
            .iter()
            .all(|key| browser.cached(key).is_some_and(|pixels| pixels.is_ok()))
    );
    assert!(session.textures.get(&ahead[0]).is_none());
    frame(&mut session, 1.36, false);
    let warmed = session.textures.get(&ahead[0]).unwrap();
    let warmed_histogram = warmed.histogram.clone().unwrap();
    assert!(warmed_histogram.get().is_none());
    let warmed = warmed.texture.id();
    assert!(session.textures.get(&ahead[1]).is_none());
    assert!(session.textures.get(&behind).is_none());
    frame(&mut session, 1.37, false);
    assert!(session.textures.get(&ahead[1]).is_some());
    assert!(session.textures.get(&behind).is_none());
    frame(&mut session, 1.38, false);
    assert!(session.textures.get(&behind).is_some());
    frame(&mut session, 1.39, true);
    assert_eq!(session.current, Some(PhotoId(4)));
    assert_eq!(session.preview.as_ref().unwrap().texture.id(), warmed);
    let started = std::time::Instant::now();
    while warmed_histogram.get().is_none() {
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(2));
    }

    // Retain the decoded previews while forcing a texture-cache miss on the key repeat.
    session.textures = Cache::new(TEXTURE_CACHE_BYTES, 768);
    frame(&mut session, 1.42, true);
    assert_eq!(session.current, Some(PhotoId(5)));
    assert!(session.arrow_repeat.is_some());
    assert!(!session.fit_pending);
    assert_eq!(
        &session.prefetch[0].file,
        session.preview_file_at(PhotoId(6)).unwrap()
    );
    assert_eq!(
        session.preview.as_ref().unwrap().texture.id(),
        session.textures.get(&ahead[1]).unwrap().texture.id()
    );

    frame(&mut session, 1.43, false);
    assert!(
        session
            .prefetch
            .iter()
            .any(|key| matches!(key.representation, Representation::Fit(_)))
    );
    session.set_transfer_pressure(true);
    assert!(session.prefetch.is_empty());
    frame(&mut session, 1.44, false);
    assert!(
        session
            .prefetch
            .iter()
            .all(|key| key.representation == Representation::Thumbnail)
    );
    assert!(session.preview.is_some());
    session.set_transfer_pressure(false);
    frame(&mut session, 1.45, false);
    assert_eq!(
        &session.prefetch[0].file,
        session.preview_file_at(PhotoId(6)).unwrap()
    );

    session.go_to(4);
    frame(&mut session, 1.46, false);
    for (key, index) in session.prefetch[..3].iter().zip([3, 2, 5]) {
        assert_eq!(&key.file, session.preview_file_at(PhotoId(index)).unwrap());
        assert!(matches!(key.representation, Representation::Fit(_)));
    }
}

#[test]
fn metadata_sidebar_keeps_viewport_fixed_when_values_arrive() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    chrome::install(&ctx);
    let path = temp.path().to_owned();
    let workers = Workers::start(path.clone(), None, ctx.clone()).unwrap();
    let mut session = Session::new(path, workers);
    session.records.push(Pairing::JpegOnly(SourceFile {
        relative: "photo.jpg".into(),
        kind: crate::catalog::Kind::Jpeg,
        len: 100,
        modified: std::time::SystemTime::UNIX_EPOCH,
        identity: FileIdentity(1, 2),
    }));
    session.current = Some(PhotoId(0));
    let frame = |session: &mut Session, events| {
        let mut viewport = Rect::NOTHING;
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1080.0, 760.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                session.show_metadata(ctx, true);
                egui::CentralPanel::default().show(ctx, |ui| viewport = ui.max_rect());
            },
        );
        (viewport, output)
    };
    let loading = frame(&mut session, vec![]).0;
    let texture = ctx.load_texture(
        "metadata fixture",
        egui::ColorImage::filled([1, 1], Color32::WHITE),
        egui::TextureOptions::LINEAR,
    );
    session.preview = Some(DisplayedPreview {
        texture,
        original: [640, 320],
        oriented: [320, 640],
        histogram: None,
        metadata: vec![
            (
                "Camera model",
                "Fixture camera with a long name that wraps".into()
            );
            20
        ],
    });
    assert!(loading.width() < 900.0);
    let (loaded, output) = frame(&mut session, vec![]);
    assert_eq!(loading, loaded);
    let surface_bounds = |output: &egui::FullOutput| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Rect(surface)
                    if surface.fill == chrome::palette(&ctx).panel
                        && surface.corner_radius == chrome::SURFACE_RADIUS.into() =>
                {
                    Some(surface.rect)
                }
                _ => None,
            })
            .expect("rounded metadata surface")
    };
    let open_surface = surface_bounds(&output);
    assert!(open_surface.left() > loaded.right());
    assert!(open_surface.right() < 1080.0);
    let toggle_position = |output: &egui::FullOutput, open: bool| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Path(path) if path.points.len() == 3 && path.stroke.width == 1.6 => {
                    let [top, tip, bottom] = path.points[..] else {
                        unreachable!()
                    };
                    assert_eq!(tip.x > top.x, open);
                    Some(top.lerp(bottom, 0.5).lerp(tip, 0.5))
                }
                _ => None,
            })
            .expect("metadata toggle")
    };
    let click = |session: &mut Session, pos| {
        frame(session, vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(
                session,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
    };
    let open_toggle = toggle_position(&output, true);
    let heading_y = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == "Metadaten" => {
                Some(text.pos.y + text.galley.size().y / 2.0)
            }
            _ => None,
        })
        .expect("metadata heading");
    assert!((open_toggle.y - heading_y).abs() <= 1.0);
    click(&mut session, open_toggle);
    let (collapsed, output) = frame(&mut session, vec![]);
    assert!(collapsed.width() > loading.width() + 100.0);
    assert!(surface_bounds(&output).height() < 40.0);
    click(&mut session, toggle_position(&output, false));
    assert_eq!(loading, frame(&mut session, vec![]).0);
}

#[test]
fn consecutive_double_clicks_toggle_zoom_while_detail_is_loading() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let path = temp.path().to_owned();
    let workers = Workers::start(path.clone(), None, ctx.clone()).unwrap();
    let mut session = Session::new(path, workers);
    session.preview = Some(DisplayedPreview {
        texture: ctx.load_texture(
            "zoom fixture",
            egui::ColorImage::filled([1, 1], Color32::WHITE),
            egui::TextureOptions::LINEAR,
        ),
        original: [1600, 1200],
        oriented: [1600, 1200],
        metadata: Vec::new(),
        histogram: None,
    });
    let pos = egui::pos2(520.0, 420.0);
    let frame = |session: &mut Session, time, events| {
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1080.0, 760.0),
                )),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ctx| {
                session.show(ctx, true, false, None);
            },
        );
    };
    frame(&mut session, 0.0, vec![egui::Event::PointerMoved(pos)]);
    let click = |session: &mut Session, start| {
        for (delay, pressed) in [(0.0, true), (0.01, false)] {
            frame(
                session,
                start + delay,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
    };
    click(&mut session, 0.1);
    assert!(!session.viewer.is_native());
    click(&mut session, 0.2);
    assert!(session.viewer.is_native());
    session.viewer.pending = true;
    let generation = session.generation;
    click(&mut session, 0.3);
    assert!(session.viewer.is_native());
    assert!(session.viewer.pending);
    click(&mut session, 0.4);
    assert!(!session.viewer.is_native());
    assert!(!session.viewer.pending);
    assert_eq!(session.generation, generation + 1);
}

#[test]
fn filmstrip_sort_button_reverses_thumbnails_and_navigation() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().to_owned();
    let ctx = egui::Context::default();
    chrome::install(&ctx);
    let workers = Workers::start(path.clone(), None, ctx.clone()).unwrap();
    let mut session = Session::new(path, workers);
    for index in 0..3 {
        session.records.push(Pairing::JpegOnly(SourceFile {
            relative: format!("photo{index}.jpg").into(),
            kind: crate::catalog::Kind::Jpeg,
            len: 0,
            modified: std::time::SystemTime::UNIX_EPOCH,
            identity: FileIdentity(1, index),
        }));
    }
    session.current = Some(PhotoId(1));

    let frame = |session: &mut Session, events| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(720.0, 600.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                session.show(ctx, true, false, None);
            },
        )
        .shapes
    };
    let click = |session: &mut Session, pos| {
        frame(session, vec![egui::Event::PointerMoved(pos)]);
        let button_event = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(session, vec![button_event(true)]);
        frame(session, vec![button_event(false)])
    };
    let sort_button = egui::pos2(83.0, 24.0);
    let assert_arrow = |shapes: Vec<egui::epaint::ClippedShape>, points_up| {
        let (wing, tip) = shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Path(path)
                    if path.points.len() == 3 && path.points[1].distance(sort_button) < 10.0 =>
                {
                    Some((path.points[0], path.points[1]))
                }
                _ => None,
            })
            .expect("sort arrowhead");
        assert_eq!(tip.y < wing.y, points_up);
    };
    let assert_first = |session: &Session, index| {
        assert_eq!(session.filmstrip_index(session.strip_rows.start), index);
    };

    assert_arrow(frame(&mut session, vec![]), true);
    assert_first(&session, 0);
    assert_arrow(click(&mut session, sort_button), false);
    assert_first(&session, 2);
    assert_eq!(session.current, Some(PhotoId(1)));
    click(&mut session, egui::pos2(50.0, 85.0));
    assert_eq!(session.current, Some(PhotoId(2)));
    frame(
        &mut session,
        vec![egui::Event::Key {
            key: egui::Key::ArrowRight,
            physical_key: Some(egui::Key::ArrowRight),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert_eq!(session.current, Some(PhotoId(1)));
    assert_arrow(click(&mut session, sort_button), true);
    assert_first(&session, 0);
    click(&mut session, egui::pos2(20.0, 24.0));
    assert!(!session.filmstrip_open);
    assert!(session.strip_rows.is_empty());
    assert_eq!(session.current, Some(PhotoId(1)));
    click(&mut session, egui::pos2(21.0, 24.0));
    assert!(session.filmstrip_open);
    frame(&mut session, vec![]);
    assert!(session.strip_rows.contains(&1));
}

#[test]
fn viewport_arrows_reveal_on_the_side_and_follow_the_thumbnail_order() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().to_owned();
    let ctx = egui::Context::default();
    chrome::install(&ctx);
    let workers = Workers::start(path.clone(), None, ctx.clone()).unwrap();
    let mut session = Session::new(path, workers);
    for index in 0..3 {
        session.records.push(Pairing::RawOnly(SourceFile {
            relative: format!("photo{index}.NEF").into(),
            kind: crate::catalog::Kind::Raw,
            len: 0,
            modified: std::time::SystemTime::UNIX_EPOCH,
            identity: FileIdentity(1, index),
        }));
    }
    session.current = Some(PhotoId(1));
    session.preview = Some(DisplayedPreview {
        texture: ctx.load_texture(
            "portrait fixture",
            egui::ColorImage::filled([1, 1], Color32::WHITE),
            egui::TextureOptions::LINEAR,
        ),
        original: [400, 800],
        oriented: [400, 800],
        metadata: Vec::new(),
        histogram: None,
    });
    let frame = |session: &mut Session, events| -> Vec<egui::Pos2> {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1080.0, 760.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                session.show(ctx, true, false, None);
            },
        )
        .shapes
        .iter()
        // Only inspect the viewer; the filmstrip status legend also has chevrons.
        .filter(|shape| shape.clip_rect.contains(egui::pos2(500.0, 380.0)))
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Path(path) if path.stroke.width == 1.8 && path.points.len() == 3 => {
                Some(path.points[1])
            }
            _ => None,
        })
        .collect()
    };
    let hover =
        |session: &mut Session, position| frame(session, vec![egui::Event::PointerMoved(position)]);
    let click = |session: &mut Session, pos| {
        hover(session, pos);
        for pressed in [true, false] {
            frame(
                session,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
    };

    assert!(frame(&mut session, vec![]).is_empty());
    assert!(hover(&mut session, egui::pos2(500.0, 380.0)).is_empty());
    assert!(hover(&mut session, egui::pos2(822.0, 100.0)).is_empty());
    let left = hover(&mut session, egui::pos2(250.0, 30.0));
    assert_eq!(left.len(), 1);
    assert!(left[0].x < 200.0);
    click(&mut session, left[0]);
    assert_eq!(session.current, Some(PhotoId(0)));
    frame(&mut session, vec![]);
    assert!(hover(&mut session, egui::pos2(160.0, 30.0)).is_empty());

    let right = hover(&mut session, egui::pos2(825.0, 640.0));
    assert_eq!(right.len(), 1);
    assert!(right[0].x > 800.0);
    click(&mut session, right[0]);
    assert_eq!(session.current, Some(PhotoId(1)));

    session.reverse_order = true;
    frame(&mut session, vec![]);
    click(&mut session, right[0]);
    assert_eq!(session.current, Some(PhotoId(0)));
    frame(&mut session, vec![]);
    assert!(hover(&mut session, egui::pos2(825.0, 640.0)).is_empty());
    assert_eq!(session.skipped_count(), 0);
}

#[test]
fn review_actions_stay_in_one_row_with_zoom_in_the_viewer() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    chrome::install(&ctx);
    let path = temp.path().to_owned();
    let workers = Workers::start(path.clone(), None, ctx.clone()).unwrap();
    let mut session = Session::new(path, workers);
    session.saved_session = Some("session".into());
    session.scanning = false;
    session.append_records(
        (0..2)
            .map(|index| {
                Pairing::RawOnly(SourceFile {
                    relative: format!("photo{index}.NEF").into(),
                    kind: crate::catalog::Kind::Raw,
                    len: 0,
                    modified: std::time::SystemTime::UNIX_EPOCH,
                    identity: FileIdentity(1, index),
                })
            })
            .collect(),
    );
    session.catalog_command();
    session.go_to(0);
    assert!(session.decision_command(1, Some(1)).is_some());
    session.finish_decision(1, true);
    session.snapshot = true;
    session.preview = Some(DisplayedPreview {
        texture: ctx.load_texture(
            "zoom overlay fixture",
            egui::ColorImage::filled([1, 1], Color32::WHITE),
            egui::TextureOptions::LINEAR,
        ),
        original: [640, 480],
        oriented: [640, 480],
        histogram: None,
        metadata: Vec::new(),
    });

    for width in [520.0, 800.0, 1080.0, 2548.0] {
        let mut frame = |events| {
            let mut action = None;
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 360.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| action = session.show(ctx, true, true, None),
            );
            (output, action)
        };
        frame(vec![]);
        let (output, _) = frame(vec![]);
        let label = |name| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == name => {
                        Some(text.pos + text.galley.size() / 2.0)
                    }
                    _ => None,
                })
                .expect("toolbar label")
        };
        let groups: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(surface)
                    if surface.fill == chrome::palette(&ctx).inset
                        && surface.corner_radius == chrome::SURFACE_RADIUS.into() =>
                {
                    Some(surface.rect)
                }
                _ => None,
            })
            .collect();
        assert_eq!(groups.len(), 2, "toolbar groups at width {width}");
        for (index, group) in groups.iter().enumerate() {
            assert!(group.left() >= 0.0 && group.right() <= width);
            assert!(
                groups[..index]
                    .iter()
                    .all(|other| !group.intersects(*other))
            );
        }
        let undo = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Path(path) if path.points.len() == 7 && path.stroke.width == 1.5 => {
                    Some(path.points[0] + egui::vec2(3.0, 4.0))
                }
                _ => None,
            })
            .expect("undo skip icon");
        let skip = label("Überspringen");
        let keep = label("Behalten");
        let nav = label("2 / 2");
        let progress = label("50 %");
        let filter = if width == 520.0 {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Path(path)
                        if path.points.len() == 7 && path.stroke.width == 1.25 =>
                    {
                        Some(path.points[0] + egui::vec2(6.0, 4.5))
                    }
                    _ => None,
                })
                .expect("compact open filter")
        } else {
            label("Noch offen · 1")
        };
        let zoom = label("Einpassen");
        let zoom_fill = chrome::translucent(chrome::palette(&ctx).histogram, 240);
        let zoom_frame = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Rect(surface)
                    if surface.fill == zoom_fill
                        && surface.corner_radius == chrome::SURFACE_RADIUS.into() =>
                {
                    Some(surface.rect)
                }
                _ => None,
            })
            .expect("zoom overlay frame");
        assert!(undo.x < skip.x && skip.x < keep.x && keep.x < width);
        assert!((undo.y - skip.y).abs() < 1.0 && (skip.y - keep.y).abs() < 1.0);
        assert!(nav.x < undo.x && (skip.y - nav.y).abs() < 1.0);
        assert!(progress.x < filter.x && filter.x < groups[0].left());
        assert!((progress.y - nav.y).abs() < 2.0 && (filter.y - nav.y).abs() < 1.0);
        if width == 2548.0 {
            let summary = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text)
                        if text.galley.job.text.starts_with("1 von 2 entschieden")
                            && text.galley.job.text.contains("Gespeicherter Schnappschuss") =>
                    {
                        Some(text.pos + text.galley.size() / 2.0)
                    }
                    _ => None,
                })
                .expect("decision summary and snapshot status");
            assert!(filter.x < summary.x && summary.x < groups[0].left());
            assert!((summary.y - nav.y).abs() < 2.0);
        }
        assert!(zoom_frame.contains(zoom) && zoom_frame.bottom() < groups[0].top());
        let mut click = |position| {
            frame(vec![egui::Event::PointerMoved(position)]);
            let pointer = |pressed| egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(vec![pointer(true)]);
            frame(vec![pointer(false)]).1
        };
        assert!(click(label("+")).is_none());
        assert!(
            matches!(click(undo), Some(ReviewAction::UndoSkip)),
            "Undo skip click at width {width}"
        );
        if width == 520.0 {
            assert!(click(filter).is_none());
            assert!(click(progress).is_none());
            assert!(egui::Popup::is_any_open(&ctx));
            let (details, _) = frame(vec![]);
            assert!(details.shapes.iter().any(|shape| matches!(
                &shape.shape,
                egui::Shape::Text(text) if text.galley.job.text == "Gespeicherter Schnappschuss"
            )));
            egui::Popup::close_all(&ctx);
            assert!(session.open_indices.is_some());
            session.toggle_open_filter();
        }
        assert!(!session.viewer.is_fit(), "Zoom click at width {width}");
    }
}

#[test]
fn arrows_leave_open_photos_only_after_the_skip_is_saved() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let path = temp.path().to_owned();
    let workers = Workers::start(path.clone(), None, ctx.clone()).unwrap();
    let mut session = Session::new(path, workers);
    session.saved_session = Some("session".into());
    session.scanning = false;
    session.append_records(
        (0..3)
            .map(|index| {
                Pairing::RawOnly(SourceFile {
                    relative: format!("photo{index}.NEF").into(),
                    kind: Kind::Raw,
                    len: 0,
                    modified: std::time::SystemTime::UNIX_EPOCH,
                    identity: FileIdentity(1, index),
                })
            })
            .collect(),
    );
    session.catalog_command();
    session.go_to(1);
    session.toggle_open_filter();
    let press = |session: &mut Session, key, pressed, modifiers| {
        let mut action = None;
        let _ = ctx.run(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers,
                }],
                ..Default::default()
            },
            |ctx| action = session.show(ctx, true, false, None),
        );
        action
    };
    assert!(
        press(
            &mut session,
            egui::Key::ArrowLeft,
            true,
            egui::Modifiers::SHIFT
        )
        .is_none()
    );
    assert_eq!(session.current, Some(PhotoId(0)));
    assert_eq!(session.skipped.len(), 0);
    press(
        &mut session,
        egui::Key::ArrowLeft,
        false,
        egui::Modifiers::SHIFT,
    );
    session.go_to(1);
    crate::preferences::Preferences {
        browse_only: true,
        ..Default::default()
    }
    .apply_navigation(&ctx);
    assert!(
        press(
            &mut session,
            egui::Key::ArrowRight,
            true,
            egui::Modifiers::NONE
        )
        .is_none()
    );
    assert_eq!(session.current, Some(PhotoId(2)));
    assert!(session.skipped.is_empty());
    press(
        &mut session,
        egui::Key::ArrowRight,
        false,
        egui::Modifiers::NONE,
    );
    crate::preferences::Preferences::default().apply_navigation(&ctx);
    session.go_to(1);
    let skip_with = |key, offset, token, saved, next, session: &mut Session| {
        let current = session.current;
        let Some(ReviewAction::Skip(chosen)) = press(session, key, true, egui::Modifiers::NONE)
        else {
            panic!("expected a skip action");
        };
        assert_eq!(chosen, offset);
        assert!(matches!(
            session.decision_command(token, Some(chosen)),
            Some(crate::import::Command::Decide {
                decision: Decision::Skip,
                ..
            })
        ));
        assert_eq!(session.current, current);
        assert!(!session.is_decided(current.unwrap()));
        session.finish_decision(token, saved);
        assert_eq!(session.current.map(|photo| photo.0), next);
        press(session, key, false, egui::Modifiers::NONE);
    };
    skip_with(egui::Key::ArrowLeft, -1, 1, false, Some(1), &mut session);
    assert_eq!(session.visible_count(), 3);
    skip_with(egui::Key::ArrowLeft, -1, 2, true, Some(0), &mut session);
    skip_with(egui::Key::ArrowRight, 1, 3, true, Some(2), &mut session);
    skip_with(egui::Key::ArrowRight, 1, 4, true, None, &mut session);
    assert_eq!(session.visible_count(), 0);
    assert_eq!(session.skipped.len(), 3);
    let ctrl = egui::Modifiers {
        ctrl: true,
        command: true,
        ..Default::default()
    };
    assert!(matches!(
        press(&mut session, egui::Key::Z, true, ctrl),
        Some(ReviewAction::UndoSkip)
    ));
    assert!(matches!(
        session.undo_skip_command(5),
        Some(crate::import::Command::Decide {
            decision: Decision::Unskip,
            ..
        })
    ));
    session.finish_decision(5, true);
    assert_eq!(session.current, Some(PhotoId(2)));
    assert_eq!(session.visible_count(), 1);
    assert_eq!(session.skipped.len(), 2);
    session.toggle_open_filter();
    assert_eq!(session.visible_count(), 3);
    session.go_to(0);
    assert!(
        press(
            &mut session,
            egui::Key::ArrowRight,
            true,
            egui::Modifiers::NONE
        )
        .is_none()
    );
    assert_eq!(session.current, Some(PhotoId(1)));
}

#[test]
fn source_grid_keeps_the_filter_and_search_can_open_a_photo() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    chrome::install(&ctx);
    let path = temp.path().to_owned();
    let workers = Workers::start(path.clone(), None, ctx.clone()).unwrap();
    let mut session = Session::new(path, workers);
    session.saved_session = Some("session".into());
    session.scanning = false;
    session.append_records(
        (0..3)
            .map(|index| {
                Pairing::JpegOnly(SourceFile {
                    relative: format!("photo{index}.jpg").into(),
                    kind: Kind::Jpeg,
                    len: 0,
                    modified: std::time::SystemTime::UNIX_EPOCH,
                    identity: FileIdentity(1, index),
                })
            })
            .collect(),
    );
    session.catalog_command();
    session.go_to(1);
    session.decision_command(1, Some(1)).unwrap();
    session.finish_decision(1, true);
    session.go_to(0);
    session.toggle_open_filter();
    let frame = |session: &mut Session, events| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(520.0, 700.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::TopBottomPanel::top("test-review-header").show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        session.show_grid_toggle(ui, true);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            session.show_photo_search(ui, true);
                        });
                    });
                });
                session.show(ctx, true, false, None);
            },
        )
    };
    frame(&mut session, vec![]);
    let output = frame(&mut session, vec![]);
    let grid_button = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect)
                if rect.rect.size() == egui::Vec2::splat(3.0)
                    && rect.rect.left() < 40.0
                    && rect.rect.top() < 40.0 =>
            {
                Some(rect.rect.center())
            }
            _ => None,
        })
        .nth(4)
        .expect("center of the grid icon in the top left");
    frame(&mut session, vec![egui::Event::PointerMoved(grid_button)]);
    for pressed in [true, false] {
        frame(
            &mut session,
            vec![egui::Event::PointerButton {
                pos: grid_button,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
    assert!(session.source_grid);
    assert_eq!(session.current, Some(PhotoId(0)));
    let output = frame(&mut session, vec![]);
    let has_caption = |expected| {
        output.shapes.iter().any(|shape| {
            matches!(&shape.shape,
        egui::Shape::Text(text) if text.galley.job.text == expected)
        })
    };
    assert!(has_caption("photo0.jpg") && has_caption("photo2.jpg"));
    assert!(!has_caption("photo1.jpg"));
    assert!(has_caption("33 %"));

    let key = |key, modifiers, pressed| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers,
    };
    let ctrl = egui::Modifiers {
        ctrl: true,
        command: true,
        ..Default::default()
    };
    frame(&mut session, vec![key(egui::Key::F, ctrl, true)]);
    assert!(session.search_active(&ctx));
    frame(&mut session, vec![egui::Event::Text("PHOTO2".into())]);
    frame(
        &mut session,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE, true)],
    );
    assert!(!session.search_active(&ctx));
    assert!(session.source_grid);
    assert_eq!(session.current, Some(PhotoId(2)));
    frame(
        &mut session,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE, false)],
    );
    frame(&mut session, vec![key(egui::Key::F, ctrl, false)]);
    frame(&mut session, vec![key(egui::Key::F, ctrl, true)]);
    frame(&mut session, vec![egui::Event::Text("photo0".into())]);
    let suggestions = frame(&mut session, vec![]);
    let match_position = suggestions
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == "1 · photo0.jpg" => {
                Some(text.pos + text.galley.size() / 2.0)
            }
            _ => None,
        })
        .expect("search suggestion below the field");
    frame(
        &mut session,
        vec![egui::Event::PointerMoved(match_position)],
    );
    for pressed in [true, false] {
        frame(
            &mut session,
            vec![egui::Event::PointerButton {
                pos: match_position,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
    assert!(!session.search_active(&ctx));
    assert_eq!(session.current, Some(PhotoId(0)));
    frame(
        &mut session,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE, true)],
    );
    assert!(!session.source_grid);
    assert_eq!(session.current, Some(PhotoId(0)));
}

#[test]
fn review_shortcuts_ignore_held_accept_and_let_a_skipped_photo_be_accepted() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let path = temp.path().to_owned();
    let workers = Workers::start(path.clone(), None, ctx.clone()).unwrap();
    let mut session = Session::new(path, workers);
    session.saved_session = Some("session".into());
    session.scanning = false;
    session.records.push(Pairing::RawOnly(SourceFile {
        relative: "photo.NEF".into(),
        kind: crate::catalog::Kind::Raw,
        len: 0,
        modified: std::time::SystemTime::UNIX_EPOCH,
        identity: FileIdentity(1, 2),
    }));
    session.current = Some(PhotoId(0));
    let mut press = |key: egui::Key, pressed: bool, enabled: bool| {
        let mut accept = false;
        let _ = ctx.run(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| match session.show(ctx, enabled, true, None) {
                Some(ReviewAction::Keep) => accept = true,
                Some(ReviewAction::Skip(offset)) => {
                    session.decision = Some((1, PhotoId(0), Decision::Skip, Some(offset)));
                    assert!(!session.skipped.contains(&PhotoId(0)));
                    session.finish_decision(1, true);
                }
                _ => {}
            },
        );
        (accept, session.skipped.contains(&PhotoId(0)))
    };
    assert_eq!(press(egui::Key::Space, true, true), (false, true));
    assert_eq!(press(egui::Key::Enter, true, true), (true, true));
    assert_eq!(press(egui::Key::Enter, true, true), (false, true));
    assert_eq!(press(egui::Key::Enter, false, true), (false, true));
    assert_eq!(press(egui::Key::Enter, true, false), (false, true));
    assert_eq!(press(egui::Key::Enter, false, true), (false, true));
    use crate::shortcuts::{Action, Binding, Shortcuts};
    let mut shortcuts = Shortcuts::default();
    shortcuts
        .set(
            Action::Keep,
            Binding::new(egui::Key::F2, egui::Modifiers::NONE),
        )
        .unwrap();
    shortcuts.apply(&ctx);
    assert_eq!(press(egui::Key::Enter, true, true), (false, true));
    assert_eq!(press(egui::Key::F2, true, true), (true, true));
    assert_eq!(press(egui::Key::F2, true, true), (false, true));
}

#[test]
fn right_click_opens_the_file_actions_in_the_viewer_and_filmstrip() {
    use crate::language::Language;

    let temp = tempfile::tempdir().unwrap();
    for (language, position, labels) in [
        (
            Language::German,
            egui::pos2(500.0, 200.0),
            ["kopieren", "Speichern unter…", "Speicherort öffnen"],
        ),
        (
            Language::English,
            egui::pos2(65.0, 85.0),
            ["Copy", "Save as…", "Show file location"],
        ),
    ] {
        let ctx = egui::Context::default();
        language.apply(&ctx);
        let path = temp.path().to_owned();
        let workers = Workers::start(path.clone(), None, ctx.clone()).unwrap();
        let mut session = Session::new(path, workers);
        session.records.push(Pairing::JpegOnly(SourceFile {
            relative: "photo.jpg".into(),
            kind: crate::catalog::Kind::Jpeg,
            len: 0,
            modified: std::time::SystemTime::UNIX_EPOCH,
            identity: FileIdentity(1, 2),
        }));
        session.current = Some(PhotoId(0));
        let frame = |session: &mut Session, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 700.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    session.show(ctx, true, false, None);
                },
            )
        };
        frame(&mut session, vec![egui::Event::PointerMoved(position)]);
        assert!(!egui::Popup::is_any_open(&ctx));
        for pressed in [true, false] {
            frame(
                &mut session,
                vec![egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
        let menu = frame(&mut session, vec![]);
        assert!(
            egui::Popup::is_any_open(&ctx),
            "no context menu at {position:?}"
        );
        for label in labels {
            assert!(
                menu.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Text(text) if text.galley.job.text == label)),
                "missing {label}"
            );
        }
    }
}
