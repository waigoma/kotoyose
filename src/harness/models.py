"""
OpenAI 互換のリクエスト/レスポンス Pydantic モデル。

OpenAI の /v1/chat/completions が期待する JSON 形式を定義。
必要最小限のフィールドのみ。
"""

from pydantic import BaseModel, ConfigDict


class ChatMessage(BaseModel):
    role: str       # "user" / "assistant" / "system"
    content: str


class ChatCompletionRequest(BaseModel):
    model: str                  # ← これを会話キーに流用する
    messages: list[ChatMessage]
    stream: bool = False
    # per-request cwd 上書き。preset の allow_cwd_override=True の場合のみ有効。
    # OpenAI 互換クライアントはこのフィールドを送らないだけで、既存動作は変わらない。
    cwd: str | None = None

    model_config = ConfigDict(json_schema_extra={
        "examples": [
            {
                "model": "harness-chat",
                "messages": [
                    {"role": "user", "content": "今日のタスク整理を手伝って"}
                ],
                "stream": False,
            },
            {
                "model": "harness-news",
                "messages": [
                    {"role": "user", "content": "以下のニュースを要約してください\n\n[ニュース本文...]"}
                ],
                "stream": False,
            },
            {
                "model": "harness-chat",
                "messages": [
                    {"role": "user", "content": "ストリーミングで応答して"}
                ],
                "stream": True,
            },
            {
                "model": "taskhub-coding",
                "messages": [
                    {"role": "user", "content": "src/main.py にバグがある。修正してください。"}
                ],
                "stream": False,
                "cwd": "/home/user/harness-workspace/worktrees/task-42-run-1",
            },
        ]
    })


class ChatCompletionChoice(BaseModel):
    index: int = 0
    message: ChatMessage
    finish_reason: str = "stop"


class ChatCompletionUsage(BaseModel):
    """OpenAI 互換応答へ返す token 使用量。未取得の料金は null とする。"""

    prompt_tokens: int
    completion_tokens: int
    cache_read_tokens: int = 0
    cache_write_tokens: int = 0
    cost_usd: float | None = None


class ChatCompletionResponse(BaseModel):
    id: str
    object: str = "chat.completion"
    created: int
    model: str
    choices: list[ChatCompletionChoice]
    usage: ChatCompletionUsage

    model_config = ConfigDict(json_schema_extra={
        "examples": [
            {
                "id": "chatcmpl-abc123def456",
                "object": "chat.completion",
                "created": 1712707200,
                "model": "harness-chat",
                "choices": [
                    {
                        "index": 0,
                        "message": {
                            "role": "assistant",
                            "content": "承知しました。今日のタスクを整理しましょう。",
                        },
                        "finish_reason": "stop",
                    }
                ],
            }
        ]
    })


class ErrorDetail(BaseModel):
    message: str
    type: str = "internal_error"
    request_id: str


class ErrorResponse(BaseModel):
    error: ErrorDetail

    model_config = ConfigDict(json_schema_extra={
        "examples": [
            {
                "error": {
                    "message": "Claude SDK error: connection refused",
                    "type": "internal_error",
                    "request_id": "req_abc12345",
                }
            }
        ]
    })


class ChatCompletionChunkDelta(BaseModel):
    role: str | None = None
    content: str | None = None


class ChatCompletionChunkChoice(BaseModel):
    index: int = 0
    delta: ChatCompletionChunkDelta
    finish_reason: str | None = None


class ChatCompletionChunk(BaseModel):
    id: str
    object: str = "chat.completion.chunk"
    created: int
    model: str
    choices: list[ChatCompletionChunkChoice]
