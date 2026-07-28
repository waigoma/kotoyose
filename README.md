# Agent Harness Server

Claude Agent SDK / Codex CLI / Cursor Agent CLI / Gemini CLI / Antigravity CLI などの runtime を OpenAI 互換 API でラップした個人用 AI 実行ハーネス。
Open WebUI / n8n / curl など、OpenAI 互換クライアントからそのまま接続できます。

## エンドポイント一覧

| メソッド | パス | 認証 | 説明 |
|----------|------|------|------|
| POST | `/v1/chat/completions` | 要 | チャット補完 (ストリーミング対応) |
| GET | `/v1/models` | 要 | モデル一覧 |
| GET | `/health` | 不要 | ヘルスチェック |
| GET | `/admin/ui` | Basic | 管理 Web UI (ブラウザに認証ダイアログを表示) |
| GET | `/admin/config` | Basic | 現在の設定を確認 |
| POST | `/admin/reload` | Basic | `config.yml` を再読み込み |
| POST | `/admin/models` | Basic | モデルを追加 |
| PUT | `/admin/models/{id}` | Basic | モデルを更新 |
| DELETE | `/admin/models/{id}` | Basic | モデルを削除 |
| PUT | `/admin/defaults` | Basic | デフォルト設定を更新 |
| GET | `/docs` | 不要 | Swagger UI |
| GET | `/openapi.json` | 不要 | OpenAPI スキーマ |

## 前提

- Python 3.11 以上
- `claude` CLI が同じマシンに入っていて、Max サブスクにログイン済みであること  
  (SDK は CLI の認証情報をそのまま使うので API キーは不要)
- `provider: codex` を使う場合は `codex` CLI が PATH 上にあり、ChatGPT 認証済みであること
- `provider: cursor` を使う場合は `cursor-agent` CLI が PATH 上にあり、Cursor 認証済みであること
- `provider: gemini` を使う場合は `gemini` CLI が PATH 上にあり、Google / Gemini CLI 認証済みであること
- `provider: antigravity` を使う場合は `agy` CLI が PATH 上にあり、Antigravity 認証済みであること

## セットアップ

```bash
# 1. venv を作る (uv 推奨、pip でも可)
uv venv                       # uv の場合
# python3 -m venv .venv       # pip の場合

# 2. 依存をインストール
uv pip install -e .           # uv の場合
# source .venv/bin/activate   # pip の場合
# pip install -e .

# 3. 環境変数を設定
cp .env.example .env
# .env を編集して HARNESS_TOKEN 等を設定

# 4. モデル設定ファイルを作成
cp config.example.yml config.yml
# config.yml を編集してモデルやワークスペースを設定

# 5. 作業ディレクトリを作る
mkdir -p ~/harness-workspace
```

## マイグレーション

### SDK Session Store 移行 (2026-05-05)

`claude_agent_sdk` の `SessionStore` Protocol を Postgres ミラーで採用しました。
過去の `replay_messages` による (N+1)×Claude コスト爆発が解消されています。

リリース時の手順:

1. `psql "$DATABASE_URL" -f scripts/migrate_session_store.sql`
2. `./scripts/deploy.sh` で `harness.service` を再起動する (sudo 不要。詳細は [docs/runbooks/systemd-deploy.md](./docs/runbooks/systemd-deploy.md))

進行中の会話は次のリクエストで新規セッションとして再開されます。
admin-ui の過去ログ (`harness.interactions`) は影響を受けません。

### Source of Truth と Retention

SDK Session Store は **dual-write 設計** で動作します:

- **`harness.claude_session_store` (Postgres)**: resume の authoritative store。harness 再起動・別ホストデプロイで参照される正本。
- **ローカル jsonl (`~/.claude/projects/<encoded-cwd>/<session-id>.jsonl`)**: SDK が自動的に書き続ける local diagnostic artifact。fallback 用途で残るが、複数 worker 間で共有できないため運用の正本としては使わない。

**`mirror_error` 挙動**: SDK は store.append 失敗時に `{"type": "system", "subtype": "mirror_error"}` を yield します。harness は warning ログを残してリクエストを続行します (応答は止めない)。連続発生時はログ監視で検知してください。

**Retention**: 現状の `harness.claude_session_store` は無期限保持です。長期運用では DB 容量増加が見込まれるため、将来的に以下のような cron による削除運用が必要になります (本実装には含まれません):

```sql
-- 例: 90 日経過した古いセッションを削除
DELETE FROM harness.claude_session_store
WHERE mtime < (EXTRACT(EPOCH FROM NOW() - INTERVAL '90 days') * 1000)::bigint;
```

## 起動

```bash
uvicorn harness.app:app --host 0.0.0.0 --port 8000 --reload
```

または開発用スクリプト:

```bash
bash dev.sh
```

## デプロイ (本番運用)

本番運用は systemd で常駐させます。初回セットアップは `./scripts/install.sh`、日々の更新は `./scripts/deploy.sh` (sudo 不要) です。手順の詳細は [docs/runbooks/systemd-deploy.md](./docs/runbooks/systemd-deploy.md) を参照してください。

## 設定 (config.yml)

`config.yml` でモデルごとのプリセットを定義します。`/v1/models` が返すモデル一覧はこのファイルで決まります。
`provider` で利用する runtime を選択できます。未指定の既存 preset は `claude` として扱われます。

Provider の認証情報は Admin UI の `Settings > Provider Credentials` から保存できます。優先順位は `config.yml` の `settings`、環境変数、Claude の OAuth (`~/.claude/.credentials.json`) の順です。secret は取得 API で設定有無と末尾 4 文字だけを返し、UI からは write-only です。

```yaml
defaults:
  provider: claude
  bare: true                      # CLAUDE.md/MCP/skills の自動検出を無効化
  cwd: ~/harness-workspace        # Claude の作業ディレクトリ
  deny: []                        # 拒否するツールパターン
  prompt_file_refs: []            # システムプロンプトに追記する named prompt file
  mcp_servers: {}                 # MCP サーバー設定

settings:
  cursor_api_key: "..."           # Cursor SDK 認証 (環境変数 CURSOR_API_KEY より優先)
  anthropic_auth_token: "..."     # Claude 認証 (ANTHROPIC_AUTH_TOKEN より優先)
  anthropic_base_url: "https://proxy.example/v1"  # Claude endpoint (任意)

models:
  harness-chat:
    provider: claude
    model: claude-sonnet-5        # Claude モデル ID
    cwd: ~/harness-workspace
    deny:
      - "Bash(rm -rf*)"
      - "Bash(curl*)"
    mcp_servers:
      mem0:
        type: http
        url: "http://mem0-host:3001/mcp"

  codex-coding:
    provider: codex
    model: gpt-5.1-codex
    cwd: ~/harness-workspace
    allow_cwd_override: true
    codex:
      sandbox: workspace-write
      skip_git_repo_check: false

  cursor-coding:
    provider: cursor
    model: gpt-5.1
    cwd: ~/harness-workspace
    allow_cwd_override: true
    cursor:
      output_format: stream-json
      stream_partial_output: true
      force: false

  gemini-coding:
    provider: gemini
    model: gemini-2.5-flash
    cwd: ~/harness-workspace
    allow_cwd_override: true
    gemini:
      output_format: stream-json
      skip_trust: true
      approval_mode: plan

  antigravity-coding:
    provider: antigravity
    model: "Gemini 3.5 Flash (High)"
    cwd: ~/harness-workspace
    allow_cwd_override: true
    antigravity:
      print_timeout: 5m0s
      dangerously_skip_permissions: false
      sandbox: false
```

`provider: codex` はローカルの `codex exec --json` を subprocess で呼び出します。
PATH 上に `codex` CLI があり、ChatGPT 認証済みであることが前提です。
`provider: cursor` はローカルの `cursor-agent -p --output-format stream-json --workspace <cwd>` を subprocess で呼び出します。
PATH 上に `cursor-agent` CLI があり、Cursor 認証済みであることが前提です。
`provider: gemini` はローカルの `gemini --prompt <prompt> --output-format stream-json` を subprocess で呼び出します。
PATH 上に `gemini` CLI があり、Google / Gemini CLI 認証済みであることが前提です。
headless 実行では workspace trust が必要なため、例では `gemini.skip_trust: true` を明示しています。
`provider: antigravity` はローカルの `agy --print <prompt>` を subprocess で呼び出します。
Google AI Pro / Ultra など個人サブスク枠では、Gemini CLI より Antigravity CLI の利用を推奨します。
Antigravity CLI は現状 JSON stream 出力ではなく plain text 出力のため、streaming API では最終応答を 1 chunk として返します。

変更後はサーバーを再起動するか、`POST /admin/reload` で即時反映できます。

## 環境変数 (.env)

| 変数 | 説明 | 既定値 |
|------|------|--------|
| `HARNESS_TOKEN` | Bearer トークン / Basic パスワード (未設定 = 認証なし) | なし |
| `HARNESS_BASIC_USER` | `/admin` Basic 認証ユーザー名 (パスワードは `HARNESS_TOKEN`) | `harness-service` |
| `POSTGRES_URL` | Postgres ホスト | なし |
| `POSTGRES_PORT` | Postgres ポート | `5432` |
| `POSTGRES_USER` | Postgres ユーザー | なし |
| `POSTGRES_PASSWORD` | Postgres パスワード | なし |
| `POSTGRES_DB` | Postgres DB 名 | なし |
| `ANTHROPIC_AUTH_TOKEN` | Claude サブプロセスへ渡す OAuth アクセストークン | なし |
| `ANTHROPIC_API_KEY` | Claude サブプロセスへ渡す Anthropic API キー | なし |
| `LOG_LEVEL` | ログレベル | `INFO` |
| `SESSION_TTL_SECONDS` | セッション TTL (秒) | `1800` |
| `HARNESS_CONFIG` | config.yml のパス | `config.yml` |

Postgres の全項目を設定するとセッションが永続化され、再起動後も会話を継続できます。  
いずれかが未設定の場合はインメモリのみ (再起動で会話がリセット)。

## 動作確認

```bash
# ヘルスチェック
curl http://localhost:8000/health

# モデル一覧
curl -H "Authorization: Bearer $HARNESS_TOKEN" http://localhost:8000/v1/models

# チャット (同期)
curl http://localhost:8000/v1/chat/completions \
  -H "Authorization: Bearer $HARNESS_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"model": "harness-chat", "messages": [{"role": "user", "content": "自己紹介してください"}]}'

# ストリーミング
curl http://localhost:8000/v1/chat/completions \
  -H "Authorization: Bearer $HARNESS_TOKEN" \
  -H "Content-Type: application/json" \
  --no-buffer \
  -d '{"model": "harness-chat", "messages": [{"role": "user", "content": "長めの返答をお願いします"}], "stream": true}'

# 会話継続 (会話キー指定)
curl http://localhost:8000/v1/chat/completions \
  -H "Authorization: Bearer $HARNESS_TOKEN" \
  -H "Content-Type: application/json" \
  -H "X-Conversation-Key: my-session-001" \
  -d '{"model": "harness-chat", "messages": [{"role": "user", "content": "続きを話しましょう"}]}'
```

## Open WebUI から使う

Settings → Connections → OpenAI API:

- **API Base URL**: `http://<このマシンのIP>:8000/v1`
- **API Key**: `<HARNESS_TOKEN>` (HARNESS_TOKEN 未設定なら `dummy`)

保存するとモデル選択に `config.yml` で定義したモデルが表示されます。  
Open WebUI はストリーミングに対応しており、タイピング表示でリアルタイムに応答が流れます。

## 管理 Web UI

`http://localhost:8000/admin/ui` でブラウザから設定を確認・変更できます。

`HARNESS_TOKEN` を設定している場合は HTTP Basic 認証で保護され、初回アクセス時にブラウザのダイアログで認証情報を求められます。
- ユーザー名: `HARNESS_BASIC_USER` (既定値 `harness-service`)
- パスワード: `HARNESS_TOKEN`

機能:
- モデル一覧の確認・追加・編集・削除
- デフォルト設定の変更
- config.yml の即時リロード
- Settings 画面からの Cursor SDK / Claude provider credentials 管理

## 会話キー

セッションを一意に識別する文字列。`X-Conversation-Key` ヘッダで指定します。

| 入口 | 会話キーの導出 |
|------|-------------|
| `X-Conversation-Key` ヘッダあり | ヘッダの値をそのまま使用 |
| ヘッダなし (Open WebUI) | messages 履歴のハッシュで自動生成 |

推奨フォーマット: `<source>:<scope>:<id>`  
例: `discord:channel:123456789`, `cron:morning-briefing:2026-04-14`

## 現状の制限

- セッションはインメモリ → Postgres 未設定の場合、再起動すると全部消える
- 認証はトークン固定 → Tailscale など外部到達不可な内側で動かす前提
