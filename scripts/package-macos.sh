#!/bin/bash
set -euo pipefail

app=$1
pkg=$2
shift 2
test "$(lipo -archs "$app/Contents/MacOS/imagesort")" = arm64
for notice in ImageSort-LICENSE.txt Dependencies.html Third-party.txt Upstream-notices.txt Rawler-LICENSE.txt Inter-OFL.txt; do
    test -s "$app/Contents/Resources/Licenses/$notice"
done

info="$app/Contents/Info.plist"
bundle_id=$(plutil -extract CFBundleIdentifier raw "$info")
version=$(plutil -extract CFBundleVersion raw "$info")
work=$(mktemp -d "${TMPDIR:-/tmp}/imagesort-pkg.XXXXXXXX")
trap 'rm -rf "$work"' EXIT

ditto "$app" "$work/payload/ImageSort.app"
pkgbuild --root "$work/payload" --install-location /Applications \
    --component-plist Source/assets/macos/InstallerComponents.plist \
    --identifier "$bundle_id" --version "$version" "$work/ImageSort.pkg"
productbuild --package "$work/ImageSort.pkg" --product Source/assets/macos/InstallerRequirements.plist \
    --identifier "$bundle_id" --version "$version" "$@" "$pkg"
