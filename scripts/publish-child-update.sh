#!/usr/bin/env bash
set -euo pipefail
allow_dirty=false
if [[ ${1:-} == --allow-dirty ]]; then allow_dirty=true; shift; fi
if [[ $# == 2 && $2 == --allow-dirty ]]; then allow_dirty=true; set -- "$1"; fi
[[ $# == 1 && $1 != --* ]] || { echo "Usage: $0 [--allow-dirty] <dist dir>" >&2; exit 2; }
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
python3 - "$root" "$1" "$allow_dirty" <<'PY'
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sys
import tempfile
import tomllib

root, dist, allow_dirty = Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3] == 'true'
version = tomllib.loads((root / 'Cargo.toml').read_text())['workspace']['package']['version']
destination = Path(os.environ.get('KOTOYOSE_CHILD_UPDATES_DIR') or Path.home() / '.local/share/kotoyose/child-updates')
packages = [('windows-x64', f'KotoyoseChild-Setup-{version}.exe')]
packages += [(platform, f'kotoyose-child-{version}-{platform}.tar.gz') for platform in ('linux-x64', 'linux-arm64')]
validated = []
for platform, name in packages:
    package = dist / name
    if not package.exists():
        continue
    if package.is_symlink() or not package.is_file():
        raise SystemExit(f'Expected regular package: {name}')
    offer = json.loads(package.with_name(name + '.json').read_text())
    build = offer.get('build_id', '')
    if (set(offer) != {'version', 'build_id', 'sha256', 'size'}
        or offer['version'] != version
        or not re.fullmatch(r'[0-9a-f]{40}(?:-dirty-[0-9a-f]{12})?', build)
        or ('-dirty-' in build and not allow_dirty)):
        raise SystemExit(f'Invalid offer or unapproved dirty build: {name}')
    data = package.read_bytes()
    digest = hashlib.sha256(data).hexdigest()
    if not 0 < len(data) <= 64 * 1024 * 1024 or offer['size'] != len(data) or offer['sha256'] != digest:
        raise SystemExit(f'Package verification failed: {name}')
    validated.append((platform, name, offer, data))
if not validated:
    raise SystemExit('No matching child packages found')
for platform, name, offer, data in validated:
    parent = destination / platform
    parent.mkdir(parents=True, exist_ok=True)
    snapshot = Path(tempfile.mkdtemp(prefix='.release-', dir=parent))
    try:
        (snapshot / name).write_bytes(data)
        (snapshot / 'offer.json').write_text(json.dumps(offer) + '\n')
        link = parent / (snapshot.name + '-current')
        try:
            link.symlink_to(snapshot.name)
            os.replace(link, parent / 'current')
        finally:
            link.unlink(missing_ok=True)
    except BaseException:
        shutil.rmtree(snapshot)
        raise
    print(f'Published {name} ({offer["build_id"]}) in {parent}')
PY
