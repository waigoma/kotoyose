"""世代間の Codex runtime artifact 同一性を、再開 admission より内側で検証する。"""

from types import SimpleNamespace

import pytest

from harness.execution_resources import ExecutionError, content_digest
from harness.execution_resume import build_resume_manifest
from harness.runtime.resume import ResumeSupport


@pytest.mark.parametrize("changed", [
    {"codex_rootfs": "/reviewed/runtime-b"},
    {"codex_rootfs_digest": "b" * 64},
    {"codex_rootfs": "/reviewed/runtime-b", "codex_rootfs_digest": "b" * 64},
    {"codex_rootfs": None, "codex_rootfs_digest": None},
    {"codex_auth_file": "/host/different-auth.json"},
    {"codex_auth_identity": "b" * 64},
])
def test_durable_resume_rejects_changed_codex_artifact_identity(changed):
    old = {"kind": "agent", "provider": "codex", "codex_rootfs": "/reviewed/runtime-a",
           "codex_rootfs_digest": "a" * 64}
    previous = {"snapshot": old, "request": {"caller_run_ref": "run"},
                "workspace_id": "workspace", "generation": 0}
    request = SimpleNamespace(execution=SimpleNamespace(kind="agent", caller_run_ref="run"),
                              predecessor_snapshot_digest=content_digest(old))
    snapshot = {**old, **changed, "workspace_id": "workspace", "generation": 1}
    with pytest.raises(ExecutionError) as caught:
        build_resume_manifest("caller", previous, [], request, snapshot,
                              ResumeSupport(modes=("durable_state",), reason="fixture"))
    assert (caught.value.code, caught.value.status, caught.value.reason_code) == (
        "resume_unsafe", 409, "runtime_mismatch")
