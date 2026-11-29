---
name: kotoyose-config
description: Kotoyose v2 の config.v2.yml を読む・編集する・検証するときに使う。connection / alias / pool / client / MCP / prompt / skill の追加と変更を扱う。仕様表と落とし穴を references に持つ。
---

# kotoyose-config

Kotoyose v2 の設定ファイル `config.v2.yml` を安全に編集する手順です。

## 0. 作業場所を確かめる

この skill を読み込んだ実行の `cwd` が、Kotoyose のリポジトリとは限りません。
編集を始める前に、対象の設定ファイルを確定します。

```sh
pwd
ls config.v2.yml config.v2.example.yml
```

サーバーは既定で作業ディレクトリの `config.v2.yml` を読みます。
`KOTOYOSE_CONFIG` を設定している場合は、そのパスが対象です。
見つからない場合は依頼元に場所を尋ねます。推測でパスを決めないでください。

## 1. 触る前に知っておくこと

1. `config.v2.yml` は秘密値を含み得ます (`mcps` の `env` と `headers` など)。
   内容を会話ログや外部へ貼らず、差分は該当キーだけを示します。
2. 呼び出し側が `model` に指定する名前は、`aliases` か `pools` のキーです。
3. 未知のキーは拒否されます。自由形式なのは `settings` だけです。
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
kotoyose-cli validate --config config.v2.yml
```

CLI を導入していない場合は、リポジトリのルートから実行します。

```sh
cargo run -p kotoyose-cli -- validate --config config.v2.yml
```

検証はスキーマ、参照、循環、配置、パスの書式を調べます。
ファイルの実在、provider CLI の導入、認証、接続の成否は調べません。

## 4. v1 の設定から移行する

`<v1 設定ファイル>` を実際のパスに置き換えます。出力先に既存のファイルは指定できません。

```sh
kotoyose-cli migrate-config <v1 設定ファイル> --out config.v2.yml
kotoyose-cli validate --config config.v2.yml
```

移行時の警告を読み、生成された権限を確認してから使います。

## 5. 迷ったら

仕様の正本はリポジトリの `crates/kotoyose-domain/src/` です。
キーの定義は `config.rs`、検証は `validation.rs`、権限の判定は `policy.rs` にあります。
最小の見本はルートの `config.v2.example.yml` です。
仕様表と実装が食い違う場合は、実装を信じて references を直します。
