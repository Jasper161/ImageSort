#!/bin/bash
set -euo pipefail

format=$1
baseline=$(realpath "$2")
current=$(realpath "$3")
fixture=$(realpath "$4")
desktop=/usr/share/applications/imagesort.desktop
icon=/usr/share/icons/hicolor/256x256/apps/imagesort.png
licenses=/usr/share/licenses/imagesort
state=/tmp/imagesort-installer-fixture
user=imagesort-test
test ! -e "$state"
test ! -e /usr/bin/imagesort
sha256sum "$current"
cat /etc/os-release

case "$format" in
    deb)
        export DEBIAN_FRONTEND=noninteractive
        apt-get update
        install_package() { apt-get install -y --no-install-recommends "$1"; }
        installed_version() { dpkg-query -W -f='${Version}' imagesort; }
        package_version() { dpkg-deb -f "$1" Version; }
        remove_package() { apt-get purge -y imagesort; }
        ;;
    arch)
        # pacman -U can resolve repository dependencies after a full sync.
        pacman -Syu --noconfirm
        install_package() { pacman -U --noconfirm "$1"; }
        installed_version() { pacman -Q imagesort | cut -d' ' -f2; }
        package_version() { pacman -Qp "$1" | cut -d' ' -f2; }
        remove_package() { pacman -R --noconfirm imagesort; }
        ;;
    *) exit 2 ;;
esac

install_package "$current"
test "$(installed_version)" = "$(package_version "$current")"
test -x /usr/bin/imagesort
test -s "$desktop"
test -s "$icon"
test -s "$licenses/ImageSort-LICENSE.txt"
test -s "$licenses/Dependencies.html"
command -v xdg-open
for tool in cc rustc cargo cmake nasm make; do
    if command -v "$tool"; then
        echo "Build tool present on clean target: $tool" >&2
        exit 1
    fi
done
# ldd covers ELF imports. Check the dlopen dependencies before adding GUI test tools.
ldd /usr/bin/imagesort | tee /tmp/imagesort-ldd
if grep -F 'not found' /tmp/imagesort-ldd; then exit 1; fi
ldconfig -p > /tmp/imagesort-ldconfig
for library in libX11.so.6 libX11-xcb.so.1 libXcursor.so.1 libXi.so.6 libXrandr.so.2 \
    libxcb.so.1 libxkbcommon.so.0 libxkbcommon-x11.so.0 libwayland-client.so.0 \
    libwayland-cursor.so.0 libwayland-egl.so.1 libEGL.so.1 libvulkan.so.1; do
    grep -F "$library " /tmp/imagesort-ldconfig
done

# Display servers, a graphics driver, session helpers and probes for the test runner.
case "$format" in
    deb)
        apt-get install -y --no-install-recommends xvfb xauth xdotool weston \
            mesa-vulkan-drivers libgtk-3-bin sqlite3 procps dbus-daemon desktop-file-utils
        ;;
    arch)
        pacman -S --needed --noconfirm xorg-server-xvfb xorg-xauth xdotool weston \
            vulkan-swrast gtk3 sqlite procps-ng dbus desktop-file-utils diffutils xdg-desktop-portal-gtk
        ;;
esac
test -f /usr/share/xdg-desktop-portal/portals/gtk.portal
desktop-file-validate "$desktop"
source_license="$(dirname "$0")/../LICENSE"
cmp "$licenses/ImageSort-LICENSE.txt" "$source_license"
if [[ "$format" == deb ]]; then
    cmp /usr/share/doc/imagesort/copyright "$source_license"
fi

useradd --create-home "$user"
home=$(getent passwd "$user" | cut -d: -f6)
database="$state/xdg/ImageSort/import.sqlite3"

snapshot() {
    sqlite3 -readonly "$database" '.dump app_settings' '.dump import_jobs'
    sha256sum "$state/photos/JPEG/camera.JPG"
}
# Run the actual desktop entry as an unprivileged user in both display systems.
launch() {
    local backend=$1
    local xdg_state=$2
    runuser -u "$user" -- env XDG_STATE_HOME="$xdg_state" XDG_SESSION_TYPE="$backend" \
        dbus-run-session -- bash -s "$backend" <<'SESSION'
set -euo pipefail
export XDG_RUNTIME_DIR
XDG_RUNTIME_DIR=$(mktemp -d)
log="$XDG_RUNTIME_DIR/app.log"
server=
cleanup() {
    pkill -x -u "$(id -u)" imagesort || true
    if [[ -n "$server" ]]; then kill "$server" 2>/dev/null || true; wait "$server" || true; fi
    rm -rf "$XDG_RUNTIME_DIR"
}
trap cleanup EXIT

if [[ $1 == x11 ]]; then
    unset WAYLAND_DISPLAY
    export DISPLAY=:99
    Xvfb "$DISPLAY" -screen 0 1280x900x24 -nolisten tcp > "$XDG_RUNTIME_DIR/display.log" 2>&1 &
else
    unset DISPLAY
    export WAYLAND_DISPLAY=imagesort-test WAYLAND_DEBUG=client
    weston --backend=headless-backend.so --socket="$WAYLAND_DISPLAY" --idle-time=0 \
        --width=1280 --height=900 --use-pixman > "$XDG_RUNTIME_DIR/display.log" 2>&1 &
fi
server=$!

for ((i = 0; i < 100; i++)); do
    if [[ $1 == x11 && -S /tmp/.X11-unix/X99 ]] ||
        [[ $1 == wayland && -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]]; then break; fi
    sleep 0.1
done
gtk-launch imagesort > "$log" 2>&1

for ((i = 0; i < 150; i++)); do
    if [[ $1 == x11 ]]; then
        if xdotool search --onlyvisible --name '^ImageSort$' > /dev/null 2>&1 &&
            sqlite3 -readonly "$XDG_STATE_HOME/ImageSort/import.sqlite3" \
                "SELECT 1 FROM sqlite_schema WHERE name='import_jobs'" 2>/dev/null | grep -qx 1; then
            echo 'ImageSort window opened through the desktop entry on X11'
            exit 0
        fi
    elif grep -Eq 'xdg_toplevel[@#][0-9]+\.set_app_id\("imagesort"\)' "$log" &&
        grep -Eq 'wl_surface[@#][0-9]+\.attach\(wl_buffer[@#]' "$log"; then
        echo 'ImageSort window submitted a buffer through the desktop entry on native Wayland'
        exit 0
    fi
    sleep 0.2
done
cat "$XDG_RUNTIME_DIR/display.log" "$log" >&2
exit 1
SESSION
}

launch x11 "$home/.local/state"
test -s "$home/.local/state/ImageSort/import.sqlite3"
remove_package
install_package "$baseline"
test "$(installed_version)" = "$(package_version "$baseline")"
test "$(installed_version)" != "$(package_version "$current")"
tar -C /tmp -xf "$fixture"
mkdir "$state/xdg"
mv "$state/state" "$state/xdg/ImageSort"
chown -R "$user:$user" "$state"
test "$(sqlite3 -readonly "$database" 'SELECT count(*) FROM app_settings')" = 1
test "$(sqlite3 -readonly "$database" 'SELECT count(*) FROM import_jobs')" = 1
snapshot > "$home/before"
launch x11 "$state/xdg"
snapshot | cmp "$home/before" -
install_package "$current"
test "$(installed_version)" = "$(package_version "$current")"
launch x11 "$state/xdg"
launch wayland "$state/xdg"
snapshot | cmp "$home/before" -

remove_package
for path in /usr/bin/imagesort "$desktop" "$icon"; do test ! -e "$path"; done
test ! -e "$licenses/ImageSort-LICENSE.txt"
snapshot | cmp "$home/before" -
echo "Install, launch, upgrade and removal verified for $current"
