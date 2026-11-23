#!/usr/bin/env bash
set -euo pipefail

if ! command -v wine >/dev/null; then
    echo 'Wine is unavailable; skipping the installer smoke test.'
    exit 0
fi
if [[ $# != 1 ]]; then
    echo "Usage: $0 path/to/KotoyoseChild-Setup-<version>.exe" >&2
    exit 2
fi
if [[ -z ${DISPLAY:-} ]]; then
    exec xvfb-run -a "$0" "$@"
fi

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
exe=$(realpath -- "$1")
name=${exe##*/}
version=${name#KotoyoseChild-Setup-}
version=${version%.exe}
test -f "$exe"
scratch=$(mktemp -d "$root/dist/.child-wine.XXXXXX")
export WINEPREFIX="$scratch/prefix" WINEARCH=win64 WINEDEBUG=-all
export WINEDLLOVERRIDES='mscoree,mshtml='
export HOME="$scratch/home" XDG_CONFIG_HOME="$scratch/home/xdg-config"
unset KOTOYOSE_CHILD_HOME KOTOYOSE_CHILD_PYTHON
mkdir -p "$HOME"
cleanup() {
    wineserver -k || true
    wineserver -w || true
    rm -rf -- "$scratch"
}
trap cleanup EXIT

wine "$exe" /S /NOCLAUDE
shopt -s nullglob
locations=("$WINEPREFIX/drive_c/users/"*/AppData/Local/Programs/Kotoyose\ Child/"$version")
[[ ${#locations[@]} == 1 ]]
installed=${locations[0]}
test -f "$installed/bin/kotoyose-child-background.exe"
test -f "$installed/python/kotoyose-ready"
test -f "$installed/../Uninstall.exe"
wine "$installed/bin/kotoyose-child-app.exe" --version | tr -d '\r' | grep -Fx "kotoyose-child-app $version"
wine "$installed/python/python.exe" -I -c \
    'from importlib.metadata import version; from kotoyose.child_runner import Runner; from kotoyose.child_client import available_adapters; import sys; assert version("kotoyose") == sys.argv[1]; assert not available_adapters(["claude.agent-sdk"])' \
    "$version"
wine reg query 'HKCU\Software\Microsoft\Windows\CurrentVersion\Run' /v KotoyoseChild \
    | grep -F 'kotoyose-child-background.exe'
echo 'Wine installer smoke test passed.'
