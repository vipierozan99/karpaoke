#!/bin/sh
# Builds karpaoke-daemon, installs it in ~/.cargo/bin, installs its systemd
# user service, and a "Karpaoke Daemon" launcher that starts the service. It
# does not start at login. Run it again after changing the daemon to rebuild
# it; a daemon that is running is restarted.
#
#   install.sh              install, or update
#   install.sh --uninstall  stop and remove the service and the launcher
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
units=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user
data=${XDG_DATA_HOME:-$HOME/.local/share}
name=karpaoke-daemon.service
launcher=karpaoke-daemon.desktop

if [ "${1:-}" = "--uninstall" ]; then
    systemctl --user disable --now "$name" 2>/dev/null || true
    rm -f "$units/$name" "$data/applications/$launcher"
    systemctl --user daemon-reload
    update-desktop-database -q "$data/applications" 2>/dev/null || true
    echo "Removed the service and the launcher. The program stays in ~/.cargo/bin;"
    echo "remove it too with: cargo uninstall karpaoke-daemon"
    exit 0
fi

cargo install --locked --path "$root/crates/karpaoke-daemon"
mkdir -p "$units"
sed "s|@REPO@|$root|" "$here/$name" >"$units/$name"
systemctl --user daemon-reload
# An earlier install started it at login: it no longer does.
systemctl --user disable "$name" 2>/dev/null || true
systemctl --user try-restart "$name"

install -Dm644 "$here/$launcher" "$data/applications/$launcher"
install -Dm644 "$root/karpaoke-icon.svg" "$data/icons/hicolor/scalable/apps/karpaoke.svg"
gtk-update-icon-cache -qtf "$data/icons/hicolor" 2>/dev/null || true
update-desktop-database -q "$data/applications" 2>/dev/null || true

echo
if systemctl --user is-active --quiet "$name"; then
    echo "karpaoke-daemon is running, restarted with the new build."
else
    echo "karpaoke-daemon is installed. Start it from \"Karpaoke Daemon\" in the"
    echo "app menu, or with: systemctl --user start karpaoke-daemon"
fi
echo "  logs:    journalctl --user -u karpaoke-daemon -f"
echo "  status:  karpaoke-daemon status"
echo "  stop:    the tray icon, or systemctl --user stop karpaoke-daemon"
