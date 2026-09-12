"""実行終了後に workspace から安全に artifact を収集する契約と collector。"""

from __future__ import annotations

import hashlib
import os
import stat
from dataclasses import dataclass
from typing import Literal, Mapping

from pydantic import ConfigDict, Field, field_validator, model_validator

from .execution_contract import ContractModel

MAX_ARTIFACT_BYTES = 32 * 1024 * 1024
MAX_TOTAL_BYTES = 64 * 1024 * 1024
_CHUNK_SIZE = 1024 * 1024


class ArtifactCaptureError(ValueError):
    """artifact 収集の filesystem identity または安全境界に反する要求。"""


class ArtifactSpecEntry(ContractModel):
    """一つの workspace 相対 artifact の収集条件。"""

    model_config = ConfigDict(extra="forbid", frozen=True)

    name: str = Field(min_length=1, max_length=128, pattern=r"^[A-Za-z0-9][A-Za-z0-9_.:-]*$")
    path: str = Field(min_length=1, max_length=4096)
    media_type: Literal[
        "text/plain",
        "application/json",
        "image/png",
        "image/jpeg",
        "image/gif",
        "image/webp",
        "application/zip",
        "video/webm",
        "application/octet-stream",
    ]
    required: bool = False
    max_bytes: int = Field(ge=1, le=MAX_ARTIFACT_BYTES)

    @field_validator("path")
    @classmethod
    def validate_relative_path(cls, value: str) -> str:
        """絶対 path、NUL、dot segment、portable boundary を拒否する。"""
        if "\0" in value or "\\" in value or value.startswith("/"):
            raise ValueError("artifact path must be workspace-relative")
        parts = value.split("/")
        if not parts or any(part in {"", ".", ".."} for part in parts):
            raise ValueError("artifact path contains an unsafe segment")
        return value


class ArtifactCaptureSpec(ContractModel):
    """終端後に保存する artifact の固定仕様。"""

    model_config = ConfigDict(extra="forbid", frozen=True)

    schema_version: Literal["1"]
    kind: Literal["artifact_spec"]
    entries: list[ArtifactSpecEntry] = Field(min_length=1)
    max_total_bytes: int = Field(ge=1, le=MAX_TOTAL_BYTES)

    @model_validator(mode="after")
    def validate_unique_entries(self) -> "ArtifactCaptureSpec":
        """同じ保存先を複数の意味で収集しない。"""
        names = [entry.name for entry in self.entries]
        paths = [entry.path for entry in self.entries]
        if len(names) != len(set(names)):
            raise ValueError("artifact names must be unique")
        if len(paths) != len(set(paths)):
            raise ValueError("artifact paths must be unique")
        return self


@dataclass(frozen=True)
class CapturedArtifact:
    """収集済み artifact の immutable payload。"""

    content: bytes
    media_type: str


@dataclass(frozen=True)
class CaptureManifestEntry:
    """artifact ごとの収集結果。"""

    name: str
    state: Literal["captured", "missing", "error"]
    reason: str | None = None
    digest: str | None = None


@dataclass(frozen=True)
class ArtifactCaptureResult:
    """収集 payload と required 契約の判定結果。"""

    artifacts: Mapping[str, CapturedArtifact]
    manifest: tuple[CaptureManifestEntry, ...]
    contract_valid: bool


def collect_execution_artifacts(
    workspace: str | os.PathLike[str],
    expected_dev: int,
    expected_inode: int,
    spec: ArtifactCaptureSpec,
) -> ArtifactCaptureResult:
    """root fd を基準に artifact を bounded read し、欠落・異常を manifest に残す。

    workspace path の再解決や glob は行わない。required artifact が欠落・異常なら
    `contract_valid=False` とし、呼出元が成功扱いしないようにする。
    """
    if not isinstance(spec, ArtifactCaptureSpec):
        raise ArtifactCaptureError("artifact spec is invalid")
    if not isinstance(expected_dev, int) or not isinstance(expected_inode, int):
        raise ArtifactCaptureError("workspace identity is required")
    root_fd = _open_root(workspace, expected_dev, expected_inode)
    artifacts: dict[str, CapturedArtifact] = {}
    manifest: list[CaptureManifestEntry] = []
    total_bytes = 0
    try:
        for entry in spec.entries:
            remaining = spec.max_total_bytes - total_bytes
            if remaining <= 0:
                manifest.append(
                    CaptureManifestEntry(entry.name, "error", "aggregate byte limit exceeded")
                )
                continue
            try:
                content = _read_entry(root_fd, entry.path, min(entry.max_bytes, remaining))
            except FileNotFoundError:
                state: Literal["missing", "error"] = "missing"
                manifest.append(CaptureManifestEntry(entry.name, state, "artifact is absent"))
                continue
            except (ArtifactCaptureError, OSError) as exc:
                manifest.append(
                    CaptureManifestEntry(entry.name, "error", _safe_reason(exc))
                )
                continue
            digest = hashlib.sha256(content).hexdigest()
            artifacts[entry.name] = CapturedArtifact(content, entry.media_type)
            manifest.append(CaptureManifestEntry(entry.name, "captured", digest=digest))
            total_bytes += len(content)
        _verify_root_identity(root_fd, expected_dev, expected_inode)
    finally:
        os.close(root_fd)
    contract_valid = all(
        item.state == "captured"
        or (item.state == "missing" and not next(entry for entry in spec.entries if entry.name == item.name).required)
        for item in manifest
    )
    return ArtifactCaptureResult(artifacts, tuple(manifest), contract_valid)


def _open_root(workspace: str | os.PathLike[str], expected_dev: int, expected_inode: int) -> int:
    try:
        fd = os.open(
            os.fspath(workspace),
            os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC,
        )
    except OSError as exc:
        raise ArtifactCaptureError("workspace root is not a safe directory") from exc
    try:
        _verify_root_identity(fd, expected_dev, expected_inode)
    except Exception:
        os.close(fd)
        raise
    return fd


def _verify_root_identity(fd: int, expected_dev: int, expected_inode: int) -> None:
    identity = os.fstat(fd)
    if identity.st_dev != expected_dev or identity.st_ino != expected_inode:
        raise ArtifactCaptureError("workspace identity changed")


def _read_entry(root_fd: int, relative_path: str, max_bytes: int) -> bytes:
    parts = relative_path.split("/")
    parent_fd = root_fd
    opened: list[int] = []
    try:
        for component in parts[:-1]:
            parent_fd = os.open(
                component,
                os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC,
                dir_fd=parent_fd,
            )
            opened.append(parent_fd)
        try:
            fd = os.open(
                parts[-1],
                os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK,
                dir_fd=parent_fd,
            )
        except FileNotFoundError:
            raise
        try:
            before = os.fstat(fd)
            if not stat.S_ISREG(before.st_mode):
                raise ArtifactCaptureError("artifact is not a regular file")
            if before.st_nlink != 1:
                raise ArtifactCaptureError("hardlinked artifacts are not allowed")
            if before.st_size > max_bytes:
                raise ArtifactCaptureError("artifact exceeds byte limit")
            chunks: list[bytes] = []
            remaining = max_bytes + 1
            while remaining > 0:
                chunk = os.read(fd, min(_CHUNK_SIZE, remaining))
                if not chunk:
                    break
                chunks.append(chunk)
                remaining -= len(chunk)
            content = b"".join(chunks)
            after = os.fstat(fd)
            if len(content) > max_bytes:
                raise ArtifactCaptureError("artifact exceeds byte limit")
            if (
                before.st_dev != after.st_dev
                or before.st_ino != after.st_ino
                or before.st_size != after.st_size
                or before.st_mtime_ns != after.st_mtime_ns
            ):
                raise ArtifactCaptureError("artifact changed while being read")
            return content
        finally:
            os.close(fd)
    finally:
        for fd in reversed(opened):
            os.close(fd)


def _safe_reason(exc: BaseException) -> str:
    if isinstance(exc, FileNotFoundError):
        return "artifact is absent"
    if isinstance(exc, PermissionError):
        return "artifact permission denied"
    if isinstance(exc, ArtifactCaptureError):
        return str(exc)
    return "artifact could not be captured"
