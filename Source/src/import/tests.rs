use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{self, Command};

use crate::catalog::{Kind, SourceFile};
use crate::source::{Root, file_identity};

#[cfg(any(target_os = "linux", target_os = "macos"))]
use super::coordinator::validate_pair;
#[cfg(target_os = "linux")]
use super::coordinator::verify_intent;
use super::coordinator::{Coordinator, SOURCE_RETRY_INTERVAL};
use super::journal::Journal;
use super::model::{Folder, Job, State};
use super::transfer::{Failure, Hooks, Point, run};

struct Fixture {
    _temp: tempfile::TempDir,
    source: PathBuf,
    target: PathBuf,
    db: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("card");
        let target = temp.path().join("destination");
        let db = temp.path().join("journal");
        fs::create_dir_all(source.join("DCIM/100MEDIA")).unwrap();
        fs::create_dir(&target).unwrap();
        Self {
            _temp: temp,
            source,
            target,
            db,
        }
    }

    fn file(&self, name: &str, content: &[u8]) -> SourceFile {
        let relative = PathBuf::from("DCIM/100MEDIA").join(name);
        fs::write(self.source.join(&relative), content).unwrap();
        let root = Root::open(&self.source).unwrap();
        let file = root.open_file(&relative).unwrap();
        let meta = file.metadata().unwrap();
        SourceFile {
            kind: Kind::from_extension(relative.extension().unwrap()).unwrap(),
            relative,
            len: meta.len(),
            modified: meta.modified().unwrap(),
            identity: file_identity(&file).unwrap(),
        }
    }

    fn open(&self) -> Journal {
        Journal::open(&self.db).unwrap()
    }

    fn with_coordinator(
        &self,
        run: impl FnOnce(
            &crossbeam_channel::Sender<super::Command>,
            &crossbeam_channel::Receiver<super::Event>,
            Option<PathBuf>,
        ),
    ) {
        let (commands, incoming) = crossbeam_channel::bounded(4);
        let (outgoing, events) = crossbeam_channel::bounded(4);
        let db = self.db.clone();
        let worker = std::thread::spawn(move || {
            Coordinator::start(
                db,
                incoming,
                outgoing,
                Default::default(),
                eframe::egui::Context::default(),
            )
        });
        let super::Event::Initial {
            last_destination, ..
        } = next_event(&events)
        else {
            panic!("expected initial import state");
        };
        run(&commands, &events, last_destination);
        drop(commands);
        drop(events);
        worker.join().unwrap().unwrap();
    }

    fn pair(&self) -> Job {
        self.job(vec![
            self.file("CaP.JPG", b"JPEG bytes"),
            self.file("cap.NEF", b"RAW bytes"),
        ])
    }

    fn job(&self, files: Vec<SourceFile>) -> Job {
        Job::new(
            Folder::read(&self.source).unwrap(),
            Folder::read(&self.target).unwrap(),
            files,
        )
        .unwrap()
    }
}

fn next_event(events: &crossbeam_channel::Receiver<super::Event>) -> super::Event {
    events
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap()
}

fn perform(journal: &mut Journal, job: &mut Job, hooks: impl Hooks) -> Result<(), Failure> {
    job.state = State::Copying;
    job.attempt += 1;
    journal.save(job).unwrap();
    run(job, |job| journal.save(job), |_, _| {}, hooks)
}

#[path = "viewer_benchmark.rs"]
mod viewer_benchmark;

#[cfg(target_os = "linux")]
#[test]
#[ignore = "the Linux workflow mounts a disposable Btrfs filesystem"]
fn legacy_btrfs_destination_is_rejected_after_reload() {
    let mount = PathBuf::from(std::env::var_os("IMAGESORT_BTRFS_TEST").unwrap());
    let mut fixture = Fixture::new();
    fixture.source = mount.join("source");
    fs::create_dir_all(fixture.source.join("DCIM/100MEDIA")).unwrap();
    let member = fixture.file("camera.JPG", b"original on a removable Btrfs volume");
    let source = Folder::read(&fixture.source).unwrap();
    let destination = Folder::read(&mount.join("destination")).unwrap();
    assert_ne!(source.identity.0, destination.identity.0);

    let mut legacy = serde_json::to_value(&destination).unwrap();
    assert!(
        legacy
            .as_object_mut()
            .unwrap()
            .remove("btrfs_uuid")
            .is_some()
    );
    let legacy: Folder = serde_json::from_value(legacy).unwrap();
    let mut job = Job::new(source.clone(), legacy.clone(), vec![member]).unwrap();
    job.state = State::Deferred;
    {
        let mut journal = fixture.open();
        journal.save_destination(&legacy).unwrap();
        journal.accept(&job).unwrap();
    }

    let journal = fixture.open();
    let saved = journal.last_destination().unwrap().unwrap();
    let error = validate_pair(&source, &saved).unwrap_err();
    assert!(error.to_string().contains("different volume"));

    let mut job = journal.list().unwrap().remove(0);
    let root = source.check().unwrap();
    let error = verify_intent(&root, &source, &job).unwrap_err();
    assert!(error.to_string().contains("different volume"));

    job.destination = Folder::read(&fixture.target).unwrap();
    verify_intent(&root, &source, &job).unwrap();
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "scripts/test-macos-media.sh supplies a disposable mounted image"]
fn macos_card_image() {
    let work = PathBuf::from(std::env::var_os("IMAGESORT_MEDIA_TEST").unwrap());
    let mount = PathBuf::from(std::env::var_os("IMAGESORT_MEDIA_MOUNT").unwrap());
    let mut journal = Journal::open(&work.join("journal")).unwrap();
    let card = mount.join("DCIM");
    let relative = Path::new("camera.JPG");
    let bytes = b"original on a removable volume";
    let destination = work.join("copies");
    match std::env::var("IMAGESORT_MEDIA_PHASE").unwrap().as_str() {
        "seed" => {
            fs::create_dir(&card).unwrap();
            fs::create_dir(mount.join("other")).unwrap();
            fs::write(card.join(relative), bytes).unwrap();
            let fresh = fs::File::open(card.join(relative)).unwrap();
            use std::os::unix::fs::MetadataExt;
            if matches!(fresh.metadata().unwrap().ino(), 0 | u64::MAX) {
                assert!(file_identity(&fresh).is_err());
            }
        }
        "prepare" => {
            fs::create_dir(&destination).unwrap();
            let source = Folder::read(&card).unwrap();
            assert!(!super::destination::is_fixed(&source).unwrap());
            assert!(validate_pair(&source, &Folder::read(&mount).unwrap()).is_err());
            let sibling = mount.join("other");
            assert!(validate_pair(&source, &Folder::read(&sibling).unwrap()).is_err());
            let root = source.check().unwrap();
            let file = root.open_file(relative).unwrap();
            let metadata = file.metadata().unwrap();
            let member = SourceFile {
                kind: Kind::Jpeg,
                relative: relative.into(),
                len: metadata.len(),
                modified: metadata.modified().unwrap(),
                identity: file_identity(&file).unwrap(),
            };
            let target = Folder::read(&destination).unwrap();
            validate_pair(&source, &target).unwrap();
            journal
                .accept(&Job::new(source, target, vec![member]).unwrap())
                .unwrap();
        }
        "offline" => {
            let mut job = journal.list().unwrap().remove(0);
            assert!(
                matches!(perform(&mut journal, &mut job, |_| Ok(())), Err(failure) if failure.waiting)
            );
            assert!(!destination.join("JPEG/camera.JPG").exists());
        }
        "resume" => {
            let mut job = journal.list().unwrap().remove(0);
            assert_eq!(
                job.source.session_key(),
                Folder::read(&card).unwrap().session_key()
            );
            successful(&mut journal, &mut job);
            let copy = destination.join("JPEG/camera.JPG");
            assert_eq!(fs::read(&copy).unwrap(), bytes);
            super::transfer::undo(&job).unwrap();
            assert!(!copy.exists());
            assert_eq!(fs::read(card.join(relative)).unwrap(), bytes);
        }
        phase => panic!("Unknown disk image test phase {phase}"),
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "scripts/test-macos-installer.sh prepares a clean runner and journal"]
fn seed_macos_installer_state() {
    assert_eq!(
        std::env::var("IMAGESORT_SEED_INSTALLER_TEST").as_deref(),
        Ok("1")
    );
    let mut journal = Journal::open(&super::journal::location().unwrap()).unwrap();
    assert!(journal.list().unwrap().is_empty());
    journal
        .save_settings(super::Settings {
            language: crate::language::Language::English,
            ram_saving: Some(true),
            ..Default::default()
        })
        .unwrap();

    let fixture = Fixture::new();
    let mut job = fixture.pair();
    journal.accept(&job).unwrap();
    successful(&mut journal, &mut job);
}

#[cfg(windows)]
#[test]
#[ignore = "the Windows installer test supplies a disposable fixture directory"]
fn seed_windows_installer_state() {
    seed_installer_state(PathBuf::from(
        std::env::var_os("IMAGESORT_INSTALLER_FIXTURE").unwrap(),
    ));
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "scripts/build-linux-deb.sh supplies a disposable fixture directory"]
fn seed_linux_installer_state() {
    seed_installer_state(PathBuf::from(
        std::env::var_os("IMAGESORT_LINUX_INSTALLER_FIXTURE").unwrap(),
    ));
}

#[cfg(any(windows, target_os = "linux"))]
fn seed_installer_state(root: PathBuf) {
    assert!(root.is_absolute());
    fs::create_dir(&root).unwrap();
    let photos = root.join("photos");
    fs::create_dir(&photos).unwrap();
    let mut journal = Journal::open(&root.join("state")).unwrap();
    journal
        .save_settings(super::Settings {
            language: crate::language::Language::English,
            ram_saving: Some(true),
            ..Default::default()
        })
        .unwrap();

    let fixture = Fixture::new();
    let jpeg = crate::preview::tests::jpeg_fixture();
    let mut job = Job::new(
        Folder::read(&fixture.source).unwrap(),
        Folder::read(&photos).unwrap(),
        vec![fixture.file("camera.JPG", &jpeg)],
    )
    .unwrap();
    journal.accept(&job).unwrap();
    successful(&mut journal, &mut job);
    assert_eq!(fs::read(photos.join("JPEG/camera.JPG")).unwrap(), jpeg);
}

fn successful(journal: &mut Journal, job: &mut Job) {
    if let Err(failure) = perform(journal, job, |_| Ok(())) {
        panic!("import failed: {}", failure.error);
    }
    assert_eq!(job.state, State::Imported);
}

#[test]
fn undo_an_imported_pair_without_the_card_and_accept_it_again() {
    use super::{Command, Event, UNDO_FOLDER};
    use crate::catalog::Pairing;

    let fixture = Fixture::new();
    let mut job = fixture.pair();
    let session = job.source.session_key();
    let jpeg = job
        .members
        .iter()
        .find(|m| m.source.kind == Kind::Jpeg)
        .unwrap()
        .source
        .clone();
    let raw = job
        .members
        .iter()
        .find(|m| m.source.kind == Kind::Raw)
        .unwrap()
        .source
        .clone();
    let photo = jpeg.review_key();
    {
        let mut journal = fixture.open();
        journal.open_review(&job.source).unwrap();
        journal.save_destination(&job.destination).unwrap();
        journal
            .catalog(
                &session,
                &[Pairing::Pair {
                    jpeg: jpeg.clone(),
                    raw: raw.clone(),
                }],
                false,
                None,
            )
            .unwrap();
        job = journal.accept_review(&job, &session).unwrap();
        successful(&mut journal, &mut job);
    }
    let absent = fixture.source.with_file_name("absent");
    fs::rename(&fixture.source, &absent).unwrap();
    fixture.with_coordinator(|commands, events, _| {
        commands.send(Command::Undo(job.id.clone())).unwrap();
        while !matches!(next_event(events), Event::Undone(id) if id == job.id) {}
    });
    {
        let mut journal = fixture.open();
        assert!(journal.list().unwrap().is_empty());
        let review = journal.open_review(&job.source).unwrap();
        assert!(!review.accepted.contains_key(&photo));
        assert!(review.viewed.contains(&photo));
    }
    let mut recovered = fs::read_dir(fixture.target.join(UNDO_FOLDER)).unwrap();
    let folder = recovered.next().unwrap().unwrap().path();
    assert!(recovered.next().is_none());
    for (file, expected) in [
        (&jpeg, b"JPEG bytes".as_slice()),
        (&raw, b"RAW bytes".as_slice()),
    ] {
        assert_eq!(fs::read(folder.join(file.name())).unwrap(), expected);
        assert_eq!(fs::read(absent.join(&file.relative)).unwrap(), expected);
    }
    for member in &job.members {
        assert!(
            !fixture
                .target
                .join(&member.stage.as_ref().unwrap().output)
                .exists()
        );
    }
    fs::rename(absent, &fixture.source).unwrap();
    fixture.with_coordinator(|commands, events, _| {
        commands.send(Command::RestoreSource).unwrap();
        assert!(matches!(
            next_event(events),
            Event::ReviewOpened(_, Some(_))
        ));
        commands
            .send(Command::Accept {
                token: 1,
                files: vec![jpeg, raw],
            })
            .unwrap();
        loop {
            match next_event(events) {
                Event::Job(saved) if saved.state == State::Imported => {
                    assert_eq!(saved.id, job.id);
                    break;
                }
                Event::Accepted(_, Err(error)) | Event::Error(error) => panic!("{error}"),
                _ => {}
            }
        }
    });
    assert_eq!(fixture.open().list().unwrap().len(), 1);
}

#[test]
fn undo_cancels_an_offline_import_request() {
    use super::{Command, Event};

    let fixture = Fixture::new();
    let mut job = fixture.pair();
    job.state = State::Deferred;
    let session = job.source.session_key();
    let photo = job.members[0].source.review_key();
    {
        let mut journal = fixture.open();
        journal.open_review(&job.source).unwrap();
        journal.accept_review(&job, &session).unwrap();
    }
    fixture.with_coordinator(|commands, events, _| {
        commands.send(Command::Undo(job.id.clone())).unwrap();
        loop {
            match next_event(events) {
                Event::Undone(id) if id == job.id => break,
                Event::Error(error) => panic!("{error}"),
                Event::Job(saved) => assert_eq!(saved.state, State::Undoing),
                _ => {}
            }
        }
    });
    let mut journal = fixture.open();
    assert!(journal.list().unwrap().is_empty());
    let review = journal.open_review(&job.source).unwrap();
    assert!(!review.accepted.contains_key(&photo));
    assert!(review.viewed.contains(&photo));
    assert_eq!(fs::read_dir(&fixture.target).unwrap().count(), 0);
}

#[test]
fn undo_preserves_an_edited_member_and_its_partner() {
    use super::{Command, Event, UNDO_FOLDER};

    let fixture = Fixture::new();
    let mut job = fixture.pair();
    {
        let mut journal = fixture.open();
        job = journal.accept(&job).unwrap();
        successful(&mut journal, &mut job);
    }
    let jpeg = fixture.target.join("JPEG/CaP.JPG");
    let raw = fixture.target.join("RAW/cap.NEF");
    // Keep the same identity and byte count, so a digest check is required.
    fs::write(&raw, b"edited!!!").unwrap();
    fixture.with_coordinator(|commands, events, _| {
        commands.send(Command::Undo(job.id.clone())).unwrap();
        loop {
            match next_event(events) {
                Event::Job(saved) if saved.state == State::UndoConflict => {
                    assert!(saved.error.unwrap().contains("digest"));
                    break;
                }
                Event::Undone(_) => panic!("edited import was undone"),
                Event::Error(error) => panic!("{error}"),
                _ => {}
            }
        }
    });
    assert_eq!(fs::read(jpeg).unwrap(), b"JPEG bytes");
    assert_eq!(fs::read(raw).unwrap(), b"edited!!!");
    assert!(!fixture.target.join(UNDO_FOLDER).exists());
    assert_eq!(fixture.open().list().unwrap()[0].state, State::UndoConflict);
}

#[test]
fn restart_finishes_an_undo_that_moved_one_member() {
    use super::{Event, UNDO_FOLDER, destination::Destination};

    let fixture = Fixture::new();
    let mut job = fixture.pair();
    let folder;
    {
        let mut journal = fixture.open();
        job = journal.accept(&job).unwrap();
        successful(&mut journal, &mut job);
        job.state = State::Undoing;
        journal.save(&job).unwrap();
        let stage = job.members[0].stage.as_ref().unwrap();
        folder = Path::new(UNDO_FOLDER).join(
            stage
                .temporary
                .trim_start_matches(".imagesort-")
                .trim_end_matches(".part"),
        );
        let destination = Destination::open(&job.destination).unwrap();
        let parent = destination
            .parent(stage.output.parent().unwrap(), false)
            .unwrap();
        let recovery = destination.parent(&folder, true).unwrap();
        let name = Path::new(job.members[0].source.name());
        parent.move_to(name, &recovery, name).unwrap();
    }
    fixture.with_coordinator(|_, events, _| {
        assert!(matches!(next_event(events), Event::Undone(id) if id == job.id));
    });
    assert!(fixture.open().list().unwrap().is_empty());
    assert_eq!(
        fs::read_dir(fixture.target.join(folder)).unwrap().count(),
        2
    );
}

#[test]
fn undo_removes_owned_partial_files_after_an_interrupted_copy() {
    use super::{Command, Event, UNDO_FOLDER};

    let fixture = Fixture::new();
    let mut job = fixture.pair();
    {
        let mut journal = fixture.open();
        job = journal.accept(&job).unwrap();
        let mut chunks = 0;
        let result = perform(&mut journal, &mut job, |point| {
            if point == Point::ChunkWritten {
                chunks += 1;
                if chunks == 2 {
                    return Err(io::Error::other("Stop during RAW copy"));
                }
            }
            Ok(())
        });
        assert!(result.is_err());
        job.state = State::WaitingForSource;
        journal.save(&job).unwrap();
    }
    fixture.with_coordinator(|commands, events, _| {
        commands.send(Command::Undo(job.id.clone())).unwrap();
        while !matches!(next_event(events), Event::Undone(id) if id == job.id) {}
    });
    assert!(fixture.open().list().unwrap().is_empty());
    for dir in ["JPEG", "RAW"] {
        assert_eq!(fs::read_dir(fixture.target.join(dir)).unwrap().count(), 0);
    }
    assert!(!fixture.target.join(UNDO_FOLDER).exists());
}

#[test]
fn gallery_reads_the_published_pair_without_the_card_and_rejects_replacements() {
    use std::sync::Arc;
    use std::time::Duration;

    use eframe::egui;

    use crate::browse::Key;
    use crate::catalog::Pairing;
    use crate::preview::Representation;
    use crate::source_io::SourceAccess;
    use crate::workers::{ScanEvent, Workers};

    let fixture = Fixture::new();
    let jpeg = crate::preview::tests::jpeg_fixture();
    let original = fixture.job(vec![
        fixture.file("photo7.JPG", &jpeg),
        fixture.file("photo7.NEF", b"RAW bytes"),
    ]);
    fs::create_dir(fixture.target.join("JPEG")).unwrap();
    fs::write(fixture.target.join("JPEG/photo7.JPG"), b"foreign file").unwrap();
    let mut journal = fixture.open();
    let mut imported = journal.accept(&original).unwrap();
    successful(&mut journal, &mut imported);
    let pending = journal
        .accept(&fixture.job(vec![fixture.file("pending.JPG", &jpeg)]))
        .unwrap();
    drop(journal);
    let jobs = fixture.open().list().unwrap();
    fs::rename(&fixture.source, fixture.source.with_file_name("removed")).unwrap();

    let published = imported
        .members
        .iter()
        .find(|member| member.source.kind == Kind::Jpeg)
        .unwrap()
        .stage
        .as_ref()
        .unwrap()
        .output
        .clone();
    assert_ne!(published, Path::new("JPEG").join("photo7.JPG"));
    let target = imported.destination.clone();
    let ctx = egui::Context::default();
    let mut workers = Workers::start_bound(
        target.path.clone(),
        Some(target.identity),
        ctx.clone(),
        None,
        Arc::new(SourceAccess::default()),
        false,
    )
    .unwrap();
    workers
        .load_imports(target.clone(), jobs, ctx.clone())
        .unwrap();
    let timeout = Duration::from_secs(10);
    let ScanEvent::Records(records) = workers.scans.recv_timeout(timeout).unwrap() else {
        panic!("expected the published pair");
    };
    let [Pairing::Pair { jpeg, raw }] = &records[..] else {
        panic!("expected only the imported pair")
    };
    assert_eq!(jpeg.relative, published);
    assert_eq!(raw.kind, Kind::Raw);
    assert!(matches!(
        workers.scans.recv_timeout(timeout).unwrap(),
        ScanEvent::Finished
    ));
    workers.browser.request(
        1,
        Key {
            file: jpeg.clone(),
            representation: Representation::Fit([320, 240]),
        },
    );
    let frame = workers.browser.results.recv_timeout(timeout).unwrap();
    assert_eq!(frame.pixels.unwrap().original, [640, 320]);

    let path = target.path.join(&published);
    fs::rename(&path, path.with_extension("moved")).unwrap();
    fs::write(&path, b"replacement").unwrap();
    workers
        .load_imports(target.clone(), vec![imported.clone(), pending], ctx.clone())
        .unwrap();
    assert!(matches!(workers.scans.recv_timeout(timeout).unwrap(),
        ScanEvent::Records(records) if matches!(&records[..], [Pairing::RawOnly(_)])));
    assert!(matches!(
        workers.scans.recv_timeout(timeout).unwrap(),
        ScanEvent::Finished
    ));

    fs::rename(
        target.path.join(&raw.relative),
        target.path.join(&raw.relative).with_extension("moved"),
    )
    .unwrap();
    workers
        .load_imports(target.clone(), vec![imported.clone()], ctx.clone())
        .unwrap();
    assert!(matches!(
        workers.scans.recv_timeout(timeout).unwrap(),
        ScanEvent::Finished
    ));

    let mut unavailable = target;
    unavailable.path = unavailable.path.with_file_name("unavailable");
    workers
        .load_imports(unavailable, vec![imported], ctx)
        .unwrap();
    assert!(matches!(
        workers.scans.recv_timeout(timeout).unwrap(),
        ScanEvent::Warning { .. }
    ));
    assert!(matches!(
        workers.scans.recv_timeout(timeout).unwrap(),
        ScanEvent::Finished
    ));
}

#[test]
fn pair_and_singletons_keep_bytes_names_and_fixed_destination() {
    let fixture = Fixture::new();
    let mut journal = fixture.open();
    let pair = fixture.pair();
    let mut durable = journal.accept(&pair).unwrap();
    successful(&mut journal, &mut durable);
    assert_eq!(
        fs::read(fixture.target.join("JPEG/CaP.JPG")).unwrap(),
        b"JPEG bytes"
    );
    assert_eq!(
        fs::read(fixture.target.join("RAW/cap.NEF")).unwrap(),
        b"RAW bytes"
    );
    for (name, bytes, kind) in [
        ("only.jpeg", &[255_u8, 0, 1][..], "JPEG"),
        ("single.CR3", &[0_u8, 2, 255][..], "RAW"),
    ] {
        let mut job = journal
            .accept(&fixture.job(vec![fixture.file(name, bytes)]))
            .unwrap();
        successful(&mut journal, &mut job);
        assert_eq!(
            fs::read(fixture.target.join(kind).join(name)).unwrap(),
            bytes
        );
        assert_eq!(
            fs::read(fixture.source.join(&job.members[0].source.relative)).unwrap(),
            bytes
        );
    }
    let mut duplicate = pair.clone();
    duplicate.members.reverse();
    let equivalent = Job::new(
        duplicate.source,
        duplicate.destination,
        duplicate
            .members
            .into_iter()
            .map(|member| member.source)
            .collect(),
    )
    .unwrap();
    assert_eq!(journal.accept(&equivalent).unwrap().state, State::Imported);
    assert_eq!(journal.list().unwrap().len(), 3);
    assert!(Journal::open(&fixture.db).is_err());
}

#[test]
fn existing_output_gets_a_shared_collision_folder_and_stays_intact() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.target.join("JPEG")).unwrap();
    fs::write(fixture.target.join("JPEG/CaP.JPG"), b"previous").unwrap();
    let mut journal = fixture.open();
    let mut job = journal.accept(&fixture.pair()).unwrap();
    successful(&mut journal, &mut job);
    assert_eq!(
        fs::read(fixture.target.join("JPEG/CaP.JPG")).unwrap(),
        b"previous"
    );
    assert!(!fixture.target.join("RAW/cap.NEF").exists());
    let outputs: Vec<_> = job
        .members
        .iter()
        .map(|member| &member.stage.as_ref().unwrap().output)
        .collect();
    assert_eq!(
        outputs[0].parent().unwrap().file_name(),
        outputs[1].parent().unwrap().file_name()
    );
    for (output, member) in outputs.into_iter().zip(&job.members) {
        assert_eq!(
            fs::read(fixture.target.join(output)).unwrap(),
            fs::read(fixture.source.join(&member.source.relative)).unwrap()
        );
    }
}

#[test]
fn racing_output_stays_intact_and_published_member_survives_retry() {
    let fixture = Fixture::new();
    let mut journal = fixture.open();
    let mut job = journal.accept(&fixture.pair()).unwrap();
    let obstructed = fixture.target.join("RAW/cap.NEF");
    let mut inserted = false;
    let result = perform(&mut journal, &mut job, |point| {
        if point == Point::StageRecorded {
            assert!(!fixture.target.join("JPEG/CaP.JPG").exists());
            assert!(!obstructed.exists());
        }
        if point == Point::Renamed && !inserted {
            fs::write(&obstructed, b"racing file").unwrap();
            inserted = true;
        }
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(fs::read(&obstructed).unwrap(), b"racing file");
    assert_eq!(
        fs::read(fixture.target.join("JPEG/CaP.JPG")).unwrap(),
        b"JPEG bytes"
    );
    assert!(journal.list().unwrap()[0].members[0].published);
    assert!(perform(&mut journal, &mut job, |_| Ok(())).is_err());
    assert_eq!(fs::read(&obstructed).unwrap(), b"racing file");
    fs::remove_file(&obstructed).unwrap();
    successful(&mut journal, &mut job);
    assert_eq!(fs::read(&obstructed).unwrap(), b"RAW bytes");
}

#[test]
fn disk_full_during_staging_preserves_acceptance_and_retries_from_zero() {
    let fixture = Fixture::new();
    let mut journal = fixture.open();
    let content = vec![113; 1_100_000];
    let mut job = journal
        .accept(&fixture.job(vec![fixture.file("large.NEF", &content)]))
        .unwrap();
    struct FullAfterShortWrite;
    impl Hooks for FullAfterShortWrite {
        fn checkpoint(&mut self, _: Point) -> io::Result<()> {
            Ok(())
        }

        fn write(&mut self, file: &mut fs::File, bytes: &[u8]) -> io::Result<()> {
            let partial = file.write(&bytes[..97])?;
            assert!(partial > 0 && partial < bytes.len());
            #[cfg(windows)]
            let disk_full = 112;
            #[cfg(unix)]
            let disk_full = 28;
            Err(io::Error::from_raw_os_error(disk_full))
        }
    }
    let result = perform(&mut journal, &mut job, FullAfterShortWrite);
    assert!(matches!(result, Err(failure) if failure.disk_full()));
    assert!(!fixture.target.join("RAW/large.NEF").exists());
    assert_eq!(fs::read_dir(fixture.target.join("RAW")).unwrap().count(), 0);
    drop(journal);
    let mut journal = fixture.open();
    let mut durable = journal.list().unwrap().remove(0);
    successful(&mut journal, &mut durable);
    assert_eq!(
        fs::read(fixture.target.join("RAW/large.NEF")).unwrap(),
        content
    );
}

#[test]
fn capacity_check_counts_both_members_before_staging_either() {
    struct SmallDestination;

    impl Hooks for SmallDestination {
        fn checkpoint(&mut self, point: Point) -> io::Result<()> {
            assert_ne!(point, Point::TemporaryCreated);
            Ok(())
        }

        fn available_bytes(&mut self, _: &super::destination::Parent) -> io::Result<u64> {
            Ok(16 * 1024 * 1024 + 8)
        }
    }

    let fixture = Fixture::new();
    let mut journal = fixture.open();
    let mut job = journal.accept(&fixture.pair()).unwrap();
    let result = perform(&mut journal, &mut job, SmallDestination);
    assert!(matches!(result, Err(failure)
        if failure.error.kind() == io::ErrorKind::FileTooLarge && !failure.disk_full()));
    assert_eq!(
        fs::read_dir(fixture.target.join("JPEG")).unwrap().count(),
        0
    );
    assert_eq!(fs::read_dir(fixture.target.join("RAW")).unwrap().count(), 0);
    let mut job = journal.list().unwrap().remove(0);
    successful(&mut journal, &mut job);
    assert_eq!(
        fs::read(fixture.target.join("JPEG/CaP.JPG")).unwrap(),
        b"JPEG bytes"
    );
    assert_eq!(
        fs::read(fixture.target.join("RAW/cap.NEF")).unwrap(),
        b"RAW bytes"
    );
}

#[cfg(unix)]
#[test]
fn private_journal_preserves_existing_jobs_and_tightens_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    let mut journal = fixture.open();
    let job = journal.accept(&fixture.pair()).unwrap();
    let db_path = fixture.db.join("import.sqlite3");
    let lock_path = fixture.db.join("import.lock");
    assert_eq!(
        fs::metadata(&fixture.db).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(&db_path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    drop(journal);
    fs::set_permissions(&fixture.db, fs::Permissions::from_mode(0o755)).unwrap();
    for path in [&db_path, &lock_path] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
    }

    let alias = fixture._temp.path().join("state-alias");
    std::os::unix::fs::symlink(fixture._temp.path(), &alias).unwrap();
    let journal = Journal::open(&alias.join("journal")).unwrap();
    assert_eq!(journal.list().unwrap()[0].id, job.id);
    assert_eq!(
        fs::metadata(&fixture.db).unwrap().permissions().mode() & 0o777,
        0o700
    );
    for path in [&db_path, &lock_path] {
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[test]
fn source_disappearance_is_retryable_and_changed_source_is_rejected() {
    let fixture = Fixture::new();
    let mut journal = fixture.open();
    let mut job = journal.accept(&fixture.pair()).unwrap();
    let offline = fixture.source.with_file_name("unmounted");
    fs::rename(&fixture.source, &offline).unwrap();
    assert!(matches!(perform(&mut journal, &mut job, |_| Ok(())), Err(failure) if failure.waiting));
    fs::rename(&offline, &fixture.source).unwrap();
    let source_file = fixture.source.join(&job.members[0].source.relative);
    let saved = source_file.with_extension("unchanged");
    fs::rename(&source_file, &saved).unwrap();
    fs::write(&source_file, b"replacement").unwrap();
    assert!(perform(&mut journal, &mut job, |_| Ok(())).is_err());
    assert!(!fixture.target.join("JPEG/CaP.JPG").exists());
    fs::remove_file(&source_file).unwrap();
    fs::rename(saved, &source_file).unwrap();
    successful(&mut journal, &mut job);
}

// The child exits without destructors or a SQLite connection close, exercising WAL replay.
#[test]
fn recovery_child() {
    let Ok(checkpoint) = std::env::var("IMAGESORT_TEST_CHECKPOINT") else {
        return;
    };
    let db = PathBuf::from(std::env::var_os("IMAGESORT_TEST_JOURNAL").unwrap());
    let mut journal = Journal::open(&db).unwrap();
    if matches!(checkpoint.as_str(), "BeforeCommit" | "Accepted") {
        let proposed =
            serde_json::from_slice(&fs::read(db.join("test-proposal")).unwrap()).unwrap();
        journal
            .accept_before_commit(&proposed, || {
                if checkpoint == "BeforeCommit" {
                    process::exit(79);
                }
            })
            .unwrap();
        process::exit(79);
    }
    let mut job = journal.list().unwrap().remove(0);
    if checkpoint == "IntentPromoted" {
        assert_eq!(job.state, State::Deferred);
        job.state = State::Pending;
        journal.save(&job).unwrap();
        process::exit(79);
    }
    let mut occurrences = 0;
    let _ = perform(&mut journal, &mut job, |point| {
        if checkpoint == format!("{point:?}") {
            process::exit(79);
        }
        if checkpoint == "AllStaged" && point == Point::StageRecorded {
            occurrences += 1;
            if occurrences == 2 {
                process::exit(79);
            }
        }
        Ok(())
    });
    panic!("child did not reach {checkpoint}");
}

fn interrupt(db: &Path, checkpoint: &str) {
    let result = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "import::tests::recovery_child", "--nocapture"])
        .env("IMAGESORT_TEST_JOURNAL", db)
        .env("IMAGESORT_TEST_CHECKPOINT", checkpoint)
        .output()
        .unwrap();
    assert_eq!(
        result.status.code(),
        Some(79),
        "{checkpoint}: {}",
        String::from_utf8_lossy(&result.stdout)
    );
}

#[test]
fn process_exit_at_each_checkpoint_recovers_durable_pairs() {
    for point in [
        "Accepted",
        "TemporaryCreated",
        "ChunkWritten",
        "FileSynced",
        "StageRecorded",
        "AllStaged",
        "Renamed",
        "PublicationRecorded",
    ] {
        let fixture = Fixture::new();
        {
            let mut journal = fixture.open();
            let proposed = fixture.pair();
            if point == "Accepted" {
                fs::write(
                    fixture.db.join("test-proposal"),
                    serde_json::to_vec(&proposed).unwrap(),
                )
                .unwrap();
            } else {
                journal.accept(&proposed).unwrap();
            }
        }
        interrupt(&fixture.db, point);
        if point == "AllStaged" {
            fs::rename(&fixture.source, fixture.source.with_file_name("offline")).unwrap();
        }
        let mut journal = fixture.open();
        let mut job = journal.list().unwrap().remove(0);
        successful(&mut journal, &mut job);
        assert_eq!(
            fs::read(fixture.target.join("JPEG/CaP.JPG")).unwrap(),
            b"JPEG bytes"
        );
        assert_eq!(
            fs::read(fixture.target.join("RAW/cap.NEF")).unwrap(),
            b"RAW bytes"
        );
    }
}

#[test]
fn acceptance_interrupted_before_commit_leaves_no_queued_job() {
    let fixture = Fixture::new();
    drop(fixture.open());
    fs::write(
        fixture.db.join("test-proposal"),
        serde_json::to_vec(&fixture.pair()).unwrap(),
    )
    .unwrap();
    interrupt(&fixture.db, "BeforeCommit");
    assert!(fixture.open().list().unwrap().is_empty());
    assert!(fs::read_dir(&fixture.target).unwrap().next().is_none());
}

#[test]
fn offline_review_keeps_choices_and_intents_across_reconnect_and_restart() {
    use super::{Command, Decision, Event, FolderKind, ReviewWrite};
    use crate::catalog::{Pairing, pair_directory};
    use crossbeam_channel::bounded;
    use std::sync::Arc;
    use std::time::Duration;

    let fixture = Fixture::new();
    let pair = fixture.pair();
    let jpeg = pair.members[0].source.clone();
    let raw = pair.members[1].source.clone();
    let other_jpeg = fixture.file("cap.jpeg", b"alternate JPEG");
    let skip = fixture.file("skip.JPG", b"skip this");
    let preview_only = fixture.file("preview.JPG", b"view without a decision");
    let changed = fixture.file("changed.NEF", b"original bytes");
    let mut ambiguous = pair_directory(vec![jpeg.clone(), raw.clone(), other_jpeg]);
    let group = ambiguous[0].review_key();
    let skip_key = skip.review_key();
    let preview_key = preview_only.review_key();
    let offline = fixture.source.with_file_name("unmounted");
    fixture.with_coordinator(|commands, events, _| {
        commands.send(Command::Folder(FolderKind::Source, fixture.source.clone())).unwrap();
        let Event::ReviewOpened(review, Some(access)) = next_event(events) else { panic!("expected open session") };
        let session = review.folder.session_key();
        commands.send(Command::Folder(FolderKind::Destination, fixture.target.clone())).unwrap();
        assert!(matches!(next_event(events), Event::Folder(FolderKind::Destination, Ok(_))));
        ambiguous.push(Pairing::JpegOnly(skip.clone()));
        ambiguous.push(Pairing::JpegOnly(preview_only));
        ambiguous.push(Pairing::RawOnly(changed.clone()));
        let (ack, saved) = bounded(1);
        commands.send(Command::SaveReview(Arc::new(ReviewWrite::Catalog { session: session.clone(), records: ambiguous, complete: false, seen: None }), ack)).unwrap();
        assert!(saved.recv_timeout(Duration::from_secs(5)).unwrap().is_ok());
        fs::rename(&fixture.source, &offline).unwrap();
        assert!(matches!(next_event(events), Event::SourceDisconnected));
        assert!(!access.is_open());
        commands.send(Command::Decide { token: 1, session: session.clone(), photo: skip_key.clone(), decision: Decision::Skip }).unwrap();
        assert!(matches!(next_event(events), Event::Decided(1, Ok(()))));
        let (ack, saved) = bounded(1);
        commands.send(Command::SaveReview(Arc::new(ReviewWrite::ReviewProgress {
            session: session.clone(),
            cursor: Some(group.clone()),
            viewed: vec![preview_key.clone(), preview_key.clone()],
            layout: None,
        }), ack)).unwrap();
        assert!(saved.recv_timeout(Duration::from_secs(5)).unwrap().is_ok());
        commands.send(Command::Decide {
            token: 2, session, photo: group.clone(), decision: Decision::Choose(vec![jpeg.clone(), raw.clone()]),
        }).unwrap();
        assert!(matches!(next_event(events), Event::Decided(2, Ok(()))));
        for (token, files) in [(3, vec![jpeg.clone(), raw.clone()]), (4, vec![changed.clone()])] {
            commands.send(Command::Accept { token, files }).unwrap();
            assert!(matches!(next_event(events), Event::Accepted(actual, Ok(job)) if actual == token && job.state == State::Deferred));
        }
        assert!(fs::read_dir(&fixture.target).unwrap().next().is_none());
    });

    // A different card presents the same names at the old mount location.
    fs::create_dir_all(fixture.source.join("DCIM/100MEDIA")).unwrap();
    fs::write(fixture.source.join(&jpeg.relative), b"foreign JPEG").unwrap();
    fs::write(fixture.source.join(&raw.relative), b"foreign RAW").unwrap();
    fs::write(offline.join(&changed.relative), b"new version of RAW").unwrap();
    fixture.with_coordinator(|commands, events, _| {
        commands.send(Command::RestoreSource).unwrap();
        let Event::ReviewOpened(review, None) = next_event(events) else {
            panic!("expected offline review")
        };
        assert_eq!(review.records.len(), 4);
        assert!(!review.complete);
        assert_eq!(review.cursor.as_ref(), Some(&group));
        assert!(review.skipped.contains(&skip_key));
        assert!(review.viewed.contains(&preview_key));
        assert!(review.viewed.contains(&skip_key));
        assert_eq!(review.viewed.len(), 4);
        assert_eq!(
            review.choices.get(&group),
            Some(&vec![jpeg.clone(), raw.clone()])
        );
        assert_eq!(review.accepted.get(&group), Some(&pair.id));
        commands
            .send(Command::Folder(FolderKind::Source, fixture.source.clone()))
            .unwrap();
        assert!(matches!(
            next_event(events),
            Event::Folder(FolderKind::Source, Err(_))
        ));
        assert!(fs::read_dir(&fixture.target).unwrap().next().is_none());
        fs::remove_dir_all(&fixture.source).unwrap();
        fs::rename(&offline, &fixture.source).unwrap();
        assert!(matches!(
            next_event(events),
            Event::SourceConnected(_, _, false)
        ));
        let (mut imported, mut conflict) = (false, false);
        while !imported || !conflict {
            match next_event(events) {
                Event::Job(job) if job.state == State::Imported => imported = true,
                Event::Job(job) if job.state == State::SourceConflict => conflict = true,
                Event::Error(error) => panic!("{error}"),
                _ => {}
            }
        }
    });
    assert_eq!(fixture.open().list().unwrap().len(), 2);
    assert_eq!(
        fs::read(fixture.target.join("JPEG/CaP.JPG")).unwrap(),
        b"JPEG bytes"
    );
    assert_eq!(
        fs::read(fixture.target.join("RAW/cap.NEF")).unwrap(),
        b"RAW bytes"
    );
    assert_eq!(
        fs::read(fixture.source.join(&raw.relative)).unwrap(),
        b"RAW bytes"
    );
    assert!(!fixture.target.join("RAW/changed.NEF").exists());
}

#[test]
fn process_exit_after_intent_promotion_does_not_duplicate_the_job() {
    use super::{Command, Event};

    let fixture = Fixture::new();
    let mut intent = fixture.pair();
    intent.state = State::Deferred;
    {
        let mut journal = fixture.open();
        journal.open_review(&intent.source).unwrap();
        journal.save_destination(&intent.destination).unwrap();
        journal
            .accept_review(&intent, &intent.source.session_key())
            .unwrap();
    }
    interrupt(&fixture.db, "IntentPromoted");
    fixture.with_coordinator(|commands, events, _| {
        commands.send(Command::RestoreSource).unwrap();
        commands
            .send(Command::Accept {
                token: 5,
                files: intent
                    .members
                    .iter()
                    .map(|member| member.source.clone())
                    .collect(),
            })
            .unwrap();
        let (mut accepted, mut imported) = (false, false);
        while !accepted || !imported {
            match next_event(events) {
                Event::Accepted(5, Ok(job)) => {
                    assert_eq!(job.id, intent.id);
                    accepted = true;
                }
                Event::Job(job) if job.state == State::Imported => imported = true,
                Event::Accepted(_, Err(error)) | Event::Error(error) => panic!("{error}"),
                _ => {}
            }
        }
    });
    assert_eq!(fixture.open().list().unwrap().len(), 1);
    assert_eq!(
        fs::read_dir(fixture.target.join("JPEG")).unwrap().count(),
        1
    );
    assert_eq!(fs::read_dir(fixture.target.join("RAW")).unwrap().count(), 1);
}

#[test]
fn release_waits_for_source_handles_and_is_revoked_by_an_offline_keep() {
    use super::{Command, Event, FolderKind};
    use std::time::Duration;

    let fixture = Fixture::new();
    let file = fixture.file("review.JPG", b"review");
    fixture.with_coordinator(|commands, events, _| {
        commands.send(Command::Folder(FolderKind::Source, fixture.source.clone())).unwrap();
        let Event::ReviewOpened(_, Some(access)) = next_event(events) else { panic!("expected open source") };
        commands.send(Command::Folder(FolderKind::Destination, fixture.target.clone())).unwrap();
        assert!(matches!(next_event(events), Event::Folder(FolderKind::Destination, Ok(_))));
        let lease = access.lease().unwrap();
        commands.send(Command::PauseSource).unwrap();
        assert!(matches!(next_event(events), Event::SourcePaused));
        assert!(access.lease().is_err());
        assert!(events.recv_timeout(Duration::from_millis(200)).is_err());
        drop(lease);
        assert!(matches!(next_event(events), Event::ReleaseReady(true)));

        let absent = fixture.source.with_file_name("absent");
        fs::rename(&fixture.source, &absent).unwrap();
        assert!(events.recv_timeout(SOURCE_RETRY_INTERVAL + Duration::from_millis(200)).is_err());
        commands.send(Command::Accept { token: 9, files: vec![file] }).unwrap();
        assert!(matches!(next_event(events), Event::Accepted(9, Ok(job)) if job.state == State::Deferred));
        assert!(matches!(next_event(events), Event::ReleaseReady(false)));
        fs::rename(&absent, &fixture.source).unwrap();
        commands.send(Command::ResumeSource).unwrap();
        assert!(matches!(next_event(events), Event::SourceConnected(_, _, false)));
        loop {
            match next_event(events) {
                Event::Job(job) if job.state == State::Imported => break,
                Event::Error(error) => panic!("{error}"),
                _ => {}
            }
        }
    });
}

#[test]
fn a_missing_original_is_a_conflict_without_disconnecting_the_card() {
    use super::{Command, Event, FolderKind};

    let fixture = Fixture::new();
    let missing = fixture.file("missing.JPG", b"missing original");
    let kept = fixture.file("keep.JPG", b"readable original");
    fixture.with_coordinator(|commands, events, _| {
        commands.send(Command::Folder(FolderKind::Source, fixture.source.clone())).unwrap();
        let Event::ReviewOpened(_, Some(access)) = next_event(events) else { panic!("expected open source") };
        commands.send(Command::Folder(FolderKind::Destination, fixture.target.clone())).unwrap();
        assert!(matches!(next_event(events), Event::Folder(FolderKind::Destination, Ok(_))));
        fs::remove_file(fixture.source.join(&missing.relative)).unwrap();
        commands.send(Command::Accept { token: 1, files: vec![missing] }).unwrap();
        assert!(matches!(next_event(events), Event::Accepted(1, Ok(job)) if job.state == State::Deferred));
        assert!(matches!(next_event(events), Event::Job(job) if job.state == State::SourceConflict));
        assert!(access.is_open());
        commands.send(Command::Accept { token: 2, files: vec![kept] }).unwrap();
        loop {
            match next_event(events) {
                Event::Job(job) if job.state == State::Imported => break,
                Event::SourceDisconnected => panic!("missing member disconnected the card"),
                Event::Error(error) => panic!("{error}"),
                _ => {}
            }
        }
        assert!(access.is_open());
    });
    assert_eq!(
        fs::read(fixture.target.join("JPEG/keep.JPG")).unwrap(),
        b"readable original"
    );
}

#[test]
fn an_intent_does_not_follow_a_replaced_or_reselected_destination() {
    use super::{Command, Event, FolderKind};

    let fixture = Fixture::new();
    let file = fixture.file("keep.JPG", b"original");
    let card = fixture.source.with_file_name("absent");
    let old_destination = fixture.target.with_file_name("old destination");
    let new_destination = fixture.target.with_file_name("new destination");
    fs::create_dir(&new_destination).unwrap();
    fixture.with_coordinator(|commands, events, _| {
        commands.send(Command::Folder(FolderKind::Source, fixture.source.clone())).unwrap();
        assert!(matches!(next_event(events), Event::ReviewOpened(_, Some(_))));
        commands.send(Command::Folder(FolderKind::Destination, fixture.target.clone())).unwrap();
        let Event::Folder(_, Ok(original_destination)) = next_event(events) else { panic!("expected destination") };
        fs::rename(&fixture.source, &card).unwrap();
        assert!(matches!(next_event(events), Event::SourceDisconnected));
        commands.send(Command::Accept { token: 1, files: vec![file] }).unwrap();
        assert!(matches!(next_event(events), Event::Accepted(1, Ok(job)) if job.state == State::Deferred));
        commands.send(Command::Folder(FolderKind::Destination, new_destination.clone())).unwrap();
        assert!(matches!(next_event(events), Event::Folder(_, Ok(_))));
        fs::rename(&fixture.target, &old_destination).unwrap();
        fs::create_dir(&fixture.target).unwrap();
        fs::rename(&card, &fixture.source).unwrap();
        assert!(matches!(next_event(events), Event::SourceConnected(_, _, false)));
        assert!(matches!(next_event(events), Event::Job(job)
            if job.state == State::SourceConflict && job.destination.identity == original_destination.identity));
        for path in [&fixture.target, &old_destination, &new_destination] {
            assert!(fs::read_dir(path).unwrap().next().is_none());
        }
    });
}

#[test]
fn completed_rescan_drops_missing_catalog_rows_and_keeps_the_stable_cursor() {
    use crate::catalog::Pairing;

    let fixture = Fixture::new();
    let old = Pairing::JpegOnly(fixture.file("old.JPG", b"old"));
    let current = Pairing::JpegOnly(fixture.file("current.JPG", b"current"));
    let cursor = current.review_key();
    let folder = Folder::read(&fixture.source).unwrap();
    let session = folder.session_key();
    let mut journal = fixture.open();
    journal.open_review(&folder).unwrap();
    journal
        .catalog(&session, &[old, current.clone()], true, None)
        .unwrap();
    journal
        .progress(&session, Some(&cursor), &[], None)
        .unwrap();
    journal
        .decision(&session, &cursor, super::Decision::Skip)
        .unwrap();
    journal.catalog(&session, &[], false, None).unwrap();
    assert_eq!(journal.open_review(&folder).unwrap().records.len(), 2);
    journal
        .catalog(&session, &[], true, Some(&[cursor.clone()].into()))
        .unwrap();
    let review = journal.open_review(&folder).unwrap();
    assert!(review.complete);
    assert_eq!(review.records, vec![current]);
    assert!(review.skipped.contains(&cursor));
    assert_eq!(review.cursor, Some(cursor));
}

#[test]
fn progress_write_acknowledges_transaction_failure_then_success_on_retry() {
    use super::{Command, Event, FolderKind, ReviewWrite};
    use crossbeam_channel::bounded;
    use std::sync::Arc;
    use std::time::Duration;

    let fixture = Fixture::new();
    let photo = fixture.file("seen.JPG", b"seen").review_key();
    let folder = Folder::read(&fixture.source).unwrap();
    fixture.with_coordinator(|commands, events, _| {
        commands
            .send(Command::Folder(FolderKind::Source, fixture.source.clone()))
            .unwrap();
        assert!(matches!(next_event(events), Event::ReviewOpened(_, _)));
        let db = rusqlite::Connection::open(fixture.db.join("import.sqlite3")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER fail_progress BEFORE INSERT ON review_views
             BEGIN SELECT RAISE(ABORT, 'simulated write failure'); END;",
        )
        .unwrap();
        let write = Arc::new(ReviewWrite::ReviewProgress {
            session: folder.session_key(),
            cursor: Some(photo.clone()),
            viewed: vec![photo.clone()],
            layout: None,
        });
        let save = || {
            let (ack, saved) = bounded(1);
            commands
                .send(Command::SaveReview(write.clone(), ack))
                .unwrap();
            saved.recv_timeout(Duration::from_secs(5)).unwrap()
        };
        assert!(save().is_err());
        db.execute_batch("DROP TRIGGER fail_progress").unwrap();
        assert!(save().is_ok());
    });
    let review = fixture.open().open_review(&folder).unwrap();
    assert_eq!(review.cursor, Some(photo.clone()));
    assert!(review.viewed.contains(&photo));
}

#[test]
fn review_layout_and_latest_skip_survive_reopening_the_journal() {
    use super::{Decision, ReviewLayout};
    use crate::catalog::Pairing;

    let fixture = Fixture::new();
    let first = fixture.file("first.jpg", b"first");
    let second = fixture.file("second.jpg", b"second");
    let folder = Folder::read(&fixture.source).unwrap();
    let key = folder.session_key();
    let first_id = first.review_key();
    let second_id = second.review_key();
    let mut journal = fixture.open();
    let initial = journal.open_review(&folder).unwrap();
    assert!(initial.layout.metadata_open && initial.layout.filmstrip_open);
    journal
        .catalog(
            &key,
            &[Pairing::JpegOnly(first), Pairing::JpegOnly(second)],
            true,
            None,
        )
        .unwrap();
    journal
        .progress(
            &key,
            Some(&second_id),
            &[],
            Some(ReviewLayout {
                open_only: true,
                reverse_order: true,
                metadata_open: false,
                filmstrip_open: false,
                grid: true,
            }),
        )
        .unwrap();
    for photo in [&first_id, &second_id, &first_id] {
        journal.decision(&key, photo, Decision::Skip).unwrap();
    }
    drop(journal);

    let mut journal = fixture.open();
    let review = journal.open_review(&folder).unwrap();
    assert!(review.layout.open_only && review.layout.reverse_order && review.layout.grid);
    assert!(!review.layout.metadata_open && !review.layout.filmstrip_open);
    assert_eq!(review.skip_history, [first_id.clone(), second_id.clone()]);
    journal
        .decision(&key, review.skip_history.last().unwrap(), Decision::Unskip)
        .unwrap();
    let review = journal.open_review(&folder).unwrap();
    assert_eq!(review.skip_history, std::slice::from_ref(&first_id));
    assert_eq!(review.skipped, [first_id].into());
    assert!(review.viewed.contains(&second_id));
}

#[test]
fn a_replaced_photo_has_no_old_review_state_but_keeps_its_import_history() {
    use crate::catalog::Pairing;

    let fixture = Fixture::new();
    let original = fixture.file("current.JPG", b"original");
    let skipped = fixture.file("skipped.JPG", b"old skipped photo");
    let folder = Folder::read(&fixture.source).unwrap();
    let session = folder.session_key();
    let job = Job::new(
        folder.clone(),
        Folder::read(&fixture.target).unwrap(),
        vec![original.clone()],
    )
    .unwrap();
    let mut journal = fixture.open();
    journal.open_review(&folder).unwrap();
    let records = [
        Pairing::JpegOnly(original.clone()),
        Pairing::JpegOnly(skipped.clone()),
    ];
    journal.catalog(&session, &records, true, None).unwrap();
    let photo = original.review_key();
    let skipped_photo = skipped.review_key();
    journal.accept_review(&job, &session).unwrap();
    journal
        .decision(&session, &skipped_photo, super::Decision::Skip)
        .unwrap();
    journal
        .progress(
            &session,
            Some(&photo),
            &[photo.clone(), skipped_photo.clone()],
            None,
        )
        .unwrap();
    journal.catalog(&session, &records, true, None).unwrap();
    assert_eq!(
        journal.open_review(&folder).unwrap().accepted.get(&photo),
        Some(&job.id)
    );
    let replacements = [
        Pairing::JpegOnly(fixture.file("current.JPG", b"replacement image")),
        Pairing::JpegOnly(fixture.file("skipped.JPG", b"replacement")),
    ];
    journal
        .catalog(&session, &replacements, true, None)
        .unwrap();
    drop(journal);
    let mut journal = fixture.open();
    let review = journal.open_review(&folder).unwrap();
    assert_eq!(review.records, replacements);
    assert!(review.accepted.is_empty() && review.skipped.is_empty() && review.viewed.is_empty());
    assert_eq!(review.cursor, Some(photo));
    assert!(
        journal
            .list()
            .unwrap()
            .iter()
            .any(|saved| saved.id == job.id)
    );
}

#[test]
fn the_coordinator_saves_all_settings_across_restarts() {
    use super::{Command, Event, Settings};
    use crate::language::Language;
    use crate::preferences::{Preferences, PreviewCacheLimit};
    use crate::shortcuts::{Action, Binding, Shortcuts};
    use crate::theme::Theme;
    use eframe::egui;

    let fixture = Fixture::new();
    let mut shortcuts = Shortcuts::default();
    shortcuts
        .set(
            Action::Keep,
            Binding::new(egui::Key::F2, egui::Modifiers::NONE),
        )
        .unwrap();
    assert_eq!(fixture.open().settings().unwrap(), Settings::default());
    for settings in [
        Settings {
            language: Language::English,
            ram_saving: None,
            theme: Theme::Gray,
            shortcuts,
            preferences: Preferences {
                browse_only: true,
                start_on_home: true,
                remember_window_size: true,
                preview_cache: PreviewCacheLimit::GiB4,
            },
        },
        Settings {
            language: Language::German,
            ram_saving: Some(true),
            theme: Theme::Light,
            ..Settings::default()
        },
        Settings {
            language: Language::English,
            ram_saving: Some(false),
            theme: Theme::Classic,
            ..Settings::default()
        },
        Settings {
            theme: Theme::BlackOrange,
            ..Settings::default()
        },
        Settings::default(),
    ] {
        fixture.with_coordinator(|commands, events, _| {
            commands.send(Command::SaveSettings(settings)).unwrap();
            assert!(
                matches!(next_event(events), Event::SettingsSaved(Ok(saved)) if saved == settings)
            );
        });
        assert_eq!(fixture.open().settings().unwrap(), settings);
    }
    fixture.with_coordinator(|commands, _, _| {
        let (ack, result) = crossbeam_channel::bounded(1);
        commands
            .send(Command::Flush {
                ack,
                window_size: Some([1100, 620]),
            })
            .unwrap();
        result
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
    });
    assert_eq!(fixture.open().window_size().unwrap(), Some([1100, 620]));
}

#[test]
fn existing_preferences_survive_migration_and_saving() {
    use super::Settings;
    use crate::language::Language;
    use crate::theme::Theme;

    for (schema, ram_saving) in [
        (
            "CREATE TABLE app_settings (id INTEGER PRIMARY KEY, language TEXT NOT NULL);
             INSERT INTO app_settings VALUES (1, 'en');",
            None,
        ),
        (
            "CREATE TABLE app_settings (
                 id INTEGER PRIMARY KEY, language TEXT NOT NULL, ram_saving INTEGER
             );
             INSERT INTO app_settings VALUES (1, 'en', 1);",
            Some(true),
        ),
        (
            "CREATE TABLE app_settings (
                 id INTEGER PRIMARY KEY, language TEXT NOT NULL, ram_saving INTEGER,
                 theme TEXT NOT NULL DEFAULT 'classic', photo_mode TEXT NOT NULL DEFAULT 'automatic'
             );
             INSERT INTO app_settings VALUES (1, 'en', 1, 'classic', 'raw');",
            Some(true),
        ),
    ] {
        let fixture = Fixture::new();
        fs::create_dir(&fixture.db).unwrap();
        let legacy = rusqlite::Connection::open(fixture.db.join("import.sqlite3")).unwrap();
        legacy.execute_batch(schema).unwrap();
        drop(legacy);

        let settings = Settings {
            language: Language::English,
            ram_saving,
            ..Settings::default()
        };
        let new = Settings {
            theme: Theme::Light,
            ..settings
        };
        let journal = fixture.open();
        assert_eq!(journal.settings().unwrap(), settings);
        journal.save_settings(new).unwrap();
        drop(journal);
        assert_eq!(fixture.open().settings().unwrap(), new);
    }
}

#[test]
fn revoking_source_access_mid_raw_copy_preserves_the_staged_jpeg() {
    use super::transfer::run_with_access;
    use crate::source_io::SourceAccess;

    let fixture = Fixture::new();
    let jpeg = fixture.file("test.JPG", b"short JPEG");
    let raw_bytes = vec![42; 2 << 20];
    let raw = fixture.file("test.NEF", &raw_bytes);
    let mut journal = fixture.open();
    let mut job = journal
        .accept(&fixture.job(vec![jpeg, raw.clone()]))
        .unwrap();
    let access = SourceAccess::default();
    let mut chunks = 0;
    let result = run_with_access(
        &mut job,
        |job| journal.save(job),
        |_, _| {},
        |point| {
            if point == Point::ChunkWritten {
                chunks += 1;
                if chunks == 2 {
                    assert!(!access.drained());
                    access.stop();
                }
            }
            Ok(())
        },
        &access,
    );
    assert!(matches!(result, Err(failure) if failure.waiting));
    assert!(access.drained());
    let mut job = journal.list().unwrap().remove(0);
    assert!(job.members[0].stage.as_ref().unwrap().digest.is_some());
    assert!(job.members[1].stage.as_ref().unwrap().digest.is_none());
    assert!(!fixture.target.join("JPEG/test.JPG").exists());
    successful(&mut journal, &mut job);
    assert_eq!(
        fs::read(fixture.target.join("RAW/test.NEF")).unwrap(),
        raw_bytes
    );
    assert_eq!(
        fs::read(fixture.source.join(raw.relative)).unwrap(),
        raw_bytes
    );
}

#[test]
fn coordinator_validates_folders_and_acknowledges_duplicate_accepts() {
    use super::{Command, Coordinator, Event, FolderKind};
    use crossbeam_channel::bounded;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    let fixture = Fixture::new();
    let file = fixture.file("review.JPG", b"chosen bytes");
    let (commands, incoming) = bounded(16);
    let (outgoing, events) = bounded(32);
    let db = fixture.db.clone();
    let worker = std::thread::spawn(move || {
        Coordinator::start(
            db,
            incoming,
            outgoing,
            Arc::new(Mutex::new(None)),
            eframe::egui::Context::default(),
        )
    });
    let next = || events.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(
        matches!(next(), Event::Initial { jobs, last_destination: None, .. } if jobs.is_empty())
    );
    commands
        .send(Command::Folder(FolderKind::Source, fixture.source.clone()))
        .unwrap();
    assert!(matches!(next(), Event::ReviewOpened(_, Some(_))));
    commands
        .send(Command::Folder(
            FolderKind::Destination,
            fixture.source.join("DCIM"),
        ))
        .unwrap();
    assert!(
        matches!(next(), Event::Folder(FolderKind::Destination, Err(error)) if error.contains("overlap"))
    );
    commands
        .send(Command::Folder(
            FolderKind::Destination,
            fixture.target.clone(),
        ))
        .unwrap();
    match next() {
        Event::Folder(FolderKind::Destination, Ok(_)) => (),
        Event::Folder(_, Err(error)) => panic!("destination rejected: {error}"),
        _ => panic!("expected validated destination"),
    }
    for token in [1, 2] {
        commands
            .send(Command::Accept {
                token,
                files: vec![file.clone()],
            })
            .unwrap();
    }
    let mut accepted = Vec::new();
    let mut imported = false;
    while accepted.len() < 2 || !imported {
        match next() {
            Event::Accepted(_, Ok(job)) => accepted.push(job.id),
            Event::Accepted(_, Err(error)) | Event::Error(error) => panic!("{error}"),
            Event::Job(job) if job.state == State::Imported => imported = true,
            Event::Job(job) if job.state == State::NeedsAttention => panic!("{:?}", job.error),
            _ => (),
        }
    }
    assert_eq!(accepted[0], accepted[1]);
    drop(commands);
    worker.join().unwrap().unwrap();
    assert_eq!(fixture.open().list().unwrap().len(), 1);
    assert_eq!(
        fs::read(fixture.target.join("JPEG/review.JPG")).unwrap(),
        b"chosen bytes"
    );
}

#[test]
fn coordinator_restores_the_last_valid_source_across_restarts() {
    use super::{Command, Event, FolderKind};

    let fixture = Fixture::new();
    let saved = Folder::read(&fixture.source).unwrap();
    fixture.with_coordinator(|commands, events, _| {
        commands.send(Command::RestoreSource).unwrap();
        assert!(matches!(next_event(events), Event::NoSavedSource));
        commands.send(Command::Folder(FolderKind::Source, fixture.source.clone())).unwrap();
        assert!(matches!(next_event(events), Event::ReviewOpened(review, Some(_)) if review.folder.identity == saved.identity));
        commands.send(Command::Folder(FolderKind::Source, fixture.source.join("missing"))).unwrap();
        assert!(matches!(next_event(events), Event::Folder(FolderKind::Source, Err(_))));
    });
    fixture.with_coordinator(|commands, events, _| {
        commands.send(Command::RestoreSource).unwrap();
        assert!(
            matches!(next_event(events), Event::ReviewOpened(review, Some(_))
            if review.folder.identity == saved.identity && review.folder.path == saved.path)
        );
    });
}

#[test]
fn selecting_the_open_source_keeps_its_connection_until_rescan_or_switch() {
    use super::{Command, Event, FolderKind};

    let fixture = Fixture::new();
    fixture.with_coordinator(|commands, events, _| {
        let choose = |kind, path| commands.send(Command::Folder(kind, path)).unwrap();

        choose(FolderKind::Source, fixture.source.clone());
        let Event::ReviewOpened(_, Some(access)) = next_event(events) else {
            panic!("expected the source to open");
        };
        choose(FolderKind::SwitchSource, fixture.source.join("DCIM/.."));
        assert!(matches!(next_event(events), Event::SourceUnchanged));
        assert!(access.is_open());

        choose(FolderKind::Source, fixture.source.clone());
        let Event::ReviewOpened(_, Some(rescanned)) = next_event(events) else {
            panic!("expected a rescan to reopen the source");
        };
        assert!(!access.is_open());

        choose(FolderKind::SwitchSource, fixture.target.clone());
        let target = Folder::read(&fixture.target).unwrap();
        assert!(matches!(
            next_event(events),
            Event::ReviewOpened(review, Some(_)) if review.folder.same_location(&target)
        ));
        assert!(!rescanned.is_open());
    });
}

#[test]
fn coordinator_remembers_the_last_valid_destination_for_the_picker() {
    use super::{Command, Event, FolderKind};

    let fixture = Fixture::new();
    let proposal = fixture.pair();
    let mut journal = fixture.open();
    let mut job = journal.accept(&proposal).unwrap();
    job.state = State::Imported;
    journal.save(&job).unwrap();
    drop(journal);

    let next_destination = fixture.target.join("Event").join("Part 1");
    fs::create_dir_all(&next_destination).unwrap();
    fixture.with_coordinator(|commands, events, last_destination| {
        assert_eq!(last_destination, Some(proposal.destination.path.clone()));
        commands
            .send(Command::Folder(
                FolderKind::Destination,
                next_destination.clone(),
            ))
            .unwrap();
        assert!(matches!(
            next_event(events),
            Event::Folder(FolderKind::Destination, Ok(_))
        ));
        commands
            .send(Command::Folder(
                FolderKind::Destination,
                next_destination.join("missing"),
            ))
            .unwrap();
        assert!(matches!(
            next_event(events),
            Event::Folder(FolderKind::Destination, Err(_))
        ));
    });

    fixture.with_coordinator(|commands, events, last_destination| {
        assert_eq!(last_destination, Some(Folder::read(&next_destination).unwrap().path));
        commands.send(Command::Folder(FolderKind::Source, fixture.source.clone())).unwrap();
        assert!(matches!(next_event(events), Event::ReviewOpened(_, Some(_))));
        commands.send(Command::Accept { token: 1, files: vec![proposal.members[0].source.clone()] }).unwrap();
        assert!(matches!(next_event(events), Event::Accepted(1, Ok(job)) if job.destination.path == Folder::read(&next_destination).unwrap().path));
    });
}

#[test]
fn coordinator_reopens_a_late_source_until_another_source_is_chosen() {
    use super::{Command, Event, FolderKind};
    use crossbeam_channel::RecvTimeoutError;
    use std::time::Duration;

    for choose_another in [false, true] {
        let fixture = Fixture::new();
        let mut saved = Folder::read(&fixture.source).unwrap();
        saved.fixed_source = super::destination::is_fixed(&saved).unwrap();
        fixture.open().open_review(&saved).unwrap();
        let offline = fixture.source.with_file_name("unplugged");
        fs::rename(&fixture.source, &offline).unwrap();

        fixture.with_coordinator(|commands, events, _| {
            commands.send(Command::RestoreSource).unwrap();
            assert!(
                matches!(next_event(events), Event::ReviewOpened(review, None)
                if review.folder.path == saved.path)
            );

            if choose_another {
                commands
                    .send(Command::Folder(
                        FolderKind::NewSource,
                        fixture.target.clone(),
                    ))
                    .unwrap();
                assert!(matches!(
                    next_event(events),
                    Event::ReviewOpened(_, Some(_))
                ));
                fs::rename(&offline, &fixture.source).unwrap();
            } else {
                commands
                    .send(Command::Folder(
                        FolderKind::Destination,
                        fixture.target.clone(),
                    ))
                    .unwrap();
                assert!(matches!(
                    next_event(events),
                    Event::Folder(FolderKind::Destination, Ok(_))
                ));
                commands
                    .send(Command::Folder(FolderKind::Source, fixture.source.clone()))
                    .unwrap();
                assert!(matches!(
                    next_event(events),
                    Event::Folder(FolderKind::Source, Err(_))
                ));
                fs::create_dir(&fixture.source).unwrap();
            }

            assert!(matches!(
                events.recv_timeout(SOURCE_RETRY_INTERVAL + Duration::from_millis(250)),
                Err(RecvTimeoutError::Timeout)
            ));
            if !choose_another {
                fs::remove_dir(&fixture.source).unwrap();
                fs::rename(&offline, &fixture.source).unwrap();
                assert!(
                    matches!(next_event(events), Event::SourceConnected(folder, _, false)
                    if folder.identity == saved.identity && folder.path == saved.path)
                );
            }
        });
        let expected = if choose_another {
            Folder::read(&fixture.target).unwrap().identity
        } else {
            saved.identity
        };
        assert_eq!(
            fixture.open().last_source().unwrap().unwrap().identity,
            expected
        );
    }
}

#[test]
fn interrupted_publication_does_not_adopt_a_foreign_identical_file() {
    let fixture = Fixture::new();
    {
        let mut journal = fixture.open();
        journal.accept(&fixture.pair()).unwrap();
    }
    interrupt(&fixture.db, "Renamed");
    let foreign = fixture.target.join("JPEG/CaP.JPG");
    fs::rename(&foreign, foreign.with_extension("original")).unwrap();
    fs::write(&foreign, b"JPEG bytes").unwrap();
    let mut journal = fixture.open();
    let mut job = journal.list().unwrap().remove(0);
    assert!(perform(&mut journal, &mut job, |_| Ok(())).is_err());
    assert!(!fixture.target.join("RAW/cap.NEF").exists());
    assert_eq!(fs::read(foreign).unwrap(), b"JPEG bytes");
}

#[cfg(unix)]
#[test]
fn destination_replaced_with_link_cannot_redirect_publication_into_source() {
    let fixture = Fixture::new();
    let mut journal = fixture.open();
    let proposal = fixture.job(vec![fixture.file("only.jpeg", b"fixture")]);
    let mut job = journal.accept(&proposal).unwrap();
    let planned = fixture.target.join("JPEG");
    let held = fixture.target.join("moved");
    let result = perform(&mut journal, &mut job, |point| {
        if point == Point::StageRecorded {
            fs::rename(&planned, &held).unwrap();
            std::os::unix::fs::symlink(fixture.source.join("DCIM/100MEDIA"), &planned).unwrap();
        }
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(
        fs::read(fixture.source.join("DCIM/100MEDIA/only.jpeg")).unwrap(),
        b"fixture"
    );
    assert_eq!(
        fs::read_dir(fixture.source.join("DCIM/100MEDIA"))
            .unwrap()
            .count(),
        1
    );
    assert!(!held.join("only.jpeg").exists());
}
