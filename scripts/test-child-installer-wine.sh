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

# NSIS requires /D to be last and the path to be passed without literal quotes.
custom='C:\Program Choices\Kotoyose Test'
expected_exe="$custom\\$version\bin\kotoyose-child-background.exe"
install_root="$WINEPREFIX/drive_c/Program Choices/Kotoyose Test"
mkdir -p "$install_root"
touch "$install_root/keep-me.txt"
cp -- "$exe" "$WINEPREFIX/drive_c/kotoyose-setup.exe"
wine cmd.exe /c "start /wait C:\kotoyose-setup.exe /S /D=$custom"
installed="$install_root/$version"
test -f "$installed/bin/kotoyose-child-background.exe"
test -f "$installed/python/kotoyose-ready"
test -f "$install_root/Uninstall.exe"
test -f "$installed/bin/parts/requirements-claude.txt"
test -f "$installed/bin/parts/requirements-codex.txt"
wine "$installed/bin/kotoyose-child-app.exe" --version | tr -d '\r' | grep -Fx "kotoyose-child-app $version"
wine "$installed/python/python.exe" -I -c \
    'from importlib.metadata import version; from importlib.util import find_spec; from kotoyose.child_runner import Runner; import sys; assert version("kotoyose") == sys.argv[1]; assert find_spec("claude_agent_sdk") is None; assert find_spec("openai_codex") is None' \
    "$version"
wine "$installed/python/python.exe" -I -m kotoyose.child_runner --home "$custom" --components availability \
    | python3 -c 'import json, sys; rows = {row["id"]: row for row in json.load(sys.stdin)}; assert rows["claude"]["turns_supported"]; assert rows["codex"]["turns_supported"]; assert not any(row["sdk_importable"] or row["bundled_cli"] for row in rows.values())'
wine reg query 'HKCU\Software\Microsoft\Windows\CurrentVersion\Run' /v KotoyoseChild \
    | grep -F "$expected_exe"
wine reg query 'HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\KotoyoseChild' /v UninstallString \
    | grep -F "$custom\Uninstall.exe"
shortcut=$(find "$WINEPREFIX/drive_c/users" -name 'Kotoyose Child.lnk' -print -quit)
test -n "$shortcut"
python3 - "$shortcut" "$expected_exe" <<'PY'
from pathlib import Path
import sys

raw = Path(sys.argv[1]).read_bytes()
target = sys.argv[2]
assert any(target.encode(codec) in raw for codec in ("ascii", "utf-16le"))
PY

# A previous version directory with Claude metadata must be reinstalled or marked for Repair.
old="$install_root/0.0.1"
mkdir -p "$old/python/Lib/site-packages/claude_agent_sdk-9.9.0.dist-info"
mkdir -p "$old/bin"
: > "$old/bin/kotoyose-child-app.exe"
mkdir -p "$install_root/notes"
echo keep > "$install_root/notes/keep.txt"
wine reg add 'HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\KotoyoseChild' /v DisplayVersion /d 0.0.1 /f
wine cmd.exe /c "start /wait C:\kotoyose-setup.exe /S /D=$custom"
test -f "$installed/python/kotoyose-ready"
test -f "$old/bin/kotoyose-child-app.exe"
if [[ -f "$installed/python/claude.needs-reinstall" ]]; then
    echo 'Upgrade kept Claude for Repair.'
else
    wine "$installed/python/python.exe" -I -c 'from importlib.util import find_spec; assert find_spec("claude_agent_sdk") is not None'
fi

# start /wait under Wine does not surface the installer exit code, so check the files.
wine cmd.exe /c "start /wait C:\kotoyose-setup.exe /S /D=C:\." || true
test ! -e "$WINEPREFIX/drive_c/$version/kotoyose-child.install"
wine cmd.exe /c "start /wait C:\kotoyose-setup.exe /S /D=C:\Program Choices\Somewhere Else" || true
test ! -e "$WINEPREFIX/drive_c/Program Choices/Somewhere Else/$version/bin/kotoyose-child-app.exe"
test -f "$installed/bin/kotoyose-child-background.exe"

wine "$install_root/Uninstall.exe" /S
for (( attempt = 0; attempt < 100; attempt++ )); do
    [[ -d "$installed" ]] || break
    sleep 0.1
done
test ! -d "$installed"
test ! -d "$old"
test -f "$install_root/keep-me.txt"
test -f "$install_root/notes/keep.txt"
wineserver -w
if wine reg query 'HKCU\Software\Microsoft\Windows\CurrentVersion\Run' /v KotoyoseChild >/dev/null 2>&1; then
    echo 'Start at sign-in remained after uninstall.' >&2
    exit 1
fi
echo 'Wine custom-directory installer and uninstall smoke test passed.'
