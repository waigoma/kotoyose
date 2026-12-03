# Kotoyose v2.1.0 利用ガイド

## 導入と起動

### Linux x64 向けの配布バイナリを使う

実行先に、利用する provider CLI を導入してください。
Linux の配布バイナリ (Host / Child) は musl で静的リンクしており、NSS モジュールによる mDNS の `.local` 名や LDAP / SSSD のユーザーを解決できません。Child の接続先や Local LLM の `base_url` には IP アドレスまたは DNS で解決できる名前を指定してください。
Linux で隔離実行 (`place: isolated`) を使う場合は `bwrap` が必要です。
PostgreSQL は任意です。未設定の場合、Host はインメモリで動作します。

公開リポジトリの GitHub Releases から `kotoyose-<版>-linux-x64.tar.gz` と対応する `.sha256` を同じディレクトリにダウンロードします。
以下の `2.1.0` は、ダウンロードした版に置き換えてください。
SHA-256 の照合に成功すると展開に進みます。

```sh
version=2.1.0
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

Host と Child は Pure Rust です。
単一 Cargo workspace の構成と必要な Rust toolchain は [README](../README.md) と [Cargo.toml](../Cargo.toml) を参照してください。
TLS は `rustls` を使い、Python ランタイムと OpenSSL は不要です。
provider CLI は実行先ごとに導入します。
リポジトリのルートで実行します。

```sh
cargo build --release -p kotoyose-server -p kotoyose-cli
cp config.example.yml config.yml
cp .env.example .env
target/release/kotoyose-cli validate --config config.yml
# 起動前に .env で設定した変数をプロセス環境へ読み込む。
target/release/kotoyose-server
```

サーバーは `config.yml` を読みます。
別の設定ファイルには `KOTOYOSE_CONFIG` を使います。
バイナリと `./dev.sh` は `.env` を自動で読み込まないため、必要な変数をプロセス環境へ設定します。
`./dev.sh` は Cargo 経由で起動します。
常駐運用では [systemd テンプレート](../infra/systemd/harness.service.in) を展開します。
この unit は `.env` を EnvironmentFile として読み、release バイナリを起動します。

設定検証は CLI の導入、認証、接続成功を保証しません。

## Config v2

[設定見本](../config.example.yml) のモデル名、接続、workspace root を利用環境に合わせて編集します。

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
client の `workspace_roots` が制限するのは、リクエストで指定された `cwd` だけです。
alias に設定した `cwd` は管理者の決定として扱い、`workspace_roots` では制限しません。
`full` には client の `allow_full: true` と対応する権限上限が必要です。
`data_policy` は契約に合わせて `no_training`、`trains`、`unknown` を設定します。
Host (`local` / `isolated`) の実行で `no_training` 以外の接続には、workspace、MCP、skill、個別承認を付けず、権限を `read` に固定します。
この接続へのリクエストで `cwd` を指定すると拒否します。
`claude` / `codex` / `acp` driver は隔離実行になるため、Linux の `bwrap` が必要です。認証の保存先は `config_dir` または `home` で指定します。
隔離実行の CLI には、利用者の普段のホーム (例: `~/.codex`) を公開しません。
子機の実行にはこの制限を適用しません。
Host の実行では、`cwd`、各 root、認証の `config_dir` / `home` の単独の `~` と先頭の `~/` をサーバーの `HOME` に展開します。
API key の値は YAML に直接書かず、`auth.secret` の secret 名または `auth.env` の環境変数名を使います。

### 隔離実行のサブスク認証

Console の Providers で隔離実行の接続に Kotoyose 専用の `config_dir` を設定します。
新規接続で `home` が空なら、`~/.local/share/kotoyose/auth/<name>` が初期値になります。
隔離接続のログインは Host の端末で公式 CLI を使って行います。
以下では `my-connection` を接続名に置き換え、利用する CLI のコマンドを 1 つ実行してください。

```sh
dir="$HOME/.local/share/kotoyose/auth/my-connection"
mkdir -p "$dir"

CLAUDE_CONFIG_DIR="$dir" claude auth login
CODEX_HOME="$dir" codex login

# ACP の CLI。Kotoyose は隔離実行で次の環境変数をそろえて渡すので、ログイン時も同じにする。
acp_env=(HOME="$dir" XDG_CONFIG_HOME="$dir/.config" XDG_DATA_HOME="$dir/.local/share" GROK_HOME="$dir" CURSOR_CONFIG_DIR="$dir")
env "${acp_env[@]}" agent login                         # Cursor
env "${acp_env[@]}" grok login --device-auth            # Grok Build
env "${acp_env[@]}" agy -p /usage --output-format json  # Antigravity (表示されるコードを貼り付けてログイン)
```

## Library (prompt・skill・MCP)

prompt と skill は 2 種類の持ち方があります。

| 種類 | 設定 | 本文の保存先 |
| --- | --- | --- |
| 管理型 | `path` を書かない | Kotoyose (PostgreSQL の `kotoyose.library_documents`) |
| リンク型 | `path` を書く | 指定したファイル (skill はディレクトリまたは `SKILL.md`) |

Console の Prompts / Skills から本文と skill のファイル (`references/` 等) を編集でき、リンク型は「Import into Kotoyose」で管理型に取り込めます。
PostgreSQL を設定していない場合、管理型の本文はメモリにだけ保持され、再起動で失われます。
リンク型の `path` に Kotoyose 自身のデータ領域、`/proc`、資格情報のディレクトリは指定できません。

alias の `skills_mode` で skill の渡し方を選びます。

- `index` (既定): skill ツリーを Kotoyose のデータ領域 (`skill-cache/`) に読み取り専用で展開し、名前・説明・`SKILL.md` のパスを system prompt に入れます。エージェントは必要なときに本文と付属ファイルを読みます。隔離実行では `/run/kotoyose/skills/<名前>` に読み取り専用で見せます。
- `inline`: `SKILL.md` の本文を system prompt に入れます。`openai` driver はこちらです。

隔離実行では、system prompt の実行環境節が skill の配置先を読み取り可能な場所として伝えます。
local 実行で作業ディレクトリ外の読み取りを禁じる alias は、`inline` を選びます。

MCP の `headers` / `env` の値には `secret:NAME` を書けます。
実行時に Secrets から解決し、解決した値は出力から除去します。
Console の MCPs では、接続確認 (保存前の定義も可)、名前変更 (参照している alias も更新)、選択したキーの Secrets への移行ができます。

### Sources (取り込み元)

Console の `Sources` (`#/sources`) で、外部の skill や plugin を Library へ取り込み、取り込み元を追跡できます。取り込んだ skill は管理型になり、Skills の一覧に取り込み元のチップが付きます。

| 種類 | 指定するもの |
| --- | --- |
| GitHub | `owner/repo`、任意で tag・branch・commit とサブフォルダ。私有リポジトリは token の Secret 名 |
| Claude marketplace | `.claude-plugin/marketplace.json` を持つ場所 (GitHub またはローカルフォルダ) と、その中の plugin |
| npm | パッケージ名と任意の版 (または dist-tag)、サブフォルダ |
| Local folder | Host から読めるフォルダ |

`Add source` で種類を選び、`Preview` で内容を確認してから取り込みます。名前が既存の skill や別の取り込み元と衝突するものは、改名してから取り込みます。

- **token の Secret**: 私有リポジトリは、Secrets に登録した GitHub token の名前を指定して取得します (`git` コマンドは使いません)。token は `api.github.com` にだけ送り、エラー表示やログには出しません。token が無い・誤っている場合は「repository not found or private: set a token secret」と表示します。
- **接続先**: `api.github.com`、`codeload.github.com`、`registry.npmjs.org` だけに HTTPS で接続します。ローカルフォルダには、Library のリンク型と同じ制限 (Kotoyose のデータ領域・`/proc`・資格情報のディレクトリは不可) がかかります。
- **取り込めるファイル**: 1 ファイル 512 KiB まで、1 skill あたり 256 ファイル、深さ 8 までの UTF-8 ファイルです。リンク・特殊ファイル・上限を超えるものはプレビューの `Skipped` / `Not imported` に表示し、取り込みません。npm は tarball を取得するだけで、install script の実行も依存パッケージの導入もしません。
- **plugin の MCP は下書き**: plugin に含まれる MCP サーバーは、MCPs に `Draft` として表示されます。どの alias にも接続されず、起動もされません。警告 (Secret に置換した `${NAME}`、置換できない `${VAR}`、`${CLAUDE_PLUGIN_ROOT}`、`npx` / `uvx` / `node` など runtime が必要なコマンド) を読んで確認し、`Enable…` で MCP として登録します。不要な下書きは破棄できます。
- **更新の確認**: 自動では更新しません。`Check` (1 件) または `Check all for updates` を押したときだけ取得元を調べ、`Up to date` / `Update available` / `Not pinned` / `Check failed: <理由>` と確認時刻を表示します。branch を追跡する場合は branch の先頭、tag の場合はリポジトリの最新の tag、commit の場合は既定の branch の先頭、npm は `latest` の版と比べます。`Update` は差分をプレビューしてから適用し、Library で編集済みの skill があるときは `Keep my version` か `Overwrite` を選びます。取得元から消えた skill は追跡対象から外れるだけで、Library の本文は消えません。
- **手動登録した MCP の出所**: MCP の詳細で npm または GitHub の出所を宣言すると、同じ `Check` で更新を確認できます。宣言だけで、MCP の定義は書き換えません。
- **取り込まないもの**: plugin の commands、agents、hooks、output styles、LSP servers、依存パッケージの導入は行いません。プレビューに対象外として表示します。
- **忘れる**: `Forget source` は取り込み元の記録を消すだけで、取り込んだ skill や有効化した MCP は残ります (管理型の skill として使い続けられます)。
- **保存先**: 記録は PostgreSQL の `kotoyose.library_sources` に保存します。PostgreSQL を設定していないとメモリにだけ保持され、再起動で失われます。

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

## Console Chat

Console の **Chat** (`#/chat`) は、alias や combo を選んで対話・ツール実行・承認を行える開発者向け画面です。

> 注意: 現在の Console Chat は PC ブラウザ向けレイアウトです。スマートフォン向けのレイアウト対応は **v2.2 T2** で追加予定です。

### タブ (`Chat` / `Trajectory` / `Context`)

上部タブで表示を切り替えられます。選択したタブは会話ごとに `sessionStorage` に保存されます。

| タブ | 内容 |
| --- | --- |
| `Chat` | 会話ログ、ツールの引数・出力・ファイル差分 (`Changes`)、思考内容 (`Thinking`)、インライン承認 (`Allow once` / `Reject once`) |
| `Trajectory` | ターンごとの時系列イベント一覧。行を選ぶとツール入出力・差分・所要時間・usage の詳細を確認可能 |
| `Context` | コンテキスト占有率 (`context_tokens / context_window`) と内訳 (`System prompt`、`Skills`、`Sandbox note`、`MCP servers`、`Conversation and CLI internals`) |

### デタッチ実行と Stop の動作

Console Chat は `POST /admin/chat/completions` に `X-Kotoyose-Detach: 1` を付けてターンを起動し、HTTP 接続から切り離してサーバー側で実行を続けます。

- **画面移動と再接続**: 実行中に別の会話や他の Console ページへ移動してもターンは中断しません。元の会話を開き直すと `GET /admin/chat/turns/{turn_id}/events?after_seq=...` で記録済みイベントを再生し、ライブ配信へ再接続します。完了または失敗したターンも、再接続のため **60 秒間** 保持されます。
- **状態表示と通知**: サイドバーには実行中 (`Running`)・承認待ち (`Approval`)・未読完了 (`Unread`)・失敗 (`Failed`) の状態が表示されます。別の画面や非表示タブにいるときはブラウザ通知も届きます。
- **Stop の動作**: 実行中は送信ボタンが `Stop` に変わります。`Stop` を押すと `POST /admin/chat/turns/{turn_id}/cancel` を送り、サーバー側のターンをキャンセルします（最初のイベント到着前に押した場合も、ターン ID を受け取り次第キャンセルを送ります）。停止したターンは `Failed` ではなく `Stopped` と表示されます。
- **同時実行の制限**: 同じ会話でターンが実行中の間に次のターンを開始しようとすると `409` (`turn_in_progress`) になります。

### 承認待機タイムアウト (`approval_timeout_seconds`)

`config.yml` の `settings.approval_timeout_seconds` に正の整数（秒）を設定すると、承認待ちの上限時間を変更できます（未指定時は `1800` 秒。2.1 の既定値は `120` 秒）。全 principal に適用され、`/v1/chat/completions` の `x-kotoyose-approvals` 利用者も対象です。承認待機時間は alias の `timeout_seconds` に算入しません。設定値はターン開始時に読み取り、Child へのターン開始プリセット (`preset.approval_timeout_seconds`) にも渡します。`null` や `0` 以下の値は設定検証で拒否されます。

### 会話の削除

Chat ヘッダーの `Delete` → `Confirm delete`（`DELETE /admin/sessions/{conversation_key}`）を実行すると、**所有者をまたいでその会話全体と関連するランタイムセッションのキャッシュを完全に削除します（物理削除のため元に戻せません）**。同じ会話でターンが実行中の間は削除できず `409` (`turn_in_progress`) を返すため、先に `Stop` してから削除してください。

### ステータスバーとコンテキスト数値

入力欄の下にあるステータスバーには、ターン数 (`turns`)、ツール呼び出し回数 (`steps`)、直近ターンの生成速度 (`tok/s`、最初のトークンから完了まで 0.5 秒以上の場合)、セッション合計トークン数 (`tokens` / `cached`)、キャッシュヒット率 (`cache %` = `cache_read / (input + cache_read + cache_write)`)、コンテキスト占有率 (`◔ %`) を表示します。

`Context` タブに **Context window unknown**（ステータスバーのツールチップに `(window unknown)`）と表示される場合、provider から現在の `context_tokens` は取得できたものの、`context_window`（上限値）が不明であることを意味します。Kotoyose は不明な上限値を推測や `0` で補完しないため、使用率と円グラフは `—` のまま表示されます。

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
設定画面の確認は GET 以外の `/admin/` 要求をブラウザ内で横取りして 200 を返すためサーバー設定を変更しません。最後の Chat シナリオは実際の `/admin/chat/*` と `/admin/sessions/*` を使って一時会話を作成・停止・削除します。

```sh
KOTOYOSE_SMOKE_PASSWORD=<管理パスワード> node tests/smoke/console-smoke.mjs http://127.0.0.1:8099 --chat-alias <alias>
```

`KOTOYOSE_SMOKE_USER` (既定 `kotoyose-service`)、`KOTOYOSE_SMOKE_CHAT_ALIAS` (`--chat-alias` 省略時の alias、未指定時は先頭の alias)、`KOTOYOSE_SMOKE_CHAT_TIMEOUT_MS` (既定 `120000`)、`PLAYWRIGHT_NODE_MODULES` (`playwright` を含むディレクトリ、既定 `npm root -g`)、`CHROME_PATH` (既定 `/usr/bin/google-chrome`) で環境に合わせます。
対象サーバーには、alias が使う prompt、prompt を 2 つ以上持つ alias、MCP サーバーが 1 つ以上、および Chat 用の alias が必要です。

Child UI の smoke test は、ローカルのモックサーバーを自動で起動し、Chrome のヘッドレスモードで 4 画面の描画と、未保存の Workspace から移動する際の確認ダイアログを検証します。
リポジトリのルートから手で実行します。Playwright と Chrome の指定には上と同じ環境変数を使います。

```sh
node tests/smoke/child-smoke.mjs
```

リリース前の E2E スモーク (`tests/smoke/e2e-v2.mjs`) は、稼働中の Host に API キーで接続し、各 driver の実 turn、ストリーミング、会話の継続、skill の配信、MCP 付き turn、Child turn を確認します。
対象 alias を参照できる client の API キーを使い、キーはファイルで渡すと出力や履歴に残りません。

確認する alias と内容は、環境ごとの計画ファイル (JSON) に書きます。形式は [見本](../tests/smoke/e2e-plan.example.json) を参照し、実際の alias 名を書いたファイルはリポジトリの外に置きます。デタッチ実行・再接続・キャンセル・`tool_call.input` を確認する場合は `--detach` と `--aliases` を指定します（管理認証が有効な Host では `KOTOYOSE_E2E_ADMIN_PASSWORD` または `KOTOYOSE_E2E_ADMIN_PASSWORD_FILE` を設定します）。

```sh
KOTOYOSE_E2E_PLAN=<計画ファイル> KOTOYOSE_E2E_API_KEY_FILE=<キーのファイル> node tests/smoke/e2e-v2.mjs
KOTOYOSE_E2E_PLAN=<計画ファイル> KOTOYOSE_E2E_API_KEY_FILE=<キーのファイル> node tests/smoke/e2e-v2.mjs --only <alias>,<alias>
KOTOYOSE_E2E_ADMIN_PASSWORD_FILE=<管理パスワードファイル> node tests/smoke/e2e-v2.mjs --detach --aliases claude-local,codex-local,agy-local
```

`KOTOYOSE_E2E_URL` (既定 `http://127.0.0.1:8000`) で接続先を変えられます。
検証用のキーは終了後に Console の Endpoint から失効させます。

公開エクスポートのスクリプトには Python 3 が必要です。
これは Host / Child のランタイム依存ではありません。

```sh
python3 scripts/export-public.py --out /tmp/kotoyose-public-check
python3 scripts/check-public.py /tmp/kotoyose-public-check
```
