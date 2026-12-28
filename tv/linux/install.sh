#!/bin/sh
# Installs for the current user, no root needed. With "autostart" the app also opens when the session starts.
set -eu
cd "$(dirname "$0")"
case $(uname -m) in armv6*) echo "Raspberry Pi 1 and Zero are ARMv6; the app needs ARMv7" >&2; exit 1 ;; esac
libraries=$(ldd ./materialfy-tv 2>&1) || { echo "this package is for another architecture; your computer is $(uname -m)" >&2; exit 1; }
if echo "$libraries" | grep -q "libSDL2.*not found"; then
    echo "SDL2 is missing. On Debian, Ubuntu and Raspberry Pi OS: sudo apt install libsdl2-2.0-0" >&2
    exit 1
fi
if echo "$libraries" | grep "not found"; then
    echo "this Linux is too old: it has to be from Debian 12's time or newer" >&2
    exit 1
fi
data=${XDG_DATA_HOME:-$HOME/.local/share}
program=$HOME/.local/bin/materialfy-tv
install -Dm755 materialfy-tv "$program"
install -Dm644 materialfy-tv.png "$data/icons/hicolor/128x128/apps/materialfy-tv.png"
mkdir -p "$data/applications"
sed "s|^Exec=.*|Exec=\"$program\"|" materialfy-tv.desktop > "$data/applications/materialfy-tv.desktop"
if [ "${1:-}" = autostart ]; then
    install -Dm644 "$data/applications/materialfy-tv.desktop" "${XDG_CONFIG_HOME:-$HOME/.config}/autostart/materialfy-tv.desktop"
fi
echo "installed in $program"
