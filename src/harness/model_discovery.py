"""Provider ごとの利用可能モデル候補を安全に収集する。"""

import asyncio
import json
from datetime import UTC, datetime
from typing import Any

import structlog

DISCOVERY_TIMEOUT_SECONDS = 10.0
CAPTURE_LIMIT_BYTES = 256 * 1024
READ_CHUNK_BYTES = 64 * 1024
CLI_COMMANDS = {
    "cursor": ("cursor-agent", "models"),
    "antigravity": ("agy", "models"),
}
BUNDLED_CATALOGS = {
    # CLI に model list command がない Provider は、repository の設定例で実証済みの ID だけを載せる。
    "claude": ["claude-sonnet-5"],
    "codex": ["gpt-5.1-codex"],
    "gemini": ["gemini-2.5-flash"],
}
SUPPORTED_PROVIDERS = set(CLI_COMMANDS) | set(BUNDLED_CATALOGS)

log = structlog.get_logger()


async def _read_limited(reader: asyncio.StreamReader) -> bytes:
    """Stream を最後まで drain しつつ、保持する byte 数を制限する。

    Args:
        reader: subprocess の stdout または stderr。

    Returns:
        最大 CAPTURE_LIMIT_BYTES までの先頭 byte 列。
    """
    captured = bytearray()
    while chunk := await reader.read(READ_CHUNK_BYTES):
        remaining = CAPTURE_LIMIT_BYTES - len(captured)
        if remaining > 0:
            captured.extend(chunk[:remaining])
    return bytes(captured)


async def _run_command(*command: str) -> tuple[int, bytes, bytes]:
    """CLI を timeout 付きで実行し、終了コードと標準出力・標準エラーを返す。

    Args:
        *command: 実行ファイル名と引数。

    Returns:
        終了コード、標準出力、標準エラーの tuple。

    Raises:
        FileNotFoundError: 実行ファイルが存在しない場合。
        TimeoutError: 規定時間内に CLI が終了しない場合。
        OSError: subprocess を開始できない場合。
    """
    process = await asyncio.create_subprocess_exec(
        *command,
        stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.PIPE,
        limit=READ_CHUNK_BYTES,
    )
    assert process.stdout is not None
    assert process.stderr is not None
    try:
        stdout, stderr, _ = await asyncio.wait_for(
            asyncio.gather(
                _read_limited(process.stdout),
                _read_limited(process.stderr),
                process.wait(),
            ),
            timeout=DISCOVERY_TIMEOUT_SECONDS,
        )
    except TimeoutError:
        # timeout 後の子 process を残すと、管理 API の反復利用で資源を浪費するため停止する。
        process.kill()
        await process.wait()
        raise
    return process.returncode, stdout, stderr


def _extract_models(stdout: bytes) -> list[str]:
    """CLI の JSON または行形式の出力から model ID を抽出する。

    Args:
        stdout: CLI の標準出力。

    Returns:
        出現順を保ち、重複と空文字を除いた model ID 一覧。
    """
    text = stdout.decode(errors="replace").strip()
    if not text:
        return []

    values: list[Any]
    try:
        payload = json.loads(text)
        if isinstance(payload, dict):
            values = payload.get("models") or payload.get("data") or []
        elif isinstance(payload, list):
            values = payload
        else:
            values = []
    except json.JSONDecodeError:
        values = [line.strip() for line in text.splitlines()]

    models: list[str] = []
    for value in values:
        if isinstance(value, str):
            model = value.strip()
        elif isinstance(value, dict):
            model = str(
                value.get("id") or value.get("name") or value.get("model") or ""
            ).strip()
        else:
            continue
        if model and model not in models:
            models.append(model)
    return models


def _response(
    provider: str,
    models: list[str],
    source: str,
    warning: str | None = None,
    error_code: str | None = None,
) -> dict[str, Any]:
    """Model discovery API の共通レスポンスを組み立てる。

    Args:
        provider: Provider ID。
        models: 利用可能な model ID 候補。
        source: 候補の取得元。
        warning: 手入力 fallback を促す警告。正常時は None。
        error_code: 機械判定用の定型 error code。正常時は None。

    Returns:
        API がそのまま JSON 化できる辞書。
    """
    return {
        "provider": provider,
        "models": models,
        "source": source,
        "fetched_at": datetime.now(UTC).isoformat().replace("+00:00", "Z"),
        "warning": warning,
        "error_code": error_code,
    }


async def discover_models(provider: str) -> dict[str, Any]:
    """Provider の model 候補を返し、取得障害は警告へ変換する。

    Args:
        provider: 対象 Provider ID。

    Returns:
        provider、models、source、fetched_at、warning を含む辞書。

    Raises:
        ValueError: 未対応 Provider が指定された場合。
    """
    if provider not in SUPPORTED_PROVIDERS:
        raise ValueError(f"Unsupported provider: {provider}")

    command = CLI_COMMANDS.get(provider)
    if command is None:
        return _response(
            provider,
            BUNDLED_CATALOGS[provider],
            "bundled_catalog",
            "この候補は bundled catalog です。現在の account での利用可否は未検証です。",
        )

    source = " ".join(command)
    try:
        return_code, stdout, stderr = await _run_command(*command)
    except FileNotFoundError:
        log.warning(
            "admin.model_discovery.failed",
            provider=provider,
            error_code="command_not_found",
        )
        return _response(
            provider,
            [],
            source,
            "モデル一覧を取得できませんでした。Model ID を手入力してください。",
            "command_not_found",
        )
    except TimeoutError:
        log.warning("admin.model_discovery.failed", provider=provider, error_code="timeout")
        return _response(
            provider,
            [],
            source,
            "モデル一覧の取得が timeout しました。Model ID を手入力してください。",
            "timeout",
        )
    except OSError:
        log.warning(
            "admin.model_discovery.failed",
            provider=provider,
            error_code="spawn_failed",
        )
        return _response(
            provider,
            [],
            source,
            "モデル一覧を取得できませんでした。Model ID を手入力してください。",
            "spawn_failed",
        )

    if return_code != 0:
        log.warning(
            "admin.model_discovery.failed",
            provider=provider,
            exit_code=return_code,
            error_code="nonzero_exit",
        )
        return _response(
            provider,
            [],
            source,
            "モデル一覧の取得に失敗しました。Model ID を手入力してください。",
            "nonzero_exit",
        )

    models = _extract_models(stdout)
    warning = None if models else "モデル候補がありません。Model ID を手入力してください。"
    error_code = None if models else "empty_result"
    return _response(provider, models, source, warning, error_code)
