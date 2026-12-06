#!/bin/bash
set -euo pipefail

# All images, journals and output files live in a new private test directory.
work=$(mktemp -d "${TMPDIR:-/tmp}/imagesort-media.XXXXXXXX")
mount="$work/card"
attached=false
detach() {
    if "$attached"; then
        hdiutil detach "$mount" || return 1
        attached=false
    fi
}
cleanup() {
    detach && rm -rf "$work"
}
trap cleanup EXIT

test_phase() {
    IMAGESORT_MEDIA_TEST="$case_dir" IMAGESORT_MEDIA_MOUNT="$mount" IMAGESORT_MEDIA_PHASE="$1" \
        cargo +stable test --release --locked --manifest-path Source/Cargo.toml \
        import::tests::macos_card_image -- --exact --ignored
}

for format in APFS ExFAT; do
    case_dir="$work/$format"
    mkdir -p "$case_dir" "$mount"
    hdiutil create -size 160m -fs "$format" -volname ImageSort "$case_dir/card.dmg"
    hdiutil attach -nobrowse -mountpoint "$mount" "$case_dir/card.dmg"
    attached=true
    test_phase seed
    detach
    # Model a camera card inserted after the camera finished writing its files.
    mkdir -p "$mount"
    hdiutil attach -readonly -nobrowse -mountpoint "$mount" "$case_dir/card.dmg"
    attached=true
    test_phase prepare
    detach
    test_phase offline
    mkdir -p "$mount"
    hdiutil attach -readonly -nobrowse -mountpoint "$mount" "$case_dir/card.dmg"
    attached=true
    test_phase resume
    detach
done
