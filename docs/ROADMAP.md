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
- [x] Console UI の共通部品化と Library (管理型 / リンク型の prompt・skill、skill ファイル、MCP の Secrets 参照・接続確認・名前変更)。
- [x] skill の配信 (`skills_mode: index | inline`) と隔離実行・Child への展開。
- [x] Host の ACP 実行コマンドを provider 宣言から組み立てる。
- [x] Host 側の E2E スモーク (`tests/smoke/e2e-v2.mjs`): claude / codex / cursor / grok / agy、ストリーミング、会話の継続、隔離 codex への skill 配信、MCP 付き turn。

## v2.0 リリース前の残作業

- [x] Child の E2E: win (claude / grok の turn) と Linux (Host と同居させた検証用 Child: claude の turn、Child への skill の index 配信)。
- [x] 本番の MCP で `secret:` 参照が turn 内で解決されることの確認 (Secrets へ移行後に MCP 付き alias で E2E)。
- [x] PostgreSQL に保存した管理型の本文が再起動後も残ることの確認。
- [x] Child の v1 の名残 (SDK パッケージ管理・自動修復の UI と API) の削除 (Linux 版 Child の画面で確認)。
- [x] タグ付けと公開エクスポートの検査 (`v2.0.0`、2026-12-01)。

## v2.0.1: Windows インストーラーの公開

`v2.0.0` の公開 Release には Windows インストーラーが添付されていない。公開側の wine テストで、新規インストール先 (まだ存在しないフォルダ) を「ドライブ直下」と誤判定して中断したため。

- [x] インストーラーの修正と wine テストでの確認 (ローカル)。
- [ ] 2.0.1 として公開し、インストーラーと Linux 版パッケージが Release に添付されることを確認する。
- [ ] 新規の Windows 環境 (Child 未導入) で、既定のフォルダへのインストールを実機で確認する。

## v2.1: 設定ファイル名の整理

- [x] 既定の設定ファイルを `config.yml`、secret の既定の保存先を `secrets.json` にする。旧名 (`config.v2.yml` / `secrets.v2.json`) は読まない。
- [x] v1 からの移行 (`kotoyose-cli migrate-config`) と v1 の設定見本を削除する。

## v2.1: 隔離実行の仕様 (ADR 予定)

技術的な境界 (bwrap が公開するもの) とプロンプトで伝える境界が食い違わないよう、隔離実行の仕様を ADR にまとめる。

- 隔離実行の turn に、書き込める場所・読み取り専用のリソース (skill の展開先など)・ネットワークの説明を Kotoyose が注入するか。プロンプト側の境界の書き方もそれに揃える。
- 隔離実行と、作業ディレクトリ外の読み取りを禁じるプロンプトの組み合わせで、`skills_mode` の既定をどうするか。
- 隔離実行の認証は、各 provider の Kotoyose 専用 `config_dir` で公式 CLI がログインする形を標準にする (ADR 0001 の形 (1))。
- ネットワークの宛先制限 (v1 の egress relay 相当) を戻すか。

## v2.1: Child UI の改修

Console と同じ表示部品と作法に Child のローカル UI を揃える。Child は変更のたびに Windows での更新と実機確認が必要なため、v2.0 では v1 の名残の削除だけを行う。

- Console の表示部品 (DOM ヘルパー、カード、一覧の行、状態チップ、空・エラー表示、フォーム、削除確認) を Child から配信して使う。API とセッションは Child 独自のまま。
- Workspace / Settings の静的 HTML フォームを部品で組み立てる形に揃え、Providers の状態チップを Host と同じ見た目にする。
- `window.confirm` (切断・終了・未保存ポリシーの破棄) をアプリ内の確認に置き換え、未保存の変更の確認を Console と共通化する。Host MCP と Local LLM の入力をキーと値・リストの編集欄にする。
- `selectPage`、`renderDeclarationCard`、`renderProviderPage` などの大きい関数をページ・カード単位のモジュールに分ける。
- `tests/child_web_ui.mjs` の偽 DOM を `tests/support/fake-dom.mjs` に寄せ、Child 画面のモックサーバーで実ブラウザの smoke テストを追加する。
- (任意) Host から配られた MCP の接続状態、skill の展開状況、承認待ちの宣言数を表示する。
- Linux 版 Child は画面からのログインに対応せず、ログイン済みでも「ターミナルでログイン」の固定案内が出る。ログイン状態に応じた文言にする。

## v2.1: Host のビルド済みバイナリの配布

Host は利用者が `cargo build --release` する必要がある。Child と同じく、ビルド済みのバイナリを Release に添付する。

- `kotoyose-<版>-linux-x64.tar.gz` と SHA-256 を添付する。中身は `kotoyose-server`、`kotoyose-cli`、`config.example.yml`、`.env.example`、ライセンス。Console はバイナリに埋め込み済み。PostgreSQL と provider の CLI は利用者が用意する。
- 対象は Linux x64 (隔離実行が bwrap 前提のため)。ビルド方法は musl の静的リンクを第一候補とし、ネイティブ依存 (ring・SQLite・zstd) のビルドと性能を確認する。難しければ、古い glibc の環境でビルドする。
- 公開 workflow の安定化と合わせて行う。2.0.1 では apt のミラーが遅く、30 分の制限で打ち切られた。制限時間の延長と、apt のインストールを 1 回にまとめる。
- README のクイックスタートに、ダウンロードして使う手順を追加する (ソースからのビルド手順は残す)。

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
