# Kotoyose v2.4.0 (Pure Rust)

**ことばひとつで、いつもの AI を呼び寄せる。**

[English](README.en.md) / [Apache-2.0](LICENSE)

Kotoyose は、公式 AI CLI と OpenAI 互換接続先を alias にまとめるセルフホストサーバーです。
alias に接続、モデル、prompt、skill、MCP、実行場所、権限を定義し、OpenAI 互換チャット API から呼び出します。
管理者は Console UI で接続と会話を管理できます。

## Pure Rust の構成

v2 は単一の Cargo workspace です。
ランタイムは 100% Pure Rust で、`kotoyose-server` と `kotoyose-child-app` の実行に Python は一切不要です。
任意で使うビルドとリリースのパッケージ用スクリプト (`scripts/*.py`、`child-app/installer/`) は、Python 3.11 以降の標準ライブラリだけを使います。
OpenSSL への依存はなく、TLS には `rustls` を使います。
各 provider CLI の導入要件は別途確認してください。

| Crate | 責務 |
| --- | --- |
| `kotoyose-server` | axum HTTP API、管理機能、埋め込み Console UI、Child mTLS |
| `kotoyose-cli` | 設定ファイルの検証 |
| `kotoyose-child-app` | Windows / Linux のネイティブ子機 (`child-app/`) |
| `kotoyose-runtime` | Claude / Codex / ACP / OpenAI 互換 driver、quota、隔離 |
| `kotoyose-storage` | PostgreSQL、会話取り込み、暗号化 secret、API key |
| `kotoyose-protocol` | API、SSE、provider 宣言、Host / Child 通信の型 |
| `kotoyose-domain` | Config v2、検証、配置と権限のポリシー |

## クイックスタート

### Linux x64 向けの配布バイナリを使う

実行先に、利用する provider CLI を導入してください。
musl で静的リンクした配布版は NSS による mDNS の `.local` 名や LDAP / SSSD のユーザーを解決できません。接続先には IP アドレスまたは DNS 名を使ってください。
Linux で隔離実行 (`place: isolated`) を使う場合は `bwrap` が必要です。
PostgreSQL は任意です。未設定の場合、Host はインメモリで動作します。

公開リポジトリの GitHub Releases から `kotoyose-<版>-linux-x64.tar.gz` と対応する `.sha256` を同じディレクトリにダウンロードします。
以下の `2.4.0` は、ダウンロードした版に置き換えてください。
SHA-256 の照合に成功すると展開に進みます。

```sh
version=2.4.0
archive="kotoyose-${version}-linux-x64.tar.gz"
sha256sum -c "${archive}.sha256" && tar -xzf "$archive" && cd "kotoyose-${version}"
```

展開先で設定見本をコピーします。

```sh
cp config.example.yml config.yml
cp .env.example .env
```

`config.yml` の接続、モデル、作業ルートを利用環境に合わせて編集し、`.env` に必要な環境変数を設定します。
管理機能をローカル開発環境の外で公開する場合は、起動前に `KOTOYOSE_TOKEN` を設定してください。
Host は `.env` を自動で読み込まないため、端末から起動する場合は `.env` をシェルで読める形式で記述し、変数をエクスポートします。

```sh
set -a
. ./.env
set +a
bin/kotoyose-cli validate --config config.yml && bin/kotoyose-server
```

systemd で常駐させる場合は、同梱の `kotoyose.service.example` を使います。
`/opt/kotoyose` を実際の展開先に変更し、`__DEPLOY_USER__` を実行ユーザー名、`__DEPLOY_UID__` をその UID、`__SERVICE_PATH__` を provider CLI などを含む実行環境の PATH に置き換えてください。
unit は展開先の `.env` を `EnvironmentFile` として読み込みます。

### ソースからビルドする

[Cargo.toml](Cargo.toml) が要求する Rust と、ネイティブ依存のビルド用 C/C++ ツールチェーンを用意します。
リポジトリのルートで実行します。

```sh
cargo build --release -p kotoyose-server -p kotoyose-cli
cp config.example.yml config.yml
cp .env.example .env
target/release/kotoyose-cli validate --config config.yml
# 起動前に .env で設定した変数をプロセス環境へ読み込む。
target/release/kotoyose-server
```

見本の接続、モデル、作業ルートを、導入済み CLI と許可する作業場所に合わせて編集してください。
サーバーはプロセス環境を読み、`.env` を自動では読み込みません。
ローカル開発以外で管理機能を公開する前に `KOTOYOSE_TOKEN` を設定します。
HTTP 接続先 (既定ポート `8000`) の `/admin/ui` を開き、接続、alias、client と Client API key を設定します。
v2 ネイティブ Console UI は `assets/console/` からバイナリへ埋め込まれ、別のフロントエンドビルドは不要です。
`/v1/*` には管理認証とは別の Client Bearer key を使います。

開発時は `./dev.sh` でも起動できます。
systemd では [.env を読み込むサービスのテンプレート](infra/systemd/harness.service.in) を環境に合わせて展開し、release バイナリを起動します。

## Provider と利用枠

Rust driver は Claude、Codex、ACP CLI、OpenAI 互換接続先を扱います。
Claude、Codex、Grok Build、Antigravity の quota probe は Host と Child の両方で Pure Rust により実行し、Child との通信は mTLS を使います。
Cursor は status probe に対応しますが、status を利用枠の実測値として扱いません。
使える操作は CLI、provider 宣言、Child のポリシーによって決まります。

## Library

prompt と skill は、本文を Kotoyose が保存する管理型 (既定) と、外部ファイルを正本にするリンク型を選べます。
Console から本文と skill の付属ファイル (`references/` 等) を編集できます。
skill は既定で、名前・説明・`SKILL.md` の場所だけを渡し、エージェントが必要なときに読みます (`skills_mode: index`)。
本文をそのまま渡す `inline` も選べます。
MCP の headers / env には `secret:NAME` で Secrets を参照でき、Console から接続確認と Secrets への移行ができます。

## Windows と Linux の Child

`kotoyose-child-app` v2.4.0 は Pure Rust の子機エージェントです。
Windows インストーラーは 14 MB で、Python の同梱はありません。
Host に `KOTOYOSE_CHILD_PORT=8443` を設定して mTLS WebSocket を有効にし、Child の登録後、子機側で provider と workspace を許可します。
`Operation::Turn` / `Status` / `Quota` / `SessionCollect` と、`app-update/1` による自動更新に対応します。
会話収集は子機ポリシーの明示許可が必要で、送信前に機密内容を除去します。

## 安全性

**`place: local` は、ファイルシステムやネットワークの信頼境界ではありません。**
CLI はサーバーを動かす利用者の権限で起動し、`surface` と承認設定は OS レベルの隔離の代わりになりません。
信頼できない入力やコードを扱う実行、サンドボックスが必要な実行には、Linux の `bwrap` を使う `place: isolated` を指定してください。
`isolated` が制限するのは主にファイルシステムです。ネットワークは Host と共有するため、通信の制限は別途用意してください。
隔離実行の CLI には利用者の普段のホームを見せないため、隔離用の接続には Kotoyose 専用の `config_dir` を指定し、公式 CLI でログインします。

Linux の隔離実行は `bwrap` の `--unshare-all --share-net --cap-drop ALL` を使います。
バイナリとツールを厳密な読み取り専用 bind で公開し、Host の secret を除外します。
Full 権限には明示的な `Surface::Full` の認可が必要で、Child の unrestricted 実行には子機側の承認も必要です。
`/admin/browse` と `/admin/imports/run` は allowed-roots を強制します。
`GET /admin/config` と `PUT /admin/settings/provider-order` のレスポンスは secret をマスクし、`output_guard` は出力中の secret を除去します。
設定の詳細は [利用ガイド](docs/usage-guide.md)、脆弱性報告は [Security policy](SECURITY.md) を参照してください。

## 検証

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
node --test tests/*.mjs 'assets/console/js/**/*.test.mjs'
```

稼働中の Host に対する E2E スモークは `tests/smoke/e2e-v2.mjs` です。手順は [利用ガイド](docs/usage-guide.md) を参照してください。

## 文書

- [文書一覧](docs/README.md)
- [利用ガイド](docs/usage-guide.md)
- [provider の追加](docs/adding-a-provider.md)
- [ロードマップ](docs/ROADMAP.md)
- [変更履歴](CHANGELOG.md)
