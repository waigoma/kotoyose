# config.yml 仕様表

正本は `crates/kotoyose-domain/src/` です。本書と食い違う場合はソースを信じ、本書を直してください。
「実行時の扱い」は `crates/kotoyose-server/` と `crates/kotoyose-runtime/` の実装に基づきます。

## 1. トップレベル

| キー | 型 | 役割 |
| --- | --- | --- |
| `version` | `2` | 必須 |
| `connections` | 名前 -> connection | driver、認証、実行先、データ利用方針 |
| `aliases` | 名前 -> alias | モデル、実行場所、権限、参照する部品。キーが呼び出し名になる。平たい形か `compose` の形 |
| `models` | `<provider>/<model>` -> 上書き | label・effort・efforts・context window・cost・connections の上書き (2.2)。モデルの指し方は 3a |
| `toolsets` | 名前 -> toolset | prompt・MCP・skill・委譲先・承認プリセットの既定値 (2.2) |
| `places` | 名前 -> place | 機械・隔離・cwd・許可ルート (2.2) |
| `pools` | 名前 -> combo | モデルの控えの並び (画面では Combos)。alias の `compose.model` に名前を書いて使う |
| `clients` | 名前 -> client | Client API key が持つ権限の上限 |
| `mcps` | 名前 -> MCP server | alias の `mcps` が参照する |
| `prompts` | 名前 -> prompt | alias の `prompts` が参照する |
| `skills` | 名前 -> skill | alias の `skills` が参照する |
| `settings` | 任意のマップ | 拡張設定 |

`version` 以外は省略でき、省略時は空です。未知のキーは拒否します (`settings` の中身を除く)。

名前は空でない slug (英数字と `-` `_` `.`) で、`.` と `..` を含む名前は使えません。
alias と pool に同じ名前は付けられません。`adhoc:` と `adhoc.` で始まる alias と pool の名前は予約済みです。toolset・place の名前も slug です。`models` のキーは slug ではなく `<provider>/<model>` です。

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
| `delegates` | alias 名の一覧 | `[]` | 参照と循環を検証する。委譲先になる (2.2 以降)。`delegates` か `team` があると、デタッチ実行の Host の turn に `kotoyose` の MCP が自動で付く |
| `team` | `{models, toolsets, places, max_approval}` | なし | 組み立てて委譲できる範囲 (flat の alias のみ。compose の alias は toolset から引き継ぐ)。3a の表を参照 |
| `fixed_conversation_key` | 文字列 | なし | `X-Conversation-Key` がないリクエストの会話キー。保存先は呼び出し元ごとに分かれる |
| `bare` | bool | `false` | `child:<slug>` の実行に渡す。Host の driver は参照しない |
| `skills_mode` | `index` / `inline` | `index` | skill の渡し方。`index` は名前・説明・`SKILL.md` のパスだけを渡す |
| `approval_preset` | `read-only` / `edit-auto` / `edit-auto-ask` / `ask-all` / `full` | なし | 指定すると `surface` と `approval` より優先する。上限はプリセットの `ceiling` |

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

### compose 形式

```yaml
aliases:
  coding-sonnet:
    description: 実装用
    compose: {model: claude/claude-sonnet-5-5, effort: medium, toolset: coding, place: host, approval: edit-auto-ask}
    timeout_seconds: 600
```

| キー | 型 | 備考 |
| --- | --- | --- |
| `compose.model` | `<provider>/<model>` か combo (`pools`) の名前 | 必須。`/` を含めばモデル参照、含まなければ combo 名 |
| `compose.effort` | 文字列 | 省略時はモデルの既定。そのモデルが持つ段階であること。combo を指すときは書けない (候補ごとに持つ) |
| `compose.toolset` | toolsets の名前 | 省略時は toolset なし |
| `compose.place` | places の名前 | 必須 |
| `compose.approval` | プリセット | 省略時は toolset の `approval`、それも無ければ `edit-auto-ask` |
| `description` / `timeout_seconds` / `fixed_conversation_key` | 平たい形と同じ | compose と併記できる唯一のキー |

compose の alias はメモリ上で平たい alias に展開され、保存時は compose の形に戻ります。
平たい項目と `compose` を同じ alias に書くと拒否されます。

## 3a. models / toolsets / places

| セクション | キー | 型 | 備考 |
| --- | --- | --- | --- |
| `models` | (キー) | `<provider>/<model>` | 最初の `/` で provider と model に分ける。model 側に `/` があってよい。どちらも空不可。`engines` は 2.2 で廃止 (書くと `models` への置き換えを案内して拒否) |
| | `label`, `description` | 文字列 | 表示用。表示名は `label` → 同梱カタログ → model ID から作る名前の順 |
| | `effort` | 文字列 | 既定の推論 effort。接続の driver の段階に含まれること |
| | `efforts` | 文字列の一覧 | 選べる段階を絞る。省略時は driver の段階 |
| | `context_window` | 正の整数 | `0` は不可 |
| | `cost` | `low` / `medium` / `high` | 委譲先を選ぶ相対的な目安 (`list_agents` に出る) |
| | `connections` | `connections` の名前の一覧 | 優先順。すべて同じ driver。同じ provider の接続が place の機械に複数あるときは必須 |
| `toolsets` | `description` | 文字列 | |
| | `prompts`, `mcps`, `skills`, `delegates` | 名前の一覧 | alias の同名キーと同じ参照規則 |
| | `skills_mode` | `index` / `inline` | 既定 `index` |
| | `approval` | プリセット | この toolset の既定の承認プリセット |
| | `team` | 下の表 | 組み立てて委譲できる範囲。alias の `team` と同じ形 |
| `places` | `on` | `host` / `child:<slug>` | 必須 |
| | `isolation` | `local` / `isolated` | 既定 `local`。`child:<slug>` では `isolated` 不可 |
| | `cwd` | 絶対パス | `roots` があるとき、いずれかの内側 |
| | `roots` | 絶対パスの一覧 | 作業フォルダの境界。Console のフォルダ参照も、この内側だけ |
| | `description` | 文字列 | |

driver ごとの effort の段階は、claude が `low` `medium` `high` `xhigh` `max`、codex が `none` `minimal` `low` `medium` `high` `xhigh`、openai が `none` `minimal` `low` `medium` `high` で、acp には段階がありません。

`team` (toolset と flat の alias) のキーです。`deny_unknown_fields` で、未知のキーは拒否します。

| キー | 型 | 備考 |
| --- | --- | --- |
| `models` | モデル参照か combo 名の一覧 | 明示した名前だけ。`"*"` と未知の名前は検証が拒否する |
| `toolsets` / `places` | 名前の一覧 | 同上 |
| `max_approval` | プリセット | 既定 `edit-auto-ask`。組み立てた子の承認は、これと同じか、道具の分類ごとに同じか厳しい必要がある |

MCP の名前 `kotoyose` は予約されています。`mcps` に定義すると検証が `"kotoyose" is a reserved MCP name` で拒否します。サーバーが委譲用に自動で足す MCP がこの名前を使います。

モデルの一覧は、同梱カタログ (`assets/model-catalog.json`)、API キー接続が返すモデル一覧、`models:` のキーの和集合で、接続のある provider のものだけです。`models:` に書かなくても使えます。

承認プリセットは固定の 5 行です (read / edit / execute / other の順。上限 `ceiling` は read・write・full)。

| プリセット | read | edit | execute | other | ceiling |
| --- | --- | --- | --- | --- | --- |
| `read-only` | 許可 | 拒否 | 拒否 | 拒否 | read |
| `ask-all` | 許可 | 確認 | 確認 | 確認 | write |
| `edit-auto` | 許可 | 許可 | 拒否 | 拒否 | write |
| `edit-auto-ask` | 許可 | 許可 | 確認 | 確認 | write |
| `full` | 許可 | 許可 | 許可 | 許可 | full |

道具の種別は `read` `search` `think` が read、`edit` `write` `delete` `move` が edit、`execute` が execute、それ以外が other です。
この分類は `approval_preset` を使う alias にだけ適用します。`approval_preset` のない alias は従来どおり `surface` と `approval` で判定します。

## 4. pools (Combos)

```yaml
pools:
  assist:
    cooldown_seconds: 60
    candidates:
      - {model: claude/claude-sonnet-5-5}
      - {model: codex/gpt-6.2-sol, effort: high}
```

| キー | 型 | 既定 | 備考 |
| --- | --- | --- | --- |
| `candidates` | `{model, effort?}` の一覧 | 必須 | 1 個以上。記載順に試す。`model` は `<provider>/<model>` (入れ子の combo 名は不可)、`effort` はそのモデルが持つ段階 |
| `cooldown_seconds` | 整数 | `30` | 利用制限を受けた候補を外す秒数。鍵は `接続\|モデル参照` で、combo をまたいで共有する |
| `description` | 文字列 | なし | |

combo は、`compose.model` に名前を書いた alias か Console の選択でだけ使えます。`/v1` の `model` に名前では呼べず、`/v1/models` にも出ず、client の `aliases` にも書けません (combo を使う alias を許可します)。全候補が cooldown 中、または place で動かせないと、503 `no available combo members` で止まります。

## 5. clients

Client API key は client に結び付き、`/v1/*` の権限を決めます。

| キー | 型 | 既定 | 備考 |
| --- | --- | --- | --- |
| `aliases` | alias 名の一覧 (combo 名は不可) | `[]` | 空は拒否。`"*"` はすべて許可 |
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
| `approval_timeout_seconds` | 承認待ちの上限秒数 (正の整数。未指定は `1800`) |
| `migration_v1_subscription_secrets` | 移行ツールが予約する内部情報 |

## 9. 検証と反映

```sh
kotoyose-cli validate --config config.yml
kotoyose-cli suggest-components config.yml
```

`suggest-components` は部品の案を出力するだけで、ファイルを書き換えません。

| 手段 | 動作 |
| --- | --- |
| `POST /admin/reload` | 設定ファイルを読み直す。管理認証、`X-Kotoyose-Admin: 1`、接続先と同じ origin の `Origin` (または `Referer`) が必要。不正な内容なら現在の設定を保つ |
| サーバーの再起動 | 起動時に設定ファイルがなかった場合は、こちらが必要。不正な内容では起動しない |
