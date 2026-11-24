# Development

## Build and test

Install the native tools listed in the [README](../README.md), then run these commands from the repository root.

```sh
cargo fmt --manifest-path Source/Cargo.toml --check
cargo test --locked --manifest-path Source/Cargo.toml
cargo build --release --locked --manifest-path Source/Cargo.toml
```

The release binary is `Source/target/release/imagesort.exe` on Windows and `Source/target/release/imagesort` on Linux. If the TurboJPEG build cannot find CMake or NASM, check that both commands are available in the same shell that runs Cargo.

Commit `Source/Cargo.lock` when dependencies change. Keep personal photos and manual test destinations outside the checkout. Rust build products and local ImageSort state are ignored by Git. The [architecture guide](architecture.adoc) maps the application modules and data flow.

## Viewer smoke test

1. Make a disposable folder with a `DCIM/100TEST` subdirectory. In that subdirectory put valid JPEGs named `photo2.JPG`, `photo10.jpeg`, `pick.jpg`, and `pick.jpeg`. Add dummy files called `PHOTO2.NEF` and `raw-only.CR3`, plus an invalid JPEG named `broken.jpg`. Add a dummy `photo10.ARW` at the root.
2. Choose the root in ImageSort. Check that the DCIM records appear first, `photo2.JPG` pairs with `PHOTO2.NEF`, and `photo10.jpeg` stays JPEG-only. The root RAW appears as its own record.
3. Use Left and Right, including holding a key, and resize the window. Check that previews fit, the corrupt JPEG and dummy RAW files show clear preview errors, and the ambiguous group previews each explicitly chosen JPEG. Navigate away and back, then restart to verify the member choice persists.
4. Start a **New session** with another folder while scanning or previewing. Check that the old records and preview disappear. Confirm the fixture files and their contents are unchanged.

## Import and recovery smoke test

1. Prepare separate disposable source and destination folders. Add a JPEG/RAW pair, a JPEG-only file, and a RAW-only file. Choose the folders in ImageSort.
2. Press **Space** to skip a record. Navigate back and press **Enter** or click **Keep** to accept it. Open **Transfers** to check the per-file progress and published paths. Hold **Enter** to check that a held key accepts a single record.
3. Put a file with a matching basename in the destination's `JPEG` directory before accepting the pair. Confirm that the existing file is preserved and both new members land in matching collision subfolders under `JPEG` and `RAW`. Compare source and output bytes.
4. Accept a large fixture and terminate ImageSort during copying. Reopen it and inspect **Transfers**. Reconnect the original card and select the source folder again if the mount path changed. An already-staged pair can finish while the source is unavailable.
5. From **Transfers**, undo a completed import and confirm that the copies move into `ImageSort-Undo/` and the photo becomes available to review again. Check that the pre-existing collision fixture remains intact.

## Card session smoke test

For a disposable smoke test, unplug during preloading, resize the viewer, skip a photo, and keep a second one. Restart with the card absent and open a previously displayed photo. Reconnect the original card and check that the saved Keep becomes one import. Repeat with a different card containing the same names and verify the saved session stays offline. Repeat during a large RAW copy, then compare the output and original bytes after recovery.

## Local performance fixtures

To time fit decoding in isolation, run `cargo test --locked --manifest-path Source/Cargo.toml jpeg_fit_decode -- --ignored --nocapture`. This uses generated 20 MP baseline and progressive JPEGs already in memory.

To compare the 256 MiB, 512 MiB, and 1 GiB fit caches, run `cargo test --locked --manifest-path Source/Cargo.toml fit_cache_lookahead -- --ignored --nocapture`. It measures how many QHD and UHD previews become ready after short pauses, how long the configured lookahead takes to fill, and how much pixel data it holds.

To measure the time from selecting a photo to a ready fit preview during a quick burst of navigation, run `cargo test --locked --manifest-path Source/Cargo.toml rolling_prefetch -- --ignored --nocapture`. It compares finishing the preview already in progress with starting it again.

To measure the persistent preview cache, run `cargo test --locked --manifest-path Source/Cargo.toml reopen_preview_cache -- --ignored --nocapture`. It compares the first embedded thumbnail and fit preview on unseen JPEGs, then measures fit previews after reopening the cache with a fresh browser.

Run the opt-in benchmark from the workspace root.

```sh
cargo test --locked --manifest-path Source/Cargo.toml browse_and_import -- --ignored --nocapture
```

The benchmark creates disposable catalogs of 1,000, 10,000, and 50,000 JPEG entries, 20 MP and 60 MP baseline and progressive JPEGs, and a 1,536 MiB RAW copy fixture. It measures source-open to decoded preview, worker request to decoded result, process peak resident memory, and end-to-end transfer throughput. The JPEG fixtures use hard links to keep the catalogs small. The timing includes local filesystem and OS cache behavior. Display presentation and GPU-resident texture latency need a desktop trace.
