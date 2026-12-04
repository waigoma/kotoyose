---
name: kotoyose-config
description: Kotoyose v2 の config.yml を読む・編集する・検証するときに使う。connection / alias / pool (combo) / client / MCP / prompt / skill / model / toolset / place の追加と変更を扱う。仕様表と落とし穴を references に持つ。
---

# kotoyose-config

Kotoyose v2 の設定ファイル `config.yml` を安全に編集する手順です。

## 0. 作業場所を確かめる

この skill を読み込んだ実行の `cwd` が、Kotoyose のリポジトリとは限りません。
編集を始める前に、対象の設定ファイルを確定します。

```sh
pwd
ls config.yml config.example.yml
```

サーバーは既定で作業ディレクトリの `config.yml` を読みます。
`KOTOYOSE_CONFIG` を設定している場合は、そのパスが対象です。
見つからない場合は依頼元に場所を尋ねます。推測でパスを決めないでください。

## 1. 触る前に知っておくこと

1. `config.yml` は秘密値を含み得ます (`mcps` の `env` と `headers` など)。
   内容を会話ログや外部へ貼らず、差分は該当キーだけを示します。
2. 呼び出し側が `model` に指定する名前は、`aliases` のキーです。`pools` (combo) の名前では呼べず、combo を指す alias を作ります。
3. 未知のキーは拒否されます。自由形式なのは `settings` だけです。
   v2.1 以前のサーバーは `models`、`toolsets`、`places`、`compose`、`approval_preset` も拒否します。
4. Console から設定を保存するとファイル全体が書き直され、コメントは消えます。

## 2. 編集の手順

1. **読む**: 対象の alias と、役割の近い既存の alias を 1 つ読みます。
2. **仕様を引く**: キーの意味、型、既定値は [references/schema.md](references/schema.md) にあります。
3. **罠を避ける**: 触る箇所が [references/pitfalls.md](references/pitfalls.md) に載っていないか確かめます。
4. **書く**: 依頼に関係しないキーは変えません。
5. **検証する**: 次のコマンドが `Configuration valid` を出すまで直します。
6. **反映する**: 管理認証を付けて `POST /admin/reload` を呼びます。
   `X-Kotoyose-Admin: 1` と、接続先と同じ origin を示す `Origin` ヘッダーも必要です。

## 3. 検証コマンド

```sh
kotoyose-cli validate --config config.yml
```

CLI を導入していない場合は、リポジトリのルートから実行します。

```sh
cargo run -p kotoyose-cli -- validate --config config.yml
```

検証はスキーマ、参照、循環、配置、パスの書式に加えて、部品の参照とモデル × place の接続解決も調べます。
`kotoyose-cli validate-config config.yml` も同じ検証です。
ファイルの実在、provider CLI の導入、認証、接続の成否は調べません。

## 4. 部品 (models / toolsets / places / pools) と compose

v2.2 では、alias の中身を 3 つの部品に分けて書けます。平たい alias はそのまま使えます。

```yaml
models:                       # 上書きだけ。書かなくてもモデルは `<provider>/<model>` で使える
  claude/claude-sonnet-5-5: {effort: medium, cost: medium}
toolsets:
  coding: {prompts: [example-prompt], mcps: [], approval: edit-auto-ask}
places:
  host: {on: host, cwd: /srv/workspaces/example, roots: [/srv/workspaces]}
pools:                        # combo。使用上限に当たると次のモデルへ
  assist:
    candidates:
      - {model: claude/claude-sonnet-5-5}
      - {model: codex/gpt-6.2-sol, effort: high}
aliases:
  coding-sonnet:
    compose: {model: claude/claude-sonnet-5-5, toolset: coding, place: host}
  coding-assist:
    compose: {model: assist, toolset: coding, place: host}   # `/` が無ければ combo 名
```

- モデルは `<provider>/<model>` で、最初の `/` で分けます (`openrouter/openai/gpt-x` の model は `openai/gpt-x`)。`engines:` は 2.2 で廃止され、書くと `models:` への置き換えを案内して拒否されます。

- `compose` の alias には `compose` のほか `description`、`timeout_seconds`、`fixed_conversation_key` だけを書けます。平たい項目 (`connection`、`model`、`surface` など) とは混在できません。
- 接続は自動で決まります。`models.<参照>.connections` があればその順で place の機械に合う最初のもの、なければ `connection.provider` (なければ driver 名) がモデル参照の provider と等しく place の機械に合う接続が 1 つだけのときです。0 件か複数だと検証が失敗するので、`models.<参照>.connections` を書きます。
- `approval_preset` は `read-only` / `edit-auto` / `edit-auto-ask` / `ask-all` / `full` の 5 つです。平たい alias に直接書くと `surface` と `approval` より優先します。compose では `compose.approval`、toolset の `approval` でも指定でき、未指定は `edit-auto-ask` です。
- combo は alias の `compose.model` か Console の選択でだけ使えます。`/v1` の `model` や client の `aliases` には書けません。
- `adhoc:` と `adhoc.` で始まる alias 名・pool 名は予約されています。
- 既存の alias から部品の案を作るには、次を使います。出力するだけで、ファイルは書き換えません。

```sh
kotoyose-cli suggest-components config.yml
```

CLI を導入していない場合は、リポジトリのルートから実行します。

```sh
cargo run -p kotoyose-cli -- suggest-components config.yml
```

## 5. 迷ったら

仕様の正本はリポジトリの `crates/kotoyose-domain/src/` です。
キーの定義は `config.rs`、検証は `validation.rs`、権限の判定は `policy.rs` にあります。
最小の見本はルートの `config.example.yml` です。
仕様表と実装が食い違う場合は、実装を信じて references を直します。
