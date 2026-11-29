# skills/ — 同梱 skill

各サブディレクトリが 1 つの束です。束の中の `SKILL.md` を `config.v2.yml` の `skills` に登録し、
alias の `skills` から名前で参照します。

## 束の構造

```text
skills/<bundle-name>/
  .claude-plugin/
    plugin.json          # { "name": "<bundle-name>", "version": "0.0.1" }
  skills/
    <skill-name>/
      SKILL.md           # frontmatter に name と description を書く
```

`plugin.json` は Claude Code の plugin として束を直接使う場合の定義です。
Kotoyose の設定は `SKILL.md` を指定するため、このファイルを読みません。

## config.v2.yml での使い方

```yaml
skills:
  hello-kotoyose:
    path: skills/example-bundle/skills/hello-kotoyose/SKILL.md
    description: skill 配線の見本

aliases:
  child-review:
    connection: claude-win
    model: example-claude
    place: "child:win"
    skills:
      - hello-kotoyose
```

この例は、`on: "child:win"` を指定した connection `claude-win` がある前提です。
`place: local` と `place: isolated` の alias も同じ書き方で skill を使えます。

| キー | 内容 |
| --- | --- |
| `skills.<name>.path` | `SKILL.md`、またはそれを含むディレクトリ |
| `skills.<name>.description` | 任意の説明 |
| `aliases.<name>.skills` | 適用する skill 名の一覧 |

編集後は検証します。

```sh
kotoyose-cli validate --config config.v2.yml
```

## 注意

- skill の本文は、Host (`local` / `isolated`) では system prompt の `prompts` の後ろに追加し、
  `child:<slug>` では子機へ渡します。
- Host の実行では、`data_policy` が `no_training` 以外の接続に skill を適用しません。
- 本文は frontmatter を含むファイル全体を、リクエストのたびに読みます。
- 相対パスはサーバーの作業ディレクトリが基準です。`~` は展開しません。
- 検証はファイルの実在を確認しません。読めない場合は実行時に失敗します。
- `SKILL.md` 以外のファイルは渡しません。必要な内容は本文に書いてください。

設定全体の仕様は [kotoyose-config の仕様表](kotoyose-config-bundle/skills/kotoyose-config/references/schema.md) を参照してください。
