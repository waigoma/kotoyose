"""
秘書サービス: OpenAI 互換 API を受けて Claude Agent SDK を呼ぶ最小実装。

ざっくりやっていること:
  1. FastAPI で /v1/chat/completions エンドポイントを生やす
  2. Open WebUI などから来たリクエストを受け取る
  3. Claude Agent SDK に質問を丸投げ
  4. 返ってきたテキストを OpenAI 形式に包んで返す

認証について:
  Claude Agent SDK は `claude` CLI と同じ認証情報を使う。
  Max サブスクにログイン済みなら API キーは不要。

会話の継続について:
  「model 名 = 会話キー」方式で実現している。
  同じ model 名で叩いている限り Claude は過去の文脈を覚えている。
  別の会話を始めたいときは別の model 名(例: secretary-journal)を使う。
"""

import os
import time
import uuid
from contextlib import asynccontextmanager

from claude_agent_sdk import (
    AssistantMessage,
    ClaudeAgentOptions,
    ClaudeSDKClient,
    TextBlock,
)
from fastapi import FastAPI, HTTPException
from pydantic import BaseModel


# =====================================================================
# 設定
# =====================================================================

# 秘書がファイルを読み書きする時の作業ディレクトリ。
# Claude Agent SDK は cwd を基準に project 配下の .claude/ を探す。
# ~/.claude/ (user 設定) はホームから自動で読まれる。
WORK_DIR = os.environ.get(
    "SECRETARY_CWD",
    os.path.expanduser("~/secretary-workspace"),
)


# =====================================================================
# OpenAI 互換のリクエスト/レスポンス型
# =====================================================================
# OpenAI の /v1/chat/completions が期待する JSON 形式を
# Pydantic モデルで定義。必要最小限のフィールドだけ。

class ChatMessage(BaseModel):
    role: str          # "user" / "assistant" / "system"
    content: str

class ChatCompletionRequest(BaseModel):
    model: str                    # ← これを会話キーに流用する
    messages: list[ChatMessage]
    stream: bool = False          # 最小版ではストリーミング非対応

class ChatCompletionChoice(BaseModel):
    index: int = 0
    message: ChatMessage
    finish_reason: str = "stop"

class ChatCompletionResponse(BaseModel):
    id: str
    object: str = "chat.completion"
    created: int
    model: str
    choices: list[ChatCompletionChoice]


# =====================================================================
# セッション管理(最小版: メモリ上の辞書)
# =====================================================================
# { 会話キー: 接続済みの ClaudeSDKClient } を保持する。
# 同じキーで2回目以降の問い合わせが来たら、同じ client を使いまわす。
# → Claude Agent SDK が文脈を覚えていてくれる。
#
# 注意: プロセスを再起動すると全部消える。将来 Postgres に永続化する。
sessions: dict[str, ClaudeSDKClient] = {}


def build_options() -> ClaudeAgentOptions:
    """秘書用のデフォルトオプションを組み立てる。"""
    return ClaudeAgentOptions(
        cwd=WORK_DIR,
        # ↓ これが超重要。
        # setting_sources を指定しないと SDK は ~/.claude/ を
        # 一切読まない(CLAUDE.md も agents も skills も無視される)。
        # ["user", "project"] を指定することで、
        # Claude Code CLI と全く同じ設定を読んでくれるようになる。
        setting_sources=["user", "project"],
        # ファイル編集系のツールを自動承認。
        # 秘書は日記書いたりメモしたりするので、毎回承認を聞かれたら困る。
        permission_mode="acceptEdits",
    )


async def get_or_create_client(conversation_key: str) -> ClaudeSDKClient:
    """会話キーに対応する Claude クライアントを返す。無ければ新規作成。"""
    # 既に存在すればそれを再利用(文脈が継続する)
    if conversation_key in sessions:
        return sessions[conversation_key]

    # 初回は新しく作って接続する
    client = ClaudeSDKClient(options=build_options())
    await client.connect()
    sessions[conversation_key] = client
    return client


async def ask_claude(client: ClaudeSDKClient, prompt: str) -> str:
    """Claude に質問して、最終的なテキスト応答だけを文字列で返す。"""
    # クライアントに質問を送る
    await client.query(prompt)

    # receive_response() は1ターン分のメッセージを async iterator で返す。
    # メッセージには色々な種類がある:
    #   - AssistantMessage (Claude の発言。TextBlock や ToolUseBlock を含む)
    #   - SystemMessage (内部イベント)
    #   - ResultMessage (完了通知、トークン使用量など)
    # 今回は Claude の「しゃべった文章」だけ欲しいので、
    # AssistantMessage の TextBlock だけを拾う。
    parts: list[str] = []
    async for message in client.receive_response():
        if isinstance(message, AssistantMessage):
            for block in message.content:
                if isinstance(block, TextBlock):
                    parts.append(block.text)
    return "".join(parts)


# =====================================================================
# FastAPI アプリ本体
# =====================================================================

@asynccontextmanager
async def lifespan(app: FastAPI):
    """アプリの起動/終了時のフック。"""
    # 起動時: 特に何もしない。セッションは必要になったら作る。
    yield
    # 終了時: 開いてる全セッションを綺麗に閉じる。
    for client in sessions.values():
        try:
            await client.disconnect()
        except Exception:
            pass  # 終了時のエラーは無視
    sessions.clear()


app = FastAPI(title="Secretary Service", lifespan=lifespan)


@app.get("/health")
async def health():
    """生存確認用。curl で叩いてサービスが生きてるか確認できる。"""
    return {"status": "ok", "active_sessions": len(sessions)}


@app.get("/v1/models")
async def list_models():
    """Open WebUI はまず /v1/models を叩いてモデル一覧を取得してくる。
    ここで返した id が「モデル選択」UI に並ぶ。
    秘書の用途ごとに別々の id を返すことで、用途ごとに会話が分離される。"""
    model_ids = [
        "secretary-chat",     # 雑多な相談用
        "secretary-journal",  # 日記壁打ち用
        "secretary-news",     # ニュース要約用
    ]
    return {
        "object": "list",
        "data": [
            {"id": m, "object": "model", "owned_by": "local"}
            for m in model_ids
        ],
    }


@app.post("/v1/chat/completions", response_model=ChatCompletionResponse)
async def chat_completions(req: ChatCompletionRequest):
    """OpenAI 互換のチャットエンドポイント。WebUI はここを叩いてくる。"""

    # ストリーミング対応は次のステップで。今は弾く。
    if req.stream:
        raise HTTPException(
            status_code=400,
            detail="streaming is not implemented yet; set stream=false",
        )

    # 最新のユーザー発言を取り出す。
    # OpenAI 形式では messages に履歴が全部入ってくるが、
    # Claude 側のセッションが文脈を覚えてるので最新1件だけ渡せばよい。
    user_messages = [m for m in req.messages if m.role == "user"]
    if not user_messages:
        raise HTTPException(status_code=400, detail="no user message found")
    latest_prompt = user_messages[-1].content

    # model 名をそのまま会話キーに使う
    try:
        client = await get_or_create_client(req.model)
        answer = await ask_claude(client, latest_prompt)
    except Exception as e:
        # SDK からのエラーは 500 で返す
        raise HTTPException(status_code=500, detail=f"Claude SDK error: {e}")

    # OpenAI 形式のレスポンスを組み立てて返す
    return ChatCompletionResponse(
        id=f"chatcmpl-{uuid.uuid4().hex[:12]}",
        created=int(time.time()),
        model=req.model,
        choices=[
            ChatCompletionChoice(
                message=ChatMessage(role="assistant", content=answer),
            )
        ],
    )
