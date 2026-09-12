"""明示設定された Native execution をアプリの寿命に組み込む。"""

import os
from pathlib import Path

from . import db
from .artifact_storage_factory import create_artifact_storage
from .execution_resources import NativeExecutionConfig
from .execution_service import ExecutionService
from .execution_store import ExecutionStore
from .local_worker import DockerLocalWorker


async def start_execution_service() -> ExecutionService | None:
    """設定なしは legacy 運用を維持し、設定不備は起動時に失敗させる。"""
    config_path = os.environ.get("HARNESS_EXECUTION_CONFIG")
    if config_path is None:
        return None
    config = NativeExecutionConfig.model_validate_json(Path(config_path).read_text())
    if db._pool is None:
        raise RuntimeError("Native execution requires DATABASE_URL and a durable Postgres store")
    storage = create_artifact_storage(config.artifact_storage, [
        root for caller in config.callers.values() for root in caller.workspace_roots
    ])
    service = ExecutionService(config, ExecutionStore(db._pool, storage), DockerLocalWorker(config.image_id))
    await service.start()
    return service
