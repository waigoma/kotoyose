# Agent Harness Server

[English](README.md)

Agent Harness Server (AHS) は、Claude Code と Claude Agent SDK、OpenAI Codex、Cursor、Google Antigravity、xAI Grok Build をまとめて使えるセルフホスト型のサーバーです。既存のクライアント向けに OpenAI 互換のチャット API を提供し、エージェントやコマンドの実行はネイティブ実行 API で管理できます。ブラウザーから使える管理コンソールも備えています。

## 主な機能

- サブスクリプション認証には公式 CLI または SDK を使います。管理対象の CLI は専用のホームディレクトリを使い、公式ランタイム自身が認証するため、AHS がログイントークンを取り出して再利用する必要はありません。明示的に渡した認証情報も接続設定から参照できます。
- 対応する隔離実行では jail を使います。プロバイダーへの外向き通信を許可リストで制限でき、認証情報の漏えい検査を有効にすると、チャット応答と実行成果物を検査します。
- 名前付きの接続ごとにデータポリシーを指定します。`trains` または `unknown` の経路では機密情報に関わる機能が既定で制限されます。対応する機能を許可するには、エイリアスごとに明示的な承諾が必要です。
- クライアント API キーは、利用できるエイリアス、実行場所、機能を定めるポリシーにひも付きます。コンソールでは使用量と取得可能な利用枠を確認でき、対応プラットフォームではバージョンを固定し、完全性を検証した公式 CLI をインストールできます。

## プロバイダーと認証

表は実装されている経路を示します。実際の利用可否はアカウント、ランタイム、プラットフォームに依存します。利用枠はプロバイダーが報告する情報です。

| プロバイダー | ドライバー | 認証 | ホストでのチャット | jail でのコーディング | 利用枠 |
| --- | --- | --- | --- | --- | --- |
| Claude | `claude.agent-sdk` | CLI ログイン、公式 setup token、API キー、カスタム Anthropic 互換エンドポイント | 対応 | ネイティブワーカーの設定が必要 | CLI の使用量照会 |
| OpenAI Codex | `codex.app-server` | ChatGPT ログイン、API キー、カスタムモデルプロバイダー | 対応 | ChatGPT ログインで対応 | app-server のレート制限 |
| Cursor | `cursor.sdk`、`cli.print` (`cursor`) | SDK 用 API キー、CLI ログイン | 対応 | CLI のみ | 照会機能なし |
| Google Antigravity | `antigravity.agy`、`antigravity.sdk`、`cli.print` (`agy`) | Google CLI ログイン、SDK 用 API キーまたは Vertex の認証情報 | 対応 | Print CLI のみ | CLI の使用量照会 |
| xAI Grok Build | `cli.print` (`grok`) | CLI ログイン | 対応 | 対応 | ACP の課金情報照会 |

## 重要なお知らせ

サブスクリプションを自動化で利用する場合は、各プロバイダーの利用規約が適用されます。規約の遵守は利用者の責任です。AHS はプロバイダーのバイナリを同梱していません。公式 SDK の依存関係を通じて配布されるものや、対応する場合にコンソールから導入できるものを含め、利用者の環境にインストールした公式バイナリを使います。AHS は各プロバイダーと提携していません。商標はそれぞれの権利者に帰属します。

## 動作要件

- Linux、Python 3.11 以降、`uv` が必要です。
- クライアント API キーの永続化とネイティブ実行には PostgreSQL が必要です。
- 使用する経路に対応した公式ランタイムと認証情報を用意してください。Antigravity SDK を使う場合は `antigravity` extra をインストールします。
- 隔離実行でコンテナ型ワーカーを使う場合は Docker を設定します。ネイティブの bubblewrap ワーカーには `bwrap` と Linux の名前空間が必要です。systemd ワーカーには systemd ユーザーマネージャーも必要です。Codex の隔離実行ではルートファイルシステムも設定します。

## クイックスタート

新規チェックアウトで、`<PUBLIC_REPOSITORY_URL>` をクローン URL に置き換えて実行します。

```sh
git clone '<PUBLIC_REPOSITORY_URL>' agent-harness-server
cd agent-harness-server
uv sync
cp .env.example .env
cp config.example.yml config.yml
mkdir -p ~/harness-workspace
```

`.env` に `HARNESS_TOKEN` を設定します。再起動後もクライアント API キーを使う場合は、用意した PostgreSQL データベースの接続設定 (`POSTGRES_URL`、`POSTGRES_PORT`、`POSTGRES_USER`、`POSTGRES_PASSWORD`、`POSTGRES_DB`) も `.env` に設定します。サンプルの `harness-chat` を使うには、`.env` に `ANTHROPIC_API_KEY` を設定し、`claude-token` 接続を `kind: api_key`、`secret: "env:ANTHROPIC_API_KEY"` に変更して `quota_from` を削除します。`data_policy` はアカウントの設定に合わせ、`claude-sonnet` 経路にはキーで利用できるモデルを指定します。`clients` のサンプルポリシー `chat-app` を有効にします。

```sh
uv run uvicorn harness.app:app --host localhost --port 8000
```

[コンソール](http://localhost:8000/admin/ui) を開き、`HARNESS_BASIC_USER` (既定値は `harness-service`) と `HARNESS_TOKEN` でログインします。**Endpoint** で `chat-app` 用のキーを発行し、以下のコマンドで使います。

```sh
AHS_API_KEY='<CLIENT_API_KEY>'
curl http://localhost:8000/v1/chat/completions \
  -H "Authorization: Bearer $AHS_API_KEY" \
  -H 'Content-Type: application/json' \
  -d '{"model":"harness-chat","messages":[{"role":"user","content":"Say hello."}]}'
```

## 基本概念

- **接続 (connection)** は、アカウントやエンドポイント、その認証、データポリシーを定義します。
- **経路 (route)** は、ドライバー、モデル、接続を選びます。
- **エイリアス (alias)** は、クライアントが指定するモデル名として経路を公開します。
- **クライアントポリシー** は、許可するエイリアス、実行場所、機能を定めます。
- **クライアント API キー** は、ひとつのクライアントポリシーに基づいてリクエストを認証します。
- 実行場所は、ホストで実行する `host` と、対応する処理を jail で実行する `isolated` です。

## API の概要

| エンドポイント | 用途 |
| --- | --- |
| `POST /v1/chat/completions` | OpenAI 互換チャット。ストリーミングにも対応します。 |
| `GET /v1/models` | クライアントが利用できるモデルエイリアスを一覧表示します。 |
| `GET /v1/conversations/models`、`POST /v1/conversations/executions` | 設定すると、呼び出し側が渡す履歴で Claude Messages API の会話を扱えます。 |
| `POST /v1/executions` | 設定するとネイティブ実行を開始できます。 |
| `GET /health`、`GET /ready` | プロセスの稼働状態とネイティブ実行の受付可否を確認します。 |
| `GET /admin/ui` | 管理コンソールを表示します。 |

起動中のサーバーで [`/docs`](http://localhost:8000/docs) を開くと、操作可能な OpenAPI ドキュメントを参照できます。

## 設定とドキュメント

- [設定例](config.example.yml) には接続、経路、エイリアス、クライアントポリシーの例があります。既定の `config.yml` は `HARNESS_CONFIG` で変更できます。
- [実行設定例](execution.example.json) をもとに、マシンの実行設定を作成できます。読み込み先は `~/.config/agent-harness/execution.json` (または `$XDG_CONFIG_HOME/agent-harness/execution.json`) で、`HARNESS_EXECUTION_CONFIG` で場所を変えられます。
- [会話設定例](conversation.example.json) をもとに、必要に応じて `HARNESS_CONVERSATION_CONFIG` が指す JSON ファイルを作成できます。
- 設計判断の記録では、[接続モデル](docs/adr/0004-connections.md) と [プロバイダーの利用枠の取得元](docs/adr/0007-quota-from-official-sources.md) を説明しています。

## コントリビュート

Issue と Pull Request を歓迎します。変更を提出する前に、開発用チェックアウトで以下のコマンドを実行してください。

```sh
uv sync --extra dev
uv run ruff check src tests
uv run pytest -q
```

## セキュリティ

脆弱性は GitHub の非公開報告機能でお知らせください。詳しくは [セキュリティポリシー](SECURITY.md) を参照してください。

## ライセンス

[Apache License 2.0](LICENSE) です。
