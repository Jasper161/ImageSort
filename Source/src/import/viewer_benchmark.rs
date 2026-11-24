use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering::Relaxed},
};
use std::time::{Duration, Instant};

use crossbeam_channel::bounded;
use eframe::egui;
use turbojpeg::{Compressor, Image, PixelFormat, Subsamp};

use super::*;
use crate::browse::{Browser, Key};
use crate::catalog::Pairing;
use crate::preview::Representation;
use crate::preview_disk::{self, DiskCache};
use crate::workers::{ScanEvent, Workers};

const VIEW: Representation = Representation::Fit([1280, 896]);
const RAW_MIB: usize = 1536;
const SAMPLES: usize = 24;

fn encoded(width: usize, height: usize, progressive: bool) -> Vec<u8> {
    let mut data = Vec::with_capacity(width * height * 3);
    let mut noise = 0x812e_a54fu32;
    for y in 0..height {
        for x in 0..width {
            noise ^= noise << 13;
            noise ^= noise >> 17;
            noise ^= noise << 5;
            data.extend_from_slice(&[
                (x as u8).wrapping_add(noise as u8 / 3),
                (y as u8).wrapping_add((noise >> 8) as u8 / 3),
                ((x + y) as u8).wrapping_add((noise >> 16) as u8 / 3),
            ]);
        }
    }
    let mut encoder = Compressor::new().unwrap();
    encoder.set_quality(88).unwrap();
    encoder.set_subsamp(Subsamp::Sub2x2).unwrap();
    encoder.set_progressive(progressive).unwrap();
    encoder
        .compress_to_vec(Image {
            pixels: &data,
            width,
            height,
            pitch: width * 3,
            format: PixelFormat::RGB,
        })
        .unwrap()
}

fn stats(name: &str, mut times: Vec<Duration>) {
    times.sort_unstable();
    let rank = |percentile: usize| {
        times[(times.len() * percentile).div_ceil(100) - 1].as_secs_f64() * 1000.0
    };
    println!(
        "{name} n={} p50={:.3} ms p95={:.3} ms p99={:.3} ms",
        times.len(),
        rank(50),
        rank(95),
        rank(99)
    );
}

fn visible(browser: &Browser, keys: &[Key], done: Option<&AtomicBool>) -> (Vec<Duration>, usize) {
    let mut times = Vec::new();
    let mut overlap = 0;
    for (i, key) in keys.iter().enumerate() {
        let started = Instant::now();
        browser.request(i as u64 + 1, key.clone());
        let result = browser
            .results
            .recv_timeout(Duration::from_secs(30))
            .unwrap();
        assert_eq!(&result.key, key);
        assert!(result.pixels.is_ok(), "{:?}", result.pixels.err());
        times.push(started.elapsed());
        if done.is_some_and(|done| !done.load(Relaxed)) {
            overlap += 1;
        }
    }
    (times, overlap)
}

fn scan(fixture: &Fixture) -> (Workers, HashMap<PathBuf, SourceFile>, Duration, Duration) {
    let start = Instant::now();
    let workers = Workers::start(fixture.source.clone(), None, egui::Context::default()).unwrap();
    let mut all = HashMap::new();
    let mut first = None;
    loop {
        match workers.scans.recv_timeout(Duration::from_secs(45)).unwrap() {
            ScanEvent::Records(batch) => {
                first.get_or_insert_with(|| start.elapsed());
                for record in batch {
                    if let Pairing::JpegOnly(file) | Pairing::RawOnly(file) = record {
                        all.insert(file.relative.clone(), file);
                    }
                }
            }
            ScanEvent::Finished => return (workers, all, first.unwrap(), start.elapsed()),
            ScanEvent::Warning { relative, error } => panic!("{relative:?}: {error}"),
        }
    }
}

fn first_preview(fixture: &Fixture) -> Duration {
    let start = Instant::now();
    let workers = Workers::start(fixture.source.clone(), None, egui::Context::default()).unwrap();
    loop {
        if let ScanEvent::Records(batch) =
            workers.scans.recv_timeout(Duration::from_secs(30)).unwrap()
            && let Some(file) = batch.into_iter().find_map(|record| match record {
                Pairing::JpegOnly(file) => Some(file),
                _ => None,
            })
        {
            visible(
                &workers.browser,
                &[Key {
                    file,
                    representation: VIEW,
                }],
                None,
            );
            return start.elapsed();
        }
    }
}

fn measure_peak() {
    #[cfg(windows)]
    {
        let output = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-Command",
                &format!("(Get-Process -Id {}).PeakWorkingSet64", process::id()),
            ])
            .output()
            .unwrap();
        let peak: u64 = String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse()
            .unwrap();
        println!(
            "Process peak working set, including fixture generation = {:.1} MiB",
            peak as f64 / 1048576.0
        );
    }
    #[cfg(target_os = "linux")]
    {
        let status = fs::read_to_string("/proc/self/status").unwrap();
        println!(
            "Process peak RSS, including fixture generation = {}",
            status.lines().find(|l| l.starts_with("VmHWM:")).unwrap()
        );
    }
}

#[test]
#[ignore = "compares cold first previews with reopening the persistent preview cache"]
fn reopen_preview_cache() {
    for progressive in [false, true] {
        let fixture = Fixture::new();
        let directory = fixture._temp.path().join("preview-cache");
        fs::create_dir(&directory).unwrap();
        let cache = DiskCache::start(directory.clone()).unwrap();
        let jpeg =
            crate::preview::tests::with_thumbnail(&encoded(5000, 4000, progressive), 160, 128);
        let keys: Vec<_> = (0..6)
            .map(|index| Key {
                file: fixture.file(&format!("cache{index}.jpg"), &jpeg),
                representation: VIEW,
            })
            .collect();
        drop(jpeg);

        let mut first_thumbs = [Vec::new(), Vec::new()];
        let mut first_fits = [Vec::new(), Vec::new()];
        for (index, key) in keys.iter().enumerate() {
            let thumb = Key {
                file: key.file.clone(),
                representation: Representation::Thumbnail,
            };
            for enabled in [index % 2 != 0, index % 2 == 0] {
                let browser = Browser::start(
                    fixture.source.clone(),
                    None,
                    egui::Context::default(),
                    enabled.then(|| cache.clone()),
                )
                .unwrap();
                if enabled {
                    assert!(preview_disk::open(&directory, &fixture.source, key).is_none());
                }
                let start = Instant::now();
                browser.request(1, key.clone());
                while browser.cached(&thumb).is_none() {
                    assert!(start.elapsed() < Duration::from_secs(20));
                    std::thread::sleep(Duration::from_millis(1));
                }
                first_thumbs[usize::from(enabled)].push(start.elapsed());
                let result = browser
                    .results
                    .recv_timeout(Duration::from_secs(20))
                    .unwrap();
                first_fits[usize::from(enabled)].push(start.elapsed());
                let pixels = result.pixels.unwrap();
                if enabled {
                    browser.remember_fit(key, &pixels);
                    let started = Instant::now();
                    while preview_disk::open(&directory, &fixture.source, key).is_none() {
                        assert!(started.elapsed() < Duration::from_secs(10));
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }
            }
        }
        drop(cache);
        let reopened = Browser::start(
            fixture.source.clone(),
            None,
            egui::Context::default(),
            Some(DiskCache::start(directory).unwrap()),
        )
        .unwrap();
        let hits = visible(&reopened, &keys, None).0;
        let jpeg_type = if progressive {
            "Progressive JPEG"
        } else {
            "Baseline JPEG"
        };
        let [disabled_thumb, enabled_thumb] = first_thumbs;
        let [disabled_fit, enabled_fit] = first_fits;
        stats(
            &format!("{jpeg_type}, first thumbnail with cache disabled"),
            disabled_thumb,
        );
        stats(
            &format!("{jpeg_type}, first thumbnail with empty cache"),
            enabled_thumb,
        );
        stats(
            &format!("{jpeg_type}, first fit with cache disabled"),
            disabled_fit,
        );
        stats(
            &format!("{jpeg_type}, first fit with empty cache"),
            enabled_fit,
        );
        stats(&format!("{jpeg_type}, cached fit after reopening"), hits);
    }
}

#[test]
#[ignore = "times the sharp preview after two quick navigation steps"]
fn rolling_prefetch() {
    for progressive in [false, true] {
        let fixture = Fixture::new();
        let jpeg = encoded(5000, 4000, progressive);
        let keys: Vec<_> = (0..4)
            .map(|i| Key {
                file: fixture.file(&format!("next{i}.jpg"), &jpeg),
                representation: VIEW,
            })
            .collect();
        drop(jpeg);
        let interval = Duration::from_millis(83);
        let mut times = [Vec::new(), Vec::new()];
        for trial in 0..6 {
            for reuse in [trial % 2 != 0, trial % 2 == 0] {
                let browser =
                    Browser::start(fixture.source.clone(), None, egui::Context::default(), None)
                        .unwrap();
                visible(&browser, &keys[..2], None);
                let started = Instant::now();
                browser.prefetch(
                    Some(keys[0].clone()),
                    vec![keys[2].clone(), keys[3].clone()],
                );
                std::thread::sleep(interval.saturating_sub(started.elapsed()));

                // First click on a preview already in RAM. Refresh the lookahead as the viewer does.
                if reuse {
                    browser.invalidate_visible(3);
                } else {
                    browser.invalidate(3);
                }
                assert!(
                    browser
                        .cached(&keys[1])
                        .is_some_and(|pixels| pixels.is_ok())
                );
                browser.prefetch(
                    Some(keys[1].clone()),
                    vec![keys[2].clone(), keys[3].clone(), keys[0].clone()],
                );
                std::thread::sleep((interval * 2).saturating_sub(started.elapsed()));

                // Second click on the preview still being prepared.
                let clicked = Instant::now();
                if reuse {
                    browser.invalidate_visible(4);
                } else {
                    browser.invalidate(4);
                }
                if browser.cached(&keys[2]).is_none() {
                    browser.request(4, keys[2].clone());
                    let result = browser
                        .results
                        .recv_timeout(Duration::from_secs(20))
                        .unwrap();
                    assert_eq!(result.generation, 4);
                    assert_eq!(result.key, keys[2]);
                    assert!(result.pixels.is_ok());
                }
                times[usize::from(reuse)].push(clicked.elapsed());
            }
        }
        let jpeg_type = if progressive {
            "Progressive JPEG"
        } else {
            "Baseline JPEG"
        };
        let [restart, reuse] = times;
        stats(&format!("{jpeg_type}, restart on navigation"), restart);
        stats(&format!("{jpeg_type}, keep preview in progress"), reuse);
    }
}

#[test]
#[ignore = "decodes full QHD and UHD previews to compare RAM cache sizes"]
fn fit_cache_lookahead() {
    for viewport @ [width, height] in [[2560, 1440], [3840, 2160]] {
        let fixture = Fixture::new();
        let first = fixture.file("photo00.jpg", &encoded(width, height, false));
        let first_path = fixture.source.join(&first.relative);
        let parent = first_path.parent().unwrap();
        for index in 1..75 {
            fs::hard_link(&first_path, parent.join(format!("photo{index:02}.jpg"))).unwrap();
        }
        let (_, files, _, _) = scan(&fixture);
        let keys: Vec<_> = (0..75)
            .map(|index| Key {
                file: files[&PathBuf::from("DCIM/100MEDIA").join(format!("photo{index:02}.jpg"))]
                    .clone(),
                representation: Representation::Fit(viewport),
            })
            .collect();
        for mib in [256, 512, 1024] {
            let browser = Browser::start_with_fit_budget(
                fixture.source.clone(),
                None,
                egui::Context::default(),
                mib << 20,
            )
            .unwrap();
            let ahead = (mib << 20) / (width * height * 4) - 2;
            let forward = &keys[2..2 + ahead];
            let sentinel = Key {
                file: keys.last().unwrap().file.clone(),
                representation: Representation::Thumbnail,
            };
            let plan = forward[..2]
                .iter()
                .chain([&keys[0]])
                .chain(&keys[4..keys.len() - 1])
                .chain([&sentinel])
                .cloned()
                .collect();
            let cold = visible(&browser, &keys[1..2], None).0[0];
            let start = Instant::now();
            browser.prefetch(Some(keys[1].clone()), plan);
            let mut ready_at = Vec::new();
            for key in forward {
                let pixels = loop {
                    if let Some(pixels) = browser.cached(key) {
                        break pixels.unwrap();
                    }
                    assert!(start.elapsed() < Duration::from_secs(90));
                    std::thread::sleep(Duration::from_millis(2));
                };
                assert_eq!(pixels.image.size, viewport);
                ready_at.push(start.elapsed());
            }
            while browser.cached(&sentinel).is_none() {
                assert!(start.elapsed() < Duration::from_secs(90));
                std::thread::sleep(Duration::from_millis(2));
            }
            assert!(browser.cached(&keys[2 + ahead]).is_none());
            let cached = keys[..2 + ahead].iter().fold(0, |bytes, key| {
                bytes + browser.cached(key).unwrap().unwrap().byte_size()
            });
            let ready_after = [250, 1000, 2000]
                .map(|ms| ready_at.partition_point(|time| *time <= Duration::from_millis(ms)));
            println!(
                "{width}x{height}, {mib} MiB: first decode {:.0} ms, ready after 0.25/1/2 s {ready_after:?}, all {ahead} ahead after {:.2} s, fit cache {:.1} MiB including current and back neighbor",
                cold.as_secs_f64() * 1000.0,
                ready_at.last().unwrap().as_secs_f64(),
                cached as f64 / 1048576.0,
            );
            let (hits, _) = visible(&browser, forward, None);
            stats("Warm preview requests", hits);
        }
    }
    measure_peak();
}

#[test]
#[ignore = "times JPEG fit decoding in isolation"]
fn jpeg_fit_decode() {
    for progressive in [false, true] {
        let jpeg = encoded(5000, 4000, progressive);
        for viewport in [[1280, 896], [3000, 2000]] {
            let representation = Representation::Fit(viewport);
            crate::preview::decode_representation(&jpeg, representation).unwrap();
            let times = (0..9)
                .map(|_| {
                    let start = Instant::now();
                    let result = crate::preview::decode_representation(&jpeg, representation);
                    let elapsed = start.elapsed();
                    assert!(result.is_ok());
                    elapsed
                })
                .collect();
            stats(
                &format!(
                    "{} {viewport:?}",
                    if progressive {
                        "progressive"
                    } else {
                        "baseline"
                    }
                ),
                times,
            );
        }
    }
}

#[test]
#[ignore = "writes a disposable 1536 MiB RAW fixture and times local disk IO"]
fn browse_and_import() {
    let fixture = Fixture::new();
    let baseline = encoded(5000, 4000, false);
    let progressive = encoded(5000, 4000, true);
    println!(
        "20 MP JPEG sizes: baseline={} progressive={} bytes",
        baseline.len(),
        progressive.len()
    );
    let dir = fixture.source.join("DCIM/100MEDIA");
    let mut seeds = Vec::new();
    for index in 0..SAMPLES {
        let name = format!("photo{index:02}.jpg");
        fixture.file(
            &name,
            if index % 2 == 0 {
                &baseline
            } else {
                &progressive
            },
        );
        seeds.push(dir.join(name));
    }
    drop((baseline, progressive));
    let raw_path = dir.join("large.CR3");
    let mut output = fs::File::create(&raw_path).unwrap();
    let chunk = vec![0x5a; 1 << 20];
    for _ in 0..RAW_MIB {
        output.write_all(&chunk).unwrap();
    }
    output.sync_all().unwrap();
    drop(output);

    let mut created = SAMPLES;
    for count in [1000, 10_000, 50_000] {
        for index in created..count {
            let path = fixture
                .source
                .join("DCIM")
                .join(format!("group{:03}", index / 500));
            if index == created || index % 500 == 0 {
                fs::create_dir_all(&path).unwrap();
            }
            // Independent directory entries keep the fixture disk footprint small.
            // Extra unique seed inodes keep Windows hard-link counts below its limit.
            let group = index / 12_000;
            let seed = if group == 0 {
                seeds[index % seeds.len()].clone()
            } else {
                let extra = fixture
                    .target
                    .join(format!("seed{group}-{}", index % seeds.len()));
                if !extra.exists() {
                    fs::copy(&seeds[index % seeds.len()], &extra).unwrap();
                }
                extra
            };
            fs::hard_link(seed, path.join(format!("copy{index:05}.jpg"))).unwrap();
        }
        created = count;
        println!(
            "{count} JPEG catalog: source open to first decoded preview {:.1} ms",
            first_preview(&fixture).as_secs_f64() * 1000.0
        );
        let (workers, files, first_batch, elapsed) = scan(&fixture);
        assert_eq!(files.len(), count + 1);
        println!(
            "{count} JPEG catalog: first batch {:.1} ms, complete {:.1} ms",
            first_batch.as_secs_f64() * 1000.0,
            elapsed.as_secs_f64() * 1000.0
        );
        if count != 1000 {
            continue;
        }

        let keys: Vec<_> = (0..SAMPLES)
            .map(|i| Key {
                file: files[&PathBuf::from("DCIM/100MEDIA").join(format!("photo{i:02}.jpg"))]
                    .clone(),
                representation: VIEW,
            })
            .collect();
        let cold = visible(&workers.browser, &keys, None).0;
        println!(
            "First decoded preview, after catalog scan: {:.3} ms",
            cold[0].as_secs_f64() * 1000.0
        );
        stats("Cold application cache, idle", cold);
        drop(workers);
        let warmed =
            Browser::start(fixture.source.clone(), None, egui::Context::default(), None).unwrap();
        warmed.prefetch(None, keys.clone());
        let started = Instant::now();
        while warmed.cached(keys.last().unwrap()).is_none() {
            assert!(started.elapsed() < Duration::from_secs(30));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(
            keys.iter()
                .all(|key| warmed.cached(key).is_some_and(|pixels| pixels.is_ok()))
        );
        stats(
            "Speculatively decoded CPU hits, idle",
            visible(&warmed, &keys, None).0,
        );
        drop(warmed);

        let raw = files[Path::new("DCIM/100MEDIA/large.CR3")].clone();
        let mut journal = fixture.open();
        let mut job = journal.accept(&fixture.job(vec![raw.clone()])).unwrap();
        let start = Instant::now();
        successful(&mut journal, &mut job);
        println!(
            "Idle RAW transfer = {:.1} MiB/s (includes staging, digest, sync, journal and publication)",
            RAW_MIB as f64 / start.elapsed().as_secs_f64()
        );

        let other = fixture.target.join("concurrent");
        fs::create_dir(&other).unwrap();
        let job = Job::new(
            Folder::read(&fixture.source).unwrap(),
            Folder::read(&other).unwrap(),
            vec![raw],
        )
        .unwrap();
        let mut job = journal.accept(&job).unwrap();
        let done = Arc::new(AtomicBool::new(false));
        let copy_done = done.clone();
        let (copying, started) = bounded(1);
        let busy =
            Browser::start(fixture.source.clone(), None, egui::Context::default(), None).unwrap();
        let worker = std::thread::spawn(move || {
            let start = Instant::now();
            let mut sent = false;
            if let Err(failure) = perform(&mut journal, &mut job, |point| {
                if point == Point::ChunkWritten && !sent {
                    copying.send(()).unwrap();
                    sent = true;
                }
                Ok(())
            }) {
                panic!("{}", failure.error);
            }
            copy_done.store(true, Relaxed);
            start.elapsed()
        });
        started.recv_timeout(Duration::from_secs(20)).unwrap();
        let (mut times, overlap) = visible(&busy, &keys, Some(&done));
        let elapsed = worker.join().unwrap();
        println!(
            "Concurrent RAW transfer = {:.1} MiB/s, {overlap}/{SAMPLES} preview requests finished during copy",
            RAW_MIB as f64 / elapsed.as_secs_f64()
        );
        assert!(overlap > 0, "Copy ended before a browsing sample completed");
        times.truncate(overlap);
        stats("Cold application cache, RAW copy active", times);
    }
    measure_peak();

    for progressive in [false, true] {
        let jpeg = encoded(10_000, 6000, progressive);
        let started = Instant::now();
        let preview = crate::preview::decode_representation(&jpeg, VIEW).unwrap();
        println!(
            "60 MP {} JPEG: fit decode {:.1} ms to {:?}",
            if progressive {
                "progressive"
            } else {
                "baseline"
            },
            started.elapsed().as_secs_f64() * 1000.0,
            preview.image.size
        );
        let detail = crate::preview::decode_representation(&jpeg, Representation::Detail);
        assert!(matches!(detail, Err(reason) if reason.contains("256 MiB")));
    }
}
