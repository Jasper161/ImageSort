#!/bin/bash
set -euo pipefail

# Run as root inside a disposable archlinux:base-devel x86_64 container.
output=$(realpath -m "${1:?output directory required}")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
chmod 755 "$work"
mkdir -p "$output"/{current,baseline}

pacman -Syu --noconfirm
useradd --create-home imagesort-builder
printf 'imagesort-builder ALL=(root) NOPASSWD: /usr/bin/pacman\n' > /etc/sudoers.d/imagesort-builder

install -m644 packaging/arch/PKGBUILD "$work/PKGBUILD"
tar --exclude=Source/target -czf "$work/imagesort-source.tar.gz" \
    LICENSE Source scripts/install-linux-payload.sh scripts/package-licenses.py
chown -R imagesort-builder:imagesort-builder "$work"
cd "$work"

runuser -u imagesort-builder -- makepkg --syncdeps --noconfirm
current=$(runuser -u imagesort-builder -- makepkg --packagelist)
test -f "$current"
install -m644 "$current" "$output/current/"
readelf -d src/Source/target/release/imagesort | awk '/\(NEEDED\)/'

# Reuse the compiled executable to make the lower-version upgrade fixture.
runuser -u imagesort-builder -- env IMAGESORT_TEST_BASELINE=1 makepkg
baseline=$(runuser -u imagesort-builder -- makepkg --packagelist)
test -f "$baseline"
install -m644 "$baseline" "$output/baseline/"
pacman -Qip "$current"
