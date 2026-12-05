#!/bin/sh
# Builds karpaoke-daemon, installs it in ~/.cargo/bin, and runs it as a
# systemd user service that starts at login. Run it again after changing the
# daemon to rebuild and restart it.
#
#   install.sh              install, or update, and start
#   install.sh --uninstall  stop and remove the service
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
units=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user
name=karpaoke-daemon.service

if [ "${1:-}" = "--uninstall" ]; then
    systemctl --user disable --now "$name" 2>/dev/null || true
    rm -f "$units/$name"
    systemctl --user daemon-reload
    echo "Removed the service. The program stays in ~/.cargo/bin;"
    echo "remove it too with: cargo uninstall karpaoke-daemon"
    exit 0
fi

cargo install --locked --path "$root/crates/karpaoke-daemon"
mkdir -p "$units"
sed "s|@REPO@|$root|" "$here/$name" >"$units/$name"
systemctl --user daemon-reload
systemctl --user enable "$name"
systemctl --user restart "$name"
echo
echo "karpaoke-daemon is running and starts at login."
echo "  logs:    journalctl --user -u karpaoke-daemon -f"
echo "  status:  karpaoke-daemon status"
echo "  stop:    systemctl --user stop karpaoke-daemon"
