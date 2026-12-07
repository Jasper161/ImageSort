#!/bin/bash
set -euo pipefail

pkg=$1
source_app=$2
app=/Applications/ImageSort.app
executable="$app/Contents/MacOS/imagesort"
state_dir="$HOME/Library/Application Support/ImageSort"
database="$state_dir/import.sqlite3"

# Use a clean runner so the test cannot overwrite an existing app or journal.
for path in "$app" "$state_dir"; do
    if [[ -e "$path" || -L "$path" ]]; then
        echo "Installer test needs a clean runner: $path already exists" >&2
        exit 1
    fi
done

bundle_id=$(plutil -extract CFBundleIdentifier raw "$source_app/Contents/Info.plist")
install_and_check() {
    sudo installer -pkg "$pkg" -target /
    pkgutil --pkg-info "$bundle_id"
    codesign --verify --strict "$app"
    cmp "$source_app/Contents/Info.plist" "$app/Contents/Info.plist"
    cmp "$source_app/Contents/MacOS/imagesort" "$executable"
    diff -qr "$source_app/Contents/Resources/Licenses" "$app/Contents/Resources/Licenses"
    "$executable" --check-installation
}

install_and_check
IMAGESORT_SEED_INSTALLER_TEST=1 cargo +stable test --release --locked --manifest-path Source/Cargo.toml \
    import::tests::seed_macos_installer_state -- --exact --ignored

saved_state() {
    sqlite3 -readonly "$database" '.dump app_settings' '.dump import_jobs'
}
test "$(sqlite3 -readonly "$database" 'SELECT count(*) FROM app_settings')" = 1
test "$(sqlite3 -readonly "$database" 'SELECT count(*) FROM import_jobs')" = 1
before=$(saved_state)

# Check that the installer replaced the bundle even when reinstalling the same version.
sudo touch "$app/Contents/installer-test-obsolete-file"
install_and_check
test ! -e "$app/Contents/installer-test-obsolete-file"
swift scripts/test-macos-window.swift "$executable"
after=$(saved_state)
if [[ "$before" != "$after" ]]; then
    echo 'Reinstall changed the saved settings or import journal' >&2
    exit 1
fi
echo 'Reinstalled ImageSort in /Applications and verified settings and import history.'
