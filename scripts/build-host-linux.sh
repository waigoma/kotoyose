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
stage=$(mktemp -d "$root/dist/.host-linux.XXXXXX")
trap 'rm -rf -- "$stage"' EXIT
folder=kotoyose-$version
payload=$stage/$folder
mkdir -p "$payload/bin" "$payload/licenses"

cargo_target="$root/target"
"$cargo" build --locked --release --target "$target" --target-dir "$cargo_target" \
    --config profile.release.strip=true -p kotoyose-server -p kotoyose-cli
cp "$cargo_target/$target/release/"{kotoyose-server,kotoyose-cli} "$payload/bin/"
cp config.example.yml .env.example LICENSE infra/systemd/kotoyose.service.example "$payload/"
"$cargo" metadata --locked --format-version 1 --filter-platform "$target" \
    > "$payload/cargo-metadata.json"
python3 child-app/installer/rust_licenses.py "$payload" kotoyose-server kotoyose-cli
rm -- "$payload/cargo-metadata.json"

name=$folder-linux-x64.tar.gz
tar --format=ustar --dereference --hard-dereference \
    -czf "$stage/$name" -C "$stage" "$folder"
(cd "$stage" && sha256sum "$name" > "$name.sha256")
mv -- "$stage/$name" "$stage/$name.sha256" dist/
ls -lh "dist/$name" "dist/$name.sha256"
