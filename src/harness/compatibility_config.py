"""互換 client の既定 Grant を管理者の明示設定から組み立てる。"""

from datetime import datetime
import os
from pathlib import Path
from typing import Literal

from pydantic import Field, field_validator, model_validator

from .execution_contract import ContractModel
from .execution_resources import ExecutionError, TimeoutPolicy


class CompatibilityProfile(ContractModel):
    """公開 model alias と固定 Native profile / workspace / 制限を結び付ける。"""

    runtime_profile: str = Field(min_length=1)
    workspace_path: Path
    caller_workspace_ref: str = Field(min_length=1)
    policy_ref: str = Field(min_length=1)
    policy_version: int = Field(ge=1)
    expires_at: datetime
    instructions: str = Field(min_length=1, max_length=65536)
    accept_system_instructions: bool = False
    tool_refs: list[Literal["builtin:sandbox-exec@1"]] = Field(default_factory=list)
    max_turns: int = Field(ge=1, le=1000)
    timeout: TimeoutPolicy
    memory_bytes: int = Field(ge=16 * 1024 * 1024)
    pids_limit: int = Field(ge=1)
    cpus: float = Field(gt=0, allow_inf_nan=False)
    output_limit_bytes: int = Field(ge=1024, le=8 * 1024 * 1024)

    @field_validator("expires_at")
    @classmethod
    def aware_expiry(cls, value: datetime) -> datetime:
        """期限を host の timezone に依存させない。"""
        if value.tzinfo is None:
            raise ValueError("expires_at must include a timezone")
        return value

    @model_validator(mode="after")
    def absolute_workspace(self):
        """管理者が指定した既存 workspace だけを Native admission へ渡す。"""
        if not self.workspace_path.is_absolute():
            raise ValueError("workspace_path must be absolute")
        return self


class CompatibilityConfig(ContractModel):
    """principal ごとの公開 alias。client は default Grant の内容を変更できない。"""

    schema_version: Literal["1"]
    callers: dict[str, dict[str, CompatibilityProfile]]

    def profile(self, principal: str, model: str) -> CompatibilityProfile:
        """認証済み主体の alias だけを解決し、名前による routing を行わない。"""
        profile = self.callers.get(principal, {}).get(model)
        if profile is None:
            raise ExecutionError("permission_denied", "Model is not configured for this Caller", 403)
        return profile


def load_compatibility_config() -> CompatibilityConfig:
    """Native 有効時の設定漏れを legacy 実行で埋めない。"""
    filename = os.environ.get("HARNESS_COMPATIBILITY_CONFIG")
    if not filename:
        raise ExecutionError("unsupported_capability", "Native chat defaults are not configured", 501)
    try:
        return CompatibilityConfig.model_validate_json(Path(filename).read_bytes())
    except (OSError, ValueError) as error:
        raise ExecutionError("invalid_configuration", "Native chat defaults are invalid", 503) from error
