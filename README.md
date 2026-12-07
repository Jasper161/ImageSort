# ImageSort

ImageSort is a desktop app for Windows and Linux, with an experimental Apple Silicon port, for reviewing photos on a camera card or in a local folder. It groups matching JPEG and RAW originals and copies the files you keep to a separate destination. You can review cached previews while the card is disconnected. The transfer queue saves accepted jobs and resumes eligible work after a restart.

## Install on Windows x64

1. Download `ImageSort-<version>-windows-x64-setup.exe` from the Assets section of a [published GitHub Release](https://github.com/Jasper161/ImageSort/releases).
2. Double-click the setup file and follow the prompts. Setup installs ImageSort for your Windows account and requires no administrator privileges.
3. Open **ImageSort** from the **Start** menu. To uninstall, use **Settings → Apps → Installed apps**.

For a directly runnable copy, download the separate `imagesort.exe` and open it. Both versions use your account's ImageSort settings and import history. Unsigned development builds are available from successful runs of the [Windows build](.github/workflows/windows.yml) under **Artifacts**.

## Install on macOS (Apple Silicon)

1. Download `ImageSort-<version>-macOS-arm64.pkg` from the Assets section of a [GitHub Release](https://github.com/Jasper161/ImageSort/releases).
2. Open the downloaded `.pkg` and confirm the installation when prompted.
3. Open **ImageSort** from **Applications** in Finder.

## Install on Linux

Use an x86_64 desktop with X11 or Wayland and a Vulkan or OpenGL driver. Source traversal needs Linux 5.6 or newer and a mounted `/proc`.

Download the package under **Assets** on the [Releases page](https://github.com/Jasper161/ImageSort/releases) when available. For development builds, download and extract the test artifact for your distribution from a successful [Linux Actions run](https://github.com/Jasper161/ImageSort/actions/workflows/linux.yml). Run the installation command in the download folder with the version and revision from the package filename.

| Distribution | Install or update | Uninstall |
| --- | --- | --- |
| Debian 12 and Ubuntu 24.04 | `sudo apt install ./imagesort_<version>_amd64.deb` | `sudo apt remove imagesort` |
| Arch Linux (fully updated) | `sudo pacman -U ./imagesort-<version>-1-x86_64.pkg.tar.zst` | `sudo pacman -R imagesort` |

Open **ImageSort** from the applications menu. Settings and the import journal stay in your user state directory. Imported photos stay in your chosen destination.

On Arch, use the [file chooser portal for your desktop](docs/development.md#linux-x86_64-packages) to enable **Save as…**. **Show file location** opens the containing folder in the default file manager.

## Build and run

Install stable Rust with Cargo, a native C compiler, and CMake. Put NASM on `PATH` for x86 and x64 builds of the bundled libjpeg-turbo decoder.

- On **Windows**, use the Rust MSVC toolchain and install the Visual Studio C++ build tools and a Windows SDK. The viewer uses Direct3D 12.
- On **Linux**, use a native C compiler and the development libraries listed below.
- On **macOS** the experimental port targets Apple Silicon and uses Metal. Native builds need the Xcode Command Line Tools, stable Rust and CMake. See the [macOS build and test instructions](docs/development.md#macos-apple-silicon).

On Debian 12 x64, the native build packages are `build-essential`, `pkg-config`, `cmake`, `nasm`, `libwayland-dev`, and `libxkbcommon-dev`. Install `libxkbcommon-x11-0` for X11 sessions.

Run ImageSort from the repository root.

```sh
cargo run --locked --manifest-path Source/Cargo.toml
```

## Review and import

1. Select **Source** and **Destination** in the folder picker, or drag a folder onto the corresponding side of the window.
2. Press **Enter** to keep the current photo or **Space** to skip it. By default, **Left** and **Right** also mark undecided photos as skipped when you move past them. Hold **Shift** to browse without changing decisions.
3. Open **Transfers** to check progress, retry a transfer, or undo a completed import. Open **Imported photos** to browse completed imports.

## Repository layout

| Path | Contents |
| --- | --- |
| [`Source/`](Source/) | Rust application, tests, Cargo manifest and lockfile, and app assets |
| [`docs/user-guide.md`](docs/user-guide.md) | Review controls, card sessions, and transfer recovery |
| [`docs/development.md`](docs/development.md) | Formatting, automated tests, manual smoke tests, and performance benchmarks |
| [`docs/architecture.adoc`](docs/architecture.adoc) | Application components, platform integration, preview rendering, and import recovery |
| [`docs/architecture.puml`](docs/architecture.puml) | Editable PlantUML source for the component diagram |

Run the repository checks from the same directory.

```sh
cargo fmt --manifest-path Source/Cargo.toml --check
cargo test --locked --manifest-path Source/Cargo.toml
```
