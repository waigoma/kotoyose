---
project: agent-harness-server
subtitle: 複数のサブスクと endpoint を 1 つの口で、安全に実行する個人用 AI 実行基盤
started: 2026-04-13
updated: 2026-11-15
vision: |
  任意の複数サブスク (Claude / ChatGPT / Antigravity …) と endpoint (API key・gateway) を、
  1 つの API と 1 つの管理画面から使えるようにする。各社が似た機能を作っているが、
  特定の 1 社に縛られずに組み合わせられることがこのプロジェクトの本質である。
  実行は jail で閉じ込め、サブスクは公式 CLI を通してだけ使う (ADR-0001)。
  将来は child (別の機械、Windows を含む) を実行場所として足し、host に登録したクライアントから
  別環境の AI を動かせるようにする (Cursor の Cloud Agent に近いが、自分の機械で動く)。
---

# agent-harness-server ロードマップ

判断の記録は [docs/adr/](adr/README.md)、全体の仕組みの図解は console 作り直しの記録とあわせて ADR から辿る。

## 原則

- 変わるのは「何で (モデル)」と「どの道具 (MCP・skills)」だけ。「どこで (place)」「どこまで (allow)」と中の処理は全モデル共通にする ([ADR-0010](adr/0010-execution-axes.md))。
- サブスクは公式 CLI 経由だけ。トークンを取り出さない・自分で更新しない・中継しない ([ADR-0001](adr/0001-subscriptions-through-official-clients.md))。
- v1 までは互換を作らない。邪魔な旧実装は破壊的に置き換えてよい ([ADR-0009](adr/0009-breaking-changes-before-v1.md))。

## v1: 1 台 (host + jail) で、複数のサブスクと endpoint を 1 つの口から安全に使える

- [-] **実行の軸の共通化** (段 1・2 前半は済): alias が持つのは model・道具・place・allow だけ。chat と execution は出入口の形だけが違い、閉じ込めは同じ runner で決める。今の chat (閉じ込めなし)・legacy (環境変数を丸ごと継承) を無くす ([ADR-0010](adr/0010-execution-axes.md))
- [x] **呼び出し元ごとの API key と alias の制限**: key ごとに呼べる alias を絞る (#138)。旧 bearer 認証は 2026-11-20 に撤去。
- [ ] **一般化** ([ADR-0011](adr/0011-generalize-for-release.md)): 呼び出し元を「Clients」として `config.yml` に置き console で編集できるようにする / 実行の API の Hub 固有の名前と契約を整理 / 設定とデータを AHS 自身の場所へ移し個人のパスの直書きを無くす
- [ ] **AHS 用の jail image**: 今は Hub の検証用 image を借りている。AHS のリポジトリで作る
- [ ] **console の chat 画面**: 複雑な agent 実行を試す最小の画面 (DSH の plugin は v2)
- [ ] **インストールと運用の docs**: 新しい機械に入れて、connection を作ってログインするまで
- [x] connection を 1 つの entity に、秘密は暗号化した store に ✅ 2026-11-14 ([ADR-0003](adr/0003-secrets-store.md), [ADR-0004](adr/0004-connections.md))
- [x] Claude は setup-token と公式 /login、9router は廃止 ✅ 2026-11-15 ([ADR-0002](adr/0002-drop-9router.md))
- [x] console からのログインと残量の表示 (Claude・Codex・agy) ✅ 2026-11-15 ([ADR-0006](adr/0006-console-login-via-cli-pty.md), [ADR-0007](adr/0007-quota-from-official-sources.md))
- [x] -p 系 CLI の共通 driver `cli.print` と agy の jail 実行 ✅ 2026-11-15 ([ADR-0005](adr/0005-print-mode-cli-driver.md))
- [x] Execution の SSE、API key / endpoint の有効性確認 ✅ 2026-11-15

## v2: child と広い道具

- [ ] **child**: 別の機械 (Linux → Windows) を実行場所 `child:<名前>` として足す。接続設定は host、ログインは child の上で (トークンは運ばない)。今の remote worker はコマンド専用で、作業場の共有マウントが前提
- [ ] **browser use / computer use**: allow の段として許可制で。Windows で UE・Blender の開発を頼む想定
- [ ] **AHS を MCP サーバーに**: host で動く agent から「この alias を別の場所で動かす」を道具として呼べる。Execution の SSE を土台にする
- [ ] **クライアントが tool を回す chat** (OpenAI の `tools` 互換)
- [ ] **DSH の plugin**
- [ ] 2 本目の -p 系 CLI (例: Cursor の `agent -p`) で `cli.print` の共通化を確かめる
- [ ] Codex の jail を agy と同じ「CONNECT の素通し + CLI 自身の home」に寄せる (今は broker が auth.json を読む。ADR-0001 の残り)

## これまでの段 (履歴)

以下は 2026-11 以前の段の記録。番号は当時のもの。

## Agent Platform v2 Phase 1A: 共通実行境界

詳細: [初回実装の対応表と残作業](features/agent-platform-v2-phase1a.md)。既存の Phase 番号とは別の v2 仕様の導入順。

- [x] AHS PR #31 を実装ブランチへ取り込み、Codex SDK/CLI 更新と lockfile を検証 ✅ 2026-09-12
- [x] Native agent/command 受付契約、capability 公開、未対応要求の開始前拒否 ✅ 2026-09-12
- [x] Caller/Grant、Docker sandbox、credential を分離した Claude agent/command 実行 ✅ 2026-09-12
- [x] durable Attempt、dispatch idempotency、workspace writer、停止確認と local process journal ✅ 2026-09-12
- [x] 明示 opt-in native の systemd/bubblewrap 実装と実機適合確認 ✅ 2026-09-12
- [x] ArtifactCaptureSpec、terminal manifest、command_completed reason、confirmed stop 後の収集 ✅ 2026-09-12
- [x] Native Claude の immutable image ArtifactRef、digest/媒体/provenance 検証と入力上限 ✅ 2026-09-12
- [x] 専用 DB/Docker と TaskHub Native client の実 HTTP 接続試験 ✅ 2026-09-12
- [x] 実 provider Coding / Review、5 stage 検証、fresh Repair と新 Candidate PASS の TaskHub 縦断試験 ✅ 2026-09-12
- [x] Repository Context Pack / Skill の immutable pin、依存 closure と provenance 境界 ✅ 2026-09-12
- [x] ArtifactStore の Postgres / Local FS / S3 選択、実 MinIO / Native HTTP の保存・認可・復旧試験 ✅ 2026-09-12
- [x] Output Artifact の Caller retention CAS、機械的な保持条件、GC / tombstone と TaskHub HTTP 接続 ✅ 2026-09-13
- [x] [外部 MCP](features/external-mcp.md) の管理者上限、Tool pin、送信前 journal、unknown 効果の照合と TaskHub 実 HTTP 適合 ✅ 2026-09-13
- [x] [圧縮 mode と context 観測](features/context-compression.md): runtime 標準の許可、保証不能 mode の開始前拒否、欠測と実測の区別 ✅ 2026-09-13
- [x] [選択ファイルの checkpoint](features/workspace-checkpoints.md): 停止済み世代の保存、fresh workspace への復元、明示保持解除と TaskHub HTTP 接続 ✅ 2026-09-13
- [x] [Workspace 本体の保持 / GC](features/workspace-retention.md): 世代 CAS、削除 fence、回復 bytes の再確認、tombstone と復元先の初期 pin ✅ 2026-09-13
- [x] 回復点を使う workflow の選択と未完了復元の運用経路: 未完了復元の照会・再試行・破棄は AHS 側、repository identity の再構築と workflow 選択は TaskHub 側で実装 ✅ 2026-09-15
- [x] [client tool 引数 digest の正準化](features/agent-platform-v2-client-tools.md): 共有 vector で TaskHub と一致 ✅ 2026-09-14
- [x] [safe resume](features/agent-platform-v2-safe-resume.md): 不変 manifest、§14.1 の安全条件の admission 照合、旧 Attempt の fencing、native / durable_state の申告、TaskHub 適合試験 fixture ✅ 2026-09-15
- [x] [Memory の境界](features/agent-platform-v2-memory.md): MCP pin の narrowing、memory_snapshot resource、revocation epoch 照合、memory_bootstrap capability ✅ 2026-09-15
- [x] [benchmark runner](standards/agent-development-standard-v1.md): replay 制約、外部呼び出しの fixture 隔離、反復変動、分類分布の偏り警告、AHS 指標と caller_metrics の分離、保持参照 ✅ 2026-09-15
- [-] 外部 Operation handler、完全版 Native API、Memory / client tools / Child Run の接続。残り: provider-native resume、remote agent、provider-native Subagent、caller-controlled 圧縮の対応 backend と適合試験
- [x] [Agent Development Standard v1](standards/agent-development-standard-v1.md) の文書・checklist・schema 雛形を完成実装に合わせて更新し、最小非 coding Caller への適用条件を表にした ✅ 2026-09-14
- [-] [Agent Platform v2 Phase 3 の評価計画と未提供能力の有効化条件](features/agent-platform-v2-phase3-evaluation.md) を文書化済み。code search / RAG と Skill 自己生成の実測は未実施

## Phase 1: v1 MVP (基盤)
- [x] OpenAI 互換 API (`/v1/chat/completions`, `/v1/models`, `/health`) ✅ 2026-04-13
- [x] HARNESS_TOKEN による Bearer 認証 ✅ 2026-04-13
- [x] 会話キー (header 優先 + messages hash フォールバック) ✅ 2026-04-13
- [x] インメモリセッションプール + Postgres 永続化 ✅ 2026-04-13
- [x] JSONL ログ + structlog + request_id ✅ 2026-04-13
- [x] systemd ユニット ✅ 2026-04-13

## Phase 2: v2 機能拡張
- [x] ストリーミング応答 (SSE) ✅ 2026-04-22
- [x] 履歴ハッシュ + replay によるセッション復旧 ✅ 2026-04-22
- [x] セッション TTL 管理 (1800s アイドルで切断) ✅ 2026-04-22

## Phase 3: メモリ統合
- [x] M2.5 secretary memory hook (memory-service への fire-and-forget 記録) ✅ 2026-04-22
- [x] preset 単位の memory_enabled / memory_force トグル ✅ 2026-04-26
- [x] config.yml YAML 駆動 (ModelPreset / SecretaryConfig) ✅ 2026-04-11

## Phase 4: 運用品質
- [x] admin UI clone & dirty guard ✅ 2026-05-01
- [x] /admin を Bearer プロンプトから HTTP Basic 認証に切替 ✅ 2026-05-03
- [x] thinking / effort / thinking_budget_tokens の preset 化 (Haiku 4.5 の 400 回避) ✅ 2026-05-03
- [x] task-hub-structurer preset 追加 ✅ 2026-04-30

## Phase 5: クライアント互換性
- [x] Open WebUI の画像付き Chat Completions 入力対応 ✅ 2026-08-06
  - OpenAI 互換 `text` / `image_url` content parts を Claude / Codex / Cursor の native 画像入力へ変換
  - Antigravity と Codex remote URL は画像を破棄せず `400` で明示拒否
  - base64 / URL は interaction ログへ保存せず `[image]` marker のみ記録
- [x] preset 単位の固定 conversation_key + セッション clear API ✅ 2026-05-04
  - related: docs/features/fixed-conversation-key.md
- [x] セッション境界識別 (interactions.claude_session_id) ✅ 2026-05-04
  - related: docs/features/fixed-conversation-key.md
- [x] 真の claude_session_id 取得 + soft-delete + memory fallback 拡張 ✅ 2026-05-04
  - related: docs/features/fixed-conversation-key.md
  - `AssistantMessage.session_id` 経由で SDK の本物のセッション ID を取得 (resume 機能修正)
  - Sessions タブからの soft-delete (`deleted_at` 印付け)、Models タブから SESSION CLEAR 撤去
  - `memory_channel` / `memory_sender` を ModelPreset に追加 (HEADER 付与困難クライアント向け)
- [x] SDK resume silent failure 修正 + Sessions リセットボタン ✅ 2026-05-05
  - related: docs/features/fixed-conversation-key.md
  - `model_copy()` (Pydantic 専用) を `dataclasses.replace()` (ClaudeAgentOptions は dataclass) に修正
  - bare except 撤去で resume 失敗を顕在化、早期 upsert を削除して conversation_key の session_id 上書きを防止
  - Sessions タブ: active 行に「リセット」(履歴保持) / 全行に「削除」(soft-delete) の 2 ボタン構成
  - サイドバーフォーカス同期バグ修正 (obs 系の active class 残留)
- [ ] airi 固定セッション運用での context 肥大ガイドライン整備
- [x] Open WebUI 履歴同梱クライアントとの v2 ハッシュパス整合性再確認 ✅ 2026-06-28
- [x] Open WebUI からの会話が Sessions タブに表示されないバグ修正 ✅ 2026-06-28
  - related: docs/features/fix-openwebui-sessions-visibility.md
  - lookup_key を record_received 前に計算し effective_conv_key を渡す
  - backfill_conversation_key で 1 ターン目の NULL を storage_key で補完

## Phase 6: 監視・観測 (Subproject B)
- [ ] Observability Layer (interactions ログの集計 / ダッシュボード)
- [x] TaskHub session activity events (RuntimeEvent / SSE / admin timeline) ✅ 2026-07-23
- [x] session_event を応答ヘッダ `X-Session-Event` として公開 ✅ 2026-08-06
  - 呼び出し側が「既存の鍵を送ったのに `created`」で harness 側の文脈喪失を
    検知できるようにするため。session 管理・DB schema は不変
  - 同期成功パスは `Response` 注入、streaming と SDK 500 は `headers=` で個別に付与
  - related: ai-task-hub/docs/superpowers/specs/2026-08-06-session-context-repair-design.md
- [ ] Recent Requests UI のフィルタ強化 (preset / source / status)
- [ ] エラー率 / token 消費の可視化

## Phase 6: 管理 UI UX 改善
- [x] system_prompt_files ファイルブラウザ (GET /admin/browse + modal UI) ✅ 2026-05-28
  - related: docs/features/file-browser-and-deny-picker.md
- [x] DENY ツールクイックピッカー (ツール名チップ / パターン例 / テンプレートバンドル) ✅ 2026-05-28
  - related: docs/features/file-browser-and-deny-picker.md

## Phase 7: 並列エージェント・オーケストレーション連携
- [x] coding preset + per-request cwd 上書き (TaskHub 並列オーケストレーション Step 3) ✅ 2026-06-05
  - related: docs/features/coding-preset.md
  - 設計: bare=false + setting_sources [user, project] + allow_cwd_override gate (400 で明示拒否)
  - 成果: ModelPreset 2 フィールド追加、body cwd plumbing、admin UI round-trip 対応、テスト 231 pass (+27)

## Phase 8: Multi Runtime Provider
- [x] preset 単位で Claude / Codex / Cursor / Gemini / Antigravity の runtime provider を選択可能にする ✅ 2026-07-01
  - related: docs/features/multi-runtime-provider.md
  - spec: docs/superpowers/specs/2026-06-29-multi-runtime-provider-design.md
  - 方針: OpenAI 互換 API と control plane は維持し、実行層だけ RuntimeProvider adapter 化する
  - 成果: Claude adapter / Codex CLI adapter / Cursor Agent CLI adapter / Gemini CLI adapter / Antigravity CLI adapter を実装
  - 2026-11-20 に個人ログインに依存する Gemini CLI adapter を削除。Google モデルは Antigravity で利用する
- [x] Claude Sonnet 5 対応確認と設定例更新 ✅ 2026-07-01
  - related: docs/features/claude-sonnet-5-update.md
  - 成果: `claude-agent-sdk 0.2.110` と Claude Code `2.1.197` が最新要件を満たすことを確認し、設定例を `claude-sonnet-5` へ更新

## Phase 9: 品質強化 (2026-07-03 総合レビュー対応)
- [x] Tier 1: session provider mismatch 実バグ修正 ✅ 2026-07-03
  - related: docs/features/2026-07-03-review-tier1-fixes.md
- [x] Tier 1: subprocess 4 provider 堅牢化 (timeout / kill / stderr 並行読み) ✅ 2026-07-03
  - related: docs/features/2026-07-03-review-tier1-fixes.md
- [x] Tier 1: cwd override 許可ルート検証 ✅ 2026-07-03
  - related: docs/features/2026-07-03-review-tier1-fixes.md, docs/features/coding-preset.md
- [x] Tier 1: OAuth リフレッシュのイベントループブロック解消 ✅ 2026-07-03
  - related: docs/features/2026-07-03-review-tier1-fixes.md
- [x] Tier 1: RequestValidationError ハンドラ追加 ✅ 2026-07-03
  - related: docs/features/2026-07-03-review-tier1-fixes.md
- [x] Tier 2: RuntimeSession Protocol 定義と provider registry 化 (レビュー Tier 2) ✅ 2026-07-04
  - related: docs/reviews/2026-07-03-project-review.md
  - related: docs/features/2026-07-04-runtime-session-registry.md
- [x] Tier 3: Bearer compare_digest + upsert_session 例外方針統一 ✅ 2026-07-05
  - related: docs/reviews/2026-07-03-project-review.md
  - related: docs/features/2026-07-05-tier3-auth-session-hardening.md
- [x] Task Hub session-sized decomposition + researcher subagent 対応 ✅ 2026-07-06
  - related: docs/features/taskhub-session-sized-decomposition-and-researcher.md
  - request: docs/requests/2026-07-05-taskhub-researcher-subagent.md
  - request: docs/requests/2026-07-05-taskhub-decomposer-session-sizing.md
  - follow-up resolved: `taskhub-coding` / `taskhub-task-agent` を `bare:false + setting_sources:[]` へ移行し、cwd / project (未信頼 worktree スコープ) 設定の遮断を維持したまま researcher 実委譲を解禁。`setting_sources:null` への手戻りは `ModelPreset.require_isolation` バリデータ (admin API 経由も含む) で拒否。

## Phase 10: 管理 UI と Provider 設定の再設計
- [x] Model 基本設定の 2 カラム再配置・全幅化と濃色スクロールバー統一 ✅ 2026-07-13
- [x] Individual resources 選択 UI の 1 カラム化・追加 picker 改善 ✅ 2026-07-13
- [x] Provider-first UI と自己説明的な設定メタデータ ✅ 2026-07-11
- [x] Provider ごとの利用可能 Model discovery と手入力 fallback ✅ 2026-07-11
- [x] Skills / MCP の named profile 化と Model からの参照 ✅ 2026-07-11
- [x] CWD directory picker と browse root 制限 ✅ 2026-07-11
- [x] Model 画面の responsive layout と Advanced 分離 ✅ 2026-07-11
- [x] Memory Gateway (`127.0.0.1:8101` / `memory.waigoma.net`) 追随調査と example 更新 ✅ 2026-07-11
  - AHS は `harness.interactions` と named MCP injection を担当し、Gateway readiness / session-sync は別サービスの運用責務と確定
  - `memory-gateway-session-sync.timer` 未導入は別 repo の運用課題として継続
- [x] SDK / CLI 依存監査と Claude Agent SDK 0.2.115 更新 ✅ 2026-07-11
  - Gemini CLI 0.50.0 は更新あり。global CLI は repo 外のため適用せず監査結果へ記録
- [x] Terra review と Sol final audit ✅ 2026-07-11

## Phase 11: Task Hub PM と Sidecar 連携
- [x] PM preset・MCP token の request 単位注入・usage metadata ✅ 2026-07-11
- [x] sidecar provider presets と static cwd contract ✅ 2026-07-11
- [x] consult sidecar の最小権限設定と発動規約 ✅ 2026-07-11
- [x] PM token session isolation・usage cost・Claude idle timeout のレビュー修正 ✅ 2026-07-11
- [x] PM token の永続 resume 隔離・v2 identity 移送・Admin clone のレビュー修正 ✅ 2026-07-11
- [x] 永続 session identity digest 照合と provider preset 切替隔離 ✅ 2026-07-11
- [x] 非 Claude session の Admin UI 個別表示・削除・active 判定修正 ✅ 2026-07-11

## Phase 12: prompt_file_refs / mcp_refs の provider 横断適用
- [x] Codex / Cursor / Antigravity provider へ prompt_file_refs / mcp_refs / mcp_servers を適用 ✅ 2026-07-13
  - related: docs/features/multi-runtime-provider.md
  - Codex: `prompt_file_refs` → `--config developer_instructions=...`、`mcp_refs`/`mcp_servers` → `--config mcp_servers.<name>.*` (stdio/http)。sse type と `{{header:...}}` は ValueError で拒否
  - Cursor / Antigravity: `prompt_file_refs` を新規会話の初回ターンにだけ前置 (system prompt フラグが CLI に無いため)。MCP はフラグ不在のため未対応 (warning ログのみ)
  - config.py に `resolve_prompt_texts()` を切り出し、Claude の `_build_system_prompt()` と共用

## Phase 13: Codex provider の SDK 移行
- [x] codex runtime adapter を `codex exec --json` subprocess から公式 Python SDK `openai-codex` 0.1.0b3 (app-server JSON-RPC) へ書き換え ✅ 2026-07-16
  - バイナリ解決 3 段 fallback: preset `codex_bin` > PATH の `codex` > SDK 同梱 (openai-codex-cli-bin) — 「codex CLI が見つかりません」類型を解消
  - `developer_instructions` / `thread_resume` / 型付き delta notification / usage 正規化を SDK 一級 API へ移行 (JSONL 当て推量パースを廃止)
  - 認証は `~/.codex/auth.json` を app-server が共有 = ChatGPT サブスク枠のまま (実機確認済み)
  - 同梱バイナリは 0.137.0-alpha.4 で新 model 非対応のため stable CLI 優先。related: docs/superpowers/plans/2026-07-16-codex-sdk-migration.md
- [x] codex `model_provider` の一級キー化と admin UI「Codex Endpoint」欄 ✅ 2026-07-16
  - str = config.toml 定義済み provider の選択 / dict = custom Responses API endpoint 定義 (`model_providers.<id>.*` へ展開、wire_api は responses 固定 — chat は codex 0.144 で廃止)
  - admin UI に ENDPOINT PROVIDER ID / BASE URL / ENV KEY 専用欄 (model_provider の single source of truth。JSON textarea からは除外)。headless chrome で表示切替・保存 payload 合成を検証済み
  - 課金注意: custom endpoint はサブスク枠でなく endpoint 側 API キー課金
- [x] 履歴: runtime_models named 定義 + preset の runtime_ref 参照 (現在は routes に移行) ✅ 2026-07-16
  - provider + model + endpoint (codex: model_provider / claude: anthropic_base_url・anthropic_auth_token_env 新設) を 1 定義に束ね、モデル更新を 1 箇所の変更で全 preset に反映
  - preset_for() が解決済み preset を返す (admin CRUD は生値)。cache identity 経由で定義変更時は既存会話が自動的に新セッションへ
  - admin UI: sidebar に RUNTIME MODELS セクション (CRUD + rename + 参照ガード 409)、preset 側は ref 選択で Provider / Model ID / Codex Endpoint の個別指定欄を省略
  - 実装: tmux 常駐 codex (gpt-5.6-sol)。related: docs/superpowers/plans/2026-07-16-runtime-models.md
- [x] runtime model 選択時の preset 個別指定欄省略 ✅ 2026-07-16
- [x] runtime model の endpoint 対応 Model discovery ✅ 2026-07-16

## Phase 14: Skills の provider 横断適用
- [x] harness-skills bundle (ai-prompt-sets) を claude provider preset へ配線 ✅ 2026-07-17
  - taskhub-coding: gates-authoring / code-comment-rule / git-conventions / jp-text-formatting / model-playbooks
    — E2E 済み (5 skill 認識 + gates-authoring 起動・本文読解を実測)
  - bundle は skills 専用 (hooks / MCP を worker に載せない)。既存 skill は相対 symlink 参照で正本は waigoma-dev-settings
  - E2E で実証した制約: (1) preset の deny に `Skill` があると plugin skill は全滅する
    (2) **bare: true の preset には Skill ツールが生成されず plugin skill は起動不能** — tools preset は無関係
  - 会話系 (secretary-chat / ow-secretary-chat / airi-nahida) は上記 (2) により skill 配線を撤回し、
    jp-text-formatting を prompt_files + prompt_file_refs の system prompt 注入へ切替 (E2E で規約の適用を確認)
- [x] codex runtime へ skill 注入対応 ✅ 2026-08-12
  - openai-codex SDK は thread_start に plugins 引数が無く、`SkillInput(name, path)` を turn input に積む方式 (2026-07-17 実物調査)
  - `skill_refs` / preset `skills` を `SKILL.md` の絶対パスへ解決し、各 turn の先頭へ `SkillInput` として注入
- [ ] cursor runtime の plugin 対応検討
  - cursor-sdk 0.1.9 は `setting_sources` に "plugins" を指定できるのみ (パス注入不可)。ホストへの plugin install が前提のため、採否から検討

## Phase 15: SDK 更新と runtime 性能調査
- [x] Claude / Codex SDK 更新と 9router 経路の遅延分析 ✅ 2026-08-12
  - `claude-agent-sdk` 0.2.135、`openai-codex` / 同梱 CLI 0.144.4 へ更新
  - Codex は明示 `codex_bin` がない限り SDK と version が揃う同梱 runtime を使用
  - 9router 経由の GPT-5.6 Terra は Claude SDK で初回文字まで 12.73 秒。Codex SDK 直結は Responses API の `text` field 非対応で 400 となるため、9router 側の互換対応が必要
  - `config.yml` は変更せず、非互換時の AHS error message だけを具体化
- [x] Cursor SDK 1.0.27 更新と 1.x native option 対応 ✅ 2026-08-13
  - `cursor-sdk` 0.1.9 から 1.0.27 へ更新し、同梱 bridge の `sdk.v1` 初期化を実機確認
  - 共通 `agents` / `tools` / `deny` / `setting_sources` を `AgentOptions` / `LocalAgentOptions` へ直接変換
- [x] Antigravity CLI version gate と Admin 診断 ✅ 2026-09-04

## Phase 16: provider 共通設定の翻訳

- [x] prompt / MCP / Skill / agent / effort / timeout の共通中間表現を追加 ✅ 2026-08-12
- [x] Codex SDK の `SkillInput` と turn `effort` を配線 ✅ 2026-08-12
- [x] 共通 agent 定義を Codex custom role へ変換し、一時資源を lifecycle 管理 ✅ 2026-08-12
- [x] request header template を Codex / Cursor の MCP にも request 単位で適用 ✅ 2026-08-12
- [x] Gemini の `prompt_file_refs` と全非 Claude provider の `timeout_seconds` を適用 ✅ 2026-08-12
- [x] Admin UI で Codex の Skill / agent / effort と Gemini の Prompt Files を選択可能化 ✅ 2026-08-12
- [x] `codex-luna` / `codex-sol` / `codex-terra` を 9router custom endpoint から Codex 直接認証へ移行 ✅ 2026-08-12
- [ ] Cursor / Antigravity の Skill / agent native API が公開された時点で warning fallback を置換

## Phase 17: Observability throughput と Timeline 修復

- [x] Recent Requests / 詳細画面へ E2E output tok/s を表示 ✅ 2026-08-18
- [x] Codex RuntimeEvent payload の JSON 正規化と Timeline 保存修復 ✅ 2026-08-18
- [x] 境界値・回帰テストと live ログ表示の検証 ✅ 2026-08-18

## Phase 18: Clean Architecture 監査と責務分離

- [x] chat policy と activity service を router から分離 ✅ 2026-09-04
- [x] Claude OAuth / SDK option adapter を config schema から分離 ✅ 2026-09-04
- [x] streaming 状態機械を chat router から分離 ✅ 2026-09-04
- [x] completion 永続化を同期 / streaming 共通 use case へ統合 ✅ 2026-09-04
- [x] session lifecycle と usage 変換を chat router から分離 ✅ 2026-09-04
- [x] prompt / lookup / cache preparation を chat router から分離 ✅ 2026-09-04
