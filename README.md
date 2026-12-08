# ImageSort

ImageSort is a desktop app for Windows and Linux, with an experimental Apple Silicon port, for reviewing photos on a camera card or in a local folder. It groups matching JPEG and RAW originals and copies the files you keep to a separate destination. You can review cached previews while the card is disconnected. The transfer queue saves accepted jobs and resumes eligible work after a restart.

## Install on Windows x64

Use Windows 10 or later on x64 with a Direct3D 12-capable GPU and driver. The installer is tested on Windows Server 2025 x64 in CI.

1. If a Windows package is listed under **Assets** on the [Releases page](https://github.com/Jasper161/ImageSort-public/releases), download `ImageSort-<version>-windows-x64-setup.exe`.
2. Double-click the setup file and follow the prompts. Setup installs ImageSort for your Windows account and requires no administrator privileges.
3. Open **ImageSort** from the **Start** menu. To uninstall, use **Settings → Apps → Installed apps**.

For a portable copy, extract `ImageSort-<version>-windows-x64-portable.zip` and open `imagesort.exe`. Both versions use your account's ImageSort settings and import history. Windows SmartScreen may show a warning for a new download. Until release packages are available, successful runs of the [Windows build](https://github.com/Jasper161/ImageSort-public/actions/workflows/windows.yml) provide unsigned development packages under **Artifacts**.

## Install on macOS (experimental)

The Apple Silicon build uses Metal. CI tests the installer on macOS 15. Support for older macOS versions has yet to be verified.

If the [Releases page](https://github.com/Jasper161/ImageSort-public/releases) lists `ImageSort-<version>-macOS-arm64.pkg` under **Assets**, download and open it, then launch **ImageSort** from **Applications**. If the package is unavailable, see the [macOS build instructions](docs/development.md#macos-apple-silicon).

## Install on Linux

Use an x86_64 desktop with X11 or Wayland and a Vulkan or OpenGL driver. Source traversal needs Linux 5.6 or newer and a mounted `/proc`.

Download the package under **Assets** on the [Releases page](https://github.com/Jasper161/ImageSort-public/releases) when available. For development builds, download and extract the test artifact for your distribution from a successful [Linux Actions run](https://github.com/Jasper161/ImageSort-public/actions/workflows/linux.yml). Run the installation command in the download folder with the version and revision from the package filename.

| Distribution | Install or update | Uninstall |
| --- | --- | --- |
| Debian 12 and Ubuntu 24.04 | `sudo apt install ./imagesort_<version>_amd64.deb` | `sudo apt remove imagesort` |
| Arch Linux (fully updated) | `sudo pacman -U ./imagesort-<version>-1-x86_64.pkg.tar.zst` | `sudo pacman -R imagesort` |

Open **ImageSort** from the applications menu. Settings and the import journal stay in your user state directory. Imported photos stay in your chosen destination.

On Arch, use the [file chooser portal for your desktop](docs/development.md#linux-x86_64-packages) to enable **Save as…**. **Show file location** opens the containing folder in the default file manager.

## Build and run

Install stable Rust with Cargo, a native C compiler, and CMake. Put NASM on `PATH` for x86 and x64 builds of the bundled libjpeg-turbo decoder.

- On **Windows**, use the Rust MSVC toolchain and install the Visual Studio C++ build tools and a Windows SDK.
- On **Linux**, the native build packages on Debian 12 x64 are `build-essential`, `pkg-config`, `cmake`, `nasm`, `libwayland-dev`, and `libxkbcommon-dev`. Install `libxkbcommon-x11-0` for X11 sessions.
- On **macOS**, install the Xcode Command Line Tools. See the [macOS build and test instructions](docs/development.md#macos-apple-silicon).

Run ImageSort from the repository root.

```sh
cargo run --release --locked --manifest-path Source/Cargo.toml
```

## Review and import

1. Select **Source** and **Destination** in the folder picker, or drag a folder onto the corresponding side of the window.
2. Press **Enter** to keep the current photo or **Space** to skip it. By default, **Left** and **Right** also mark undecided photos as skipped when you move past them. Hold **Shift** to browse without changing decisions.
3. Open **Transfers** to check progress, retry a transfer, or undo a completed import. Open **Imported photos** to browse completed imports. See the [user guide](docs/user-guide.md) for all review controls.

## Documentation

- [User guide](docs/user-guide.md) for review controls, card sessions and transfer recovery.
- [Project map](docs/project-map.md) for source files, tests and platform code.
- [Development guide](docs/development.md) for checks, packaging and performance fixtures.
- [Architecture](docs/architecture.adoc) for data flow, platform behavior and recovery guarantees.

## License

ImageSort's own code is available under either **PolyForm Noncommercial 1.0.0** for noncommercial use or **PolyForm Small Business 1.0.0** for eligible businesses. The small-business license counts employees and independent contractors across related companies. It requires fewer than 100 people and total revenue in the previous tax year below the inflation-adjusted equivalent of US$1 million in 2019.

Both license texts and the additional permission for binaries containing Rawler are in [LICENSE](LICENSE). See the [third-party notices](Source/assets/third-party.txt) for Rawler and other bundled components.
