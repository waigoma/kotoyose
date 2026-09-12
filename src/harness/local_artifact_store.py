"""Local FS に immutable Artifact を fsync / atomic create で保存する。"""

from __future__ import annotations

import asyncio
import hashlib
import os
import re
import stat
from pathlib import Path
from uuid import uuid4

from .artifact_blob_store import ArtifactBlob, ArtifactMissingError, ArtifactStorageError


class LocalArtifactStore:
    """root を private に固定し、ArtifactRef を filesystem path として解釈しない。"""

    def __init__(self, root: Path):
        if not root.is_absolute():
            raise ValueError("Artifact root must be absolute")
        root.mkdir(mode=0o700, parents=True, exist_ok=True)
        if root.resolve(strict=True) != root or root.stat().st_mode & 0o077:
            raise ValueError("Artifact root must be private and must not contain symlinks")
        self.root = root
        self._root_identity = (root.stat().st_dev, root.stat().st_ino)
        self._identity = hashlib.sha256(f"local_fs:1:{root}".encode()).hexdigest()

    @property
    def identity(self) -> str:
        """管理者が保存 root を差替えた場合、過去の locator を無効とする。"""
        return self._identity

    def _open_root(self, blob: ArtifactBlob) -> int:
        if re.fullmatch(r"[0-9a-f]{64}", blob.key) is None:
            raise ArtifactStorageError("Invalid artifact storage key")
        try:
            fd = os.open(self.root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        except OSError as exc:
            raise ArtifactStorageError("Artifact storage root is unavailable") from exc
        info = os.fstat(fd)
        if (info.st_dev, info.st_ino) != self._root_identity or info.st_mode & 0o077:
            os.close(fd)
            raise ArtifactStorageError("Artifact root identity or permissions changed")
        return fd

    def _read(self, blob: ArtifactBlob) -> bytes:
        root_fd = self._open_root(blob)
        try:
            fd = os.open(blob.key, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=root_fd)
            with os.fdopen(fd, "rb") as stream:
                info = os.fstat(stream.fileno())
                # root は controller 専用。並行 upload の atomic link が残る短時間も同じ bytes を読める。
                if not stat.S_ISREG(info.st_mode) or info.st_size != blob.size:
                    raise ArtifactStorageError("Artifact file identity or size is invalid")
                return blob.verify(stream.read(blob.size + 1))
        finally:
            os.close(root_fd)

    def _put(self, blob: ArtifactBlob, content: bytes) -> None:
        blob.verify(content)
        root_fd = self._open_root(blob)
        temporary = f".upload-{uuid4().hex}"
        try:
            fd = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                         0o600, dir_fd=root_fd)
            with os.fdopen(fd, "wb") as stream:
                stream.write(content)
                stream.flush()
                os.fsync(stream.fileno())
            try:
                os.link(temporary, blob.key, src_dir_fd=root_fd, dst_dir_fd=root_fd,
                        follow_symlinks=False)
            except FileExistsError:
                pass
            os.unlink(temporary, dir_fd=root_fd)
            os.fsync(root_fd)
            self._read(blob)
        finally:
            try:
                os.unlink(temporary, dir_fd=root_fd)
            except FileNotFoundError:
                pass
            os.close(root_fd)

    async def put(self, blob: ArtifactBlob, content: bytes) -> None:
        """並行保存と再送を同じ immutable key に収束させる。"""
        try:
            await asyncio.to_thread(self._put, blob, content)
        except OSError as exc:
            raise ArtifactStorageError("Local artifact could not be saved") from exc

    async def read(self, blob: ArtifactBlob) -> bytes:
        """認可済み metadata に一致する通常ファイルだけを bounded read する。"""
        try:
            return await asyncio.to_thread(self._read, blob)
        except FileNotFoundError as exc:
            raise ArtifactMissingError("Local artifact is missing") from exc
        except OSError as exc:
            raise ArtifactStorageError("Local artifact could not be read") from exc

    def _delete(self, blob: ArtifactBlob) -> None:
        root_fd = self._open_root(blob)
        try:
            os.unlink(blob.key, dir_fd=root_fd)
            os.fsync(root_fd)
        except FileNotFoundError:
            return
        finally:
            os.close(root_fd)

    async def delete(self, blob: ArtifactBlob) -> None:
        """GC 対象を key と root identity で限定して削除する。"""
        try:
            await asyncio.to_thread(self._delete, blob)
        except OSError as exc:
            raise ArtifactStorageError("Local artifact could not be deleted") from exc
