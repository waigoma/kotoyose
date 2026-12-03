# config.yml の落とし穴

検証を通っても期待通りに動かない場合がある箇所です。
キーの定義は [schema.md](schema.md) を参照してください。

## 1. `~/` が展開されないキーがある

Host の実行は `cwd`、`cwd_allowed_roots`、`workspace_roots` の `~/` をサーバーの `HOME` に展開します。
`auth.config_dir` と `auth.home` は、文字列のまま CLI に渡ります。
`prompts` と `skills` の `path` も展開しません。
Console の接続確認は `~/` を展開するため、確認が成功しても実行が失敗することがあります。

**対処**: `config_dir`、`home`、prompt と skill の `path` には絶対パスを書きます。
見本の `~/` も置き換えてください。

## 2. `skills` は system prompt が長くなる

alias の `skills` は、選別せずに全ファイルの本文を毎回の実行に追加します。

**対処**: その alias で常に必要な skill だけを指定します。

## 3. 参照先のファイルは検証されない

`prompts` と `skills` の `path` は、検証で実在を確認しません。
読めないファイルは実行時のエラーになります。

**対処**: 追加したら、サーバーの作業ディレクトリからパスを開けることを確認します。
systemd で起動する場合は `WorkingDirectory` が基準です。

## 4. `place: local` は隔離ではない

`surface: read` は操作の承認と provider のサンドボックス指定を制限しますが、
Kotoyose が OS レベルで隔離するわけではありません。

**対処**: 信頼できない入力や作業ディレクトリには、Linux の `bwrap` を使う `place: isolated` を指定します。
`isolated` もネットワークは共有します。

## 5. `data_policy` の制限は Host の実行だけ

`no_training` 以外の接続では、Host の実行が `cwd`、`mcps`、`skills` を外し、`surface` を `read` にします。
リクエストの `cwd` は拒否します。CLI の driver は隔離実行になるため、`bwrap` がない環境では失敗します。
認証の保存先を `config_dir` か `home` で指定していないサブスク接続は、隔離内で認証できません。
CLI 自身の設定ディレクトリにある道具の設定は、Kotoyose の制限対象ではありません。
子機の実行には値を渡すだけで、`mcps` や `cwd` を取り外しません。

**対処**: 学習利用のおそれがある接続を子機で使う alias には、`mcps` と `cwd` を付けないでください。

## 6. 空の許可リストは拒否

client の `aliases`、`places`、`scopes` は、空だと何も許可しません。
alias を追加したら、使う client の `aliases` と `places` を確認します。
`cwd` を持つ alias には `workspace_roots` も必要です。

## 7. 保存済みの設定にコメントは残らない

Console や管理 API からの保存は、設定ファイル全体を書き直します。
コメント、キーの並び、アンカーは失われます。

**対処**: 設定の意図は別の文書に書きます。

## 8. 検証エラーは値を表示しない

秘密値の漏れを防ぐため、スキーマの誤りは `invalid v2 YAML schema` とだけ表示されます。
キーの綴り違い、型の誤り、未知の値が主な原因です。

**対処**: 小さい単位で編集して都度検証します。差分と [schema.md](schema.md) を照合してください。

## 9. `full` は alias だけでは使えない

client の経路では `max_surface: full` と `allow_full: true` の両方が必要です。
子機で実行する場合は、子機側でも unrestricted の承認が必要です。

## 10. `delegates` を書いても委譲が始まらないことがある

`delegates` か `team` を書くと、サーバーは `kotoyose` の MCP を自動で足します (`mcp_refs` は要りません)。ただし次の turn には足しません。

- 接続したままの `/v1/chat/completions` の turn (デタッチ実行ではないもの)。
- Child の place で動く alias (v2.3 で扱います)。
- 接続の `data_policy` が capability を許さない alias。
- 委譲された子の turn (孫は作れません)。

`mcps` に `kotoyose` を書くと、予約された名前として検証が拒否します。
`team` の `engines` / `toolsets` / `places` には `"*"` も未知の名前も書けません。
組み立て (`compose`) は、管理者の turn で動く、`team` を持つ親だけが使えます。

**対処**: Console の Chat (デタッチ実行) で試します。外部のクライアントから使うなら、Client API キーで `/v1/mcp` に直接つなぎます。

## 11. 部品を使うと 2.1 に戻せない

`engines`、`toolsets`、`places`、`compose` の alias、alias の `approval_preset` のいずれかがあると、2.1.x は設定を拒否します。
2.2 の管理 API は、初めて部品を書くときに元の `config.yml` を `config.yml.v2.1.bak` へ一度だけ複製します。
手で編集して部品を足した場合は複製されません。

**対処**: 手で編集する前に `config.yml` を複製します。戻すときは `config.yml.v2.1.bak` を `config.yml` に戻します。

## 12. compose の接続が決まらない

engine の `connections` がなく、同じ `provider` で place の機械に合う接続が複数あると、検証が候補名を挙げて失敗します。
0 件のときは「no connection for engine ... on place ...」になります。

**対処**: `engines.<名前>.connections` に接続を優先順で書きます。`child:<slug>` の place には `on: child:<slug>` の接続が必要です。

## 13. 承認プリセットは旧形式の alias と判定が違う

`approval_preset` を持つ alias と Console の組み合わせは、道具を read / edit / execute / other に分けて判定します (`delete` と `move` は edit、`think` は read)。
`approval_preset` のない alias は従来の種別単位の判定のままです。
Codex の `workspace-write` では、承認したコマンドがネットワークを使えません。

**対処**: ネットワークが必要な作業には `full` を使います。
