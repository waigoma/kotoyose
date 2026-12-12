# Kotoyose v2.4.4 利用ガイド

## v2.2 の新しい画面と設定の地図

| やりたいこと | 場所 | 詳細 |
| --- | --- | --- |
| Chat の入力欄でフォルダ・場所・モデル・承認を選ぶ | Console の Chat、入力欄 | [入力欄](#入力欄-v22)、[承認プリセット](#承認プリセットと「このセッション中は許可」) |
| モデル・toolset・place を設定で定義する | `config.yml` の `models` / `toolsets` / `places` / `pools` と alias の `compose` | [部品と compose](#部品-models--toolsets--places--combos-と-compose-v22) |
| モデルの一覧、上限に当たったときの控え (Combos) を整える | Console の Models › Providers / Models / Combos | [モデルと Combos](#モデルと-combos-v22) |
| 部品を画面で編集し、タグで整理する | Console の Models / Combos / Toolsets / Places | [部品のページとタグ](#部品のページ-models--combos--toolsets--places-とタグ) |
| Console のメニューの並び | サイドバー | [メニューの地図](#console-のメニューの地図-v24) |
| 会話をプロジェクトとタグで整理する | Chat のサイドバー | [プロジェクトとサイドバー](#プロジェクトとサイドバー) |
| 取り込み元から prompt・skill・MCP を同期する | Console の Library、Sources | [Sources](#sources-取り込み元) |
| 親のエージェントから子のエージェントへ仕事を任せる | toolset の `delegates` / `team`、`kotoyose` MCP | [委譲](#委譲-v22) |
| ブラウザを閉じても turn を続け、後から付け直す | Chat (自動) | [デタッチ実行と Stop](#デタッチ実行と-stop-の動作) |
| 互換 API (プロキシ・ゲートウェイ) に向ける | `connections` の `auth.base_url` | [互換 API に向ける](#互換-api-に向ける-base_url) |
| 2.1 へ戻す | | [ロールバック](#21-へ戻すとき-ロールバック) |


### Console のメニューの地図 (v2.4)

| グループ | ページ |
| --- | --- |
| (上) | Dashboard、Chat |
| Models | Providers (接続とログイン)、Models (モデルの一覧と上書き)、Combos (モデルの控え) |
| Agents | Aliases、Toolsets |
| Library | Prompts、Skills、MCPs、Sources |
| Machines | Children、Places |
| Monitor | Usage、Imports、Executions |
| 左下の Host 名メニュー | Settings、更新がある場合は `Update to v<版>`、サインイン中は Sign out |

Host 名メニューから Settings を開くと、General (Host 情報)、Updates、Endpoint、Secrets、Limits (skill のサイズ上限) を選べます。

Executions は委譲したターンと記録済みの親会話・親ターンを既定で表示し、Show delegated のチェックを外すと委譲行を非表示にできます。

古い `#/engines` は `#/models` に転送します。

## 導入と起動

### Linux x64 向けの配布バイナリを使う

実行先に、利用する provider CLI を導入してください。
Linux の配布バイナリ (Host / Child) は musl で静的リンクしており、NSS モジュールによる mDNS の `.local` 名や LDAP / SSSD のユーザーを解決できません。Child の接続先や Local LLM の `base_url` には IP アドレスまたは DNS で解決できる名前を指定してください。
Linux で隔離実行 (`place: isolated`) を使う場合は `bwrap` が必要です。
PostgreSQL は任意です。未設定の場合、Host はインメモリで動作します。

公開リポジトリの GitHub Releases から `kotoyose-<版>-linux-x64.tar.gz` と対応する `.sha256` を同じディレクトリにダウンロードします。
以下の `2.4.4` は、ダウンロードした版に置き換えてください。
SHA-256 の照合に成功すると展開に進みます。

```sh
version=2.4.4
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

### Host を更新する

Console の Settings › Updates で、GitHub Releases の最新版を確認し、取得と sha256 の検証、実行ファイルの差し替えまでを行えます。
実行中の turn がある間は待機でき、中断して先へ進むこともできます。
対応するのは Linux x64 の Host だけです。

自動で再起動するには、Host が見張り役の下で動いている必要があります。
systemd の `Restart=on-failure` (`kotoyose.service.example` の設定) があれば、差し替え後に Host が終了コード 75 で終了し、新しい版で起動し直します。
見張り役の有無は、環境変数 `INVOCATION_ID` (systemd が設定する) か `KOTOYOSE_SUPERVISED=1` で判定します。
見張り役がない場合は差し替えまでで止まり、手動での再起動を案内します。

実行ユーザーは、`kotoyose-server` を置いたディレクトリに書き込める必要があります。
そのディレクトリに、更新の作業用に `.kotoyose-update` フォルダーを作り、元の実行ファイルは `kotoyose-server.previous` として残します。
元に戻すには、`kotoyose-server.previous` を `kotoyose-server` へ戻して再起動します。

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
| `models` | モデルの上書き (キーは `<provider>/<model>`) |
| `pools` | Combos。モデルの控えの並び |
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
API key の値は YAML に直接書かず、`auth.secret` の secret 名または `auth.env` の環境変数名を使います。API の宛先を変える `base_url` は「互換 API に向ける (`base_url`)」を参照してください。

### 部品 (`models` / `toolsets` / `places` / `pools`) と `compose` (v2.2)

alias の中身を、モデル・toolset・place に分けて書けます。従来の平たい alias は、そのまま使えます。
モデルは名前を付けて定義せず、`<provider>/<model>` (例: `claude/claude-sonnet-5-5`、`openrouter/openai/gpt-x`) で指します。最初の `/` が provider と model の境目で、model 側に `/` があっても構いません。
2.2 で `engines` は廃止し、`models` (上書き) に置き換わりました。`engines:` を書くと、`models:` への置き換えを案内するエラーで拒否します。

| セクション | 主なキー |
| --- | --- |
| `models` | キーは `<provider>/<model>`。上書きしたい項目だけを書く: `label`、`description`、`effort` (既定の推論 effort)、`efforts` (選べる段階を絞る)、`context_window`、`cost` (1〜5。委譲先を選ぶ相対的な目安。旧表記の `low` / `medium` / `high` は 1 / 3 / 5 として読み、保存時は数値にします)、`price` (`{input, output}`。USD / 100 万 token)、`connections` (候補の接続名を優先順に)。書かなくてもモデルは使えます |
| `pools` (Combos) | `candidates` (`{model, effort?}` の並び)、`cooldown_seconds` (既定 30)、`description`。後述 |
| `toolsets` | `prompts`、`mcps`、`skills`、`skills_mode` (`index` / `inline`)、`delegates`、`team` (組み立てて委譲できる範囲。後述)、`approval` (既定の承認プリセット)、`description` |
| `places` | `on` (`host` または `child:<name>`、必須)、`isolation` (`local` / `isolated`。`isolated` は `host` だけ)、`cwd`、`roots`、`description` |

agent (ACP) のモデルでは、`efforts` を固定の段階一覧と照合しません。実行時に指定した段階を agent が報告していなければ、その指定を無視して agent の現在の段階で実行します。

```yaml
models:
  claude/claude-sonnet-5-5: {effort: medium, cost: medium}
  openrouter/openai/gpt-x: {label: GPT X (OpenRouter), connections: [openrouter-api]}
toolsets:
  coding: {prompts: [example-prompt], approval: edit-auto-ask}
places:
  host: {on: host, cwd: /srv/workspaces/example, roots: [/srv/workspaces]}
pools:
  assist:
    cooldown_seconds: 60
    candidates:
      - {model: claude/claude-sonnet-5-5}
      - {model: codex/gpt-6.2-sol, effort: high}
aliases:
  coding-sonnet:
    compose: {model: claude/claude-sonnet-5-5, effort: medium, toolset: coding, place: host}
    description: 実装用
  coding-assist:
    compose: {model: assist, toolset: coding, place: host}
    description: 上限に当たったら次のモデルへ
```

- `compose` の alias は `compose: {model, effort?, toolset?, place, approval?}` と、`description`、`timeout_seconds`、`fixed_conversation_key` だけを持てます。平たい項目 (`connection` など) とは同居できません。
- `model` には、`<provider>/<model>` か、combo の名前 (`/` を含まない名前) を書きます。combo を指すときは `effort` を書けません (候補ごとに持ちます)。
- 接続は、`models.<参照>.connections` があればその順で place の機械に合う最初のものを使います。省略時は `connection.provider` (なければ driver 名。`anthropic` → `claude` のような別名は正規名に寄せます) がモデル参照の provider と等しく、place の機械に合う接続のうち、subscription → api_key → その他、同じ種類は名前順で最初のものを選びます。同じ機械に claude の接続が複数あってもエラーにはなりません。Console の直接のモデル選択では、`selection.connection` で接続を指定できます (そのモデルを受け付け、選んだ place で動く接続に限り、違えば `422`)。接続を変えると別の会話として始まります。0 件のときだけ `no connection` のエラーです。
- `host` の place は `on: local` / `isolated` の接続、`child:<name>` の place は `on: child:<name>` の接続に対応します。
- alias には `approval_preset` (`read-only`、`edit-auto`、`edit-auto-ask`、`ask-all`、`full`) も直接書けます。書くと `surface` と `approval` より優先します。
- `adhoc:` と `adhoc.` で始まる alias 名・pool 名は予約済みで、使えません。
- 既存の設定から部品の案を作るには、`kotoyose-cli suggest-components config.yml` を使います。モデル・place・toolset と alias ごとの `compose` の案を YAML で出力するだけで、ファイルは書き換えません。

### モデルと Combos (v2.2)

**モデルの一覧**

Chat と Models ページに出るモデルは、次の和集合です。接続のある provider のものだけを出します。

- 同梱カタログ: claude、codex、antigravity、cursor、grok の代表的なモデル。
- API の一覧: `auth.kind: api_key` の接続 (Anthropic、OpenAI 互換) が返すモデル。接続ごとに 10 分キャッシュします。取得に失敗しても (401、遅い、HTTPS でない非ループバックの宛先)、カタログと上書きだけで動き、鍵は応答にもログにも出ません。Models ページの `Refresh list` で取り直せます。
- agent の報告: `driver: acp` の Host 接続 (antigravity、cursor、grok の CLI) は、CLI を起動して `session/new` までだけ進め、agent が報告するモデルと thought level を読みます (prompt は送りません)。一覧には `sources: ["agent"]` で出て、報告された thought level がそのモデルの effort の選択肢になります。antigravity の `gemini-4-hydrogen-low` のような `<モデル>-<段階>` は、モデル `gemini-4-hydrogen` と effort `low` に畳みます。畳まれた同梱の項目は一覧から隠れますが、実行には使えます。畳まれない同梱の項目は、agent が報告しなくても残ります。再取得に失敗しても、前に取れた一覧は残します。設定の検証 (combo の effort など) は取得の有無に依存せず、ACP のモデルには静的な段階が無ければ effort を受け付けます。選択と実行の時点では、報告された値だけを受け付けます。起動は重いので、成功は 1 時間、失敗は 5 分だけ覚えます。Chat や Models ページを開いて足りなければ裏で取りに行き (待たせません)、`Refresh list` は取り直しを待ちます。`on: child:<名前>` の接続は対象外です。起動に失敗しても、一覧は同梱カタログと上書きだけで開きます。
- `models:` に書いたキー。カタログにも API にもないモデルは、ここに書くか、Models の `Add model` で足します。

**並びと価格 (v2.2)**

- 一覧は provider 順に、各系列 (`claude-opus`、`gpt-sol` のように model ID から数字だけのトークンを除いたもの) の最新版を先に、出力価格の高い順で並べます。それ以前の版は最新版の後に、同じく価格の高い順です。価格が分からないモデルは各群の末尾に置きます。
- 価格は同梱の `assets/model-prices.json` (USD / 100 万 token、標準・短い context) から引き、`models.<参照>.price` で上書きできます。価格表にあるだけではモデルは一覧に出ません。`cost` は出力価格から 5 段階 (≤1 → 1、≤5 → 2、≤15 → 3、≤30 → 4、それ以上 → 5) に決め、`models.<参照>.cost` があればそちらを使います。価格も `cost` も無いモデルは `cost` が null です。
- `GET /admin/components/catalog` の各モデルは、`cost` (数値、または null)、`price`、`family`、`latest_in_family`、`released` (確かな場合だけ。現状は null)、`connections` (`{name, auth: subscription | api_key | other, places}` を既定の優先順に) を持ちます。

表示名は、`models:` の `label`、同梱カタログの `label`、model ID から作る名前の順です (`claude-haiku-5-5` → `Haiku 5.5`、`gpt-6.2-sol` → `GPT-6.2 Sol`)。作れない ID はそのまま出します。

**Combos (`pools`)**

Combo は、モデルを優先順に並べた控えです。

```yaml
pools:
  assist:
    cooldown_seconds: 60        # 省略時は 30
    candidates:
      - {model: claude/claude-sonnet-5-5}
      - {model: codex/gpt-6.2-sol, effort: high}
```

- 先頭から試し、使用上限 (`rate_limited`) に当たったら次の候補へ進みます。cooldown が過ぎると先頭へ戻ります。選んだ place で動かせない候補 (その機械に接続がない、など) は飛ばします。
- cooldown は `接続|モデル参照` ごとに、combo をまたいで共有します。ある combo で上限に当たったモデルは、別の combo でも飛ばします。状態は Combos ページの cooldown の表で見えます。
- 全候補が cooldown 中、または場所で動かせないときは、待たずに 503 (`no available combo members`) で止まります。管理者の画面には理由が出ます。
- 候補は `{model, effort?}` です。入れ子 (combo を候補にする) はできません。
- Combo は、`compose` の `model` に名前を書いた alias か、Chat のモデル一覧の `Combos` から選んで使います。`/v1/chat/completions` の `model` に combo 名を直接書いても呼べず、`/v1/models` にも出ません。client の `aliases` に combo 名は書けません (alias 経由で許可してください)。
- 管理者のターンでは、実行先が決まった時点で、どのモデルで答えているかをターンの足元に出します (`combo名 → モデル`)。これは `run_target` イベントで、再読込しても残ります。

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

### 互換 API に向ける (`base_url`)

claude / codex driver の CLI を、公式 API の代わりに互換のプロキシやゲートウェイへ向けられます。
connection の認証を `kind: api_key` にして `base_url` を書きます。
値は Host (Child の接続では Child) が CLI の環境変数として渡します。

| driver | `base_url` の渡し先 | 鍵の渡し先 |
| --- | --- | --- |
| `claude` | `ANTHROPIC_BASE_URL` | `ANTHROPIC_AUTH_TOKEN` (`base_url` なしのときは `ANTHROPIC_API_KEY`) |
| `codex` | `OPENAI_BASE_URL` | `OPENAI_API_KEY` |

```yaml
version: 2
connections:
  claude-proxy:
    driver: claude
    auth:
      kind: api_key
      env: PROXY_API_KEY               # 鍵そのものではなく環境変数名 (secret の名前でもよい)
      base_url: https://llm-proxy.example.com/anthropic
    on: isolated
    provider: claude
    data_policy: unknown               # 学習利用が不明な API の既定どおり
  codex-proxy:
    driver: codex
    auth:
      kind: api_key
      env: PROXY_API_KEY
      base_url: https://llm-proxy.example.com/v1
    on: isolated
    provider: codex
    data_policy: unknown
```

- 対応するのは `claude` と `codex` driver の `kind: api_key` だけです。`kind: subscription` には `base_url` がありません。`kind: local_llm` は `openai` driver 専用で、claude / codex では認証に失敗します。
- 認証のタグは `kind` です (`type` ではありません)。`type` と書くと検証が失敗します。
- 鍵は `auth.secret` (secret store の名前) か `auth.env` (環境変数名) から取ります。どちらからも取れないとターンは認証失敗になります。`env` は、その接続を実行するプロセス (Host、または Child) の環境変数を読みます。
- 隔離実行 (`on: isolated`) でも、CLI の環境は最小限の OS 変数に絞られたうえで、上の変数だけが追加されて `bwrap` の中へ引き継がれます。bwrap はネットワークを共有するので、`base_url` に到達できる必要があります。
- `openai` driver の `kind: api_key` も `base_url` を受け付けます (省略時は `https://api.openai.com/v1`)。これは CLI ではなく Host が HTTP で直接呼びます。ACP 系の driver (`acp`) は `base_url` を使いません。
- Host (`local` / `isolated`) の実行では、`data_policy` が `no_training` 以外の接続には workspace・MCP・skill・個別承認が付かず、権限が `read` に固定されます (「Config v2」)。プロキシ先の契約に合わせて設定してください。
- `base_url` の URL 形式は `validate` では検査しません (`local_llm` の空文字だけ拒否します)。設定ファイルの構文と参照の確認には使えますが、疎通は確かめられないため、反映後に Chat から短い turn を流して確認してください。

```sh
kotoyose-cli validate --config config.yml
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
Console の MCPs では、ヘッダーや環境変数の `Value is` で `Secret` または `Text` を選びます。ヘッダーの `Sends:` には送信内容のプレビューが出ます。Secret の値やマスク済みの値は伏せ字で表示します。

`Check again` で編集中の値を使って接続を確認できます。保存前の新規サーバーも確認できます。接続確認に成功すると、`Tools` にツール名と説明が出て、検索できます。一覧は表示専用です。名前変更、Secrets への移行 (`Move values to Secrets…`)、削除は `⋯` メニューから行います。名前変更時は参照している alias も更新します。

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
- **取り込めるファイル**: 1 ファイルと 1 skill 全体のサイズ上限は Settings › Limits の値 (既定は 2 MiB / 16 MiB) で、1 skill あたり 256 ファイル、skill のフォルダーから数えて深さ 8 までです。UTF-8 でないファイル (画像など) はバイナリのまま取り込みます。`SKILL.md` だけは UTF-8 テキストが必要です。リンク・特殊ファイル・上限を超えるものはプレビューの `Skipped` / `Not imported` に表示し、取り込みません。npm は tarball を取得するだけで、install script の実行も依存パッケージの導入もしません。
- **plugin の MCP は下書き**: plugin に含まれる MCP サーバーは、MCPs に `Draft` として表示されます。どの alias にも接続されず、起動もされません。警告 (Secret に置換した `${NAME}`、置換できない `${VAR}`、`${CLAUDE_PLUGIN_ROOT}`、`npx` / `uvx` / `node` など runtime が必要なコマンド) を読んで確認し、`Enable…` で MCP として登録します。不要な下書きは破棄できます。
- **更新の確認**: 自動では更新しません。`Check` (1 件) または `Check all for updates` を押したときと、取り込み・`Update` の直後に取得元を調べ、`Up to date` / `Update available` / `Not pinned` / `Check failed: <理由>` と確認時刻を表示します。取り込み・`Update` の直後に取得元へ届かなかったときは、`Check failed` にせず未確認のままにします。branch を追跡する場合は branch の先頭、tag の場合はリポジトリの最新の tag、commit の場合は既定の branch の先頭、npm は `latest` の版と比べます。`Update` は差分をプレビューしてから適用し、Library で編集済みの skill があるときは `Keep my version` か `Overwrite` を選びます。前回の取り込み・更新でチェックを外した skill と MCP 下書きは、外した状態で始まります。最新と確認できた取り込み元には `Update…` を表示しません。取得元から消えた skill は追跡対象から外れるだけで、Library の本文は消えません。
- **取り込み元のタグ**: 取り込み・更新・下書きの有効化のときに、項目へ取り込み元の短い名前 (GitHub はリポジトリ名、npm は scope を除いたパッケージ名、ローカルはフォルダー名、marketplace は plugin 名) のタグを足します。手で付けたタグは残り、16 件に達しているときは足しません。外したタグは次の更新で付き直します。
- **手動登録した MCP の出所**: MCP の詳細で npm または GitHub の出所を宣言すると、同じ `Check` で更新を確認できます。宣言だけで、MCP の定義は書き換えません。
- **取り込まないもの**: plugin の commands、agents、hooks、output styles、LSP servers、依存パッケージの導入は行いません。プレビューに対象外として表示します。
- **忘れる**: `Forget source` は取り込み元の記録を消すだけで、取り込んだ skill や有効化した MCP は残ります (管理型の skill として使い続けられます)。
- **保存先**: 記録は PostgreSQL の `kotoyose.library_sources` に保存します。PostgreSQL を設定していないとメモリにだけ保持され、再起動で失われます。

### skill のサイズ上限 (Settings › Limits)

skill の 1 ファイルの最大サイズと、1 skill 全体 (全ファイルの合計) の最大サイズを設定できます。Sources の取り込み、Library の編集・取り込み、エージェントに渡すファイルの展開の三か所に、再起動なしで次の操作から効きます。

```yaml
settings:
  skill_limits:
    file_bytes: 2097152     # 既定 2 MiB。範囲は 64 KiB 〜 64 MiB
    skill_bytes: 16777216   # 既定 16 MiB。範囲は file_bytes 〜 256 MiB
```

- Console の Settings › Limits では MiB で入力します (`0.5` のような小数も使えます)。範囲外の値は保存できず、サーバーの検証メッセージが画面に出ます。API は `GET` / `PUT /admin/settings/skill-limits` で、範囲外は 422 を返します。
- 値を下げても保存済みの skill は消えません。上限を超えたファイルは一覧に残り、削除はできます。次に書き込むときと、実行時にエージェントへ渡すときに上限が掛かります。
- Sources の取得量の上限 (ダウンロードと走査) は、skill 全体の上限の 2 倍と従来値の大きい方に自動で広がります。
- 画像などのバイナリは Library に `binary` として表示します (「Binary file · サイズ」)。編集はできず、削除はできます。実行時には元のバイト列のまま書き出します。旧 `skill_folders` で渡す古い Child にはバイナリを含めません (警告をログに出します)。

### 大きな skill を Child で使う (Child の更新が必要)

- **1 MiB を超える skill は、Child を更新すると使えます**。従来の Child へはターンに skill のファイルを載せて送るため、ツリー全体が約 1 MiB に収まる skill しか届きません。超える skill は `SKILL.md` の本文だけを渡し、付属ファイルは Child に届きません。画像などのバイナリも、従来の Child には送りません (同じ skill について、警告をログに 1 回だけ出します)。
- 更新した Child (hello の機能 `skill-cache/1`) へは、skill をダイジェスト単位で先に送り、Child のキャッシュ (`<Child のデータ領域>/skill-cache/`) に置きます。ターンには参照 (名前とダイジェスト) だけを載せるので、同じ内容は 2 回目以降は再送しません。送るのは 512 KiB ずつの分割で、Child が全体のダイジェストを検証してから保存します。途中で切れても半端な項目は残りません。
- Child 側の上限は Host の設定 (Settings › Limits) と無関係で、1 ファイル 64 MiB、1 skill 256 MiB、キャッシュ全体 1 GiB です。7 日使われない項目と、上限を超えた分 (古い順) は自動で消えます。
- 転送に失敗したターンは、その場で従来の送り方に戻ります (Host のログに警告が出ます)。Child の更新は、Child の更新通知か、新しいインストーラーでの上書きで行います。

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
外部クライアントの base URL は HTTP 接続先に `/v1` を付け、model に許可された alias を指定します (combo の名前は直接は呼べません。combo を指す alias を許可してください)。

| API | 用途 |
| --- | --- |
| `GET /v1/models` | モデル一覧 |
| `POST /v1/chat/completions` | OpenAI 互換チャットとストリーミング |
| `GET /v1/sessions` | 会話一覧 |
| `GET /v1/sessions/export` | `sessions:export` scope による読み出し |
| `POST /v1/sessions/continue` | `sessions:continue` scope による会話継続 |
| `POST /v1/mcp` | 委譲の MCP。Client API キーで直接つなげる (「委譲 (v2.2)」) |

v1 の実行 API (`/v1/executions` と `/v1/capabilities`) は v2.0.0 では公開していません。
クライアント向け ACP エージェントは [提供状況](acp-agent.md) を確認してください。

## Console Chat

Console の **Chat** (`#/chat`) は、alias や combo を選んで対話・ツール実行・承認を行える開発者向け画面です。

入力欄の下の選択列、プロジェクト付きのサイドバー、スマートフォン向けのレイアウト (狭い画面ではサイドバーがドロワーになり、チップが横にスクロールします) は v2.2 T2 で追加しました。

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

入力欄の下にあるステータスバーには、ターン数 (`turns`)、ツール呼び出し回数 (`steps`)、直近ターンの `TTFT` と生成速度 (`tok/s`)、セッション合計トークン数 (`tokens` / `cached`)、キャッシュヒット率 (`cache %` = `cache_read / (input + cache_read + cache_write)`)、コンテキスト占有率 (`◔ %`) を表示します。

TTFT はターンの受信から最初のテキスト・思考の差分、またはツール呼び出しまでの時間です。生成速度は、出力が始まってからツール呼び出しまたは最後の出力までの区間を合計し、出力トークン数をその時間で割った値です。ツールの実行中と、結果を受け取ってから次の出力が始まるまでの待ち時間は計測区間から外れます。合計が 0.5 秒以上で出力トークン数が正の場合に表示し、プロバイダーが出力トークン数を返さない場合は 4 文字あたり 1 トークンとして見積もり、`≈` を付けます。ツール呼び出しの開始から引数が確定するまでの生成も計測区間から外れるため、ツール呼び出しの多いターンでは `tok/s` がやや高く表示されることがあります。

`Context` タブに **Context window unknown**（ステータスバーのツールチップに `(window unknown)`）と表示される場合、provider から現在の `context_tokens` は取得できたものの、`context_window`（上限値）が不明であることを意味します。Kotoyose は不明な上限値を推測や `0` で補完しないため、使用率と円グラフは `—` のまま表示されます。

### 入力欄 (v2.2)

入力欄は、Cursor と同じ配置です。選んだ内容は会話ごとに保存され、開き直しても復元します。

| 位置 | 部品 | 選ぶもの |
| --- | --- | --- |
| 左上 | `フォルダ · 場所 ▾` のチップ | 作業フォルダと place を 1 つで選びます。検索、最近使った (フォルダ + 場所)、場所 › フォルダの一覧、`フォルダを開く…` (パスの手入力と参照)。狭い画面では横に開かず下に積みます |
| 左下 | `+`、alias の札、ツールセット | `+` は添付。alias の札は alias を選んだときだけ出ます。ツールセットは `No toolset` か `toolsets` のどれか |
| 右下 | モデル + effort (例 `Opus 5.5 High ▾`) | 上に `Effort ›`、下に `Model ›`。effort はそのモデルが対応する段と `default` で、選択中が塗られます。effort が既定のときは表示名だけを出します。モデルは provider ごとに並び、最後に `Combos` と、たためる `Saved` (保存した alias。タグごと、タグ無しは `No tag`) が続きます。モデル名の横の薄い文字は、そのモデルで最後に使った effort です |
| 右下 | 承認 | 短い名前 (Read only / Ask all / Auto edit / Auto edit, ask / Full)。並びは 読むだけ → すべて確認 → 編集まで自動 → 編集は自動・ほかは確認 → 全許可。`Full` のときだけ警告色です |
| 右下 | 送信 `↑` | 実行中は停止 `■` に替わります (`aria-label` と `title` は Send / Stop)。Enter 送信などの操作は従来どおりです |

- **alias を選んだとき**: チップに alias の中身 (モデル・ツールセット・場所) を出し、左下に alias 名の札が付きます。部品を変えると札は `lead (changed)` になり、その場の組み合わせとして送ります。札の × で alias を外します。
- **選択できないモデルを消す**: 選んだ place の機械にログインのない provider のモデルは一覧に出さず、`N providers need a login on <machine>` と 1 行だけ表示します。
- **古い保存データ**: 以前の Console が保存した engine 名の選択は無視し、既定のモデルに戻ります。
- **解決できない組み合わせ**: モデルの接続を外した、Child が落ちている、place の `roots` を狭めたなどで選択が成り立たないと、チップの下に理由を表示して `Send` を止めます。サーバーも同じ理由を付けた `422` を返し、黙って別の組み合わせに置き換えることはありません。
- **一時的な組み合わせ**: alias を選ばずモデル・toolset・place で組んだターンは、サーバー内の一時 alias (`adhoc:<モデル参照>/<toolset または ->/<place>`。effort を選んだときは末尾に `@<effort>`) として実行され、`config.yml` には保存されません。保存したいときは Aliases で `compose` の alias を作ります。
- **Fork & Send**: モデル (alias を選んでいる場合は alias)・place のどれかを変えて送ると、`Send` が `Fork & Send` に変わり、元の会話から直近のターンを最大 48 KiB まで引き継ぎ、新しい会話としてストリーミングで実行します。Chat の区切りを開くと、引き継いだ内容を確認できます。引き継ぎは各ターンのシステムプロンプトに追加されます。対応する作業フォルダでは最大 4 MiB の履歴を `.kotoyose/handoff/` に書き出し、Git の除外規則を `.git/info/exclude` に登録します。Child 側で履歴ファイルを作るには `handoff-file/1` に対応したバージョンが必要です。旧バージョンの Child では引き継ぎブロックがスキルより先に入り、履歴ファイルは作成されません。会話を削除すると履歴ファイルも削除されます (Child がオフラインの場合はファイルが残ります)。toolset、承認、effort、フォルダの変更では fork せず、同じ会話の次のターンから反映します。
- **フォルダの範囲**: 一覧をたどれるのは place の `roots` の内側だけです。`roots` のない place では、一覧と作成が使えません。Child の place では、Child 側の `workspace_roots` との共通部分だけをたどれます。Child が古くてフォルダ参照に対応しないときは `Update the Child to browse folders` と表示し、パスの手入力を使います。

### Rewind

Chat の過去のユーザーメッセージで **Rewind** を選ぶと、そのメッセージの直前までを引き継ぐ新しいチャットが開きます。選んだメッセージの本文は入力欄で編集できます。**Send** を押すと新しい会話が保存され、元の会話はサイドバーに残ります。

対応する Claude Code と Codex は CLI セッションを指定位置で分岐します。OpenAI 互換の接続では保存済みメッセージから履歴を組み立てます。モデル変更や古いセッションなどで分岐を使えない場合、指定位置より前のターンだけを引き継ぎの文脈として渡し、区切りに **carried** と表示します。Child で CLI セッションを分岐するには **rewind/1** に対応する更新が必要です。

分岐を保存した時点で残すターンを新しい会話に記録するので、元の会話を削除した後も履歴を参照できます。履歴の保存上限は 4 MiB です。超えた場合は新しい方からターン単位で残し、区切りに **history truncated** と表示します。OpenAI 互換の接続では、その範囲の履歴をモデルに渡します。CLI のネイティブ分岐には、CLI が持つ元のセッションを使います。最初の応答を停止した場合、次の送信で同じ位置から分岐し直します。

作業フォルダのファイル変更はそのまま残ります。

### 承認プリセットと「このセッション中は許可」

承認は 5 つの固定プリセットから選びます。各プリセットは、道具の分類ごとに許可・確認・拒否を決めます。表と Chat の選択肢は、制限の強い順に並びます。

| プリセット (`id`) | 表示名 | read | edit | execute | other | 上限 |
| --- | --- | --- | --- | --- | --- | --- |
| `read-only` | Read only | 許可 | 拒否 | 拒否 | 拒否 | read |
| `ask-all` | Ask for everything but reads | 許可 | 確認 | 確認 | 確認 | write |
| `edit-auto` | Auto edit, no commands | 許可 | 許可 | 拒否 | 拒否 | write |
| `edit-auto-ask` (既定) | Auto edit, ask for the rest | 許可 | 許可 | 確認 | 確認 | write |
| `full` | Allow everything | 許可 | 許可 | 許可 | 許可 | full |

- 分類は、`read` / `search` / `think` が read、`edit` / `write` / `delete` / `move` が edit、`execute` が execute、それ以外 (MCP、web など) が other です。
- 上限は、従来の `surface` と同じ位置で provider のサンドボックスを決めます。プリセットが確認や拒否を決めても、上限を超える権限は与えません。client の `max_surface` と `allow_full` も従来どおり上限です。
- 既定のプリセットは、選択列、toolset の `approval`、compose alias の `approval`、alias の `approval_preset` の順に、より具体的な指定が優先されます。何も指定しなければ `edit-auto-ask` です。
- 承認カードの `Allow for this session` を押すと、その分類の「確認」が、このセッションの間は許可になります。拒否と上限は変わりません。許可はセッションに保存され、セッションのプリセットを変えると消えます。`Allow once` / `Reject once` は従来どおりです。
- 旧形式の alias (`approval_preset` なし) は従来どおり `surface` と `approval` で判定し、`Allow for this session` は出せません。API キー経路 (`/v1/chat/approvals/{id}`) も `allow_for_session` を受け付けません。
- Codex では、`workspace-write` の下で承認したコマンドはネットワークを使えません。ネットワークが必要な作業は `Allow everything` を選びます。
- Child のターンでも同じプリセットで動きます。Host が許可・拒否を判断し、確認が必要なものだけを Child に回すため、Child の更新は不要です。

### プロジェクトとサイドバー

サイドバーは会話をプロジェクトごとにまとめます。ピン留めしたプロジェクトは上の `Pinned` に出ます。`New project` で作り、各プロジェクトのメニューから `Edit`、`Pin` / `Unpin`、`Move up` / `Move down` ができます。

- プロジェクトは、名前 (英数字と `-` `_` `.`)、ラベル、place、フォルダ、既定のモデル (effort 付き)・toolset・承認を持ちます。プロジェクトを選んだ会話は、これらを初期値として使います。
- フォルダが存在しなければ、保存時に place の `roots` の内側に作ります。`roots` の外や、`roots` のない place では保存できません。Child の place では、Child が接続中のときだけ保存できます。
- ヘッダーの `⋯` メニューの `Move to project` で、会話を別のプロジェクトへ移せます。プロジェクトを削除しても会話は消えず、プロジェクトから外れます。
- 検索欄 (`Search chats…`) で会話を絞り込めます。

プロジェクト、タグ、最近使ったフォルダ、セッションごとの選択は PostgreSQL に保存します (未構成のインメモリでは再起動で消えます)。`models` / `toolsets` / `places` / `pools` は `config.yml` の設定です。

### 部品のページ (Models / Combos / Toolsets / Places) とタグ

Console の `Models` グループに `Models`・`Combos`、`Agents` に `Toolsets`、`Machines` に `Places` のページがあります。それぞれ `config.yml` の `models`・`pools`・`toolsets`・`places` を編集します。保存はファイル全体を書き直し、コメントは残りません。

Aliases、Toolsets、MCPs、Prompts、Skills、Combos、Places では、左の一覧から項目を選び、右の編集欄で設定を変更します。左の検索欄で名前を絞り込めます。幅の狭い画面では一覧と編集欄を切り替えて表示し、編集欄の戻るリンクで一覧に戻れます。Models は専用のモデル一覧から編集画面を開きます。

Aliases、Toolsets、MCPs では、編集欄の上部に `Save` と `⋯` メニューがあり、変更があると `Unsaved` が出ます。削除は `⋯` メニューから行います。

- **Aliases**: `Tools from` の `A toolset` を選ぶと、指定した toolset の内容を `What it can use` で確認できます。`Its own list` を選ぶと、prompt、skill、MCP サーバー、委譲先を alias ごとに編集できます。
- **Models**: provider ごとにモデルを並べ、表示名・ID・出どころ (Bundled / API / Config)・place ごとに解決される接続を出します。行を開くと上書きを編集できます (label、description、既定の effort、使う effort の段、context window、cost、接続の順)。`Add model` で、接続のある provider にモデル ID を足します。`Refresh list` は API の一覧を取り直します。effort は接続の driver が持つ段階の中から選びます (claude は `low` `medium` `high` `xhigh` `max`、codex は `none` `minimal` `low` `medium` `high` `xhigh`、openai は `none` `minimal` `low` `medium` `high`。acp は段階を持ちません)。
- **Combos**: 候補を「モデル (Models の一覧から選ぶ) + effort」の並びで編集し、並べ替えます。`接続 | モデル` ごとの cooldown の表も、このページで見えます。
- **Toolsets**: `Default approval` で既定の承認プリセットを選び、`Prompts`、`Skills`、`MCP servers`、`Hands work to` の各一覧で使う項目を編集します。子からの自動再開や子の実行時間の上限は `When it hands work off` で設定します。skill の渡し方は `Advanced` の `Skills reach it as` で選びます。MCP、prompt、skill を改名すると、`toolsets` の参照も同じ書き込みで更新します。
- **Places**: 機械 (Host または Child)、隔離の有無、既定の `cwd`、`roots`。`Browse…` は、すでにある `roots` の内側だけをたどれます。最初の `roots` はパスを入力します。
- **タグ**: MCP、prompt、skill、toolset、alias に自由なタグを付けられます。1 件は 1〜32 文字で、カンマと制御文字は使えません。1 項目に 16 件まで付けられ、大文字小文字を区別せず重複を除きます。タグ付きの項目がある一覧は `# タグ名` ごとにまとまります。複数のタグを持つ項目は該当する各グループに出て、タグのない項目は末尾の `# untagged` に出ます。タグは `config.yml` ではなくデータベースに保存するため、`config.yml` のバックアップには含まれません。`config.yml` を手で編集して alias 名を変えると、タグは付け直しになります。

### 委譲 (v2.2)

orchestrator (親) のエージェントは、別のエージェント (子) に作業を頼めます。道具は `list_agents`、`ask_agent` (待つ)、`start_agent` (待たない)、`agent_status`、`cancel_agent` です。使い方は `kotoyose-delegation` の skill にもあります。

**頼める相手**

- **名前で頼む**: 親の alias (または toolset) の `delegates` に書いた alias です。combo を使うときは、combo を指す alias を作って並べます。親自身は除きます。`delegates` から外すと、すぐ効きます。
- **組み立てて頼む**: 親に `team` (チームの枠) があると、モデル (または combo)・toolset・place の組み合わせをその場で作って頼めます。名前付きの `delegates` は、枠の制限を受けません。

**チームの枠 (`team`)**

toolset または flat な alias に書きます (`compose` の alias は toolset のものを引き継ぎます)。

```yaml
toolsets:
  lead:
    delegates: [reviewer]
    team:
      models: [claude/claude-sonnet-5-5, claude/claude-haiku-5-5, assist]
      toolsets: [coding, research]
      places: [host]
      max_approval: edit-auto-ask
```

- 各一覧は名前で書きます。`"*"` と未知の名前は検証が拒否します。
- `max_approval` の既定は `edit-auto-ask` です。組み立てる子の承認は、これと同じか、道具の分類ごとに同じか厳しい必要があります。たとえば `ask-all` の枠は `edit-auto-ask` を断り、`edit-auto-ask` の枠は `edit-auto` を通します。
- 組み立てられるのは、管理者の turn で動く親だけです。Client の turn の親と、API キーで直接つないだ呼び出しは、名前付きの相手だけを頼めます。
- Console の Toolsets で `Let it set up new children` をオンにすると、子に許可するモデル、toolset、place と承認の上限を編集できます。

- 委譲ツールの `compose.place` を省くと親の place を使います。`team.places` が空なら、親の place だけを選べます。値がある場合は、既定の place もその一覧に含まれている必要があります。
- `list_agents` の `team.places` では `default` で親の place、`usable` と `note` で Child の接続状態やフォルダの制約を確認できます。`hints` には、組み立てに使える場所がない理由や既定の place が出ます。

**モデルのコスト**

モデルの `cost` (`models:` の上書きか同梱カタログの値) (`low` / `medium` / `high`) は、`list_agents` の `team.models[].cost` に出る相対的な目安です。金額ではありません。得意分野は、alias の `tags` と `description` に書きます。

**起動と組み込み**

HTTP MCP に対応していない ACP エージェントは、ホスト実行 (`place: host`) で組み込みの stdio ブリッジを通じて委譲 MCP に接続します。Child 実行では `kotoyose-child-app mcp-bridge` が Child 内の委譲リレーにつなぎます。隔離実行では HTTP MCP 対応が必要です。

alias に `delegates` か `team` があると、デタッチ実行 (Console の Chat) の turn に、サーバーが `kotoyose` という MCP を自動で足します。`mcp_refs` に書く必要はなく、`config.mcps` に `kotoyose` を定義することはできません (予約された名前です)。足さない場合は次のとおりです。

- 接続したままの `/v1/chat/completions` の turn には、`kotoyose` の MCP は付きません。エラーにはならず、通常のチャットとして動きます。
- Child の place でも、Child アプリを委譲リレー対応版に更新すれば orchestrator を使えます。委譲は既存の Child 接続を経由して Host で処理します。Child の `app.json` で `"delegation_relay": false` を設定して再接続すると無効になります。未対応または無効の場合は通常のチャットとして動きます。
- 子に渡さないので、孫への委譲はありません。
- URL は `http://127.0.0.1:<PORT>/v1/mcp` です。サーバーが `0.0.0.0`・`::`・ループバックに bind しているときは `127.0.0.1` を使います。`[::1]` だけに bind すると、この URL には届かないので、IPv4 のループバックも待ち受けてください。

**作業フォルダと 1 書き手の規則**

- 委譲に `cwd` を渡せます。相手の place の `roots` の内側に限り、`roots` の無い place は `cwd` を受け付けません。
- 書き込める子 (承認の上限が write 以上) は、そのマシンのそのフォルダを動いているあいだ独占します。同じフォルダで 2 人目の書き込める子を始めると、`Another agent that can write is already working in <cwd>.` で断られます。読み取りだけの子は、何人でも並べられます。

- `ask_agent` / `start_agent` に `worktree: true` を渡すと、書き込める子を `cwd` の Git リポジトリの `.worktrees/kotoyose-<task-id>` で動かします。ブランチは `kotoyose/<task-id>` です。作業コピーは `HEAD` から作るため、元のフォルダの未コミット変更は含まれません。
- 終了時、未コミット変更か新しいコミットがある場合は作業コピーとブランチを残します。変更がなければ両方を削除します。`ask_agent` と終了後の `agent_status` の `worktree` に、パス、ブランチ、基点、変更と削除の有無が出ます。確認やマージが済んだ作業コピーは、実行先のマシンで `git worktree remove <path>`、続いて `git branch -D <branch>` で片付けられます。Child では `worktree/1` 対応版が必要です。

- worktree はメインの作業コピーの下に作ります。`.worktrees/` が無視されていない場合、共通 Git ディレクトリの `info/exclude` (通常は `.git/info/exclude`) に `/.worktrees/` を追記します。子が追加・削除した無視対象パスも変更として扱い、作業コピーを残します。
- worktree 付きの `ask_agent` が失敗・取り消しで終わると、MCP は `isError: true` と、`status`・`error`・`worktree` を含む JSON を返します。終了処理自体に失敗した場合、`worktree.error` に理由が入り、確認できなかった `worktree.changed` は `null` になります。
- Host または Child の再起動で作成記録が失われた worktree はディスクに残ります。実行先のリポジトリで `git worktree list` と `git branch --list 'kotoyose/*'` を実行すると、残ったパスとブランチを確認できます。

**子の寿命**

- `ask_agent` (同期) の子は、親の turn の中で待ちます。親の turn が終わる、または取り消されると、子も取り消されます。
- `start_agent` (非同期) の子は、親の会話に属し、親の turn をまたいで動き続けます。どの turn の親からも、同じ会話の子を `agent_status` / `cancel_agent` で扱えます。親の turn を止めても、非同期の子は止まりません。止めるには Console のパネルか `cancel_agent` を使います。
- 親の会話を削除すると、その会話の非同期の子もすべて取り消します。

**上限と取り消し**

- 会話ごとに、同時に動く子は 4 件、1 時間に始められる子は 60 件までです。API キーで直接つなぐ場合は、非同期の子が同時 4 件までで、1 時間あたりの上限はありません。
- 非同期の子の実行時間は、子の alias の `timeout_seconds`、なければ 60 分までです。承認待ちの時間は数えません。上限を過ぎた子は、理由付きで取り消されます。`ask_agent` の子と親の turn は、これまでどおり alias の `timeout_seconds` に従います。
- 終わった子の結果は、メモリ上では終了から 1 時間で捨てます。そのあとも、同じ会話の `agent_status` は記録から状態と結果を返します。
- `agent_status` に `wait_seconds` (最大 300) を渡すと、子が終わるか時間が来るまで待って返します。

**自動の再開**

- 非同期の子が終わる (完了・失敗・取り消し) と、Kotoyose は親の会話を自動で起こします。親が手すきならすぐ、turn の最中ならその turn のあとに 1 回の turn で始め、ほぼ同時に終わった子はまとめて渡します。
- 親には `<agent-notification>` の形で `task-id`、`agent`、`conversation-id`、`status`、結果 (`<result>`) または理由 (`<error>`) を渡します。結果は 8,000 文字で切り、続きは `agent_status` で読めると添えます。
- 自動で起こすのは、管理者 (Console) の会話だけです。API キーで直接つないだ呼び出しには起きる親がいないので、結果は `agent_status` で読みます。
- オーナーが送信したときに渡していない通知があれば、別の turn は立てず、そのメッセージの前に通知を添えて 1 回の turn にします。パネルから止めた子は起こさず、通知を次の送信に添えます。
- オーナーの発言なしに続けて起こす回数は、既定で 30 回です。上限に達すると起こさず、通知は次の送信に添えます。会話に出る区切りの行で返信を促します。
- 親の turn が失敗するなどで起こせなかったときも、通知は渡さないまま残し、次の送信に添えます。理由は区切りの行に出ます。

`background` で、親の toolset (または flat な alias) ごとに調整できます。`compose` の子は toolset の値を引き継ぎます。flat な alias の `background` は YAML だけで編集します。toolset の `background` は Toolsets の編集画面に出ます。

```yaml
toolsets:
  lead:
    delegates: [reviewer]
    background:
      auto_wake: 30        # 連続で起こす回数。0 で自動では起こさない (0〜200)
      timeout_minutes: 60  # 非同期の子の実行時間の既定 (1〜1440)。alias の timeout_seconds が優先
```

**Console での見え方**

- 委譲した子は、親のチャットの中に入れ子の行で出ます。親の turn が終わったあとも、状態は更新されます。子のセッションはサイドバーには出ず、親の行から開きます。子の本文と道具の出力は親には写りません。
- チャットの右に開閉できる Agents パネルがあり、その会話で動いている子と、親に渡していない終わった子を出します。動いている子は経過時間と状態を出し、`Stop` で止められます。ヘッダーのボタンに動いている子の数が出て、承認待ちがあるとパネルが自動で開きます。幅の狭い画面では上に重なる引き出しになります。
- サイドバーでは、裏で子が動いている会話に印と人数が付きます。
- 自動で始まった turn は、吹き出しではなく区切りの行で始まります。Monitor (Executions / Usage / ダッシュボード) では `Auto` の印が付きます。
- 子の承認は、親の turn が動いていれば親のチャットで答えます。親が手すきのときは Agents パネルで答えます。承認カードの題は `writer: Bash` のように子の名前で始まります。
- 親が使う委譲の道具 (`kotoyose` MCP) は、親の承認プリセットに関係なく確認なしで使えます。子の実行は委譲先・枠・上限と、子の側の承認で守ります。
- 組み立てた子の行にある `Save as alias` で、その組み合わせを Aliases の編集に引き継ぎ、alias として保存できます。MCP の道具は設定を書きません。

**再起動したとき**

- Host が再起動すると、動いていた子は理由付き (Host の再起動) で取り消された扱いになります。起動のあと、親に渡していない非同期の子の記録 (7 日以内) があれば、会話ごとに 1 回、親を自動で起こします。同時に起こす会話は 4 件までで、連続の回数にも数えます。
- 親が Child のマシンで動く会話は、Child の再接続を最長 10 分待ちます。過ぎたら起こさず、通知は次の送信に添えます。
- 止まった子の続きは、親が `conversation_id` を渡して頼み直せます。v2.4 より前の子の記録では起こしません。

**Claude Code から使う**

Client API キー (`kys_`) で、Claude Code などの外部のエージェントから `/v1/mcp` に直接つなげます。

```sh
claude mcp add --transport http kotoyose http://<host>:<port>/v1/mcp --header "Authorization: Bearer kys_…"
```

この場合に呼べるのは、Client の `aliases` で許可された名前付きの alias だけです。チームの枠と組み立て (`compose`) はなく、`list_agents` に `team` は付きません。管理セッションと管理の Basic 認証では、この入口を呼べません。

### 2.1 へ戻すとき (ロールバック)

`models`、`toolsets`、`places`、`compose` の alias、alias の `approval_preset` のいずれかを含む `config.yml` は、2.1.x では未知のキーとして拒否され、起動できません。

- 2.2 の Console や管理 API がこれらを初めて書き込むとき、書き込み前の `config.yml` を `config.yml.v2.1.bak` (同じディレクトリ、権限 `0600`) へ一度だけ複製します。すでに `config.yml.v2.1.bak` があるとき、またはディスク上の `config.yml` がすでに部品を使っているときは、複製しません。
- ロールバックでは、2.1.x を止めて `config.yml.v2.1.bak` を `config.yml` に戻し、2.1.x を起動します。退避後に行った設定変更 (alias の追加や編集を含む) は戻りません。
- `config.yml` を手で編集して部品を足した場合、退避は作られません。先に自分で複製してください。
- データベースの変更は追加だけなので、そのまま 2.1.x を使えます。T1 の変更に伴う `interactions.provider` の SQL は、変更履歴の「アップグレード / ロールバック時の注意」を参照してください。

## Provider と quota

Rust driver は `claude`、`codex`、`acp`、`openai` の 4 種です。
ログインは実行先の公式 CLI の手順で行います。
ログインの期限切れでターンが拒否されると、その接続はターンが成功するか再ログインするまでログインが必要と表示されます。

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

Child の設定画面の Providers から Claude、Codex、Grok、Cursor、Antigravity にログインできます。
対象の CLI をインストールし、Log in を選んで画面の案内に従ってください。
Windows では Antigravity のログインを疑似コンソール (ConPTY) で実行します。
画面でログインに失敗した場合や、CLI が画面からのログインに対応しない場合は、端末で実行するコマンドを表示します。

`kotoyose-child-app` v2.4.4 は Pure Rust の子機です。
Windows インストーラーは 14 MB で、Python の同梱はありません。
Host に `KOTOYOSE_CHILD_PORT=8443` を設定すると、`:8443` の mTLS WebSocket リスナーが有効になります。
必要に応じて `KOTOYOSE_CHILD_BIND` で bind 先を制限します。
Console から登録し、Child 側で provider、workspace、実行権限を承認します。
Host の alias 設定だけで子機ポリシーは拡張できません。

接続フォームの Machine で Child を選ぶと、Config directory と Home directory の Browse… は Child ユーザーのホームからフォルダを表示します。
無効にするには、Child の `app.json` に `"home_folder_browse": false` を設定してください。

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
`GET /admin/config` と `PUT /admin/settings/provider-order` のレスポンスは secret をマスクし、`output_guard` は出力中の secret を除去します。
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

Child UI の smoke test は、ローカルのモックサーバーを自動で起動し、Chrome のヘッドレスモードで Overview の状態表示、Providers の詳細とログイン状態の更新、Child 名メニューから開く Settings、Folders の未保存変更を残して移動する際の確認ダイアログを検証します。
リポジトリのルートから手で実行します。Playwright と Chrome の指定には上と同じ環境変数を使います。

```sh
node tests/smoke/child-smoke.mjs
```

リリース前の E2E スモーク (`tests/smoke/e2e-v2.mjs`) は、稼働中の Host に API キーで接続し、各 driver の実 turn、ストリーミング、会話の継続、skill の配信、MCP 付き turn、Child turn を確認します。
対象 alias を参照できる client の API キーを使い、キーはファイルで渡すと出力や履歴に残りません。

確認する alias と内容は、環境ごとの計画ファイル (JSON) に書きます。形式は [見本](../tests/smoke/e2e-plan.example.json) を参照し、実際の alias 名を書いたファイルはリポジトリの外に置きます。デタッチ実行・再接続・キャンセル・`tool_call.input` を確認する場合は `--detach` と `--aliases` を指定します（管理認証が有効な Host では `KOTOYOSE_E2E_ADMIN_PASSWORD` または `KOTOYOSE_E2E_ADMIN_PASSWORD_FILE` を設定します）。

v2.2 の委譲と並列は、管理 API だけで確認できます (計画ファイルは不要)。`--delegation --lead <orchestrator> --worker <alias>` は、orchestrator から worker への `ask_agent`・`start_agent`・`agent_status`・`cancel_agent` を流し、子の進捗がその場と記録の両方に残ること、子の会話が親を指すことを確かめます。子が承認を求める alias では `--approve` を付けると `allow_once` で答えます。worker が委譲先にない、または `kotoyose` MCP が注入されないときは SKIP です。`--parallel --aliases <a>,<b>` は、別会話の同時実行がどちらも完了すること、同じ会話への二重送信が 409 になること、付け直して最後まで読めることを確かめます。受入の通し方は [v2.2 受入の手順](acceptance/v2.2.md) にまとめています。

```sh
KOTOYOSE_E2E_PLAN=<計画ファイル> KOTOYOSE_E2E_API_KEY_FILE=<キーのファイル> node tests/smoke/e2e-v2.mjs
KOTOYOSE_E2E_PLAN=<計画ファイル> KOTOYOSE_E2E_API_KEY_FILE=<キーのファイル> node tests/smoke/e2e-v2.mjs --only <alias>,<alias>
KOTOYOSE_E2E_ADMIN_PASSWORD_FILE=<管理パスワードファイル> node tests/smoke/e2e-v2.mjs --detach --aliases claude-local,codex-local,agy-local
```

`KOTOYOSE_E2E_URL` (既定 `http://127.0.0.1:8000`) で接続先を変えられます。
検証用のキーは終了後に Console の Endpoint から失効させます。

漏洩チェックのスクリプトには Python 3 が必要です。
これは Host / Child のランタイム依存ではありません。
Git が追跡しているファイルを書き出して検査します。

```sh
scripts/public-tree.sh /tmp/kotoyose-public-check
python3 scripts/check-public.py /tmp/kotoyose-public-check
```
