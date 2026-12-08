#!/bin/bash
set -euo pipefail

output=$(realpath -m "${1:?output directory required}")
source /etc/os-release
test "$ID:$VERSION_ID:$(dpkg --print-architecture)" = debian:12:amd64

executable=$(realpath Source/target/release/imagesort)
package_id=$(cargo pkgid --locked --manifest-path Source/Cargo.toml)
version=${package_id##*#}
version=${version##*@}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Resolve the actual ELF imports from the staged package.
root="$work/debian/imagesort"
bash scripts/install-linux-payload.sh "$executable" "$root" usr/share/licenses/imagesort
install -Dm644 LICENSE "$root/usr/share/doc/imagesort/copyright"
cat > "$work/debian/control" <<'EOF'
Source: imagesort
Section: graphics
Priority: optional
Maintainer: ImageSort contributors <157632167+Jasper161@users.noreply.github.com>

Package: imagesort
Architecture: amd64
Description: Review and import camera photos
EOF
shlibs=$(cd "$work" && dpkg-shlibdeps -O -edebian/imagesort/usr/bin/imagesort)
[[ "$shlibs" == shlibs:Depends=* ]]
readelf -d "$executable" | awk '/\(NEEDED\)/'
echo "$shlibs"
glibc=$(objdump -T "$executable" | grep -oE 'GLIBC_[0-9.]+' | sort -Vu | tail -1)
echo "Highest glibc symbol version: $glibc"
dpkg --compare-versions "${glibc#GLIBC_}" le 2.36

# These libraries are loaded by name, and the desktop services run out of process.
desktop_deps='libx11-6, libx11-xcb1, libxcursor1, libxi6, libxrandr2, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libwayland-cursor0, libwayland-egl1, libegl1, libvulkan1, hicolor-icon-theme, xdg-utils, xdg-desktop-portal'
portal_backends='xdg-desktop-portal-gtk | xdg-desktop-portal-gnome | xdg-desktop-portal-kde'

strip --strip-unneeded "$root/usr/bin/imagesort"
mkdir -p "$root/DEBIAN" "$output"/{current,baseline}
installed_size=$(du -sk "$root" | cut -f1)
make_deb() {
    local package_version=$1 directory=$2
    cat > "$root/DEBIAN/control" <<EOF
Package: imagesort
Version: $package_version
Architecture: amd64
Section: graphics
Priority: optional
Maintainer: ImageSort contributors <157632167+Jasper161@users.noreply.github.com>
Installed-Size: $installed_size
Depends: ${shlibs#shlibs:Depends=}, $desktop_deps, $portal_backends
Homepage: https://github.com/Jasper161/ImageSort
Description: Review and import camera photos
 Review JPEG and RAW originals and copy selected photos to a separate destination.
EOF
    dpkg-deb --root-owner-group --build "$root" "$directory/imagesort_${package_version}_amd64.deb"
}
make_deb "$version" "$output/current"
make_deb 0.0.0 "$output/baseline"
