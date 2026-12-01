# Kotoyose v2.0.0 利用ガイド

## 導入と起動

Host と Child は Pure Rust です。
単一 Cargo workspace の構成と必要な Rust toolchain は [README](../README.md) と [Cargo.toml](../Cargo.toml) を参照してください。
TLS は `rustls` を使い、Python ランタイムと OpenSSL は不要です。
provider CLI は実行先ごとに導入します。

```sh
cargo build --release -p kotoyose-server -p kotoyose-cli
cp config.v2.example.yml config.v2.yml
cp .env.example .env
target/release/kotoyose-cli validate --config config.v2.yml
# 起動前に .env で設定した変数をプロセス環境へ読み込む。
target/release/kotoyose-server
```

サーバーは `config.v2.yml` を読みます。
別の設定ファイルには `KOTOYOSE_CONFIG` を使います。
バイナリと `./dev.sh` は `.env` を自動で読み込まないため、必要な変数をプロセス環境へ設定します。
`./dev.sh` は Cargo 経由で起動します。
常駐運用では [systemd テンプレート](../infra/systemd/harness.service.in) を展開します。
この unit は `.env` を EnvironmentFile として読み、release バイナリを起動します。

### v1 からの移行

見本コピーの代わりに次を実行します。
出力は未作成のファイルを指定し、移行警告と生成された権限を確認してください。

```sh
target/release/kotoyose-cli migrate-config config.yml --out config.v2.yml
target/release/kotoyose-cli validate --config config.v2.yml
```

実装されている構文は位置引数の入力と `--out` です。
設定検証は CLI の導入、認証、接続成功を保証しません。

## Config v2

[設定見本](../config.v2.example.yml) のモデル名、接続、workspace root を利用環境に合わせて編集します。

| 項目 | 役割 |
| --- | --- |
| `connections` | driver、認証、provider、データ利用方針 |
| `aliases` | connection、model、place、surface、approval、prompt、skill、MCP、委譲先 |
| `pools` | 複数 alias の候補 |
| `clients` | 許可 alias、place、権限上限、workspace root、scope |
| `mcps` / `prompts` / `skills` | alias が参照する共有部品 |

配置は `local`、`isolated`、`child:<slug>` です。
権限は `read`、`write`、`full` の順に広がります。
`approval` は `auto` または `client` です。
cwd の上書きには `allow_cwd_override` と `cwd_allowed_roots` の両方が必要で、client の許可範囲も適用されます。
`full` には client の `allow_full: true` と対応する権限上限が必要です。
`data_policy` は契約に合わせて `no_training`、`trains`、`unknown` を設定します。
Host (`local` / `isolated`) の実行で `no_training` 以外の接続には、workspace、MCP、skill、個別承認を付けず、権限を `read` に固定します。
この接続へのリクエストで `cwd` を指定すると拒否します。
`claude` / `codex` / `acp` driver は隔離実行になるため、Linux の `bwrap` が必要です。認証の保存先は `config_dir` または `home` で指定します。
子機の実行にはこの制限を適用しません。
Host の実行では、`cwd` と各 root の先頭の `~/` をサーバーの `HOME` に展開します。
API key の値は YAML に直接書かず、`auth.secret` の secret 名または `auth.env` の環境変数名を使います。

## Console UI とクライアント接続

HTTP 接続先 (既定ポート `8000`) の `/admin/ui` を開きます。
v2 ネイティブ Console UI は [assets/console](../assets/console/) からサーバーバイナリに埋め込まれています。
接続、alias、client、quota、会話、Imports、Child を管理できます。

管理認証は `KOTOYOSE_TOKEN` をパスワードとして使います。
未設定では管理認証が省略されるため、ローカル開発以外では起動前に設定してください。
管理ユーザー名は `KOTOYOSE_BASIC_USER` で変更できます。
ブラウザーからの利用を含め、状態を変更する管理 API (`POST` / `PUT` / `PATCH` / `DELETE`) は、CSRF 対策として `X-Kotoyose-Admin: 1` と同一 origin の `Origin` ヘッダーの両方を要求します。
`curl` などから呼ぶ場合も、接続先と同じ origin を `Origin` に指定してください。
`Origin` がないリクエストは、`Referer` の origin で同じ照合をします。

Console で client に対応する Client API key を発行し、外部 API に Bearer として渡します。
外部クライアントの base URL は HTTP 接続先に `/v1` を付け、model に許可された alias または pool を指定します。

| API | 用途 |
| --- | --- |
| `GET /v1/models` | モデル一覧 |
| `POST /v1/chat/completions` | OpenAI 互換チャットとストリーミング |
| `GET /v1/sessions` | 会話一覧 |
| `GET /v1/sessions/export` | `sessions:export` scope による読み出し |
| `POST /v1/sessions/continue` | `sessions:continue` scope による会話継続 |

v1 の実行 API (`/v1/executions` と `/v1/capabilities`) は v2.0.0 では公開していません。
クライアント向け ACP エージェントは [提供状況](acp-agent.md) を確認してください。

## Provider と quota

Rust driver は `claude`、`codex`、`acp`、`openai` の 4 種です。
ログインは実行先の公式 CLI の手順で行います。

| Provider | Host / Child の probe |
| --- | --- |
| Claude | Pure Rust quota probe |
| Codex | Pure Rust quota probe |
| Grok Build | Pure Rust quota probe |
| Antigravity | Pure Rust quota probe |
| Cursor | status probe (利用枠の測定ではない) |

Child probe は mTLS 経由です。
取得できる情報は CLI の版、ログイン状態、対応操作によって異なります。
不明な利用枠を推定しないでください。
追加方法は [provider ガイド](adding-a-provider.md) を参照してください。

## Windows / Linux Child

`kotoyose-child-app` v2.0.0 は Pure Rust の子機です。
Windows インストーラーは 14 MB で、Python の同梱はありません。
Host に `KOTOYOSE_CHILD_PORT=8443` を設定すると、`:8443` の mTLS WebSocket リスナーが有効になります。
必要に応じて `KOTOYOSE_CHILD_BIND` で bind 先を制限します。
Console から登録し、Child 側で provider、workspace、実行権限を承認します。
Host の alias 設定だけで子機ポリシーは拡張できません。

`Operation::Turn`、`Operation::Status`、`Operation::Quota`、`Operation::SessionCollect` に対応します。
自動更新には `app-update/1` を使います。
会話収集は子機の `session_import_sources` の明示許可が必要で、送信前に secret と思考内容を除去します。

## 保存と取り込み

PostgreSQL は `DATABASE_URL` または互換の `POSTGRES_*` 変数で構成します。
未構成ではインメモリのため、再起動をまたぐ永続化はありません。
secret store は `KOTOYOSE_SECRETS_KEY` または `KOTOYOSE_MASTER_KEY_FILE` と、必要に応じて `KOTOYOSE_SECRETS_PATH` を設定します。
実際の鍵や接続情報は公開ファイルに保存しません。

Console の Imports から会話を取り込めます。
`/admin/browse` と `/admin/imports/run` は allowed-roots を強制します。
別モデルへの会話継続でも、元データのデータ利用方針と client scope を確認してください。

## 実行時の保護

Linux 隔離実行は `bwrap` の `--unshare-all --share-net --cap-drop ALL` を使います。
filesystem・認証情報・PID・IPC は隔離しますが、provider API へ HTTPS 接続するためネットワークは Host と共有します。
必要な binary/tool を厳密な読み取り専用 bind で公開し、Host secret を除外します。
`Surface::Full` の明示認可に加え、Child unrestricted 実行では子機側の承認も検査します。
`/admin/settings` と `/admin/config` は secret をマスクし、`output_guard` は出力中の secret を除去します。
脆弱性は [Security policy](../SECURITY.md) に従って非公開で報告してください。

## 開発時の検証

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
node --test tests/*.mjs 'assets/console/js/**/*.test.mjs'
```

管理コンソールの単体テストは `tests/support/fake-dom.mjs` の共通 fake DOM 上で動きます。
実ブラウザでの smoke test (`tests/smoke/console-smoke.mjs`) は上の `node --test` には含めず、起動中のサーバーに対して手で実行します。
Playwright と Chrome が必要です。
コンソールが送る書き込み (GET 以外の `/admin/` 要求) はすべてブラウザ内で横取りして 200 を返すため、サーバーの設定は変わりません。

```sh
KOTOYOSE_SMOKE_PASSWORD=<管理パスワード> node tests/smoke/console-smoke.mjs http://127.0.0.1:8099
```

`KOTOYOSE_SMOKE_USER` (既定 `kotoyose-service`)、`PLAYWRIGHT_NODE_MODULES` (`playwright` を含むディレクトリ、既定 `npm root -g`)、`CHROME_PATH` (既定 `/usr/bin/google-chrome`) で環境に合わせます。
対象サーバーには、alias が使う prompt、prompt を 2 つ以上持つ alias、MCP サーバーが 1 つ以上必要です。

公開エクスポートのスクリプトには Python 3 が必要です。
これは Host / Child のランタイム依存ではありません。

```sh
python3 scripts/export-public.py --out /tmp/kotoyose-public-check
python3 scripts/check-public.py /tmp/kotoyose-public-check
```
