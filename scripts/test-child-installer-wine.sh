#!/usr/bin/env bash
set -euo pipefail
[[ $# == 1 && -f $1 ]] || { echo "Usage: $0 path/to/KotoyoseChild-Setup-<version>.exe" >&2; exit 2; }
installer=$(realpath -- "$1")
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
version=$(python3 -c 'import sys,tomllib; print(tomllib.load(open(sys.argv[1], "rb"))["workspace"]["package"]["version"])' "$root/Cargo.toml")
scratch=$(mktemp -d)
trap 'WINEPREFIX="$scratch/prefix" wineserver -k || true; rm -rf -- "$scratch"' EXIT
export WINEPREFIX="$scratch/prefix" WINEDEBUG=-all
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
