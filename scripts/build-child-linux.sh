#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 0 || $(uname -sm) != 'Linux x86_64' ]]; then
    echo "Usage: $0 (on Linux x64)" >&2
    exit 2
fi

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"
version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["workspace"]["package"]["version"])')
if [[ ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$ ]]; then
    echo "Unsupported package version: $version" >&2
    exit 1
fi
export GIT_OPTIONAL_LOCKS=0 GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
build_id=$(git rev-parse HEAD)
dirty=$(git -c core.fsmonitor=false -c core.excludesFile=/dev/null status --porcelain)
if [[ -n "$dirty" ]]; then build_id+=-dirty-000000000000; fi
export KOTOYOSE_CHILD_BUILD_ID="$build_id"
if ! command -v musl-gcc >/dev/null; then
    echo "musl-gcc is required (Debian/Ubuntu: install musl-tools)." >&2
    exit 1
fi
target=x86_64-unknown-linux-musl
export CC_x86_64_unknown_linux_musl=musl-gcc
cargo=${CARGO:-$HOME/.cargo/bin/cargo}
if [[ ! -x "$cargo" ]]; then
    cargo=${CARGO:-cargo}
fi

mkdir -p dist
stage=$(mktemp -d "$root/dist/.child-linux.XXXXXX")
trap 'rm -rf -- "$stage"' EXIT
folder=kotoyose-child-$version
payload=$stage/$folder
mkdir -p "$payload/bin" "$payload/licenses"

cargo_target="$root/child-app/target"
build=("$cargo" build --locked --release --target "$target" --target-dir "$cargo_target" --manifest-path child-app/Cargo.toml --bin kotoyose-child-app)
"${build[@]}"
cp "$cargo_target/$target/release/kotoyose-child-app" "$payload/bin/"
cp LICENSE "$payload/licenses/Kotoyose.txt"
"$cargo" metadata --locked --format-version 1 --filter-platform "$target" --manifest-path child-app/Cargo.toml \
    > "$payload/cargo-metadata.json"
python3 child-app/installer/rust_licenses.py "$payload"
rm -- "$payload/cargo-metadata.json"
install -m 755 child-app/installer/install-linux.sh "$payload/install.sh"

python3 child-app/installer/build_payload.py "$payload" --linux

if [[ -n "$dirty" ]]; then
    build_id=$(python3 child-app/installer/payload_fingerprint.py "$payload" "$build_id" .)
fi
name=$folder-linux-x64.tar.gz
tar --format=ustar --dereference --hard-dereference \
    -czf "$stage/$name" -C "$stage" "$folder"
(cd "$stage" && sha256sum "$name" > "$name.sha256")
python3 child-app/installer/package_metadata.py "$stage" "$name" "$version" "$build_id"
mv -- "$stage/$name" "$stage/$name.sha256" "$stage/$name.json" dist/
ls -lh "dist/$name" "dist/$name.sha256" "dist/$name.json"
