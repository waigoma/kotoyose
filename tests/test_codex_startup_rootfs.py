"""Model-free regression for rootfs validation in the real service startup path."""

from types import SimpleNamespace
from unittest.mock import AsyncMock, Mock

import pytest

from harness import config as config_module
from harness import execution_service
from harness.codex_coding_policy import HOST_MODE, LEGACY_MODE
from harness.codex_rootfs import rootfs_digest
from harness.config import HarnessConfig
from harness.execution_resources import NativeExecutionConfig
from harness.execution_service import ExecutionService


def _rootfs(parent, name, *, coding):
    root = parent / name
    root.mkdir(mode=0o755)
    for directory in ("tmp", "home", "runtime", "proc", "dev", "usr", "usr/bin"):
        (root / directory).mkdir(mode=0o755, parents=True, exist_ok=True)
    executables = ["usr/bin/python3"]
    if coding:
        executables += ["bin/sh", "bin/bash", "usr/bin/git", "runtime/codex-resources/bwrap"]
    for relative in executables:
        path = root / relative
        path.parent.mkdir(mode=0o755, parents=True, exist_ok=True)
        path.write_text("fixture only; never executed\n")
        path.chmod(0o755)
    return root


def _profile(root, digest, mode):
    profile = {
        "provider": "codex", "model": "gpt-6-luna",
        "credential_mode": "chatgpt_subscription", "credential_name": "CODEX_CHATGPT_AUTH",
        "codex_auth_file": str(root.parent / "unused-fixture-auth.json"),
        "codex_rootfs": str(root), "codex_rootfs_digest": digest,
    }
    if mode is not None:
        profile["codex_execution_mode"] = mode
    return profile


@pytest.fixture
def startup(tmp_path, monkeypatch):
    """Keep config/resolution/rootfs checks real; replace only external readiness/DB."""
    monkeypatch.setattr(config_module, "_config", HarnessConfig(models={}))
    monkeypatch.setenv("CODEX_STARTUP_TEST_CALLER_TOKEN", "fixture-only")
    binary = tmp_path / "fixture-cli"
    binary.write_text("fixture only; never executed\n")
    binary.chmod(0o755)

    def build(profiles):
        config = NativeExecutionConfig.model_validate({
            "schema_version": "1", "image_id": "sha256:" + "a" * 64,
            "runtime_profiles": {name: {**profile, "cli_binary": str(binary)}
                                 for name, profile in profiles.items()},
            "callers": {"caller": {
                "token_env": "CODEX_STARTUP_TEST_CALLER_TOKEN", "workspace_roots": [str(tmp_path)],
                "isolation_modes": ["sandbox"], "runtime_profiles": list(profiles),
                "provenance": ["trusted", "project"], "max_seconds": 30,
                "max_memory_bytes": 128 * 1024 * 1024, "max_pids": 32, "max_cpus": 1,
                "max_concurrent": 1,
            }},
        })
        lease = SimpleNamespace(fetchval=AsyncMock(return_value=True), execute=AsyncMock())
        store = SimpleNamespace(
            artifact_retention=SimpleNamespace(), workspace_retention=SimpleNamespace(),
            initialize=AsyncMock(), active=AsyncMock(return_value=[]),
            pool=SimpleNamespace(
                acquire=AsyncMock(return_value=lease), release=AsyncMock(), fetch=AsyncMock(return_value=[])
            ),
        )
        worker = SimpleNamespace(probe=AsyncMock(return_value=True), execute=AsyncMock(), stop=AsyncMock())
        service = ExecutionService(config, store, worker)
        monkeypatch.setattr(service.agent_executor.codex_runtime, "launcher_path", binary)
        monkeypatch.setattr(execution_service, "version", Mock(return_value="0.160.0"))
        monkeypatch.setattr(execution_service.shutil, "which", Mock(return_value=str(binary)))
        return service

    return build


async def _assert_ready(service):
    try:
        await service.start()
        assert service._accepting is True
        service.worker.probe.assert_awaited_once()
        service.store.initialize.assert_awaited_once()
        service.store.pool.acquire.assert_awaited_once()
        service.store.active.assert_awaited_once()
        execution_service.version.assert_called_once_with("openai-codex")
        execution_service.shutil.which.assert_called_once_with("bwrap")
        service.worker.execute.assert_not_awaited()
    finally:
        await service.close()
    assert service._accepting is False
    assert service._lease is None
    service.store.pool.release.assert_awaited_once()


async def _assert_rejected(service):
    try:
        with pytest.raises(ValueError, match="invalid_codex_rootfs"):
            await service.start()
        assert service._accepting is False
        assert service._lease is None
        service.worker.probe.assert_not_awaited()
        service.worker.execute.assert_not_awaited()
        service.store.initialize.assert_not_awaited()
        service.store.pool.acquire.assert_not_awaited()
    finally:
        await service.close()


@pytest.mark.parametrize("mode", [None, LEGACY_MODE, HOST_MODE])
async def test_startup_accepts_rootfs_for_its_profile_mode(tmp_path, startup, mode):
    coding = mode == HOST_MODE
    root = _rootfs(tmp_path, "rootfs", coding=coding)
    profile = _profile(root, rootfs_digest(root, coding=coding), mode)
    await _assert_ready(startup({"codex": profile}))


@pytest.mark.parametrize("mode", [None, LEGACY_MODE])
async def test_startup_legacy_mode_rejects_coding_toolchain(tmp_path, startup, mode):
    root = _rootfs(tmp_path, "rootfs", coding=True)
    profile = _profile(root, rootfs_digest(root, coding=True), mode)
    await _assert_rejected(startup({"codex": profile}))


async def test_startup_coding_mode_requires_coding_executables(tmp_path, startup):
    root = _rootfs(tmp_path, "rootfs", coding=False)
    profile = _profile(root, rootfs_digest(root, coding=True), HOST_MODE)
    await _assert_rejected(startup({"codex": profile}))


@pytest.mark.parametrize("mode", [None, LEGACY_MODE, HOST_MODE])
@pytest.mark.parametrize("change", ["digest", "content", "forbidden_path"])
async def test_startup_keeps_digest_and_inventory_checks(tmp_path, startup, mode, change):
    coding = mode == HOST_MODE
    root = _rootfs(tmp_path, "rootfs", coding=coding)
    digest = rootfs_digest(root, coding=coding)
    if change == "digest":
        digest = "0" * 64
    elif change == "content":
        (root / "usr/bin/python3").write_text("changed after approval\n")
    else:
        (root / "home/auth.json").write_text("forbidden fixture content\n")
    await _assert_rejected(startup({"codex": _profile(root, digest, mode)}))


@pytest.mark.parametrize("legacy_coding_tree", [False, True])
async def test_startup_uses_each_profiles_own_mode(tmp_path, startup, legacy_coding_tree):
    coding = _rootfs(tmp_path, "coding", coding=True)
    legacy = _rootfs(tmp_path, "legacy", coding=legacy_coding_tree)
    service = startup({
        "coding": _profile(coding, rootfs_digest(coding, coding=True), HOST_MODE),
        "legacy": _profile(legacy, rootfs_digest(legacy, coding=legacy_coding_tree), LEGACY_MODE),
    })
    if legacy_coding_tree:
        await _assert_rejected(service)
    else:
        await _assert_ready(service)
