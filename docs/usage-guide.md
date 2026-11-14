# Agent Harness Server 利用ガイド

Agent Harness Server は Claude を OpenAI 互換 API でラップする AI 実行ハーネスです。
Open WebUI / n8n / curl など、OpenAI 互換クライアントからそのまま接続できます。

---

## 1. エンドポイント一覧

| メソッド | パス | 説明 |
|----------|------|------|
| POST | `/v1/chat/completions` | チャット補完 (メイン) |
| GET | `/v1/models` | モデル一覧 |
| GET | `/health` | ヘルスチェック |
| GET | `/docs` | Swagger UI (対話的 API ドキュメント) |
| GET | `/openapi.json` | OpenAPI スキーマ (JSON) |

---

## 2. 認証

`HARNESS_TOKEN` 環境変数が設定されている場合、全リクエストに Bearer トークンが必要です。

```
Authorization: Bearer <HARNESS_TOKEN>
```

未設定時は認証なし (開発用)。

---

## 3. curl からの呼び出し

### 3.1 通常の会話 (同期)

```bash
curl -X POST http://localhost:8000/v1/chat/completions \
  -H "Authorization: Bearer $HARNESS_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "harness-chat",
    "messages": [
      {"role": "user", "content": "今日のタスク整理を手伝って"}
    ]
  }'
```

### 3.2 ストリーミング

```bash
curl -X POST http://localhost:8000/v1/chat/completions \
  -H "Authorization: Bearer $HARNESS_TOKEN" \
  -H "Content-Type: application/json" \
  --no-buffer \
  -d '{
    "model": "harness-chat",
    "messages": [
      {"role": "user", "content": "長めの回答をストリーミングで"}
    ],
    "stream": true
  }'
```

SSE (Server-Sent Events) 形式で `data: {...}` が順次返されます。
最後に `data: [DONE]` が送信されます。

### 3.3 画像入力

Open WebUI と同じ OpenAI 互換の `image_url` content part を送信できます。
Claude / Codex / Cursor provider が対応し、Codex は base64 data URL のみ受理します。
Gemini / Antigravity provider は画像を黙って破棄せず `400` を返します。
1 画像は最大 20 MiB、1 message は最大 20 画像です。runtime へ送るのは最新の user message で、過去履歴は session から復元されます。

```bash
curl -X POST http://localhost:8000/v1/chat/completions \
  -H "Authorization: Bearer $HARNESS_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "harness-chat",
    "messages": [{
      "role": "user",
      "content": [
        {"type": "text", "text": "この画像を説明してください"},
        {"type": "image_url", "image_url": {"url": "https://example.com/image.png"}}
      ]
    }]
  }'
```

### 3.4 会話キー指定 (セッション継続)

```bash
curl -X POST http://localhost:8000/v1/chat/completions \
  -H "Authorization: Bearer $HARNESS_TOKEN" \
  -H "Content-Type: application/json" \
  -H "X-Conversation-Key: my-session-001" \
  -d '{
    "model": "harness-chat",
    "messages": [
      {"role": "user", "content": "さっきの続きだけど..."}
    ]
  }'
```

同じ `X-Conversation-Key` を使えば、前回の会話文脈を引き継ぎます。

---

## 4. n8n からの呼び出し

### 4.1 HTTP Request ノードの設定

| 項目 | 値 |
|------|-----|
| Method | POST |
| URL | `http://<harness-host>:8000/v1/chat/completions` |
| Authentication | Header Auth |
| Header Name | `Authorization` |
| Header Value | `Bearer <HARNESS_TOKEN>` |
| Body Content Type | JSON |

### 4.2 Body (JSON)

```json
{
  "model": "harness-chat",
  "messages": [
    {
      "role": "user",
      "content": "{{ $json.message }}"
    }
  ]
}
```

### 4.3 cron トリガー + HTTP Request の接続例

```
[Cron Trigger] → [HTTP Request]
  毎朝 8:00          POST /v1/chat/completions
```

**Cron Trigger 設定:**
- Mode: Every Day
- Hour: 8
- Minute: 0

**HTTP Request Body:**

```json
{
  "model": "harness-news",
  "messages": [
    {
      "role": "user",
      "content": "今日の主要ニュースを要約してください"
    }
  ]
}
```

**ヘッダ追加 (Send Headers → Add Header):**

| Name | Value |
|------|-------|
| `X-Conversation-Key` | `cron:morning-briefing:{{ $now.format('yyyy-MM-dd') }}` |

---

## 5. Discord webhook (n8n 経由)

Discord bot を常駐させず、webhook で n8n が中継するアーキテクチャです。

### 5.1 フロー

```
[Discord Trigger] → [Function] → [HTTP Request] → [Discord (Send)]
  webhook 受信      メッセージ加工    Secretary 呼出     応答返却
```

### 5.2 Discord Trigger 設定

n8n の Discord Trigger ノードで webhook を受信します。

### 5.3 Function ノード (メッセージ加工)

```javascript
// Discord の webhook payload からメッセージとチャンネル ID を抽出
const channelId = $input.first().json.channel_id;
const message = $input.first().json.content;

return {
  json: {
    model: "harness-chat",
    messages: [
      { role: "user", content: message }
    ],
    headers: {
      "X-Conversation-Key": `discord:channel:${channelId}`
    }
  }
};
```

### 5.4 HTTP Request ノード

| 項目 | 値 |
|------|-----|
| URL | `http://<harness-host>:8000/v1/chat/completions` |
| Headers | `X-Conversation-Key: {{ $json.headers["X-Conversation-Key"] }}` |
| Body | `{ "model": "{{ $json.model }}", "messages": {{ $json.messages }} }` |

### 5.5 Discord Send ノード

HTTP Request の応答から `choices[0].message.content` を取り出して Discord に返します。

---

## 6. Open WebUI からの接続

### 6.1 設定

1. Open WebUI の Settings → Connections を開く
2. OpenAI API の接続を追加:
   - **API Base URL**: `http://<harness-host>:8000/v1`
   - **API Key**: `<HARNESS_TOKEN>`
3. 保存後、モデル選択で `harness-chat` などが表示される

### 6.2 動作

- Open WebUI は `X-Conversation-Key` ヘッダを送らない
- Agent Harness Server は messages 履歴のハッシュで会話を自動追跡 (v2 ハッシュパス)
- ストリーミング (`stream: true`) に対応済み

---

## 7. MCP サーバーの設定

`config.yml` でモデルごとに MCP サーバーを宣言できます。
Claude SDK が起動時に MCP サーバーへ接続します。

### 7.1 HTTP / SSE 型

```yaml
models:
  harness-chat:
    mcp_servers:
      mem0:
        type: http
        url: "http://mem0-host:3001/mcp"
      memU:
        type: sse
        url: "http://memu-host:3002/sse"
```

### 7.2 stdio 型

```yaml
models:
  harness-dev:
    mcp_servers:
      filesystem:
        command: "npx"
        args: ["-y", "@modelcontextprotocol/server-filesystem", "/home/user/docs"]
      custom-tool:
        command: "python"
        args: ["my_mcp_server.py"]
        env:
          API_KEY: "xxx"
```

### 7.3 対応する MCP サーバータイプ

| type | 説明 | 必須フィールド |
|------|------|-------------|
| `http` | HTTP Streamable トランスポート | `url` |
| `sse` | SSE トランスポート | `url` |
| (省略) | stdio トランスポート | `command` |

`headers` (dict) を追加で指定可能 (http / sse のみ)。
`env` (dict) を追加で指定可能 (stdio のみ)。

---

## 8. 会話キーの設計ガイド

会話キーはセッションを一意に識別する文字列です。
推奨フォーマット: `<source>:<scope>:<id>`

### 例

| 用途 | 会話キー例 |
|------|-----------|
| Discord チャンネル | `discord:channel:123456789` |
| Discord スレッド | `discord:thread:987654321` |
| cron: 朝のブリーフィング | `cron:morning-briefing:2026-04-13` |
| cron: 日記壁打ち | `cron:journal:2026-04-13` |
| 手動タスク | `task:deploy-review:001` |

### ルール

- **ヘッダあり**: `X-Conversation-Key` の値がそのままセッションキーになる
- **ヘッダなし**: messages 履歴のハッシュで自動生成 (Open WebUI 用)
- 同じキー → 同じ Claude セッションに接続 (会話継続)
- 異なるキー → 別のセッション (新規会話)

---

## 9. レスポンス形式

### 9.1 成功 (200)

```json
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
        "content": "承知しました。今日のタスクを整理しましょう。"
      },
      "finish_reason": "stop"
    }
  ]
}
```

### 9.2 エラー

```json
{
  "error": {
    "message": "Claude SDK error: connection refused",
    "type": "internal_error",
    "request_id": "req_abc12345"
  }
}
```

| コード | 意味 |
|--------|------|
| 400 | リクエスト不正 (messages 空など) |
| 401 | 認証失敗 |
| 500 | Claude SDK 内部エラー |
| 503 | Claude SDK 接続失敗 |

---

## 10. Agent 実行の設定

chat と Agent の alias は `route` で共通の接続先を参照する。route を持つ alias に provider、model、Claude の endpoint や credential を重ねて書かない。
Agent Attempt として動かす alias は、さらに `agent`（`place` と `surface`）を宣言する。
`routes` が driver、model、credential を持ち、機械の `drivers` が CLI と認証ファイルを持つ。Codex の rootfs と egress limits は `cells.standard` と `cells.coding` に分ける。
Caller は `agent_models`、`places`、`max_surface` で許可する。
`runtime_profiles`、`agent_sandbox_profiles`、`agent_cli_binary`、`agent_credential_*`、Caller の `isolation_modes` は読み込めない。
Codex の `write` cell を `isolated` で解く alias は、容器を境界にして `execution_environment=isolated` を残す。`codex.sandbox` はそのとき働かない SDK 別名として pin し、`full-access` だけ `danger-full-access` に読み替える。jail（`exec`）は `execution_environment` も `codex_sandbox` も持たない。

### 10.1 公式の口と risk_acks (段階 1: 判定と印のみ)

各 provider は既定で公式の口だけから使う。route が外れる理由は `sanction_reasons` が返す。
`unofficial_endpoint`（Claude Agent SDK を Anthropic 以外の endpoint へ向ける）、`cross_provider_model`（driver の provider と model の家族が違う）、`custom_model_provider`（Codex route が `model_provider` を持つ）。

route の判定は 3 つ。`official`（理由なし）、`acknowledged`（理由があり、一致する承諾がある）、`needs_ack`（理由があり、承諾がない）。
承諾は config.yml の最上位 `risk_acks` に書く。

```yaml
risk_acks:
  - route: router            # routes の名前。存在しない名前は読込時に落ちる
    digest: <64 桁の hex>     # 下記。route を編集すると一致しなくなり、承諾は外れる
    reasons: [unofficial_endpoint]
    acknowledged_by: owner
    at: 2026-11-14T00:00:00+09:00   # ISO 8601
    note: 任意
```

`digest` は SHA-256。入力は route の `driver`、`endpoint`（無ければ null）、`model`、credential の種類（`env:NAME` は `env`、それ以外は credential 名のまま）、`model_provider` を、キー順固定・空白なしの JSON にしたもの。env 変数名は digest に入らない。
貼る行は `uv run python scripts/sanction_candidates.py config.yml` が出す。`acknowledged_by` と `at` は埋めてから使う（`at` は埋めるまで検証で落ちる）。credential の値は読まない。

段階 1 は印を付けるだけで、何も止めない。
`/v1/models` と `/admin/models` の `agent`、`/admin/config` の `route_sanctions` に `sanction` と `sanction_reasons` が付く（`/v1/models` と `/admin/models` は `official` の alias では省略する。無い = 公式）。
Attempt の受理時に、`official` でなければ snapshot へ任意の `sanction`（`{status, reasons}`）を残す（無い = 公式。既存 snapshot の pin を動かさないため）。参考情報で、resume の同一性比較には入らない。`needs_ack` の route を使うと、プロセスごとに route 1 つにつき 1 回だけ警告ログ（`route.needs_acknowledgement`）を出す。
`NativeExecutionConfig.sanction_enforcement`（`off` 既定 / `agent` / `all`）は休眠スイッチ。`agent` は `needs_ack` の route への Agent 受理を `route_needs_acknowledgement`（403）で断り、`all` は chat completions も断る。機械ごとの方針なので、admin UI が書き換える config.yml の `settings` ではなく Native 実行設定に置く。
