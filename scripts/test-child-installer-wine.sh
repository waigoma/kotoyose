#!/usr/bin/env bash
set -euo pipefail
[[ $# == 1 && -f $1 ]] || { echo "Usage: $0 path/to/KotoyoseChild-Setup-<version>.exe" >&2; exit 2; }
installer=$(realpath -- "$1")
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
version=$(python3 -c 'import sys,tomllib; print(tomllib.load(open(sys.argv[1], "rb"))["workspace"]["package"]["version"])' "$root/Cargo.toml")
scratch=$(mktemp -d)
trap 'WINEPREFIX="$scratch/prefix" wineserver -k || true; rm -rf -- "$scratch"' EXIT
export WINEPREFIX="$scratch/prefix" WINEDEBUG=-all
# Setup opens Settings at the end, and Wine hands the URL to the host's xdg-open.
# Record it instead, so the test never launches a browser on the build machine.
mkdir -p "$scratch/host-bin"
printf '#!/bin/sh\nprintf "%%s\\n" "$*" >> "${0%%/*}/opened-urls"\n' > "$scratch/host-bin/xdg-open"
chmod +x "$scratch/host-bin/xdg-open"
export PATH="$scratch/host-bin:$PATH" BROWSER="$scratch/host-bin/xdg-open"
wineboot -u
install_dir='C:\KotoyoseChildTest'
wine "$installer" /S "/D=$install_dir"
installed="$WINEPREFIX/drive_c/KotoyoseChildTest/$version"
test -f "$installed/bin/kotoyose-child-app.exe"
test -f "$installed/bin/kotoyose-child-background.exe"
wine "$installed/bin/kotoyose-child-app.exe" --version | tr -d '\r' | grep -Fx "kotoyose-child-app $version"
uninstaller="$WINEPREFIX/drive_c/KotoyoseChildTest/Uninstall.exe"
test -f "$uninstaller"
wine "$uninstaller" /S "_?=$install_dir"
wineserver -w
test ! -f "$installed/bin/kotoyose-child-app.exe"
# The drive root is never an install target. Wine does not surface the exit code reliably.
wine "$installer" /S '/D=C:\.' || true
wineserver -w
test ! -e "$WINEPREFIX/drive_c/$version"
