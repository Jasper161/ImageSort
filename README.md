# ImageSort

ImageSort is a Windows and Linux desktop app for reviewing photos on a camera card or in a local folder. It groups matching JPEG and RAW originals, lets you browse and decide what to keep, and copies your selections to a separate destination. You can review cached previews while the card is disconnected. The transfer queue saves accepted jobs and resumes eligible work after a restart.

## Build and run

Install stable Rust with Cargo, a native C compiler, and CMake. Put NASM on `PATH` for x86 and x64 builds of the bundled libjpeg-turbo decoder.

- On **Windows**, use the Rust MSVC toolchain and install the Visual Studio C++ build tools and a Windows SDK. The viewer uses Direct3D 12.
- On **Linux**, use a Vulkan or OpenGL driver and an XDG Desktop Portal backend that supports file selection in your desktop session. Source traversal needs Linux 5.6 or newer and a mounted `/proc`. On Debian 12 x64, the native build packages used are `build-essential`, `pkg-config`, `cmake`, `nasm`, `libwayland-dev`, and `libxkbcommon-dev`.

Run ImageSort from the repository root.

```sh
cargo run --locked --manifest-path Source/Cargo.toml
```

## Review and import

1. Choose a **Source** folder and a separate **Destination**.
2. Browse with **Left** and **Right**. Press **Enter** to keep a photo or **Space** to skip it.
3. Open **Transfers** to check progress or retry an import. Open **Imported photos** to browse completed imports.

## Repository layout

| Path | Contents |
| --- | --- |
| [`Source/`](Source/) | Rust application, tests, Cargo manifest and lockfile, and app assets |
| [`docs/user-guide.md`](docs/user-guide.md) | Review controls, card sessions, and transfer recovery |
| [`docs/development.md`](docs/development.md) | Formatting, automated tests, manual smoke tests, and performance benchmarks |
| [`docs/architecture.adoc`](docs/architecture.adoc) | Source discovery, preview rendering, and import internals |

Run the repository checks from the same directory.

```sh
cargo fmt --manifest-path Source/Cargo.toml --check
cargo test --locked --manifest-path Source/Cargo.toml
```
