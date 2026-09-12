"""Postgres に Attempt、workspace writer、event、artifact を原子的に保存する。"""

from __future__ import annotations

import hashlib
import json
from pathlib import Path
from typing import Mapping, Sequence
from uuid import uuid4

import asyncpg

from .execution_resources import ExecutionError, Resource, canonical_json, content_digest, RESOURCE_ADAPTER
from .execution_artifacts import CapturedArtifact
from .artifact_blob_store import ArtifactBlob, ArtifactBlobRegistry, ArtifactStorageError


_SCHEMA = """
CREATE TABLE IF NOT EXISTS harness.execution_cancellations (
    principal text NOT NULL, idempotency_key text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (principal, idempotency_key)
);
CREATE TABLE IF NOT EXISTS harness.execution_resources (
    principal text NOT NULL, ref text NOT NULL, payload jsonb NOT NULL,
    revoked_at timestamptz, created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (principal, ref)
);
CREATE UNIQUE INDEX IF NOT EXISTS execution_grant_version_identity
    ON harness.execution_resources(principal,(payload->>'grant_id'),(payload->>'version'))
    WHERE payload->>'kind'='grant';
CREATE TABLE IF NOT EXISTS harness.execution_workspaces (
    id text PRIMARY KEY, principal text NOT NULL, caller_ref text NOT NULL,
    path text NOT NULL UNIQUE, device bigint NOT NULL, inode bigint NOT NULL,
    generation bigint NOT NULL DEFAULT 0, writer_attempt text,
    UNIQUE (principal, caller_ref)
);
CREATE TABLE IF NOT EXISTS harness.execution_attempts (
    id text PRIMARY KEY, principal text NOT NULL, idempotency_key text NOT NULL,
    request_digest text NOT NULL, request jsonb NOT NULL, snapshot jsonb NOT NULL,
    workspace_id text NOT NULL REFERENCES harness.execution_workspaces(id),
    generation bigint NOT NULL, status text NOT NULL, reason text,
    stop_confirmation text NOT NULL DEFAULT 'unconfirmed',
    side_effect_resolution text NOT NULL DEFAULT 'unresolved',
    exit_code integer, sequence bigint NOT NULL DEFAULT 0,
    usage jsonb NOT NULL DEFAULT '{"source":"unknown","cost":null,"input_tokens":null,"output_tokens":null}',
    artifact_manifest jsonb NOT NULL DEFAULT '[]',
    created_at timestamptz NOT NULL DEFAULT now(), finished_at timestamptz,
    UNIQUE (principal, idempotency_key)
);
ALTER TABLE harness.execution_attempts ADD COLUMN IF NOT EXISTS usage jsonb NOT NULL
    DEFAULT '{"source":"unknown","cost":null,"input_tokens":null,"output_tokens":null}';
ALTER TABLE harness.execution_attempts ADD COLUMN IF NOT EXISTS artifact_manifest jsonb NOT NULL DEFAULT '[]';
CREATE TABLE IF NOT EXISTS harness.execution_events (
    attempt_id text NOT NULL REFERENCES harness.execution_attempts(id),
    sequence bigint NOT NULL, type text NOT NULL, payload jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (attempt_id, sequence)
);
CREATE TABLE IF NOT EXISTS harness.execution_artifacts (
    ref text PRIMARY KEY, attempt_id text NOT NULL REFERENCES harness.execution_attempts(id),
    name text NOT NULL, digest text NOT NULL, content bytea NOT NULL,
    media_type text NOT NULL, created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (attempt_id, name)
);
ALTER TABLE harness.execution_artifacts ALTER COLUMN content DROP NOT NULL;
ALTER TABLE harness.execution_artifacts ADD COLUMN IF NOT EXISTS storage_backend text NOT NULL DEFAULT 'postgres';
ALTER TABLE harness.execution_artifacts ADD COLUMN IF NOT EXISTS storage_identity text;
ALTER TABLE harness.execution_artifacts ADD COLUMN IF NOT EXISTS storage_key text;
ALTER TABLE harness.execution_artifacts ADD COLUMN IF NOT EXISTS byte_size bigint;
CREATE TABLE IF NOT EXISTS harness.execution_operations (
    id text PRIMARY KEY, attempt_id text NOT NULL REFERENCES harness.execution_attempts(id),
    kind text NOT NULL, state text NOT NULL, result jsonb,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now()
);
"""


def _decoded(row: asyncpg.Record) -> dict:
    result = dict(row)
    for key in ("request", "snapshot", "payload", "result", "usage", "artifact_manifest"):
        if isinstance(result.get(key), str):
            result[key] = json.loads(result[key])
    return result


class ExecutionStore:
    """No-op fallback を持たない実行台帳。全書き込みは caller と世代で限定する。"""

    def __init__(self, pool: asyncpg.Pool, artifacts: ArtifactBlobRegistry | None = None):
        self.pool = pool
        self.artifact_storage = artifacts or ArtifactBlobRegistry("postgres", {})

    async def initialize(self) -> None:
        """既存 harness schema に独立した実行台帳を追加する。"""
        await self.pool.execute(_SCHEMA)

    async def put_resource(self, principal: str, resource: Resource) -> str:
        """同内容は同じ ref に収束し、保存済み内容や取消状態を上書きしない。"""
        payload = resource.model_dump(mode="json")
        ref = "resource:sha256:" + content_digest(payload)
        inserted = await self.pool.fetchval(
            "INSERT INTO harness.execution_resources(principal,ref,payload) VALUES($1,$2,$3::jsonb) "
            "ON CONFLICT DO NOTHING RETURNING ref", principal, ref, canonical_json(payload),
        )
        if inserted is None and not await self.pool.fetchval(
            "SELECT EXISTS(SELECT 1 FROM harness.execution_resources WHERE principal=$1 AND ref=$2)", principal, ref,
        ):
            raise ExecutionError("request_conflict", "Grant version already has different immutable content", 409)
        return ref

    async def resource(self, principal: str, ref: str) -> Resource:
        """他 principal の ref や取消済み Grant を解決しない。"""
        row = await self.pool.fetchrow(
            "SELECT payload,revoked_at FROM harness.execution_resources WHERE principal=$1 AND ref=$2",
            principal, ref,
        )
        if row is None:
            raise ExecutionError("invalid_request", "Unknown resource reference", 404)
        if row["revoked_at"] is not None:
            raise ExecutionError("permission_denied", "Resource was revoked", 403)
        return RESOURCE_ADAPTER.validate_json(row["payload"])

    async def revoke_grant(self, principal: str, ref: str) -> list[str]:
        """取消記録と対象 Attempt の取消要求を一つの transaction に保存する。"""
        async with self.pool.acquire() as conn, conn.transaction():
            changed = await conn.fetchval(
                "UPDATE harness.execution_resources SET revoked_at=COALESCE(revoked_at,now()) "
                "WHERE principal=$1 AND ref=$2 AND payload->>'kind'='grant' RETURNING ref", principal, ref,
            )
            if changed is None:
                raise ExecutionError("invalid_request", "Unknown grant", 404)
            rows = await conn.fetch(
                "SELECT id FROM harness.execution_attempts WHERE principal=$1 "
                "AND request->>'execution_grant_ref'=$2 AND finished_at IS NULL FOR UPDATE", principal, ref,
            )
            for row in rows:
                await self._cancel(conn, row["id"], "policy_revoked")
        return [row["id"] for row in rows]

    async def register_workspace(self, principal: str, caller_ref: str, path: Path) -> dict:
        """同じ実体・親子ディレクトリを二重の可変 workspace に登録しない。"""
        info = path.stat()
        async with self.pool.acquire() as conn, conn.transaction():
            await conn.execute("SELECT pg_advisory_xact_lock(hashtextextended('ahs-workspaces',0))")
            prior = await conn.fetchrow(
                "SELECT * FROM harness.execution_workspaces WHERE principal=$1 AND caller_ref=$2",
                principal, caller_ref,
            )
            if prior is not None:
                if (prior["path"], prior["device"], prior["inode"]) != (str(path), info.st_dev, info.st_ino):
                    raise ExecutionError("request_conflict", "Workspace registration changed", 409)
                return _decoded(prior)
            overlaps = await conn.fetchval(
                "SELECT EXISTS(SELECT 1 FROM harness.execution_workspaces WHERE path=$1 "
                "OR starts_with(path,$1||'/') OR starts_with($1,path||'/') "
                "OR (device=$2 AND inode=$3))", str(path), info.st_dev, info.st_ino,
            )
            if overlaps:
                raise ExecutionError("request_conflict", "Workspace overlaps an existing registration", 409)
            row = await conn.fetchrow(
                "INSERT INTO harness.execution_workspaces(id,principal,caller_ref,path,device,inode) "
                "VALUES($1,$2,$3,$4,$5,$6) RETURNING *",
                str(uuid4()), principal, caller_ref, str(path), info.st_dev, info.st_ino,
            )
            return _decoded(row)

    async def workspace(self, principal: str, ref: str) -> dict:
        """Workspace ref の世代と所有を照合する。writer の獲得は admission で行う。"""
        try:
            prefix, workspace_id, generation = ref.split(":")
            if prefix != "workspace":
                raise ValueError()
            generation_number = int(generation)
        except ValueError as exc:
            raise ExecutionError("invalid_request", "Invalid workspace reference") from exc
        row = await self.pool.fetchrow(
            "SELECT * FROM harness.execution_workspaces WHERE id=$1 AND principal=$2",
            workspace_id, principal,
        )
        if row is None:
            raise ExecutionError("invalid_request", "Unknown workspace", 404)
        if row["generation"] != generation_number:
            raise ExecutionError("request_conflict", "Workspace generation is stale", 409)
        return _decoded(row)

    async def replay(self, principal: str, key: str, digest: str) -> dict | None:
        """期限切れや終端後でも、既に受理した同一 dispatch の受理証を返す。"""
        row = await self.pool.fetchrow(
            "SELECT * FROM harness.execution_attempts WHERE principal=$1 AND idempotency_key=$2",
            principal, key,
        )
        if row is not None and row["request_digest"] != digest:
            raise ExecutionError("request_conflict", "Idempotency key has a different request", 409)
        return _decoded(row) if row is not None else None

    async def admit(self, principal: str, request: dict, snapshot: dict, max_concurrent: int) -> tuple[dict, bool]:
        """排他・取消・期限を再照合し、dispatch intent と最初の event を同時に保存する。"""
        digest = content_digest(request)
        async with self.pool.acquire() as conn, conn.transaction():
            # principal 単位で予約数と key を直列化し、別 workspace の過剰 admission も防ぐ。
            await conn.execute("SELECT pg_advisory_xact_lock(hashtextextended($1,0))", "ahs-caller:" + principal)
            prior = await conn.fetchrow(
                "SELECT * FROM harness.execution_attempts WHERE principal=$1 AND idempotency_key=$2",
                principal, request["idempotency_key"],
            )
            if prior is not None:
                if prior["request_digest"] != digest:
                    raise ExecutionError("request_conflict", "Idempotency key has a different request", 409)
                return _decoded(prior), False
            if await conn.fetchval(
                "SELECT EXISTS(SELECT 1 FROM harness.execution_cancellations "
                "WHERE principal=$1 AND idempotency_key=$2)", principal, request["idempotency_key"],
            ):
                raise ExecutionError("request_conflict", "Dispatch admission was cancelled", 409)
            grant = await conn.fetchrow(
                "SELECT revoked_at,(payload->>'expires_at')::timestamptz > now() AS valid "
                "FROM harness.execution_resources WHERE principal=$1 AND ref=$2 FOR UPDATE",
                principal, request["execution_grant_ref"],
            )
            if grant is None or grant["revoked_at"] is not None or not grant["valid"]:
                raise ExecutionError("permission_denied", "Grant is no longer valid", 403)
            workspace = await conn.fetchrow(
                "SELECT * FROM harness.execution_workspaces WHERE id=$1 AND principal=$2 FOR UPDATE",
                snapshot["workspace_id"], principal,
            )
            if workspace is None or workspace["generation"] != snapshot["generation"] or workspace["writer_attempt"]:
                raise ExecutionError("request_conflict", "Workspace writer or generation changed", 409)
            active = await conn.fetchval(
                "SELECT count(*) FROM harness.execution_attempts WHERE principal=$1 "
                "AND (finished_at IS NULL OR stop_confirmation='unconfirmed')", principal,
            )
            if active >= max_concurrent:
                raise ExecutionError("request_conflict", "Caller concurrency reservation is full", 409)
            attempt_id = str(uuid4())
            await conn.execute(
                "INSERT INTO harness.execution_attempts(id,principal,idempotency_key,request_digest,request,"
                "snapshot,workspace_id,generation,status) VALUES($1,$2,$3,$4,$5::jsonb,$6::jsonb,$7,$8,'dispatched')",
                attempt_id, principal, request["idempotency_key"], digest, canonical_json(request),
                canonical_json(snapshot), workspace["id"], workspace["generation"],
            )
            await conn.execute(
                "UPDATE harness.execution_workspaces SET writer_attempt=$2 WHERE id=$1",
                workspace["id"], attempt_id,
            )
            await conn.execute(
                "INSERT INTO harness.execution_operations(id,attempt_id,kind,state) VALUES($1,$2,'local_execution','prepared')",
                "execution:" + attempt_id, attempt_id,
            )
            await self._event(conn, attempt_id, "dispatched", {"workspace_ref": request["workspace_ref"]})
            row = await conn.fetchrow("SELECT * FROM harness.execution_attempts WHERE id=$1", attempt_id)
            return _decoded(row), True

    async def cancel_dispatch(self, principal: str, key: str) -> str | None:
        """同じ admission lock 内で取消を保存し、遅延 POST の新規実行を防ぐ。"""
        async with self.pool.acquire() as conn, conn.transaction():
            await conn.execute(
                "SELECT pg_advisory_xact_lock(hashtextextended($1,0))", "ahs-caller:" + principal,
            )
            await conn.execute(
                "INSERT INTO harness.execution_cancellations(principal,idempotency_key) "
                "VALUES($1,$2) ON CONFLICT DO NOTHING", principal, key,
            )
            row = await conn.fetchrow(
                "SELECT id FROM harness.execution_attempts WHERE principal=$1 AND idempotency_key=$2 FOR UPDATE",
                principal, key,
            )
            if row is None:
                return None
            await self._cancel(conn, row["id"], "user_cancelled")
            return row["id"]

    async def attempt(self, principal: str, attempt_id: str) -> dict:
        """所有者だけに Attempt と不変 artifact の metadata を返す。"""
        row = await self.pool.fetchrow(
            "SELECT * FROM harness.execution_attempts WHERE principal=$1 AND id=$2", principal, attempt_id,
        )
        if row is None:
            raise ExecutionError("invalid_request", "Unknown attempt", 404)
        result = _decoded(row)
        result["artifacts"] = [dict(item) for item in await self.pool.fetch(
            "SELECT ref,name,digest,COALESCE(byte_size,octet_length(content)) AS size,media_type "
            "FROM harness.execution_artifacts WHERE attempt_id=$1",
            attempt_id,
        )]
        return result

    async def active(self) -> list[dict]:
        """起動時に実行中または停止未確認の実体を照合する。"""
        rows = await self.pool.fetch(
            "SELECT * FROM harness.execution_attempts WHERE finished_at IS NULL OR stop_confirmation='unconfirmed'",
        )
        return [_decoded(row) for row in rows]

    async def mark_running(self, attempt_id: str) -> bool:
        """開始済みを確定する前に cancel と writer 世代を再確認する。"""
        async with self.pool.acquire() as conn, conn.transaction():
            row = await conn.fetchrow(
                "SELECT a.* FROM harness.execution_attempts a JOIN harness.execution_workspaces w ON w.id=a.workspace_id "
                "WHERE a.id=$1 AND a.status='dispatched' AND a.generation=w.generation AND w.writer_attempt=a.id FOR UPDATE OF a", attempt_id,
            )
            if row is None:
                return False
            await conn.execute("UPDATE harness.execution_attempts SET status='running' WHERE id=$1", attempt_id)
            await conn.execute(
                "UPDATE harness.execution_operations SET state='sent',updated_at=now() WHERE attempt_id=$1", attempt_id,
            )
            await self._event(conn, attempt_id, "running", {})
            return True

    async def cancel(self, principal: str, attempt_id: str, reason: str = "user_cancelled") -> None:
        """取消要求を保存する。terminal 記録を停止確認に読み替えない。"""
        async with self.pool.acquire() as conn, conn.transaction():
            row = await conn.fetchrow(
                "SELECT id,finished_at FROM harness.execution_attempts WHERE id=$1 AND principal=$2 FOR UPDATE", attempt_id, principal,
            )
            if row is None:
                raise ExecutionError("invalid_request", "Unknown attempt", 404)
            if row["finished_at"] is None:
                await self._cancel(conn, attempt_id, reason)

    async def _cancel(self, conn: asyncpg.Connection, attempt_id: str, reason: str) -> None:
        changed = await conn.fetchval(
            "UPDATE harness.execution_attempts SET status='cancelling',reason=$2 WHERE id=$1 "
            "AND finished_at IS NULL AND status!='cancelling' RETURNING id", attempt_id, reason,
        )
        if changed:
            await self._event(conn, attempt_id, "cancelling", {"reason": reason})

    async def append_event(self, attempt_id: str, event_type: str, payload: dict) -> None:
        """Warning や progress を terminal 前にだけ追記する。"""
        async with self.pool.acquire() as conn, conn.transaction():
            row = await conn.fetchrow("SELECT finished_at FROM harness.execution_attempts WHERE id=$1 FOR UPDATE", attempt_id)
            if row is not None and row["finished_at"] is None:
                await self._event(conn, attempt_id, event_type, payload)

    async def prepare_operation(self, attempt_id: str, kind: str) -> str:
        """Agent tool / provider の起動 intent を、取消・世代照合の後に保存する。"""
        async with self.pool.acquire() as conn, conn.transaction():
            initial = await conn.fetchrow("SELECT * FROM harness.execution_attempts WHERE id=$1", attempt_id)
            if initial is None:
                raise ExecutionError("invalid_request", "Unknown attempt", 404)
            request = json.loads(initial["request"])
            grant = await conn.fetchrow(
                "SELECT revoked_at,(payload->>'expires_at')::timestamptz > now() AS valid "
                "FROM harness.execution_resources WHERE principal=$1 AND ref=$2 FOR UPDATE",
                initial["principal"], request["execution_grant_ref"],
            )
            row = await conn.fetchrow(
                "SELECT a.* FROM harness.execution_attempts a JOIN harness.execution_workspaces w ON w.id=a.workspace_id "
                "WHERE a.id=$1 AND w.generation=a.generation AND w.writer_attempt=a.id FOR UPDATE OF a", attempt_id,
            )
            if row is None or row["status"] != "running" or grant is None or grant["revoked_at"] or not grant["valid"]:
                raise ExecutionError("permission_denied", "Attempt no longer admits operations", 403)
            if await conn.fetchval(
                "SELECT EXISTS(SELECT 1 FROM harness.execution_operations WHERE attempt_id=$1 AND state='unknown')", attempt_id,
            ):
                raise ExecutionError("request_conflict", "Prior operation has an unresolved outcome", 409)
            operation_id = str(uuid4())
            await conn.execute(
                "INSERT INTO harness.execution_operations(id,attempt_id,kind,state) VALUES($1,$2,$3,'prepared')",
                operation_id, attempt_id, kind,
            )
            await self._event(conn, attempt_id, "operation_prepared", {"operation_id": operation_id, "kind": kind})
            return operation_id

    async def record_process(self, operation_id: str, identity: dict) -> None:
        """Provider に task を送る前に、停止照合できる process identity を記録する。"""
        await self.pool.execute(
            "UPDATE harness.execution_operations SET state='sent',result=$2::jsonb,updated_at=now() "
            "WHERE id=$1 AND kind='provider_process' AND state='prepared'", operation_id, canonical_json(identity),
        )

    async def resolve_operation(self, operation_id: str, stop: str) -> None:
        """操作の停止確認を記録し、unknown のまま次の tool が始まることを防ぐ。"""
        await self.pool.execute(
            "UPDATE harness.execution_operations SET state=$2,updated_at=now() WHERE id=$1",
            operation_id, "confirmed" if stop == "confirmed" else "unknown",
        )

    async def operations(self, attempt_id: str) -> list[dict]:
        """復旧処理が実体を照合するための controller-issued 操作一覧を返す。"""
        return [_decoded(row) for row in await self.pool.fetch(
            "SELECT * FROM harness.execution_operations WHERE attempt_id=$1 ORDER BY created_at,id", attempt_id,
        )]

    async def finish(
        self,
        attempt_id: str,
        status: str,
        reason: str,
        stop: str,
        exit_code: int | None,
        artifacts: Mapping[str, bytes | CapturedArtifact],
        usage: dict | None = None,
        artifact_manifest: Sequence[dict] = (),
    ) -> None:
        """Evidence 保存・停止確認・writer 解放・終端 event の部分確定を防ぐ。"""
        async with self.pool.acquire() as conn, conn.transaction():
            row = await conn.fetchrow("SELECT * FROM harness.execution_attempts WHERE id=$1 FOR UPDATE", attempt_id)
            if row is None or row["finished_at"] is not None:
                return
            if row["status"] == "cancelling" and row["reason"] == "coordinator_restarted":
                status, reason = "worker_lost", row["reason"]
            elif row["status"] == "cancelling" and stop == "confirmed":
                status, reason = "cancelled", row["reason"]
            for name, value in artifacts.items():
                if isinstance(value, CapturedArtifact):
                    content, media_type = value.content, value.media_type
                else:
                    content, media_type = value, "text/plain; charset=utf-8"
                digest = hashlib.sha256(content).hexdigest()
                ref = f"artifact:{attempt_id}:{name}:{digest}"
                blob = ArtifactBlob.from_content(ref, content, media_type)
                backend_name = self.artifact_storage.default
                identity = None
                stored_content = content
                if backend_name != "postgres":
                    backend = self.artifact_storage.resolve(backend_name)
                    # 外部保存は rollback できない。immutable key の孤児は許容し、read-back 前の成功確定は許さない。
                    await backend.put(blob, content)
                    identity, stored_content = backend.identity, None
                await conn.execute(
                    "INSERT INTO harness.execution_artifacts(ref,attempt_id,name,digest,content,media_type,"
                    "storage_backend,storage_identity,storage_key,byte_size) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
                    ref, attempt_id, name, digest, stored_content, media_type,
                    backend_name, identity, blob.key if identity else None, blob.size,
                )
            resolution = "resolved" if stop == "confirmed" else "unresolved"
            await conn.execute(
                "UPDATE harness.execution_attempts SET status=$2,reason=$3,stop_confirmation=$4,"
                "side_effect_resolution=$5,exit_code=$6,artifact_manifest=$7::jsonb,finished_at=now() WHERE id=$1",
                attempt_id, status, reason, stop, resolution, exit_code,
                canonical_json(list(artifact_manifest)),
            )
            if usage is not None:
                await conn.execute("UPDATE harness.execution_attempts SET usage=$2::jsonb WHERE id=$1", attempt_id, canonical_json(usage))
            await conn.execute(
                "UPDATE harness.execution_operations SET state=$2,result=$3::jsonb,updated_at=now() "
                "WHERE attempt_id=$1 AND kind='local_execution'",
                attempt_id, "confirmed" if stop == "confirmed" else "unknown", canonical_json({"status": status, "exit_code": exit_code}),
            )
            if stop == "confirmed":
                await conn.execute(
                    "UPDATE harness.execution_workspaces SET writer_attempt=NULL,generation=generation+1 "
                    "WHERE id=$1 AND writer_attempt=$2 AND generation=$3", row["workspace_id"], attempt_id, row["generation"],
                )
            await self._event(conn, attempt_id, status, {
                "stop_confirmation": stop, "side_effect_resolution": resolution, "exit_code": exit_code,
                "reason": reason,
                "artifact_manifest": list(artifact_manifest),
                "previous_workspace_ref": json.loads(row["request"])["workspace_ref"],
                "workspace_ref": f"workspace:{row['workspace_id']}:{row['generation'] + (stop == 'confirmed')}",
            })

    async def events(self, principal: str, attempt_id: str, after: int, limit: int) -> list[dict]:
        """Cursor より後の永続 event を順序付きで再送する。"""
        await self.attempt(principal, attempt_id)
        return [_decoded(row) for row in await self.pool.fetch(
            "SELECT * FROM harness.execution_events WHERE attempt_id=$1 AND sequence>$2 ORDER BY sequence LIMIT $3",
            attempt_id, after, limit,
        )]

    async def confirm_stop(self, attempt_id: str) -> None:
        """後日の実体照合で停止が確定した場合も、元の terminal verdict は変更しない。"""
        async with self.pool.acquire() as conn, conn.transaction():
            row = await conn.fetchrow(
                "SELECT * FROM harness.execution_attempts WHERE id=$1 FOR UPDATE", attempt_id,
            )
            if row is None or row["finished_at"] is None or row["stop_confirmation"] == "confirmed":
                return
            await conn.execute(
                "UPDATE harness.execution_attempts SET stop_confirmation='confirmed',side_effect_resolution='resolved' WHERE id=$1",
                attempt_id,
            )
            await conn.execute(
                "UPDATE harness.execution_workspaces SET writer_attempt=NULL,generation=generation+1 "
                "WHERE id=$1 AND writer_attempt=$2 AND generation=$3", row["workspace_id"], attempt_id, row["generation"],
            )
            await conn.execute(
                "UPDATE harness.execution_operations SET state='confirmed',updated_at=now() WHERE attempt_id=$1", attempt_id,
            )
            await self._event(conn, attempt_id, "stop_confirmed", {
                "status": row["status"], "source": "worker_inspection", "stop_confirmation": "confirmed",
                "side_effect_resolution": "resolved",
                "previous_workspace_ref": json.loads(row["request"])["workspace_ref"],
                "workspace_ref": f"workspace:{row['workspace_id']}:{row['generation'] + 1}",
            })

    async def artifact(self, principal: str, ref: str) -> dict:
        """HTTP path から filesystem を開かず、所有を照合した bytes だけを返す。"""
        row = await self.pool.fetchrow(
            "SELECT r.* FROM harness.execution_artifacts r JOIN harness.execution_attempts a ON a.id=r.attempt_id "
            "WHERE r.ref=$1 AND a.principal=$2", ref, principal,
        )
        if row is None:
            raise ExecutionError("invalid_request", "Unknown artifact", 404)
        result = dict(row)
        size = result["byte_size"]
        if size is None and result["content"] is not None:
            size = len(result["content"])
        if not isinstance(size, int) or size < 0:
            raise ExecutionError("artifact_storage_error", "Artifact size metadata is invalid", 503)
        blob = ArtifactBlob(result["storage_key"] or hashlib.sha256(ref.encode()).hexdigest(),
                            result["digest"], size, result["media_type"])
        try:
            if result["storage_backend"] == "postgres":
                if result["content"] is None:
                    raise ArtifactStorageError("Inline artifact content is absent")
                result["content"] = blob.verify(result["content"])
            else:
                if not result["storage_identity"] or not result["storage_key"]:
                    raise ArtifactStorageError("Artifact storage locator is incomplete")
                backend = self.artifact_storage.resolve(result["storage_backend"], result["storage_identity"])
                result["content"] = await backend.read(blob)
        except ArtifactStorageError as exc:
            raise ExecutionError("artifact_storage_error", "Saved artifact location, digest, or size could not be verified", 503) from exc
        return {key: value for key, value in result.items() if not key.startswith("storage_")}

    async def _event(self, conn: asyncpg.Connection, attempt_id: str, event_type: str, payload: dict) -> None:
        sequence = await conn.fetchval(
            "UPDATE harness.execution_attempts SET sequence=sequence+1 WHERE id=$1 RETURNING sequence", attempt_id,
        )
        await conn.execute(
            "INSERT INTO harness.execution_events(attempt_id,sequence,type,payload) VALUES($1,$2,$3,$4::jsonb)",
            attempt_id, sequence, event_type, canonical_json(payload),
        )
