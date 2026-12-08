#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"
stage_only=false
if [[ ${1:-} == --stage-only && $# == 1 ]]; then
    stage_only=true
elif [[ $# != 0 ]]; then
    echo "Usage: $0 [--stage-only]" >&2
    exit 2
fi

version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["workspace"]["package"]["version"])')
if [[ ! "$version" =~ ^([0-9]+\.[0-9]+\.[0-9]+)(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$ ]]; then
    echo "Unsupported installer version: $version" >&2
    exit 1
fi
file_version=${BASH_REMATCH[1]}.0
export GIT_OPTIONAL_LOCKS=0 GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
build_id=$(git rev-parse HEAD)
dirty=$(git -c core.fsmonitor=false -c core.excludesFile=/dev/null status --porcelain)
if [[ -n "$dirty" ]]; then build_id+=-dirty-000000000000; fi
export KOTOYOSE_CHILD_BUILD_ID="$build_id"
target=x86_64-pc-windows-gnu
cargo=${CARGO:-$HOME/.cargo/bin/cargo}
if [[ ! -x "$cargo" ]]; then
    cargo=${CARGO:-cargo}
fi

mkdir -p dist
stage=$(mktemp -d "$root/dist/.child-installer.XXXXXX")
keep_stage=false
trap 'if ! $keep_stage; then rm -rf -- "$stage"; fi' EXIT

cargo_target="$root/child-app/target"
build=("$cargo" build --locked --release --target "$target" --target-dir "$cargo_target" -p kotoyose-child-app)
"${build[@]}"
mkdir -p "$stage/bin" "$stage/licenses"
cp "$cargo_target/$target/release/"{kotoyose-child-app,kotoyose-child-background}.exe "$stage/bin/"
x86_64-w64-mingw32-gcc -Os -s -Wall -Wextra -Werror -municode \
    child-app/installer/stop_child.c -o "$stage/stop-child.exe" -ladvapi32
cp LICENSE "$stage/licenses/Kotoyose.txt"
"$cargo" metadata --locked --format-version 1 --filter-platform "$target" --manifest-path child-app/Cargo.toml \
    > "$stage/cargo-metadata.json"
python3 child-app/installer/rust_licenses.py "$stage"

: > "$stage/provider-repairs.nsh"

cp child-app/installer/setup.nsi "$stage/setup.nsi"
cp child-app/installer/kotoyose.ico "$stage/kotoyose.ico"
python3 child-app/installer/build_payload.py "$stage"

if [[ -n "$dirty" ]]; then
    build_id=$(python3 child-app/installer/payload_fingerprint.py "$stage" "$build_id" \
        bin licenses stop-child.exe provider-repairs.nsh setup.nsi kotoyose.ico)
fi
if $stage_only; then
    keep_stage=true
    printf 'Installer payload: %s\n' "$stage"
    du -sh "$stage/bin" "$stage/licenses"
    exit 0
fi
if ! command -v makensis >/dev/null; then
    echo 'makensis is required (Ubuntu package: nsis).' >&2
    exit 1
fi

name=KotoyoseChild-Setup-$version.exe
makensis -V2 -INPUTCHARSET UTF8 "-DPAYLOAD=$stage" "-DOUTPUT=$stage/$name" \
    "-DPRODUCT_VERSION=$version" "-DFILE_VERSION=$file_version" "-DBUILD_ID=$build_id" "$stage/setup.nsi"
(cd "$stage" && sha256sum "$name" > "$name.sha256")
python3 child-app/installer/package_metadata.py "$stage" "$name" "$version" "$build_id"
mv -- "$stage/$name" "$stage/$name.sha256" "$stage/$name.json" dist/
ls -lh "dist/$name" "dist/$name.sha256" "dist/$name.json"
