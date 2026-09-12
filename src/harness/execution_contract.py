"""Native Execution v1 の受付契約。参照の存在・権限確認は実行時の責務。"""

from typing import Annotated, Literal

from pydantic import BaseModel, ConfigDict, Field

from .capabilities import CapabilityName


Ref = Annotated[str, Field(min_length=1, pattern=r"\S")]


class ContractModel(BaseModel):
    """未対応 field を黙って捨てない wire model。"""

    model_config = ConfigDict(extra="forbid")


class WorkerRequirements(ContractModel):
    """Worker 選択時に緩和してはならない実行環境の条件。"""

    os: Literal["linux", "windows", "macos"] | None = None
    applications: list[str] = Field(default_factory=list, max_length=64)
    gpu: Literal["none", "any", "nvidia", "amd", "intel"] = "none"
    workspace_locality: Literal["local", "remote", "any"] = "any"
    native: Literal["forbidden", "allowed", "required"] = "allowed"


class ExecutionRequirements(ContractModel):
    """隔離 mode は sandbox が既定。native への自動 fallback は許可しない。"""

    isolation: Literal["sandbox", "native"] = "sandbox"
    capabilities: list[CapabilityName] = Field(default_factory=list)
    worker_requirements: WorkerRequirements = Field(default_factory=WorkerRequirements)


class ExecutionInput(ContractModel):
    """出所つき入力参照。trusted の自己申告だけで指示権限を与えない。"""

    kind: Literal["instructions", "task_request", "repository_context", "handoff", "image"]
    provenance: Literal[
        "trusted", "verified_fact", "project", "agent_generated", "external_untrusted", "mixed",
    ]
    content_ref: Ref


class ApprovalBinding(ContractModel):
    """事前に固定した短期 approval と provider tool 引数の対応。"""

    approval_id: str = Field(pattern=r"^[0-9a-fA-F]{8}-[0-9a-fA-F-]{27}$")
    subject_digest: str = Field(pattern=r"^(?:sha256:)?[0-9a-f]{64}$")
    wait_seconds: int = Field(default=300, ge=1, le=3600)
    mode: Literal["blocking", "asynchronous"] = "blocking"


class ExecutionPreferences(ContractModel):
    """現段階で選好は未提供。空 object のみ受け付け、未知の設定は拒否する。"""


class ExecutionBase(ContractModel):
    """Caller が固定した dispatch の参照。principal は認証から取得する。"""

    schema_version: Literal["1"]
    idempotency_key: Ref
    caller_run_ref: Ref
    workspace_ref: Ref
    execution_grant_ref: Ref
    artifact_spec_ref: Ref | None = None
    budgets_ref: Ref
    requirements: ExecutionRequirements = Field(default_factory=ExecutionRequirements)
    preferences: ExecutionPreferences = Field(default_factory=ExecutionPreferences)


class AgentExecution(ExecutionBase):
    """Agent の開始要求。runtime_profile は adapter が解釈する opaque な値。"""

    kind: Literal["agent"]
    agent_definition_ref: Ref
    runtime_profile: Ref
    inputs: list[ExecutionInput] = Field(min_length=1)
    tool_refs: list[Ref] = Field(default_factory=list)
    skill_refs: list[Ref] = Field(default_factory=list)
    mcp_refs: list[Ref] = Field(default_factory=list, max_length=32)
    approval_bindings: list[ApprovalBinding] = Field(default_factory=list, max_length=32)
    client_key: str | None = Field(default=None, min_length=1, max_length=128)


class CommandExecution(ExecutionBase):
    """Versioned command の開始要求。任意の host path や shell は受け付けない。"""

    kind: Literal["command"]
    command_spec_ref: Ref
    argv_ref: Ref
    cwd_ref: Ref
    env_refs: list[Ref] = Field(default_factory=list)
    fixture_refs: list[Ref] = Field(default_factory=list)
    timeout_policy_ref: Ref


ExecutionRequest = Annotated[AgentExecution | CommandExecution, Field(discriminator="kind")]


class ExecutionEnvelope(ContractModel):
    """Native API の versioned request envelope。"""

    execution: ExecutionRequest


class ExecutionCancellation(ContractModel):
    """受理証が届かない dispatch も、同じ principal/key の admission を閉じて取り消す。"""

    schema_version: Literal["1"]
    idempotency_key: Ref
