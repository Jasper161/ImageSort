#!/bin/bash
set -euo pipefail

executable=$1
root=$2
licenses=$3

desktop-file-validate Source/assets/linux/imagesort.desktop
install -Dm755 "$executable" "$root/usr/bin/imagesort"
install -Dm644 Source/assets/linux/imagesort.desktop "$root/usr/share/applications/imagesort.desktop"
install -Dm644 Source/assets/linux/imagesort.png "$root/usr/share/icons/hicolor/256x256/apps/imagesort.png"
install -Dm644 Source/assets/inter/LICENSE.txt "$root/$licenses/Inter-OFL.txt"
install -Dm644 Source/vendor/rawler/LICENSE "$root/$licenses/Rawler-LICENSE"
install -Dm644 Source/vendor/smithay-clipboard/LICENSE "$root/$licenses/smithay-clipboard-LICENSE"
