# ImageSort

ImageSort reviews JPEG and RAW originals on cards and local folders and copies selected files to a separate destination. It is a Rust 2024 desktop app using eframe, egui and wgpu, with TurboJPEG and rawler for decoding and a SQLite import journal. Targets are Windows, Linux and experimental Apple Silicon macOS.

The app and review session own UI state. Background workers scan and decode through the source adapters. The import coordinator owns durable review and transfer state, and transfer workers stage and publish through the destination adapters.

## Find the relevant context

1. Start with the requested behavior. Use the [project map](docs/project-map.md) to locate its implementation and tests.
2. Read the relevant source and the matching section of the [architecture guide](docs/architecture.adoc) or [development guide](docs/development.md). For a known file or simple symbol lookup, go directly to the source with a scoped search.
3. If `graphify-out/graph.json` exists, use Graphify first for architecture questions, cross-module dependencies and data flow when it can narrow the search. Check its results against current source. Refresh it when requested or when stale coverage materially affects the task.
4. Follow callers, platform adapters or fixtures when a contract crosses a boundary. Keep routine searches out of ignored build, runtime and Graphify directories. Open vendored dependency source, binary assets or the rendered architecture diagram when the task depends on them.

## Development rules

- Keep originals read-only, preserve native paths and file identity, and publish without replacing existing destination files. Preserve journal checkpoints and offline recovery when changing import behavior.
- Keep disk I/O and decoding off the UI thread. Preserve source access priorities, byte budgets and cancellation when changing previews or background work.
- Use the native toolchain in the [README](README.md) and run Cargo from the repository root.

```sh
cargo fmt --manifest-path Source/Cargo.toml --check
cargo test --locked --manifest-path Source/Cargo.toml
cargo clippy --locked --manifest-path Source/Cargo.toml --all-targets
```

See the [development guide](docs/development.md) for focused tests, platform checks, packaging and performance fixtures.

## Windows executable

After changing ImageSort's build inputs on Windows, build the release version from the repository root and refresh `imagesort.exe` in that same folder. Use the same steps when asked for an up-to-date executable.

```powershell
cargo build --release --locked --manifest-path Source/Cargo.toml
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Copy-Item -LiteralPath Source/target/release/imagesort.exe -Destination imagesort.exe -Force
```

The root executable is ignored by Git. See the [Windows compiler workaround](docs/development.md#windows-release-build) if CMake's MSVC probe fails.
