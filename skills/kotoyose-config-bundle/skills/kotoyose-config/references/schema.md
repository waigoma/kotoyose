# config.v2.yml 仕様表

正本は `crates/kotoyose-domain/src/` です。本書と食い違う場合はソースを信じ、本書を直してください。
「実行時の扱い」は `crates/kotoyose-server/` と `crates/kotoyose-runtime/` の実装に基づきます。

## 1. トップレベル

| キー | 型 | 役割 |
| --- | --- | --- |
| `version` | `2` | 必須 |
| `connections` | 名前 -> connection | driver、認証、実行先、データ利用方針 |
| `aliases` | 名前 -> alias | モデル、実行場所、権限、参照する部品。キーが呼び出し名になる |
| `pools` | 名前 -> pool | 複数の候補を 1 つの呼び出し名にまとめる |
| `clients` | 名前 -> client | Client API key が持つ権限の上限 |
| `mcps` | 名前 -> MCP server | alias の `mcps` が参照する |
| `prompts` | 名前 -> prompt | alias の `prompts` が参照する |
| `skills` | 名前 -> skill | alias の `skills` が参照する |
| `settings` | 任意のマップ | 拡張設定 |

`version` 以外は省略でき、省略時は空です。未知のキーは拒否します (`settings` の中身を除く)。

名前は空でない slug (英数字と `-` `_` `.`) で、`.` と `..` を含む名前は使えません。
alias と pool に同じ名前は付けられません。

## 2. connections

```yaml
connections:
  claude-sub:
    driver: claude
    auth:
      kind: subscription
      config_dir: /srv/kotoyose/claude
    on: local
    provider: claude
    data_policy: no_training
```

| キー | 型 | 既定 | 備考 |
| --- | --- | --- | --- |
| `driver` | `claude` / `codex` / `acp` / `openai` | 必須 | |
| `auth` | 下の表 | 必須 | `kind` で形が決まる |
| `on` | `local` / `isolated` / `child:<slug>` | `local` | |
| `provider` | 文字列 | なし | `acp` では起動するコマンドの選択に使う |
| `data_policy` | `no_training` / `training_allowed` / `unknown` | `no_training` | `trains` は `training_allowed` の別名 |
| `show_quota` | bool | `true` | Console の利用枠表示 |

### auth

| `kind` | キー | 備考 |
| --- | --- | --- |
| `subscription` | `config_dir?`, `home?` | `claude`、`codex`、`acp` で使う公式 CLI のログイン保存先 |
| `api_key` | `secret?`, `env?`, `base_url?` | `secret` は secret store の名前、`env` は環境変数名 |
| `local_llm` | `base_url` (必須、空不可) | `openai` driver の鍵なし接続 |

driver ごとの対応は次の通りです。

| driver | `subscription` | `api_key` | `local_llm` |
| --- | --- | --- | --- |
| `claude` | `config_dir` を `CLAUDE_CONFIG_DIR` に渡す | `ANTHROPIC_API_KEY`。`base_url` 指定時は `ANTHROPIC_BASE_URL` と `ANTHROPIC_AUTH_TOKEN` | 不可 |
| `codex` | `home` (なければ `config_dir`) を `CODEX_HOME` に渡す | `OPENAI_API_KEY` と `OPENAI_BASE_URL` | 不可 |
| `openai` | 不可 | `base_url` の既定は `https://api.openai.com/v1` | 可 |
| `acp` | `config_dir` (なければ `home`) を CLI の `HOME` などに渡す | 鍵を CLI に渡さない | 鍵を CLI に渡さない |

Host で `acp` を実行する場合、`provider` は検出対象の名前にします。
`cursor` / `cursor-cli`、`agy` / `agy-cli` / `antigravity` / `antigravity-cli`、
`grok` / `grok-cli` / `grok-build` です。
サーバーは起動時に `PATH` から同名のコマンドを探します (`grok` は `~/.local/share/kotoyose/tools/grok/` も探します)。

## 3. aliases

```yaml
aliases:
  review:
    connection: claude-sub
    model: example-claude
    place: local
    surface: read
    approval: auto
    cwd: /srv/workspaces/example
    prompts: [example-prompt]
```

| キー | 型 | 既定 | 実行時の扱い |
| --- | --- | --- | --- |
| `connection` | 文字列 | 必須 | `connections` の名前 |
| `model` | 文字列 | 必須 | provider のモデル ID |
| `description` | 文字列 | なし | 説明 |
| `place` | `local` / `isolated` / `child:<slug>` | `local` | 実行場所 |
| `surface` | `read` / `write` / `full` | `read` | 権限の上限 |
| `approval` | `auto` / `client` | `auto` | `client` は呼び出し元が承認する。ストリーミングが必要 |
| `cwd` | 絶対パス | なし | 作業ディレクトリ |
| `allow_cwd_override` | bool | `false` | リクエストの `cwd` を許可する。`cwd_allowed_roots` が必須 |
| `cwd_allowed_roots` | 絶対パスの一覧 | `[]` | `local` / `isolated` で空なら `cwd` 自体が許可範囲。`child:<slug>` では `cwd` もこの範囲内に書く |
| `reasoning_effort` | 文字列 | なし | リクエストの指定が優先 |
| `timeout_seconds` | 正の整数 | `300` | `0` は不可 |
| `mcps` | 名前の一覧 | `[]` | `claude` / `codex` / `acp` に渡す。`openai` は使わない |
| `prompts` | 名前の一覧 | `[]` | 本文を順に連結して system prompt にする |
| `skills` | 名前の一覧 | `[]` | 本文を system prompt に追加する。子機には本文を渡す |
| `delegates` | alias / pool 名の一覧 | `[]` | 参照と循環を検証する。v2 の Host に委譲の実行機能はない |
| `fixed_conversation_key` | 文字列 | なし | `X-Conversation-Key` がないリクエストの会話キー。保存先は呼び出し元ごとに分かれる |
| `bare` | bool | `false` | `child:<slug>` の実行に渡す。Host の driver は参照しない |

### data_policy と Host の実行

接続の `data_policy` が `no_training` 以外の場合、`local` / `isolated` の実行は次のように制限されます。

- `cwd`、`mcps`、`skills` を適用しない。リクエストで `cwd` を指定すると拒否する
- `surface` は `read`、`approval` は `auto` に固定し、個別承認を使わない
- `claude` / `codex` / `acp` driver は隔離実行にする

`prompts` は適用します。`child:<slug>` の実行にはこの制限を適用しません。

### cwd の `~`

Host の実行では、`cwd`、`cwd_allowed_roots`、`workspace_roots`、リクエストの `cwd` の先頭の `~/` を
サーバーの `HOME` に展開します。`child:<slug>` の alias のパスは展開しません。

### place と surface

- `local` は Host の利用者権限で CLI を起動します。ファイルやネットワークの信頼境界ではありません。
- `isolated` は Linux の `bwrap` で CLI を起動します。Linux 以外や `bwrap` がない環境では実行に失敗します。
  ネットワークは共有します。`cwd` は `read` なら読み取り専用、`write` と `full` なら書き込み可能です。
  認証の保存先は書き込み可能で公開します。`openai` driver は HTTP 接続のため隔離の対象になるプロセスがありません。
- `child:<slug>` は登録した子機で実行します。子機側のポリシーも適用されます。
- `connection.on` が `child:<slug>` の場合、`place` を同じ値にします。`place` が `child:<slug>` の場合も同様です。
- `connection.on` が `isolated` の場合、Host の実行は `place: local` でも隔離されます。
- `approval: auto` では、provider からの承認要求に対し、`read` は読み取りと検索、`write` は編集も、`full` はすべての操作を許可します。

## 4. pools

| キー | 型 | 既定 | 備考 |
| --- | --- | --- | --- |
| `candidates` | alias / pool 名の一覧 | 必須 | 1 個以上。記載順に試す |
| `cooldown_seconds` | 整数 | `30` | 利用制限を受けた候補を外す秒数 |
| `description` | 文字列 | なし | |

pool と `delegates` の参照は循環できません。

## 5. clients

Client API key は client に結び付き、`/v1/*` の権限を決めます。

| キー | 型 | 既定 | 備考 |
| --- | --- | --- | --- |
| `aliases` | alias / pool 名の一覧 | `[]` | 空は拒否。`"*"` はすべて許可 |
| `places` | 配置の一覧 | `[]` | 空は拒否。alias の `place` を含める |
| `max_surface` | `read` / `write` / `full` | `read` | alias の `surface` がこれを超えると拒否 |
| `allow_full` | bool | `false` | `full` の alias に必要 |
| `scopes` | 一覧 | `[]` | `sessions:export` と `sessions:continue` だけ |
| `workspace_roots` | 絶対パスの一覧 | `[]` | `cwd` を持つ実行は、この範囲内である必要がある |

`child:<slug>` で `surface: full` の alias を許可する client には、すべて `allow_full: true` が必要です。

## 6. mcps

| `type` | キー |
| --- | --- |
| `stdio` | `command` (必須)、`args`、`env` |
| `http` | `url` (必須)、`headers` |
| `sse` | `url` (必須)、`headers` |

`env` と `headers` の値は、書いた文字列をそのまま CLI に渡します。変数の展開はしません。
`codex` driver は `sse` に対応しません。
`acp` driver の `http` と `sse` は、CLI が対応を申告する場合だけ使えます。

## 7. prompts と skills

```yaml
prompts:
  example-prompt:
    path: docs/example-prompt.md
skills:
  hello-kotoyose:
    path: skills/example-bundle/skills/hello-kotoyose/SKILL.md
```

| キー | 型 | 備考 |
| --- | --- | --- |
| `path` | 文字列 (必須、空不可) | 相対パスはサーバーの作業ディレクトリが基準。`~` は展開しない |
| `description` | 文字列 | |

本文はリクエストのたびに読みます。読めない場合、その実行は失敗します。
skill の `path` はファイルか、`SKILL.md` を含むディレクトリを指定します。
frontmatter を含むファイル全体を渡します。

## 8. settings

任意のキーと値を保持します。次のキーはサーバーが使います。

| キー | 用途 |
| --- | --- |
| `provider_order` | Console の provider の並び順 (文字列の一覧) |
| `migration_v1_subscription_secrets` | 移行ツールが予約する内部情報 |

## 9. 検証と反映

```sh
kotoyose-cli validate --config config.v2.yml
```

| 手段 | 動作 |
| --- | --- |
| `POST /admin/reload` | 設定ファイルを読み直す。管理認証、`X-Kotoyose-Admin: 1`、接続先と同じ origin の `Origin` (または `Referer`) が必要。不正な内容なら現在の設定を保つ |
| サーバーの再起動 | 起動時に設定ファイルがなかった場合は、こちらが必要。不正な内容では起動しない |
