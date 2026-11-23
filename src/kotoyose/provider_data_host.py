"""Atomic host catalog updates from the data directory and the owner console."""

from dataclasses import dataclass
from pathlib import Path
import stat
from threading import RLock

from .config_paths import default_data_dir
from .print_cli_profiles import set_host_data_profiles
from .provider_data import MAX_DOCUMENT, MAX_OFFERS, Declaration, identifier, parse_declaration, validate_catalog
from .provider_data_storage import atomic_write

_lock = RLock()


@dataclass(frozen=True)
class Catalog:
    rows: tuple[Declaration, ...] = ()
    error: str | None = None

    def offers(self):
        return [row.offer() for row in self.rows]


_catalog = Catalog()


def host_catalog() -> Catalog:
    return _catalog


def _directory() -> Path:
    return default_data_dir().absolute() / "provider-declarations"


def _read(directory: Path, *, ignoring: Path | None = None):
    if directory.is_symlink():
        raise ValueError("provider declaration directory must not be a symlink")
    if not directory.is_dir():
        return []
    rows = []
    for path in sorted(directory.glob("*.json")):
        if path == ignoring:
            continue
        if len(rows) >= MAX_OFFERS:
            raise ValueError("too many provider declarations")
        try:
            if not stat.S_ISREG(path.lstat().st_mode):
                raise ValueError("expected a regular file")
            with path.open("rb") as source:
                rows.append(parse_declaration(source.read(MAX_DOCUMENT + 1)))
        except (OSError, ValueError) as exc:
            raise ValueError(f"{path.name}: {exc}") from exc
    return rows


def _publish(rows):
    global _catalog
    set_host_data_profiles(tuple(row.profile() for row in rows))
    _catalog = Catalog(rows)
    return _catalog


def reload_catalog() -> Catalog:
    global _catalog
    with _lock:
        try:
            return _publish(validate_catalog(_read(_directory())))
        except (OSError, ValueError) as exc:
            _catalog = Catalog(_catalog.rows, str(exc))
            return _catalog


def upload_declaration(raw: bytes) -> Catalog:
    row = parse_declaration(raw)
    with _lock:
        directory = _directory()
        path = directory / f"{row.id}.json"
        rows = validate_catalog((*_read(directory, ignoring=path), row))
        directory.mkdir(parents=True, exist_ok=True)
        atomic_write(path, raw)
        return _publish(rows)


def remove_declaration(provider: str) -> Catalog:
    identifier(provider)
    with _lock:
        directory = _directory()
        path = directory / f"{provider}.json"
        if not path.exists():
            # Files added by the operator may have a different basename.
            for candidate in directory.glob("*.json"):
                if candidate.is_file() and not candidate.is_symlink():
                    with candidate.open("rb") as source:
                        try:
                            row = parse_declaration(source.read(MAX_DOCUMENT + 1))
                        except ValueError:
                            continue
                    if row.id == provider:
                        path = candidate
                        break
        rows = validate_catalog(_read(directory, ignoring=path))
        path.unlink()
        return _publish(rows)
