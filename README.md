# Agent Harness Server

**契約している AI を、ひとつの API にまとめる。トークンは抜かずに。**

[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![Python 3.11+](https://img.shields.io/badge/python-3.11%2B-blue.svg)](pyproject.toml)

[English](README.en.md)

Agent Harness Server (AHS) は、Claude Code、OpenAI Codex、Cursor、Google Antigravity、xAI Grok Build を、手元のサーバーからひとつの OpenAI 互換 API として使えるようにするセルフホストのハーネスです。各社の**公式の CLI と SDK をそのまま動かし**、その入出力を API に変換します。コーディングエージェントは jail に閉じ込めて走らせ、通信先も絞ります。

## なぜ作ったのか

AI のサブスクリプションを複数契約していても、それぞれが使えるのは専用のアプリや CLI の中だけです。自分のチャット UI や n8n、Discord の bot、タスク管理から同じ AI を呼びたいと思うと、壁が 2 つあります。

- **API は別料金。** サブスクで払っている枠は、API からは使えません。
- **代わりの道具は危うい。** サブスクを外部から使う道具の多くは、ログイントークンを取り出して非公式に呼び出します。規約に触れやすく、アカウント停止の危険があります。

AHS は、この 2 つを「公式の CLI / SDK を、公式の使い方のまま動かす」ことで両立します。ログインは各社の公式の手順で行い、トークンは CLI 自身が持ちます。AHS はトークンを読みも転送もしません。

## できること

- **ひとつの口で全部の AI。** `POST /v1/chat/completions` は OpenAI 互換です。Open WebUI、n8n、OpenAI SDK、curl から、そのまま使えます。クライアントが指定するのは alias (例: `secretary-chat`) なので、裏の provider や model は設定ひとつで差し替えられます。
- **トークンを抜かない。** ログインはコンソールから公式の手順で行います (コードの貼り付け、ブラウザ、デバイスコード)。ログイン情報は AHS 専用のディレクトリに置き、個人の設定とは分けます。
- **エージェントを閉じ込める。** コーディングエージェントは jail (bubblewrap やコンテナ) の中で動きます。通信できるのは許可した宛先だけです。出力に認証情報が混ざっていれば、外に出る前に止めます。
- **学習に使われる経路は、明示の承諾が要る。** 接続ごとに「入力が学習に使われるか」を宣言します。使われる (または不明な) 経路では、MCP やツールなどの機能は既定で使えません。使うには alias ごとに承諾が要ります。
- **残量が見える。** 各社の公式の口 (CLI の `/usage` など) から、5 時間枠や週の枠の残りを取り、ダッシュボードに出します。
- **CLI の導入もコンソールから。** 版を固定し、配布物の整合性を照合してから導入します。配布物に含まれる script は実行しません。
- **タスク実行 API。** `POST /v1/executions` で、外部のタスク管理がコーディングエージェントを jail で走らせ、差分を受け取れます。上限時間、利用枠の待ち合わせ、中止、再開に対応しています。

## しくみ

```mermaid
flowchart LR
    subgraph clients[クライアント]
        A[Open WebUI / n8n / bot]
        B[タスク管理]
    end
    subgraph ahs[Agent Harness Server]
        API["/v1/chat/completions<br/>/v1/executions"]
        ALIAS[alias] --> ROUTE[route] --> CONN[connection]
        CONSOLE[管理コンソール]
    end
    subgraph places[実行場所]
        HOST[host]
        JAIL["jail<br/>通信先を許可リストで制限"]
    end
    A --> API
    B --> API
    API --> ALIAS
    CONN --> HOST
    CONN --> JAIL
    HOST --> CLI["公式 CLI / SDK<br/>claude · codex · cursor agent · agy · grok"]
    JAIL --> CLI
    CLI --> P[(各社のサービス)]
```

- **connection** は「どのアカウントを、どう認証するか」と、学習の方針です。
- **route** は「どの driver で、どの model を、どの connection で」です。
- **alias** は、クライアントが指定する名前です。route と、使ってよい道具や実行場所を束ねます。
- **client** と **API キー** は「誰が、どの alias を、どこで使ってよいか」です。

## 対応している AI

| AI | 認証の方法 | chat (host) | coding (jail) | 残量 |
| --- | --- | :---: | :---: | :---: |
| Claude (Claude Code / Agent SDK) | CLI ログイン、setup token、API キー、Anthropic 互換 endpoint | ✓ | ✓ | ✓ |
| OpenAI Codex | ChatGPT ログイン、API キー、独自の model provider | ✓ | ✓ | ✓ |
| Cursor | CLI ログイン、SDK の API キー | ✓ | ✓ (CLI) | — |
| Google Antigravity | CLI ログイン、SDK の API キー / Vertex | ✓ | ✓ (CLI) | ✓ |
| xAI Grok Build | CLI ログイン | ✓ | ✓ | ✓ |

実際に使えるかは、契約しているプラン、OS、導入した CLI の版によります。driver ごとの詳細は [設定例](config.example.yml) を参照してください。

## 大事な注意

サブスクリプションを自動化して使うことは、各社の利用規約の対象です。**規約を守る責任は利用者にあります。** AHS は各社の CLI やバイナリを同梱しません。利用者の環境に、公式のものを導入して使います。AHS は各社と提携していません。各商標はそれぞれの権利者に帰属します。

## はじめる

必要なもの: Linux、Python 3.11 以上、[`uv`](https://docs.astral.sh/uv/)。API キーの保存とタスク実行 API には PostgreSQL、jail には `bwrap` と Linux の名前空間 (またはコンテナ用の Docker) が要ります。

```sh
git clone '<PUBLIC_REPOSITORY_URL>' agent-harness-server
cd agent-harness-server
uv sync
cp .env.example .env
cp config.example.yml config.yml
mkdir -p ~/harness-workspace
```

`.env` に管理用のパスワード `HARNESS_TOKEN` を設定します。API キーを再起動後も残すなら、PostgreSQL の接続設定 (`POSTGRES_URL`、`POSTGRES_PORT`、`POSTGRES_USER`、`POSTGRES_PASSWORD`、`POSTGRES_DB`) も設定します。

いちばん手早く試すなら、Anthropic の API キーを使います。`.env` に `ANTHROPIC_API_KEY` を設定し、`config.yml` の `claude-token` 接続を `kind: api_key`、`secret: "env:ANTHROPIC_API_KEY"` に変えて `quota_from` を消します。`data_policy` はアカウントの設定に合わせ、`claude-sonnet` route の model は、その key で使えるものにします。最後に、`clients` の `chat-app` を有効にします。

```sh
uv run uvicorn harness.app:app --host localhost --port 8000
```

[コンソール](http://localhost:8000/admin/ui) を開き、`HARNESS_BASIC_USER` (既定は `harness-service`) と `HARNESS_TOKEN` でログインします。**Endpoint** で `chat-app` の API キーを発行して、呼んでみます。

```sh
AHS_API_KEY='<CLIENT_API_KEY>'
curl http://localhost:8000/v1/chat/completions \
  -H "Authorization: Bearer $AHS_API_KEY" \
  -H 'Content-Type: application/json' \
  -d '{"model":"harness-chat","messages":[{"role":"user","content":"こんにちは"}]}'
```

サブスクリプションで使うときは、コンソールの **Providers** で接続を作り、公式の手順でログインします。

## API

| endpoint | 用途 |
| --- | --- |
| `POST /v1/chat/completions` | OpenAI 互換の chat。ストリーミングと画像入力に対応 |
| `GET /v1/models` | その API キーで使える alias の一覧 |
| `POST /v1/conversations/executions` | 呼び出し側が履歴を渡す会話 (設定したときだけ) |
| `POST /v1/executions` | タスク実行 API (設定したときだけ) |
| `GET /health`、`GET /ready` | 稼働の確認と、タスク実行の受付の可否 |
| `GET /admin/ui` | 管理コンソール |

起動中のサーバーの [`/docs`](http://localhost:8000/docs) で、すべての API を OpenAPI として確かめられます。

## 設定

- [`config.example.yml`](config.example.yml): connection、route、alias、client の例。置き場所は `HARNESS_CONFIG` で変えられます。
- [`execution.example.json`](execution.example.json): マシンの実行設定 (jail、driver、実行環境) の例。読み込み先は `~/.config/agent-harness/execution.json` (または `$XDG_CONFIG_HOME/agent-harness/execution.json`) で、`HARNESS_EXECUTION_CONFIG` で変えられます。
- [`conversation.example.json`](conversation.example.json): 履歴を渡す会話 API の設定の例。
- 設計の判断: [接続のモデル](docs/adr/0004-connections.md)、[残量を公式の口から取る](docs/adr/0007-quota-from-official-sources.md)。

## これから

- OpenAI 互換の endpoint を provider として扱い、Gemini の無料枠や OpenRouter などを同じ口で使えるようにする。
- provider を足しやすくする作り (宣言ひとつで足せる provider) を、実際に足す provider に合わせて整える。

## 開発に参加する

Issue と Pull Request を歓迎します。送る前に、次を流してください。

```sh
uv sync --extra dev
uv run ruff check src tests
uv run pytest -q
```

脆弱性は Issue ではなく、GitHub の非公開の報告機能で知らせてください。詳しくは [SECURITY.md](SECURITY.md) にあります。

## ライセンス

[Apache License 2.0](LICENSE)
