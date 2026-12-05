#!/bin/sh
# Installs the desktop entry and icon for the current user, so Wayland
# desktops show the Karpaoke icon on the simulator window. Wayland has no way
# for a window to set its own icon: the desktop looks it up by the window's
# app ID, "karpaoke", in karpaoke.desktop.
set -eu
here=$(dirname "$0")
root=$(cd "$here/../../.." && pwd)
data=${XDG_DATA_HOME:-$HOME/.local/share}

install -Dm644 "$root/karpaoke-icon.svg" "$data/icons/hicolor/scalable/apps/karpaoke.svg"
install -Dm644 "$here/../assets/icon.png" "$data/icons/hicolor/256x256/apps/karpaoke.png"
mkdir -p "$data/applications"
sed "s|@REPO@|$root|" "$here/karpaoke.desktop" >"$data/applications/karpaoke.desktop"

gtk-update-icon-cache -qtf "$data/icons/hicolor" 2>/dev/null || true
update-desktop-database -q "$data/applications" 2>/dev/null || true
echo "Installed under $data"
