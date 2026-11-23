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

version=$(python3 -c 'import tomllib; print(tomllib.load(open("pyproject.toml", "rb"))["project"]["version"])')
if [[ ! "$version" =~ ^([0-9]+\.[0-9]+\.[0-9]+)([.-][0-9A-Za-z.]+)?$ ]]; then
    echo "Unsupported installer version: $version" >&2
    exit 1
fi
file_version=${BASH_REMATCH[1]}.0
target=x86_64-pc-windows-gnu
cargo=${CARGO:-$HOME/.cargo/bin/cargo}
if [[ ! -x "$cargo" ]]; then
    cargo=${CARGO:-cargo}
fi

mkdir -p dist
stage=$(mktemp -d "$root/dist/.child-installer.XXXXXX")
keep_stage=false
trap 'if ! $keep_stage; then rm -rf -- "$stage"; fi' EXIT

python_release=20261110
python_archive=cpython-3.13.18%2B20261110-x86_64-pc-windows-msvc-install_only.tar.gz
python_sha256=7e93813bd362c6413f30788b248590e2f169df2d17dcac81aafbcc7a6eeb542c
archive=${CHILD_PYTHON_ARCHIVE:-$stage/python.tar.gz}
if [[ -z ${CHILD_PYTHON_ARCHIVE:-} ]]; then
    curl --fail --silent --show-error --location --retry 3 \
        "https://github.com/astral-sh/python-build-standalone/releases/download/$python_release/$python_archive" \
        --output "$archive"
fi
printf '%s  %s\n' "$python_sha256" "$archive" | sha256sum --check
tar -xzf "$archive" -C "$stage" --exclude='*.pdb' --exclude='*/__pycache__'
test -f "$stage/python/python.exe"

cargo_target="$root/child-app/target"
"$cargo" build --locked --release --target "$target" --target-dir "$cargo_target" --manifest-path child-app/Cargo.toml
mkdir -p "$stage/bin/parts" "$stage/licenses"
cp "$cargo_target/$target/release/"{kotoyose-child-app,kotoyose-child-background}.exe "$stage/bin/"
cp LICENSE "$stage/licenses/Kotoyose.txt"
"$cargo" metadata --locked --format-version 1 --filter-platform "$target" --manifest-path child-app/Cargo.toml \
    > "$stage/cargo-metadata.json"
python3 - "$stage" <<'PY'
import json
from pathlib import Path
import shutil
import sys

stage = Path(sys.argv[1])
metadata = json.loads((stage / 'cargo-metadata.json').read_bytes())
resolved = {node['id']: node['deps'] for node in metadata['resolve']['nodes']}
pending = [metadata['resolve']['root']]
used = set(pending)
while pending:
    for dependency in resolved[pending.pop()]:
        package = dependency['pkg']
        if package not in used and any(kind['kind'] is None for kind in dependency['dep_kinds']):
            used.add(package)
            pending.append(package)
lines = []
for package in metadata['packages']:
    if package['id'] not in used or package['source'] is None:
        continue
    name = f"{package['name']}-{package['version']}"
    lines.append(f"{name}  {package['license'] or package['license_file']}")
    source = Path(package['manifest_path']).parent
    for path in source.iterdir():
        if path.is_file() and path.name.upper().startswith(('LICENSE', 'LICENCE', 'COPYING', 'NOTICE', 'AUTHORS', 'COPYRIGHT')):
            shutil.copyfile(path, stage / 'licenses' / f'{name}-{path.name}')
    if package['license_file']:
        license = source / package['license_file']
        shutil.copyfile(license, stage / 'licenses' / f'{name}-{license.name}')
(stage / 'licenses' / 'Rust-dependencies.txt').write_text('\n'.join(sorted(lines)) + '\n', encoding='utf-8')
PY

uv build --no-config --no-python-downloads --default-index https://pypi.org/simple \
    --wheel --no-create-gitignore --out-dir "$stage/bin/parts"
readarray -t wheels < <(find "$stage/bin/parts" -maxdepth 1 -name 'kotoyose-*.whl' -type f)
[[ ${#wheels[@]} == 1 ]]

# Windows pip evaluates the platform markers and selects a compatible wheel.
python3 - "$stage/bin/parts" <<'PYLOCK'
import json
from pathlib import Path
import re
import subprocess
import sys

parts = Path(sys.argv[1])
providers = json.loads(Path("src/kotoyose/child_components.json").read_bytes())
vendor_packages = {package for provider in providers for package in provider["packages"]}
excluded = {"uvloop", "cursor-sdk"} - vendor_packages


def export(pruned):
    args = ["uv", "export", "--quiet", "--offline", "--no-cache", "--no-config", "--frozen",
            "--no-dev", "--no-emit-project", "--no-header", "--no-annotate"]
    for package in sorted(excluded | pruned):
        args.extend(("--prune", package))
    rows = {}
    for entry in re.split(r"(?m)^(?=\w)", subprocess.check_output(args, text=True)):
        if not entry.strip():
            continue
        name, _, _ = entry.partition("==")
        if not re.fullmatch(r"[a-z0-9-]+", name) or "--hash=sha256:" not in entry or name in rows:
            raise SystemExit(f"Unexpected uv export entry: {entry[:120]}")
        rows[name] = entry
    return rows


base = export(vendor_packages)
(parts / "requirements.txt").write_text("".join(base.values()), encoding="utf-8")
for provider in providers:
    packages = set(provider["packages"])
    provider_runtime = export(vendor_packages - packages)
    # Keep provider-only dependencies with the provider. Shared pins are already in the base.
    provider_only = provider_runtime.keys() - base.keys()
    if not packages <= provider_only:
        raise SystemExit(f'Missing locked packages for {provider["id"]}')
    pins = "".join(entry for name, entry in provider_runtime.items() if name in provider_only)
    (parts / f'requirements-{provider["id"]}.txt').write_text(pins, encoding="utf-8")
PYLOCK

if $stage_only; then
    keep_stage=true
    printf 'Installer payload: %s\n' "$stage"
    du -sh "$stage/bin" "$stage/python" "$stage/licenses"
    exit 0
fi
if ! command -v makensis >/dev/null; then
    echo 'makensis is required (Ubuntu package: nsis).' >&2
    exit 1
fi

name=KotoyoseChild-Setup-$version.exe
makensis -V2 -INPUTCHARSET UTF8 "-DPAYLOAD=$stage" "-DOUTPUT=$stage/$name" \
    "-DPRODUCT_VERSION=$version" "-DFILE_VERSION=$file_version" child-app/installer/setup.nsi
(cd "$stage" && sha256sum "$name" > "$name.sha256")
mv -- "$stage/$name" "$stage/$name.sha256" dist/
ls -lh "dist/$name" "dist/$name.sha256"
