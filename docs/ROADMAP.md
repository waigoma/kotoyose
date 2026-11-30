# Kotoyose ロードマップ

## v2.0.0 (Pure Rust) の到達点

Host と Windows / Linux Child を単一 Cargo workspace に統合しました。
Python ランタイムと同梱 Python を除去し、TLS は OpenSSL に依存しない `rustls` を使います。

- [x] `kotoyose-domain`: Config v2、配置、権限、検証。
- [x] `kotoyose-protocol`: API、SSE、Host / Child 通信、provider 宣言。
- [x] `kotoyose-storage`: PostgreSQL、会話取り込み、暗号化 secret、API key。
- [x] `kotoyose-runtime`: Claude / Codex / ACP / OpenAI 互換 driver と隔離。
- [x] `kotoyose-server`: axum API と `assets/console/` の埋め込み Console UI (`/admin/ui`)。
- [x] `kotoyose-cli`: v1 移行と v2 検証。
- [x] `kotoyose-child-app` v2.0.0: Pure Rust、14 MB Windows インストーラー、Linux 配布、mTLS WebSocket (`:8443`)、`app-update/1`。
- [x] `Operation::Turn` / `Status` / `Quota` / `SessionCollect`。
- [x] Claude / Codex / Grok Build / Antigravity の Host / Child quota probe、Cursor status probe。
- [x] Linux `bwrap` の `--unshare-all --share-net --cap-drop ALL`、Host secret を除外する binary/tool ro-bind。
- [x] 明示的な `Surface::Full` 認可、Child unrestricted 承認の検査。
- [x] `/admin/browse` と `/admin/imports/run` の allowed-roots 強制。
- [x] `/admin/settings` と `/admin/config` のマスク、`output_guard` の出力 secret 除去。

## リリース後の確認対象

旧 ACP エージェントコマンドと実行 API v1 の契約文書は、現行 Rust バイナリの提供範囲と区別します。
現行ルーターには `/v1/executions` と `/v1/capabilities` がありません。
再提供する場合は認可、永続化、取消、再開を公開契約と合わせて検証する必要があります。
時期や互換性の確約はありません。

## 検証

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
node --test tests/*.mjs 'assets/console/js/**/*.test.mjs'
```

公開成果物は `scripts/export-public.py` と `scripts/check-public.py` で検査します。
起動と移行は [利用ガイド](usage-guide.md) を参照してください。
