# v2 で provider を追加する

Kotoyose v2.0.0 は Pure Rust です。
まず [Config v2](../config.v2.example.yml) の既存 driver (`claude` / `codex` / `acp` / `openai`) で扱えるか確認します。
OpenAI 互換接続先は `openai` 接続として定義できます。

| 対象 | 実装 |
| --- | --- |
| 設定と検証 | [kotoyose-domain](../crates/kotoyose-domain/src/) |
| 通信型と宣言 | [kotoyose-protocol](../crates/kotoyose-protocol/src/) |
| driver | [drivers](../crates/kotoyose-runtime/src/drivers/) |
| quota / status | [quota.rs](../crates/kotoyose-runtime/src/quota.rs) |
| 公式配布物の導入 | [installer.rs](../crates/kotoyose-runtime/src/installer.rs) |
| Host の接続管理 | [admin_providers.rs](../crates/kotoyose-server/src/routes/admin_providers.rs) |
| Child の実行 | [native_runner.rs](../child-app/src/native_runner.rs) |
| Console | [assets/console](../assets/console/) |

[宣言例](../examples/provider-declarations/grok-build.json) を参照し、対応プラットフォーム、固定バージョン、公式配布 URL、検証済みハッシュ、ログイン、実行引数、権限を定義します。
新しい実行プロトコルが必要なら runtime の型と既存 driver を確認します。

## 安全性と検証

公式インターフェースを使い、認証は実行先で完結させます。
`data_policy` は接続ごとに契約を確認します。
Linux の [隔離境界](../crates/kotoyose-runtime/src/isolation.rs) を維持し、Host secret を bind しません。
Full と Child unrestricted の明示承認を維持します。
quota を取得できない場合は推定せず、status と区別します。
fixture から認証情報、個人情報、実環境のパスを除去してください。

成功、未ログイン、利用制限、取消、タイムアウト、権限拒否を対応する実行場所で確認します。
Child では宣言、子機ポリシー、mTLS 経由の status / quota も確認します。

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
node --test tests/*.mjs 'assets/console/js/**/*.test.mjs'
```
