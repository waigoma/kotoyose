"""Atomic private state files for data provider catalogs and approvals."""

from contextlib import contextmanager
from pathlib import Path
import os
import tempfile


WINDOWS_UNSUPPORTED = (
    "Windows provider declarations cannot be approved or stored until Windows support (C4)"
)


def _require_posix() -> None:
    if os.name != "posix":
        raise ValueError(WINDOWS_UNSUPPORTED)


def atomic_write(path: Path, raw: bytes) -> None:
    with tempfile.NamedTemporaryFile(dir=path.parent, prefix=".provider-", delete=False) as out:
        temporary = Path(out.name)
        try:
            with out:
                out.write(raw)
                out.flush()
                os.fsync(out.fileno())
            temporary.replace(path)
            if os.name == "posix":
                os.chmod(path, 0o600)
                fd = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
                try:
                    os.fsync(fd)
                finally:
                    os.close(fd)
        finally:
            temporary.unlink(missing_ok=True)


def restrict_owner_directory(path: Path) -> None:
    """A child home we own is stored at mode 0700 before approvals are written under it."""
    import stat

    _require_posix()
    path = path.absolute()
    info = path.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid():
        raise ValueError("unsafe provider storage directory")
    if stat.S_IMODE(info.st_mode) != 0o700:
        os.chmod(path, 0o700)


def private_directory(path: Path) -> Path:
    """Require an owner-controlled POSIX path before creating or reading state."""
    import stat

    _require_posix()
    path = path.absolute()
    # The system root can have a mapped UID in a user namespace.
    system_owner = Path(path.anchor).stat().st_uid
    for parent in reversed((path, *path.parents)):
        try:
            info = parent.lstat()
        except FileNotFoundError:
            parent.mkdir(mode=0o700, exist_ok=True)
            info = parent.lstat()
        if (
            not stat.S_ISDIR(info.st_mode) or info.st_uid not in {system_owner, os.getuid()}
            or (info.st_mode & 0o022 and not (
                info.st_uid == system_owner and info.st_mode & stat.S_ISVTX and parent != path
            ))
        ):
            raise ValueError("unsafe provider storage directory")
    if info.st_uid != os.getuid() or stat.S_IMODE(info.st_mode) != 0o700:
        raise ValueError("provider storage directory must have mode 0700")
    return path


def private_read(path: Path, limit: int) -> bytes:
    import stat

    _require_posix()
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as source:
        info = os.fstat(source.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or stat.S_IMODE(info.st_mode) != 0o600:
            raise ValueError("provider storage file must be owner-only")
        data = source.read(limit + 1)
    if len(data) > limit:
        raise ValueError("provider storage file exceeds its size limit")
    return data


@contextmanager
def locked(directory: Path):
    import fcntl

    _require_posix()
    path = private_directory(directory)
    fd = os.open(path / ".lock", os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW | os.O_NONBLOCK, 0o600)
    try:
        import stat

        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or stat.S_IMODE(info.st_mode) != 0o600:
            raise ValueError("unsafe provider lock")
        fcntl.flock(fd, fcntl.LOCK_EX)
        yield path
    finally:
        os.close(fd)
