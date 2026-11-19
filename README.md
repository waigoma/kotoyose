# Agent Harness Server

Claude Agent SDK / Codex SDK / Cursor SDK / Gemini CLI / Antigravity CLI などの runtime を OpenAI 互換 API でラップした個人用 AI 実行ハーネス。
Open WebUI / n8n / curl など、OpenAI 互換クライアントからそのまま接続できます。

## エンドポイント一覧

| メソッド | パス | 認証 | 説明 |
|----------|------|------|------|
| POST | `/v1/chat/completions` | 要 | チャット補完 (ストリーミング対応) |
| GET | `/v1/models` | 要 | モデル一覧 |
| GET | `/v1/conversations/models` | Client API key | 明示履歴契約と会話モデル予算 |
| POST | `/v1/conversations/executions` | Client API key | 隔離された明示履歴会話 (SSE) |
| POST | `/v1/conversations/executions/{id}/tool-results` | 同じ主体 | 現在の tool round へ新しい結果を追加 |
| POST | `/v1/conversations/executions/{id}/cancel` | 同じ主体 | 会話の local cancel |
| GET | `/health` | 不要 | HTTP process の liveness |
| GET | `/ready` | 不要 | Native execution の受付可否 (未設定時は 503) |
| GET | `/admin/ui` | Basic / 管理セッション | 管理コンソール |
| GET | `/admin/config` | Basic | 現在の設定を確認 |
| POST | `/admin/reload` | Basic | `config.yml` を再読み込み |
| GET | `/admin/browse` | Basic | サーバーのディレクトリを一覧 |
| GET / PUT | `/admin/settings` | Basic | Anthropic の接続設定を取得・更新 |
| POST | `/admin/models` | Basic | モデルを追加 |
| PUT | `/admin/models/{id}` | Basic | モデルを更新 |
| DELETE | `/admin/models/{id}` | Basic | モデルを削除 |
| GET | `/docs` | 不要 | Swagger UI |
| GET | `/openapi.json` | 不要 | OpenAPI スキーマ |

## 明示履歴の会話 API

`HARNESS_CONVERSATION_CONFIG` を設定すると、履歴全体、要求ごとの instructions / tools、出力予算を受け取る `/v1/conversations` が有効になります。
既存の Claude alias の Messages API 接続を使い、Caller が tool を実行します。
SDK session を共有せず、既存 chat / Native Execution API は維持します。
設定例と認証、tool continuation、cancel の契約は [明示履歴の会話 API](docs/features/conversations.md) を参照してください。

## Agent Platform v2 Execution API (Phase 1A)

Phase 1A の execution API は `/v1/capabilities`、`/v1/resources`、`/v1/workspaces`、`/v1/executions` と Attempt、event、artifact、cancel、reconcile、Grant revoke の endpoint を提供します。
詳細な request/resource の対応範囲は [Phase1A 実装記録](docs/features/agent-platform-v2-phase1a.md) を参照してください。

`HARNESS_EXECUTION_CONFIG` を指定した起動時だけ、Caller の Bearer token、immutable resource、Execution Grant、workspace generation、Postgres の durable Attempt を使う execution 経路が有効になります。
設定がない場合はdirect chat API を利用できし、v2 の native dispatch は開始前に `501 unsupported_capability` として拒否されます。

`/health` は liveness 専用で、DB や execution の受付可否を保証しません。
`/ready` は Native execution が設定され、同じ DB session の coordinator lease 所有が検証済みで、受付と watchdog が有効、最後の成功 heartbeat が 10 秒未満の場合だけ 200 を返します。
応答は `{"execution_ready": true, "reason": "ready"}` です。
それ以外は 503 と安定した `reason` を返し、Native execution 未設定時は `native_execution_disabled` になります。
DB pool を持たない store も Native execution 無効として同じ 503 を返し、coordinator を作成しません。
HTTP 取得で DB 接続や lock の再取得は行いません。
理由コードと再起動手順は [systemd runbook](docs/runbooks/systemd-deploy.md#coordinator-lease-と-readiness) を参照してください。

通常の command は immutable image の Docker sandbox で実行します。
Native command は管理者が `native_worker: "systemd-bwrap-v1"` を明示した場合だけ有効になり、systemd cgroup と bubblewrap、network none、workspace-only write、allowlist environment を適用します。
Native への自動 fallback はありません。

Claude agent は固定した runtime profile と provider credential を使い、CLI の builtin tools、ambient settings、plugin、任意の MCP、skill、autonomous subagent を有効にしません。
SDK MCP の `builtin:sandbox-exec@1` と、Caller が固定した [Native client tools / Approval](docs/features/agent-platform-v2-client-tools.md) を個別に許可できます。
Agent の image input は同じ Caller が所有し Grant に含めた immutable ArtifactRef に限り、PNG、JPEG、GIF、WEBP の実 signature、digest、provenance を検証します。
image は 1 枚 20 MiB、合計 20 MiB、最大 10 枚までです。

`ArtifactCaptureSpec` による workspace 相対 artifact は confirmed stop 後だけ収集します。
bytes の保存と照合後に、media type、digest、manifest を terminal transaction に保存します。
保存先は Postgres / Local FS / S3 (MinIO) から選択できます。設定と復旧条件は [Artifact 保存 backend](docs/features/artifact-storage.md) を参照してください。
required artifact の欠落や収集失敗は `status=failed`、`reason=output_contract_error` になり、未確認停止では writer lease を保持します。
`/v1/chat/completions` は Native 有効時に [同じ実行基盤の互換 adapter](docs/features/agent-platform-v2-compatibility.md) を使い、Native 無効時は既存経路を維持します。
`safe_resume`、`strict_cost`、`operation_journal`、Caller 制御の圧縮など未保証の capability 要求は開始前に拒否します。
TaskHub との Coding / Verification / fresh Repair の縦断試験は完了しています。
Remote Worker は、管理者が mTLS enrollment と shared filesystem binding を固定した場合に限り、Linux / CPU / sandbox command の実行を提供します。独立 remote root への workspace 自動転送、GPU、agent/provider 経路は未対応です。
Coding / Judge / integration queue / Child Run の workflow は TaskHub が所有します。
Memory Platform、外部 MCP、圧縮・予算の追加保証は引き続き実装中です。

Remote Worker server は Caller token を受け付けず、管理者専用 JSON config からだけ起動します。
`harness-remote-worker --config /etc/ahs/remote-worker.json` は固定 image digest、worker 世代、gateway/server 証明書、shared workspace challenge を読み込み、登録済み binding 以外を拒否します。
config と鍵・証明書は group/world-readable にせず、`workspace_root` 外の path や URL credential を指定しないでください。

## 前提

- Python 3.11 以上
- `claude` CLI が同じマシンに入っていて、Max サブスクにログイン済みであること  
  (SDK は CLI の認証情報をそのまま使うので API キーは不要)
- `provider: codex` を使う場合は ChatGPT 認証済みであること。既定では Python SDK 同梱の互換 Codex CLI を使う
- `provider: cursor` を使う場合は Cursor SDK の local agent 用 API key を設定すること。bridge は SDK に同梱され、旧 `cursor-agent` CLI / PATH login は不要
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

### v1 の print CLI 設定

`cli.print` の各 route と参照先の subscription connection に同じ `profile` を設定します。
たとえば `connections.antigravity-cli.profile: agy` を追加します。
`execution.json` の `drivers["cli.print"].cli_binary` に agy のパスを書いていた場合は、
同じパスを `drivers["cli.print"].profile_binaries.agy` に移します。
`antigravity.agy` は永続ストリームと既存セッションの再開を扱います。
この driver の route の接続でコンソールの CLI ログインやクォータ確認を使う場合も、connection に `profile: agy` を設定します。
上書きパスが `drivers["antigravity.agy"].cli_binary` にある場合は、print CLI 用にも同じパスを `drivers["cli.print"].profile_binaries.agy` に設定します。
`GET /v1/capabilities` はチャット能力を `direct_chat` として公開します。Task Hub 側も同じ値を使うリリースに更新します。
この更新で print CLI のプロファイルダイジェストが変わるため、旧ダイジェストで受理済みの未開始 attempt は更新前に処理を終えるか、更新後に新規リクエストとして受理し直します。

### 2026-11-20 の設定更新

必要な `defaults` の値を各 alias に移し、トップレベルの `defaults` と `clients.*.token_env` を削除します。
`models.*.execution: legacy` を `direct` に書き換えます。
機械側の `execution.json` からはトップレベルの `legacy_bearer` と `runtime_profiles` を削除します。
旧設定からの移行の詳細は [運用ガイド](docs/usage-guide.md#2026-11-20-の更新前に必要な移行) を参照してください。
`worker_capabilities.local-legacy-agent` を明示している場合も削除します。
host の print CLI 用には `local-print-cli` が自動登録されます。
管理用パスワードを旧環境変数 `API_KEY` に設定していた場合は `HARNESS_TOKEN` に移します。
Playground は管理用の HTTP Basic 認証を使います。
`scripts/memory-refresh.sh` には `secretary-cron` を許可した Client API キーを `AHS_API_KEY` として渡します。

`training_acks` がある場合、変更した alias の承諾は新しい preset に対して再承諾してください。
移行スクリプトは YAML を再シリアライズするため、変更時にはコメントと書式が失われます。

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

`config.yml` でモデルごとの preset を定義します。`models` のキーがそのまま `/v1/models` が返すモデル名になります。

このファイルは gitignore 対象で、認証トークンが平文で同居します。`config.example.yml` をコピーして作成してください。

```bash
cp config.example.yml config.yml
```

### 主なトップレベルセクション

| セクション | 役割 |
|---|---|
| `models` | preset の実体。キーが公開モデル名になる |
| `mcps` | 共有 MCP server 定義。`mcp_refs` で参照 |
| `prompt_files` | 共有 system prompt file。`prompt_file_refs` で参照 |
| `skill_definitions` | 共有 Skill 定義。`skill_refs` で参照 |
| `agent_definitions` | 共有 subagent 定義。`agent_refs` で参照 |
| `routes` | driver・model・接続先・credential の組。alias の `route` で参照 |
| `settings` | provider 認証情報。コンソールの Secrets → Server settings と Providers で更新 |

共有リソースは `*_refs` に**記載した順**で合成され、preset 内の inline 設定が最後に勝ちます。

alias の省略項目には `ModelPreset` の既定値が適用されます。
未知のモデル名には 404 を返します。

### 最小例

```yaml
mcps:
  example-mcp:
    description: HTTP 型 MCP の例
    server:
      type: http
      url: "http://127.0.0.1:9000/mcp/"
      headers:
        Authorization: "Bearer <YOUR_MCP_TOKEN>"

models:
  harness-chat:
    provider: claude
    model: claude-sonnet-5
    cwd: ~/harness-workspace        # 作業ディレクトリ (省略時もこの値。~ は展開される)
    bare: true                      # CLAUDE.md / MCP / skills の自動検出を無効化
    permission_mode: bypassPermissions
    deny:
      - "Bash(rm -rf*)"
    mcp_refs: [example-mcp]

  codex-coding:
    provider: codex
    model: gpt-5.1-codex
    cwd: ~/harness-workspace
    allow_cwd_override: true
    cwd_allowed_roots: [~/harness-workspace]   # allow_cwd_override とセットで必須
    codex:
      sandbox: workspace-write
      # codex_bin: ~/.local/bin/codex  # SDK 同梱版以外を意図して使う場合だけ指定
```

provider 別の最小形 (`claude` / `codex` / `cursor` / `gemini` / `antigravity`) と参照機構の
実演は [config.example.yml](./config.example.yml) にあります。

Task Hub / secretary / memory 系のように隔離・deny・認証ヘッダを作り込んだ実戦的な preset の形は
[config.recipes.yml](./config.recipes.yml) に、秘密情報を伏せた状態でまとめてあります
(`config.yml` は gitignore 対象のため、本番 preset の形を version 管理下に残す場所を兼ねています)。

### 詳細ドキュメント

キーの網羅的な仕様と、過去に踏まれた事故は skill 束の側にまとめてあります。

| 知りたいこと | 読む先 |
|---|---|
| キーの意味・型・既定値・解決順序・起動時に落ちる不変条件の一覧 | [references/schema.md](./skills/harness-config-bundle/skills/harness-config/references/schema.md) |
| 沈黙して間違う罠と過去の事故録 | [references/pitfalls.md](./skills/harness-config-bundle/skills/harness-config/references/pitfalls.md) |
| skill 束の作り方 | [skills/README.md](./skills/README.md) |

正本は `src/harness/config.py` です。ドキュメントと食い違ったら実装を信じてください。

### 検証と反映

`config.py` は import 時に設定を読み込んで全検証を走らせます。

```bash
HARNESS_CONFIG=config.yml .venv/bin/python -c "import harness.config as c; c.get_config()"
```

無言で終了すれば通過、`ValidationError` なら該当キーとともに理由が出ます。
**検証を通してから** サーバーを再起動するか、`POST /admin/reload` で即時反映してください。
設定だけの変更に再起動は不要です。

### provider ごとの前提

- `provider: codex` — ローカルの Codex を SDK 経由で呼びます。認証は `codex login` と共有 (`~/.codex/auth.json`)
- `provider: cursor` — Cursor SDK の local agent を呼びます。**SDK 移行済み (2026-07-14) のため、CLI 時代の `output_format` / `stream_partial_output` / `force` / `command` / `args` / `resume_flag` は黙って無視されます**
- `provider: gemini` — `gemini --output-format stream-json` を subprocess で呼びます。headless 実行には workspace trust が要るため `gemini.skip_trust: true` を明示してください
- `provider: antigravity` — `agy --print` を subprocess で呼びます。Google AI Pro / Ultra など個人サブスク枠では Gemini CLI よりこちらを推奨します。plain text 出力のため、streaming API では最終応答を 1 chunk として返します

Provider の認証情報は Admin UI の `Settings > Provider Credentials` からも保存できます。優先順位は `config.yml` の `settings`、環境変数、Claude の OAuth (`~/.claude/.credentials.json`) の順です。secret は取得 API で設定有無と末尾 4 文字だけを返し、UI からは write-only です。

## 環境変数 (.env)

| 変数 | 説明 | 既定値 |
|------|------|--------|
| `HARNESS_TOKEN` | 管理画面の Basic パスワード | なし |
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
| `HARNESS_CONVERSATION_CONFIG` | 明示履歴会話の JSON 設定パス (起動時に読み込み) | 未設定 = 無効 |

Postgres の全項目を設定するとセッションが永続化され、再起動後も会話を継続できます。  
いずれかが未設定の場合はインメモリのみ (再起動で会話がリセット)。

## 動作確認

Endpoint で発行したクライアント API キーを `AHS_API_KEY` に設定します。

```bash
# ヘルスチェック
curl http://localhost:8000/health

# モデル一覧
curl -H "Authorization: Bearer $AHS_API_KEY" http://localhost:8000/v1/models

# チャット (同期)
curl http://localhost:8000/v1/chat/completions \
  -H "Authorization: Bearer $AHS_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"model": "harness-chat", "messages": [{"role": "user", "content": "自己紹介してください"}]}'

# ストリーミング
curl http://localhost:8000/v1/chat/completions \
  -H "Authorization: Bearer $AHS_API_KEY" \
  -H "Content-Type: application/json" \
  --no-buffer \
  -d '{"model": "harness-chat", "messages": [{"role": "user", "content": "長めの返答をお願いします"}], "stream": true}'

# 画像入力 (OpenAI / Open WebUI 互換 content parts)
curl http://localhost:8000/v1/chat/completions \
  -H "Authorization: Bearer $AHS_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"model":"harness-chat","messages":[{"role":"user","content":[{"type":"text","text":"この画像を説明してください"},{"type":"image_url","image_url":{"url":"https://example.com/image.png"}}]}]}'

# 会話継続 (会話キー指定)
curl http://localhost:8000/v1/chat/completions \
  -H "Authorization: Bearer $AHS_API_KEY" \
  -H "Content-Type: application/json" \
  -H "X-Conversation-Key: my-session-001" \
  -d '{"model": "harness-chat", "messages": [{"role": "user", "content": "続きを話しましょう"}]}'
```

## Open WebUI から使う

Settings → Connections → OpenAI API:

- **API Base URL**: `http://<このマシンのIP>:8000/v1`
- **API Key**: Endpoint で発行したクライアント API キー

保存するとモデル選択に `config.yml` で定義したモデルが表示されます。  
Open WebUI はストリーミングに対応しており、タイピング表示でリアルタイムに応答が流れます。
画像添付も `image_url` content part として受け取れます。画像入力に対応する provider は Claude / Codex / Cursor です。Codex / Cursor は base64 data URL のみ対応します。

## 管理 Web UI

`http://localhost:8000/admin/ui` でブラウザから設定を確認・変更できます。旧管理 UI は 2026-11-20 に撤去しました。

`HARNESS_TOKEN` を設定している場合は HTTP Basic 認証で保護され、初回アクセス時にブラウザのダイアログで認証情報を求められます。
- ユーザー名: `HARNESS_BASIC_USER` (既定値 `harness-service`)
- パスワード: `HARNESS_TOKEN`

機能:
- モデル一覧の確認・追加・編集・削除
- [MCP の疎通確認](docs/features/admin-mcp-connection-probe.md)（未保存の JSON に対して接続・初期化・ツール一覧を確認）
- Machine の **Reload config.yml** でサーバーの設定を再読み込み
- パス入力欄からサーバー上のディレクトリやファイルを選択
- Secrets の **Server settings** で Anthropic base URL と認証トークンを管理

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

