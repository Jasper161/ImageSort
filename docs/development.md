# Development

## Build and test

Install the native tools listed in the [README](../README.md), then run these commands from the repository root.

```sh
cargo fmt --manifest-path Source/Cargo.toml --check
cargo test --locked --manifest-path Source/Cargo.toml
cargo clippy --locked --manifest-path Source/Cargo.toml --all-targets
cargo build --release --locked --manifest-path Source/Cargo.toml
```

The release binary is `Source/target/release/imagesort.exe` on Windows and `Source/target/release/imagesort` on Linux and macOS. If TurboJPEG cannot find CMake or NASM, check that both commands are on `PATH` in the same shell that runs Cargo.

Pass a test name or module prefix to Cargo for focused work. For example, run `cargo test --locked --manifest-path Source/Cargo.toml import::tests::` for import and recovery tests. The [project map](project-map.md) links to other test locations.

GitHub Actions runs the automated test suites only after a pull request merges into `main`. Direct pushes (including locally created merges), open pull requests and merges into `develop` do not start tests. Closing a pull request without merging skips all jobs. Check the results on the merged commit before tagging a release.

The [Linux workflow](../.github/workflows/linux.yml) checks formatting, Clippy, release builds and tests. It also runs the journal regression test on a disposable Btrfs filesystem with separate subvolumes. The [Windows](../.github/workflows/windows.yml) and [macOS](../.github/workflows/macos.yml) workflows test their native builds and installers.

Commit `Source/Cargo.lock` when dependencies change. Keep personal photos and manual test destinations outside the checkout. Rust build products and local ImageSort state are ignored by Git.

## Windows release build

Follow the [release build and executable refresh](../AGENTS.md#windows-executable) from the repository root.

If MSVC reports `C1902` during CMake's compiler check, retry from a Visual Studio Developer PowerShell with `CMAKE_GENERATOR=Ninja` and `_CL_=/Z7`. A temporary CMake toolchain file can set `CMAKE_TRY_COMPILE_CONFIGURATION` to `Release` for the probe. Keep TurboJPEG's Windows x64 `WITH_CRT_DLL` set to `OFF` to match Cargo's static CRT setting.

## Windows x64 installer

Build in a Visual Studio x64 Developer PowerShell using the commands above. Install Inno Setup 6 (6.3 or newer) and Python 3. From the repository root, install the license report tool, check the executable's normal and delay-load PE imports, then package it.

```powershell
cargo install --version 0.9.3 --locked --features cli cargo-about
./scripts/check-windows-dependencies.ps1
./scripts/package-windows.ps1
```

The packaging script uses `ISCC.exe` from the default Inno Setup 6 location. Pass `-InnoCompiler <path>` for a different installation. The distributable files `ImageSort-<version>-windows-x64-setup.exe` and `ImageSort-<version>-windows-x64-portable.zip` go to `Source/target/windows-dist` by default. Setup installs `imagesort.exe` and its `Licenses` directory under `%LOCALAPPDATA%\Programs\ImageSort`. The portable ZIP contains the same files. Inno Setup uses a fixed `AppId` for install, update and removal. ImageSort keeps settings and the SQLite import journal under `%LOCALAPPDATA%\ImageSort` and puts imported photos in the destination selected by the user.

The x64 MSVC target selects `crt-static`. Native code built with `cc`, including bundled SQLite and BLAKE3, uses the static runtime, and the bundled libjpeg-turbo defaults to `WITH_CRT_DLL=OFF`. Keep that setting when using a CMake toolchain file. The PE import check rejects the dynamic VC/UCRT imports, including `VCRUNTIME140.dll`, and checks that the remaining imports are Windows system libraries or API sets. Setup does not install a Visual C++ Redistributable.

### Test the installer

The [Windows workflow](../.github/workflows/windows.yml) builds on Windows x64 and tests on a separate fresh runner. It installs a `0.0.0` baseline made from the same commit with a distinguishable executable, checks the per-user registration and Start menu shortcut, then starts the installed app in `--check-installation` mode to exercise the loader and open the real journal. It restores a fixture with non-default settings and a completed import before installing the current package over the baseline. It checks the updated version, compares the installed executable and notices with those in the portable ZIP, and starts the extracted executable. It verifies the fixture after update and uninstall. Successful runs expose the unsigned installer and portable ZIP as separate Actions artifacts.

Hosted runners can already contain the Redistributable. Their runtime detection and the PE import check are recorded in the job log. To exercise the Windows loader on a system without that runtime and check the actual Start menu launch, unpack the **ImageSort-windows-x64-installer-validation** artifact on a fresh Windows x64 desktop or VM. Use a standard user with a clean profile and run the following in PowerShell from the extracted directory.

```powershell
$setup = (Get-ChildItem ./current -Filter '*-setup.exe').FullName
./test-windows-installer.ps1 -BaselineSetup ./baseline/ImageSort-0.0.0-windows-x64-setup.exe `
  -Setup $setup -Standalone ./current/imagesort.exe -Fixture ./fixture -RequireNoRedistributable
```

The test checks for the v14 runtime files and registrations before installing anything. It launches the actual Start menu shortcut and waits for a window when run without `-Headless`.

### Sign Windows candidates

To sign with a certificate already available in the current user's certificate store, run `./scripts/package-windows.ps1 -SigningThumbprint <thumbprint>` with Windows SDK `signtool.exe` on `PATH`. The script signs the standalone executable before embedding it in Setup, then signs Setup. Both signatures use SHA-256 and an RFC 3161 timestamp and are verified before the candidates are distributed.

For CI signing, create a protected `windows-signing` GitHub Actions environment limited to `develop`. Where an exportable signing identity is available, set `WINDOWS_SIGNING_PFX_BASE64` and `WINDOWS_SIGNING_PFX_PASSWORD` as environment secrets. Once the workflow is available on the default branch, dispatch it on `develop` with `sign` enabled. The signing job verifies and smoke-tests the signed candidates and uploads them as Actions artifacts. Release publication is a separate manual action performed only when explicitly requested.

## Prepare a GitHub Release

1. Verify that every package includes the [ImageSort license](../LICENSE) as `ImageSort-LICENSE.txt` in its platform-specific license directory. Review the generated dependency report and the bundled notices for the release targets. When a crate ships a generic license template, verify its original copyright notice upstream and update `Source/assets/upstream-notices.txt`. Keep the corresponding app and Rawler source, `Cargo.lock`, and rebuild instructions available alongside the binaries under **Source code**. Verify that the tagged source builds using the README instructions.
2. Bring the reviewed commit and workflows to the default branch. The release tag must match the Cargo version, for example `v0.1.0` for `0.1.0`. Build and test the Windows candidates from that exact commit. If using the signed Actions artifacts, match the run's commit to the tag before attaching the setup executable and portable ZIP.
3. Use the release notes to describe the review, import, and recovery features, tested OS versions, and known limitations. State which Windows packages are signed. List the macOS installer after its notarized package is available. If including the Linux packages, use the tested candidates from the tagged commit. Include a link to the source archive for rebuilding with a modified Rawler.
4. Open each public download from a clean test profile. Check launch, JPEG and RAW review, import, and recovery after reconnecting a card. See the [card session smoke test](#card-session-smoke-test).

## Architecture diagram

Edit [architecture.puml](architecture.puml) and regenerate its SVG with PlantUML and Graphviz installed. The [architecture guide](architecture.adoc) embeds the SVG.

```sh
plantuml -charset UTF-8 -tsvg docs/architecture.puml
```

## macOS Apple Silicon

From the repository root on a Mac, use the build and test commands above. Run `bash scripts/test-macos-media.sh` to exercise a saved import across separate processes. The script writes camera fixtures to disposable APFS and exFAT images, mounts each read-only for the first scan, detaches it, then reattaches it to verify the copy and undo on the local destination.

The [macOS workflow](../.github/workflows/macos.yml) runs these checks after a pull request merges into `main`. It also builds `ImageSort-<version>-macOS-arm64.pkg` from the ad-hoc-signed `ImageSort.app` using `pkgbuild` and `productbuild`. The package installs the app to `/Applications` using the existing bundle identifier. Its license notices are in `Contents/Resources/Licenses` inside the app bundle. It takes its version from `Source/Cargo.toml` and uses the numeric version in the macOS bundle and installer metadata.

The installer test runs `installer` twice on an Apple Silicon runner and launches the binary from `/Applications/ImageSort.app` after each installation. The `--check-installation` launch opens ImageSort's journal and reads its settings and import jobs without requiring a Metal device. The test records a completed import and non-default settings before reinstalling, then compares both records with the saved state. When Metal is available, the test also checks for a visible application window. The development bundle and the test installer are available in the successful Actions run as **ImageSort-macOS-arm64** and **ImageSort-macOS-arm64-test-installer**, respectively.

For an interactive smoke test on an Apple Silicon Mac, open the app, drag a Finder folder into each drop zone, copy a JPEG and paste it into Preview, reveal the original in Finder and export a copy through the save panel. Check Metal rendering and drop targets on a Retina display. Repeat the card session smoke test below with a physical SD card and compare the source and imported bytes.

### Release the macOS installer

Create a GitHub Actions environment named `macos-release` under **Settings → Environments**. Restrict its deployment refs to trusted release tags, for example `v*` if all release tags use that prefix. Export the **Developer ID Application** and **Developer ID Installer** certificates with their private keys to a password-protected `.p12` in Keychain Access. Add these environment secrets.

| Secret | Value |
| --- | --- |
| `MACOS_CERTIFICATES_P12_BASE64` | Base64-encoded `.p12` containing both identities, for example `base64 -i signing.p12` on macOS |
| `MACOS_CERTIFICATES_PASSWORD` | Password for the `.p12` export |
| `MACOS_APPLICATION_IDENTITY` | Full signing identity beginning with `Developer ID Application: ` |
| `MACOS_INSTALLER_IDENTITY` | Full signing identity beginning with `Developer ID Installer: ` |
| `APPLE_NOTARY_ID` | Apple Account email for the Apple Developer team |
| `APPLE_NOTARY_PASSWORD` | App-specific password for that Apple Account |
| `APPLE_TEAM_ID` | Apple Developer team ID |

1. Complete [release preparation](#prepare-a-github-release) and tag a reviewed commit containing both macOS workflows.
2. Publish the GitHub Release for that tag. The [macOS release workflow](../.github/workflows/macos-release.yml) rebuilds the tagged commit and skips the Rust, media and development installer tests already run after the merge. The build job runs with read-only permissions and receives no Apple secrets.
3. The release job imports the signing identities into a temporary keychain, signs the app with Hardened Runtime and signs the installer. It submits the `.pkg` to Apple with `notarytool`, staples and validates the accepted ticket, checks the package signature and Gatekeeper assessment, then installs the signed package and checks the installed app's signature and Gatekeeper assessment. After these checks, it attaches the `.pkg` directly to the release under **Assets**.

If the Apple secrets are all unset, the workflow leaves the test installer in the run's Actions artifacts and skips the release upload. A partially configured environment fails and reports the missing secret names. To add the release download later, configure the secrets and rerun the release workflow. See the setup details in [Apple's notarization guide](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow) and [GitHub's signing guide](https://docs.github.com/en/actions/how-tos/deploy/deploy-to-third-party-platforms/sign-xcode-applications).

## Linux x86_64 packages

Run the package builds from the repository root with Docker in Linux mode. The [Linux workflow](../.github/workflows/linux.yml) runs the same scripts.

```sh
docker run --rm --platform linux/amd64 \
  --mount "type=bind,source=$PWD,target=/project" -w /project \
  rust:1.100-bookworm bash scripts/build-linux-deb.sh Source/target/linux-dist/deb
docker run --rm --platform linux/amd64 \
  --mount "type=bind,source=$PWD,target=/project" -w /project \
  archlinux:base-devel bash scripts/package-linux-arch.sh Source/target/linux-dist/arch
```

The Debian build uses Rust 1.100 and Bookworm's glibc 2.36. The packaging script runs `dpkg-shlibdeps` against the release ELF and rejects glibc symbol requirements above 2.36. The Arch script updates a disposable build image, archives the checkout sources and runs [makepkg](https://man.archlinux.org/man/makepkg.8) as an unprivileged user. The [PKGBUILD](../packaging/arch/PKGBUILD) uses the Arch Rust package and lists its build tools in `makedepends`. It reads `pkgver` from Cargo and uses its declared `pkgrel`. Both build scripts use `Cargo.lock`.

Both packages install the same `imagesort.desktop`, window ID and 256px icon extracted from `Source/assets/imagesort.ico`. The recipes explicitly declare the libraries loaded by name for X11, Wayland and wgpu, including `libxkbcommon-x11-0` on Debian or Ubuntu, `libxkbcommon-x11` on Arch, and the Vulkan and EGL loaders. The user's graphics driver supplies the Vulkan or OpenGL implementation. `xdg-utils` supplies `xdg-open` for **Show file location**.

The builds use the shared license generator and install the license bundle in `/usr/share/licenses/imagesort`. The Debian package also provides `/usr/share/doc/imagesort/copyright`.

| Desktop | File chooser for **Save as…** |
| --- | --- |
| Debian or Ubuntu, GTK, GNOME or Plasma | The package depends on `xdg-desktop-portal` and accepts the GTK, GNOME or Plasma backend. Use the backend selected by your desktop session. |
| Arch GNOME, Plasma or LXQt | Install `xdg-desktop-portal-gnome`, `xdg-desktop-portal-kde` or `xdg-desktop-portal-lxqt`, respectively. |
| Arch Xfce, Sway, Hyprland or other minimal sessions | Use `xdg-desktop-portal-gtk` for the file chooser, alongside any session-specific screencast backend. |

For a minimal session, make sure the user D-Bus service has the current desktop and display environment. If the desktop's [portal configuration](https://wiki.archlinux.org/title/Xdg-desktop-portal#Configuration) lacks a file chooser, set `org.freedesktop.impl.portal.FileChooser=gtk` under `[preferred]` in the session's portals configuration and restart the session.

| Format | Local candidate under `Source/target/linux-dist` | Actions artifact |
| --- | --- | --- |
| Debian and Ubuntu | `deb/current/imagesort_<version>_amd64.deb` | **ImageSort-linux-amd64-test-deb** |
| Arch | `arch/current/imagesort-<pkgver>-<pkgrel>-x86_64.pkg.tar.zst` | **ImageSort-linux-x86_64-test-arch** |

The scripts create a lower-version `0.0.0` upgrade fixture under each format's `baseline/` directory, using the same build. The Debian job creates a journal fixture with non-default settings and a completed JPEG import. The workflow uploads the current packages under the test artifact names after the validation jobs pass. GitHub Release publication is a separate manual action.

A future AUR `imagesort-bin` could download a fixed asset from a `v<version>` GitHub Release URL and verify it against the release asset's SHA-256 in `sha256sums`. It would extract the x86_64 payload, declare `provides=("imagesort=$pkgver")` and `conflicts=('imagesort')`, and install the same system paths.

### Package test matrix

| Check | Debian 12 x86_64 | Ubuntu 24.04 x86_64 | Arch Linux x86_64 |
| --- | --- | --- | --- |
| Build | Debian 12, Rust 1.100 | Same Debian artifact, with SHA-256 in the test log | Arch `base-devel`, `makepkg` |
| CI lifecycle | Fresh `debian:12-slim`, apt install, upgrade, purge | Fresh `ubuntu:24.04`, apt install, upgrade, purge | Fresh `archlinux:base`, pacman install, upgrade, remove |
| CI desktop launch | X11 via Xvfb and Wayland via Weston | X11 via Xvfb and Wayland via Weston | X11 via Xvfb and Wayland via Weston |
| Interactive checks | X11 and Wayland desktop sessions | X11 and Wayland desktop sessions | X11 and Wayland desktop sessions |

CI checks the desktop entry, icon and libraries, and launches the installed package through the desktop entry as an unprivileged user. It compares the settings and import rows in the SQLite journal and the imported JPEG checksum after upgrading and removing the package. The app normally keeps its state at `${XDG_STATE_HOME:-$HOME/.local/state}/ImageSort`. Package installation and removal manage system files.

### Linux desktop smoke test

1. Install the candidate with the package manager and open ImageSort from the applications menu. Run the checks once in X11 and once in native Wayland. Use a disposable destination and a source folder with a valid JPEG under `DCIM`.
2. Drag the folders from the file manager onto the **Source** and **Destination** zones. Move a dragged folder out of the window and check that the overlay clears. Repeat folder selection through the picker.
3. Right-click the JPEG and choose **Copy**. Paste it into an image editor, or read the PNG with `xclip -selection clipboard -target image/png -out` on X11 or `wl-paste --type image/png` on Wayland.
4. Choose **Save as…** and use the portal dialog to select an unused name. Compare the saved bytes with the original. Verify that **Show file location** opens the containing folder.
5. Keep the JPEG and verify the completed import and copied bytes. Repeat the [card session test](#card-session-smoke-test) with a physical camera card to cover mount detection, unplugging and reconnecting. On removable Btrfs media, check that ImageSort requires a different destination volume, including when you select a different subvolume on the same media.

The CI launch check uses virtual displays and software rendering. The interactive checks use the desktop session's file manager and portal backend. The physical card cases need a reader and disposable card.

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
