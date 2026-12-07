#!/bin/bash
set -euo pipefail

executable=$1
root=$2
licenses=$3

desktop-file-validate Source/assets/linux/imagesort.desktop
install -Dm755 "$executable" "$root/usr/bin/imagesort"
install -Dm644 Source/assets/linux/imagesort.desktop "$root/usr/share/applications/imagesort.desktop"
install -Dm644 Source/assets/linux/imagesort.png "$root/usr/share/icons/hicolor/256x256/apps/imagesort.png"
python3 scripts/package-licenses.py x86_64-unknown-linux-gnu "$root/$licenses"
install -Dm644 Source/vendor/smithay-clipboard/LICENSE "$root/$licenses/smithay-clipboard-LICENSE.txt"
