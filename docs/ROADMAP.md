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
- [x] 2.0.1 として公開し、インストーラーと Linux 版パッケージが Release に添付されることを確認する。
- [ ] 新規の Windows 環境 (Child 未導入) で、既定のフォルダへのインストールを実機で確認する。

## v2.1: 設定ファイル名の整理

- [x] 既定の設定ファイルを `config.yml`、secret の既定の保存先を `secrets.json` にする。旧名 (`config.v2.yml` / `secrets.v2.json`) は読まない。
- [x] v1 からの移行 (`kotoyose-cli migrate-config`) と v1 の設定見本を削除する。

## v2.1: 隔離実行の仕様

- [x] Linux Host の隔離 turn に、マウントに基づく実行環境節を注入する。
- [x] `skills_mode` の既定を `index` とし、alias ごとに `inline` を選べるようにする。
- [x] 隔離実行のサブスク認証では、provider ごとの Kotoyose 専用 `config_dir` で公式 CLI がログインする形を標準とし、既定値と警告で案内する。
- [x] v2.1 のネットワークは Host と共有し、宛先を制限しない。

隔離接続のログイン手順は [利用ガイド](usage-guide.md#隔離実行のサブスク認証) を参照。

### v2.2 以降

- [ ] 隔離実行のネットワークに、provider 宣言の許可リストによる宛先制限を導入する。

## v2.1: Child UI の改修

Console と同じ表示部品と作法に Child のローカル UI を揃える。Child は変更のたびに Windows での更新と実機確認が必要なため、v2.0 では v1 の名残の削除だけを行う。

- [x] Console の表示部品 (DOM ヘルパー、カード、一覧の行、状態チップ、空・エラー表示、フォーム、削除確認) を Child から配信して使う。API とセッションは Child 独自のまま。
- [x] Workspace / Settings の静的 HTML フォームを部品で組み立てる形に揃え、Providers の状態チップを Host と同じ見た目にする。
- [x] `window.confirm` (切断・終了・未保存ポリシーの破棄) をアプリ内の確認に置き換え、未保存の変更の確認を Console と共通化する。Host MCP と Local LLM の入力をキーと値・リストの編集欄にする。
- [x] `selectPage`、`renderDeclarationCard`、`renderProviderPage` などの大きい関数をページ・カード単位のモジュールに分ける。
- [x] `tests/child_web_ui.mjs` の偽 DOM を `tests/support/fake-dom.mjs` に寄せ、Child 画面のモックサーバーで実ブラウザの smoke テストを追加する。
- [x] Linux 版 Child のログイン案内を、公式 CLI の実際のログイン状態に応じて表示する。

2.2 以降の候補は、Host から配られた MCP の接続状態、skill の展開状況、承認待ちの宣言数の表示。

## v2.1: Host のビルド済みバイナリの配布

- [x] Linux x64 向け Host の `kotoyose-<版>-linux-x64.tar.gz` と `.sha256` を Release に添付する。アーカイブにはサーバー、CLI、設定見本、systemd unit の見本、本体と第三者のライセンスを収録する。
- [x] Linux 版の Host と Child を musl で静的リンクする。
- [x] 公開 workflow を分割し、apt によるインストールをジョブごとにまとめ、制限時間を延長する。
- [x] README のクイックスタートに配布バイナリの導入手順を追加し、ソースからのビルド手順を残す。

## v2.2: Chat を開発の道具にする

Console の Chat を、普段の開発で使える道具にする。すべてのモデルを同じ操作で扱い、オーケストレーターから別の alias に仕事を頼み、Host と Child をまたいで作業できるようにする。

2.2.0 として 2026-12-04 に main へマージした (T1〜T11)。

- [x] T1 チャット基盤: 道具の引数・結果・差分・thinking・usage の取得 (claude / codex / acp / openai)、ターンを接続から切り離して付け直せる形、並列チャット、Chat / Trajectory / Context の 3 タブと下のステータス、セッションの削除、承認待ちの通知。
- [x] T2 3 軸と部品: エンジン・ツールセット・場所を独立した部品にし、接続を provider と機械から自動で選ぶ。承認プリセット、プロジェクト、タグ、入力欄の選択の列、Child のフォルダ参照。既存の alias は今の書き方のまま動く。
- [x] T3 委譲: 委譲の MCP (同期・非同期・並列・取消) を v2 に作り直し、編成の枠の中での即席の組み合わせ、Child への委譲、cwd の受け渡しと書き込みの lock、Chat 内の入れ子表示を入れる。
- [x] T4 取り込み元の追跡: skill と plugin を GitHub・marketplace 形式・ローカル・npm から取り込み、版と更新の有無を表示する。plugin の MCP は下書きとして登録する。
- [x] T5 文書と受入: 利用ガイド、E2E、受入シナリオ。
- [x] T6〜T10 本番で触ったうえでの改修: Cursor 型の入力欄とピッカー、メニューの再編、ACP のモデル・effort の探索、マシン単位の Workspaces、モデルの並び (ファミリーの最新 → 値段順) と API 単価からの cost 1〜5、チャットでの接続 (subscription / API key) の選択、フォルダのパス入力と 1 ステップの追加、接続の Machine をプルダウンに。
- [x] T11 skill のサイズ上限を Settings > Limits に、skill のバイナリファイル対応、1 MiB を超える skill の Child へのキャッシュ転送。あわせて Context の上限表示 (Claude)、Child の会話の再開 (Chats の行が増える件)、ACP の agent への委譲 MCP の stdio 中継を直した。
- [x] オーナーのまとめテストと 2.2.0 のリリース。

## v2.3: Chat と委譲を本番で使える形に整える

v2.2 の Chat と委譲を本番で使いながら、引っかかった所を直した。2.3.0 として 2026-12-07 に main へマージした。

- [x] A 細かな残り: CI の Node 24 対応、たまに落ちるテスト、Windows の clippy、接続フォームの Browse… で Child のホーム配下を開く。
- [x] B 委譲の使いやすさ: `team.places` が空なら親の place を既定にする、`list_agents` の案内、Child で動く親からの委譲 (Child 接続で中継)、委譲時の worktree の自動作成 (`worktree: true`)。
- [x] C 生成指標と引き継ぎ: TTFT とツール時間を除いた tok/s をサーバーで記録する。Fork & Send の引き継ぎを「A → B」の区切りにして中身を折りたたむ。
- [x] D Rewind: 過去のメッセージの直前から会話を分岐し、編集して送り直す。
- [x] 本番での確認と修正: Child の画面からの CLI ログイン (Windows の Antigravity は ConPTY)、ログイン状態の確認の一元化、ログインの期限切れの表示、Full 専用の接続への分かりやすい拒否、委譲したターンを Executions・Usage・ダッシュボードに表示。

## v2.4

2.4.0 として 2026-12-09 に main へマージした。2.4.1 (2026-12-10) で、参照されている Library 項目と MCP の削除、Sources の階層の数え方、Update の選択の記憶を直した。 2.4.2 (2026-12-10) で、取り込んだ項目に取り込み元のタグを自動で付けるようにした。 2.4.3 (2026-12-11) で、client や委譲先から参照されている alias を削除できるようにした。 2.4.4 (2026-12-12) で、Console の一覧ページで項目を切り替えてもページ全体を描き直さないようにし、Sources の取り込み・更新の直後に確認結果を残すようにした。

- [x] 委譲の非同期実行を親のターンから切り離した。`start_agent` の子は会話単位で動き続け、終わると親のターンを自動で起こす。同時数・最長時間・自動起床の回数に上限があり、Host 再起動後も記録から復元する。`agent_status` に `wait_seconds` を足し、取り消し済みの task には理由を返す。 設計: [2026-12-07-delegation-detach-design.md](superpowers/specs/2026-12-07-delegation-detach-design.md)。
- [x] Child のローカル UI を見直した。画面を Overview / Providers / Settings に作り直し、要対応のカード、Provider の一覧と詳細、節分けした Settings、左下の Child メニューを置いた。画面を再読み込みしてもセッションを保つ。
- [x] Host の更新画面を作った。Settings › Updates で GitHub Releases を確認し、取得、sha256 の検証、差し替え、systemd 下での自動再起動までを行う (Linux x64 のみ)。
- [x] Host の Console の設定画面を見直した。Aliases・Toolsets・MCPs などを 2 ペインにし、左メニューを整理して Host 名のメニューから Settings (General / Updates / Endpoint / Secrets / Limits) を開くようにした。
- [x] grok の使用枠: 週の使用量が 0 でも、期間があれば 0% として表示する。
- [x] Secrets の「Server settings」(Anthropic auth token / base URL) を削除した。
- [x] 設定画面の統一と仕上げ: フォルダー選択を Host と Child で共通のダイアログにし、Child の MCP servers を Host と同じ画面にした。Alias のモデル選択を provider 見出し付きの 1 つの一覧に統一し、Models の Preferred connections・effort・Cost、Places の呼び名 (Starts in / Workspaces)、メニューやスクロールの不具合を直した。設計と計画: [2026-12-09-console-ui-unify-design.md](superpowers/specs/2026-12-09-console-ui-unify-design.md)、[2026-12-09-console-ui-unify.md](superpowers/plans/2026-12-09-console-ui-unify.md)。
- 実装計画: [2026-12-07-delegation-detach.md](superpowers/plans/2026-12-07-delegation-detach.md) (委譲の切り離し、grok の使用枠、Server settings の削除)。
- シェル・更新・Child UI の設計と計画: [2026-12-08-shell-updates-child-ui-design.md](superpowers/specs/2026-12-08-shell-updates-child-ui-design.md)、[2026-12-08-shell-updates-child-ui.md](superpowers/plans/2026-12-08-shell-updates-child-ui.md)。

### v2.4 以降の候補

- [ ] 途中でモデルを変えたときの引き継ぎを、会話としてではなく背景情報 (例: Claude の `--append-system-prompt`) として渡す方法を CLI ごとに検討する。
- [ ] 共有タスクボードと子同士のメッセージ (agent teams の拡張)。
- [ ] デスクトップ版 (Tauri で Console を包む)。
- [ ] `openai` driver に道具と自前のループを持たせる。
- [ ] ファイルの巻き戻し (Git または Claude のチェックポイント)。
- [ ] ACP のネイティブ分岐 (ターン位置の cursor に対応するエージェント)。
- [ ] MCP のツールを 1 つずつ止める (使う場面は少ない見込み)。方針は B: すべての MCP を Kotoyose の中継 (`mcp-bridge` を広げる) に通し、止めたツールを `tools/list` から消して `tools/call` も断る。CLI ごとの設定 (Claude `disallowedTools`、Codex `disabled_tools`、Gemini `excludeTools`) は ACP の CLI で置き場がなく、承認で断る方法は一覧に残るので採らない。着手前に中継の遅延、stdio 型、isolated、Child 上の MCP を確かめる。

### v2.5 候補

- [ ] (v2.4 から持ち越し) Windows の Child の画面から、未ログインの状態で Antigravity にログインできるかを実機で確かめる (ConPTY で認証 URL を取る部分は実装済み。ログイン済みの環境でだけ確認した)。
- [ ] (v2.4 から持ち越し) 短い返事の tok/s: 出力が 1 回で届くと生成時間が 0.5 秒未満になり、tok/s を出さない。ターン全体の時間で割る値を別に出すかを決める。
- [ ] API キー周りの改修: 無料・互換エンドポイントのプリセット、接続ごとの複数キーの切り替え、無料枠の残量表示。公式クライアントを装う中継は ADR-0002 により入れない。
- [ ] Sources の GitHub トークンの既定値: 取り込み元にトークンの指定がないとき、全体で 1 つ設定した GitHub トークンを使う。トークンなしの GitHub API は IP ごとに 1 時間 60 回で、Check all と Update を何度か繰り返すと届く (2026-12-10 に本番で到達)。今はトークンを取り込み元ごとにしか指定できない。
- [ ] Sources の確認の問い合わせを減らす: 同じカタログを持つ marketplace の取り込み元で、Check all のカタログ取得を 1 回にまとめる (今は marketplace 1 件で 5〜6 回、GitHub 1 件で 2〜3 回)。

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

Git が追跡しているファイルは `scripts/public-tree.sh` で書き出し、`scripts/check-public.py` で検査します。
起動と移行は [利用ガイド](usage-guide.md) を参照してください。
