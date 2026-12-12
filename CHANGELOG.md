# Kotoyose の変更履歴

## 2.4.4 (2026-12-12)

### 修正

- Console の一覧ページ (Aliases・Toolsets・Places・Models・Combos・Prompts・Skills・MCPs) で項目を選ぶたびにページ全体を描き直していたため、見出しや一覧がチカチカし、一覧のスクロール位置も先頭に戻っていた問題を直しました。同じページの中で項目を切り替えるときは、選択中の印と右の詳細だけを入れ替えます。右側は次の詳細がそろってから一度に差し替え、読み込みが 0.3 秒を超えたときだけ「Loading…」を表示します。Providers の一覧も、別の provider を開いたときにスクロール位置を保ちます。
- Sources で取り込みや Update をした直後に、最新でも「Not checked」と表示されていた問題を直しました。適用のあとに `Check` と同じ確認を行い、その結果 (`Up to date` など) を表示します。取得元に届かなかったときは未確認のままにします。

## 2.4.3 (2026-12-11)

### 修正

- client の許可一覧や、他の alias・toolset の委譲先に入っている alias を、管理画面から削除できなかった問題を直しました (`unknown client alias` / `unknown delegate` で止まっていました)。削除と同じ保存の中で、これらの参照も外します。client の `*` はそのまま残ります。

## 2.4.2 (2026-12-10)

### 追加

- Sources から取り込んだ Skill と、下書きから有効にした MCP に、取り込み元の短い名前のタグを自動で付けるようにしました。GitHub はリポジトリ名、npm は scope を除いたパッケージ名、ローカルはフォルダー名、marketplace はプラグイン名です。一覧のタグで取り込み元ごとに絞り込めます。手で付けたタグは残り、16 件に達しているときは足しません。2.4.2 より前に取り込んだものは、次の Update で付きます。

## 2.4.1 (2026-12-10)

2.4.0 を本番で使って見つかった、Library と Sources の不具合を直しました。

### 修正

- 参照されている Skill・Prompt・MCP を削除できるようにしました。これまでは Alias や Toolset の参照が残ったまま保存しようとして `unknown skill reference` などで失敗し、リンク先が消えた Skill も削除できませんでした。削除すると、Alias と Toolset からの参照も外れます。
- Sources の取り込みで、スキル内の階層をスキルのルートから数えるようにしました。`skills/<name>/` の下にある深いファイルが、Library に格納できる深さ (スキル内で 8 階層) でも「Path too deep」で除外されていました。
- Sources の Update で、前回の取り込み・更新でチェックを外したスキルと MCP 下書きを外した状態で始めるようにしました。前回より後に増えた候補は選んだ状態で出ます。2.4.1 より前に取り込んだものは、次の Update で選び直すと以降は覚えます。
- 最新と確認できた取り込み元では、Update… ボタンを表示しないようにしました。

## 2.4.0 (2026-12-09)

v2.4 では、`start_agent` で頼んだ非同期の子を親の turn から切り離しました。子は親の会話に属し、turn をまたいで動き続け、終わると親が自動で起きて続きの作業を進めます。あわせて、Host を Console から更新できるようにし、Console の左メニューと Child の画面を作り直しました。後半では、フォルダーの選択、Alias のモデル選択、Models の編集欄など、Host と Child の設定画面の見た目と操作を揃えています。

### 追加・修正

- `start_agent` の子は、親の turn が終わる、または利用者が turn を止めても取り消されません。同じ会話のどの turn からも `agent_status` / `cancel_agent` で扱えます。`ask_agent` の寿命は変わりません。
- 子の台帳を会話単位にし、上限を会話ごとの同時 4 件、1 時間 60 件 (従来は 32 件) にしました。API キーで直接つなぐ場合の上限は変わりません。
- 非同期の子の実行時間の上限を、子の alias の `timeout_seconds`、なければ 60 分にしました (承認待ちを除く)。toolset と flat な alias の `background` (`auto_wake`、`timeout_minutes`) で調整できます。
- 非同期の子が終わると、管理者の会話を自動で起こし、結果を `<agent-notification>` として渡します。オーナーの送信に未配達の通知があれば、そのメッセージに添えます。連続で起こす回数は既定 30 回で、0 で無効にできます。
- `agent_status` に `wait_seconds` (最大 300) を追加しました。取り消された子には理由を返します。
- Host の再起動で止まった子と、親に渡していない子の結果を記録から復元し、起動後に親を起こします。親の会話を削除すると、その会話の子も取り消します。
- Console のチャットに Agents パネルを追加し、動いている子の確認、停止、承認への回答ができます。サイドバーに子が動いている会話の印を付け、自動で始まった turn を区切りの行と Monitor の `Auto` の印で示します。
- Console の動作中 turn の一覧から、子のターンを除きました。
- Console の設定画面を 2 ペインにし、左の一覧で名前の検索やタグごとの確認、右の編集欄で設定の変更ができるようにしました。Aliases、Toolsets、MCPs の編集欄を整理し、保存ボタンと `⋯` メニューを上部にまとめました。
- Host Console の Providers と Models を、左の一覧から選び、右の欄で編集できる画面にしました。広い画面では一覧を表示したまま、右の編集欄だけをスクロールできます。Host と Child でプロバイダーを製品名で表示し、API キーは共通の Secrets から選べます。
- Console の MCPs で、接続確認で取得したツール名と説明を一覧表示し、検索できるようにしました。
- Console の左メニューを整理し、Host 名のメニューから Settings (General / Updates / Endpoint / Secrets / Limits) を開くようにしました。旧 URL は新しい画面へ転送します。
- Settings › Updates で、GitHub Releases の確認、sha256 の検証、実行ファイルの差し替えができます。systemd 下では自動で再起動し、実行中の turn は待つか中断するかを選べます。見張り役がない場合は手動の再起動を案内します。Linux x64 の Host のみ対応します。
- Child の画面を Overview / Providers / Settings に作り直しました。Overview に要対応のカード、Providers に一覧と詳細、Settings に節分けを置き、左下の Child メニューから Settings や停止を開けます。
- Child の画面を再読み込みしても、セッションを保つようにしました。
- Windows の Child の実行ファイルとインストーラーに、Kotoyose のアイコンを付けました。Console と Child、トレイにも Kotoyose のロゴを表示します。
- 新しい版があると、Console の Dashboard と Child の Overview にカードで知らせます。
- フォルダーの選択を Host と Child で共通のダイアログにしました。Alias の作業フォルダー、Places の Workspaces、Child の Workspaces で、そのマシンのフォルダーをたどって選べます。
- Child の MCP servers を Host と同じ一覧と編集欄の画面にし、Host から提供されたサーバーも同じ画面で確認できるようにしました。
- Alias のモデル選択を、A toolset と Its own list の両方で、provider ごとに見出しを付けた 1 つの一覧にしました。Its own list では接続がモデルから自動で決まり、複数の接続が使えるときだけ `via` で選べます。Tools from はフォームの先頭に移しました。
- Models の Preferred connections を、そのモデルを動かせる接続だけを候補にした順序付きの一覧にしました。Cost は空のとき出力単価から自動の値を表示します。
- agy など ACP のモデルでも、agent が報告した effort を Models、Aliases、Chat で選べるようにし、保存時の検証で弾かないようにしました。
- Places の Roots を Workspaces、Working directory を Starts in と呼ぶようにしました。設定のキー (`roots` / `cwd`) は変わりません。
- メニューの行を枠のない一覧にし、説明が重ならないようにしました。開いたメニューがスクロールで横にずれる問題、Models の画面全体がスクロールする問題も直しました。
- setup-token を保存した Claude の接続で、`config_dir` が無いという警告を出さないようにしました。
- grok の週の使用量が 0 で使用率が省かれた場合も、使用枠を 0% として表示します。
- Secrets の、どこからも読まれていなかった「Server settings」(Anthropic の auth token と base URL) を削除しました。

## 2.3.0 (2026-12-07)

v2.3 では、v2.2 で作った Chat と委譲を本番で使いながら整えました。委譲の `compose.place` の既定化と `list_agents` の案内、Child で動くチャットからの委譲、`worktree: true` による専用 worktree での実行を入れています。ターンの TTFT と tok/s をサーバーで記録し、Fork & Send の引き継ぎを区切りとして確認できるようにしました。Chat の Rewind で、過去のメッセージの直前から会話を分岐できます。あわせて、Child の画面からの CLI ログイン (Windows の Antigravity を含む) と、ログイン状態の確認を一元化しました。

### 追加・修正

- Child の接続が Full 専用の場合は、権限の変更方法を案内します。
- Executions、Usage、ダッシュボードの一覧に委譲したターンを既定で表示し、Delegated の印と親会話を確認できるようにしました。
- Antigravity のログイン状態を Child と Host Console で正しく確認できるようにしました。
- Console で作成した Child の ACP 接続で、承認済みの無制限権限を認識できるようにしました。
- Windows の Child で Antigravity にログインできるようにし、ログインに失敗した場合は端末用のコマンドを表示します。
- Child の画面からのログインで、すでにログイン済みの CLI が認証 URL を出さずに終わった場合も成功として扱います。
- Child の設定画面から Claude、Codex などの組み込み CLI にログインできるようにしました。
- ログインの期限切れでターンが拒否された接続を、Host Console と Child の画面で再ログインが必要と表示します。
- Console 以外から送ったチャットで、所要時間と TTFT が実際より短く記録されていた問題を直しました。
- Usage の平均所要時間が常に 0ms と表示されていた問題を直しました。
- 会話を削除すると、Kotoyose が書き出した引き継ぎ履歴ファイルも削除するようにしました。
- 利用枠の値に「401」が含まれると、Antigravity などの接続をログアウトと誤って表示していた問題を直しました。
- Chat の Rewind で過去のメッセージの直前から会話を分岐し、編集して送り直せるようにしました。
- Console の Chat、Usage、Executions に、サーバーが記録したターンの生成指標を表示します。
- 対応する Child で動くチャットから、既存の Child 接続を経由してエージェントへ作業を委譲できるようにしました。
- 委譲の `compose.place` を省くと、親の place を既定で使えるようになりました。
- `list_agents` は既定の place と、各 place の利用可否や理由を返します。
- `ask_agent` と `start_agent` は、書き込める子を `worktree: true` で専用の Git worktree に委譲できます。
- CI の checkout と setup-node を Node 24 対応版へ更新し、Child の ACP キャンセルテストの競合を解消しました。
- Child 上の接続を設定するとき、Browse… で Child ユーザーのホーム配下のフォルダを選べるようにしました。
- Fork & Send の引き継ぎを Chat の区切りで確認でき、対応する作業フォルダから履歴ファイルを参照できます。

### 挙動の変更

- Fork & Send の引き継ぎはシステムプロンプトに入り、保存するユーザープロンプトには含まれません。

## 2.2.0 (2026-12-04)

Console の Chat 基盤 (v2.2 T1) を刷新し、ターンを HTTP 接続から切り離して画面移動後も実行を継続できるようにしました。ツールの入出力と差分・思考内容・トークン内訳の可視化、セッション設定と会話全体の削除、承認待機タイムアウト設定を追加しています。さらに v2.2 T2 として、alias の中身をモデル・toolset・place の部品に分けて独立に選べるようにし、承認を 5 つのプリセットで決める形にしました。Console の入力欄の下に選択の列を置き、プロジェクト、タグ、Child のフォルダ参照を追加しています。v2.2 T3 では、委譲を Host の組み込み機能にしました。orchestrator が `/v1/mcp` の道具で別の alias や、チームの枠内で組み立てた組み合わせに作業を頼め、子の進捗と承認は親のチャットで扱えます。v2.2 T4 として、skill と MCP の取り込み元を追跡し、更新を手動で確認・適用する Sources ページを追加しました。v2.2 T6 では、まとめテスト前のレビューを受けて、名前付きの engine をやめてモデルを `provider/model` で指す形にし、Combos をモデルの控えの並びにして、Chat の入力欄とメニューを整理しました。 T7〜T10 では、本番で触ったうえでの改修として、マシン単位の Workspaces、ACP のモデルと effort の探索、モデルの並びと API 単価からの cost、チャットでの接続 (subscription / API key) の選択を入れました。T11 では、skill のサイズ上限を設定にし、バイナリのファイルと、1 MiB を超える skill の Child への転送に対応しました。`2.1.x` へダウングレードする場合は「アップグレード / ロールバック時の注意」を確認してください。

### 破壊的変更・挙動の変更

- **デタッチ実行時の認可後エラー表現**: `POST /admin/chat/completions` に `X-Kotoyose-Detach: 1` を指定してターンを受理した後に発生したエラーは、HTTP ステータスではなくストリーム内の `error` イベントとして配信します。
- **承認待機時間**: 2.2 で `config.yml` に `settings.approval_timeout_seconds` を追加しました。既定値は全 principal で 120 秒から 1800 秒になり、`/v1` の `x-kotoyose-approvals` 利用者にも適用されます。ターン開始時の設定値を使い、Child にも渡します。承認待機時間は alias の `timeout_seconds` に算入しません。
- **`/v1/chat/completions` のチャンク配信**: 伏せ字処理が保留しているテキストの末尾をツールや承認のイベントに先立って配信します。テキストの内容は同一で、標準チャンクの分割や配信タイミングが変わる場合があります。
- **`/v1` セッション一覧と詳細の集計変更**: `GET /v1/sessions` では、`runtime_session_id` を持たない停止済み／失敗済みインタラクションを同じ会話の最新ランタイムグループへ折りたたみます。また、`runtime_session_id`（または `claude_session_id`）や `provider` を指定したセッション詳細取得では既定でサブエージェント行を除外し、`include_subagents=true` を付けた場合のみ含めます。
- **デタッチされた pool ターンのヘッダー**: pool を指定したデタッチターンでは、応答開始時に候補が未確定であるため `x-resolved-model` レスポンスヘッダーを送信しません。解決後のモデル名は `GET /admin/chat/turns` の `resolved_model` と後続チャンクから取得できます。
- **セッション設定 `PUT /admin/sessions/settings` は部分更新になりました**: 送ったキーだけを更新し、省略したキーは保持します。`null` を送ったキーは消去します。以前は送った内容で全体を置き換えていました。対象のキーは `cwd`、`reasoning_effort`、`project`、`alias`、`model`、`toolset`、`place`、`approval` です。ターン開始時の設定保存も同じ規則です。Console は変更したキーだけを送ります。
- **Console の Fork & Send はストリーミングのターンとして実行します**: 実行先 (モデル、alias、place) を変えて送ると、Console はまず `POST /admin/sessions/handoff-preview` で引き継ぎ要約を作り、新しい会話キーで通常のチャットと同じ経路 (`POST /admin/chat/completions`) にターンを流します。承認ルールが `Ask` のプリセットでも承認カードが出ます。`POST /admin/sessions/continue` と `POST /v1/sessions/continue` はそのままで、API の呼び出し元には変更がありません。toolset、承認、effort、フォルダの変更では fork せず、同じ会話の次のターンに反映します。
- **alias 名の予約**: `adhoc:` または `adhoc.` で始まる alias 名・pool 名は検証で拒否します。Console の一時的な組み合わせが内部で使う名前です。該当する名前を使っている設定は、更新前に改名してください。
- **pool の会話キー**: pool の会話キーは、クールダウン中を除いた先頭ではなく、設定上の先頭の候補から決めます。
- **context window の補完**: provider が `context_window` を報告しないとき、provider キー (`connection.provider`、なければ driver 名) とモデルが `models` の上書きまたは同梱カタログと一致する alias の使用率は、その `context_window` で補います。複数が一致する場合は最小の値を使います。
- **旧形式の alias の承認は変わりません**: `approval_preset` を持たない alias は、従来どおり `surface` と `approval` で判定します。道具の種別 (`think`、`delete`、`move` など) の扱いも以前と同じです。新しい分類表は、`approval_preset` を使う alias と Console の組み合わせにだけ適用します。

- **`kotoyose` は予約された MCP 名になりました**: `config.mcps` に `kotoyose` を定義すると、検証が `"kotoyose" is a reserved MCP name` で拒否します。該当する MCP は、更新前に改名してください。サーバーが委譲用に自動で足す MCP がこの名前を使います。
- **v1 の委譲の設定は不要になりました**: 親 alias の `mcp_refs: [kotoyose]` は要りません。alias に `delegates` か `team` があり、条件を満たすデタッチ実行の turn には、サーバーが `kotoyose` の MCP を自動で足します。詳細は「委譲 (v2.2 T3)」を参照してください。

- **`engines` は 2.2 で廃止し、`models` に置き換わりました**: モデルは `<provider>/<model>` (最初の `/` で分ける) で指し、上書きは `models:` (キーはモデル参照) に書きます。`engines:` を含む `config.yml` は、`models:` への置き換えを案内するエラーで拒否します。`compose` は `{model, effort?, toolset?, place, approval?}` になり、`team` は `engines` ではなく `models` を持ちます。
- **`pools` (Combos) の形が変わりました**: 候補は alias 名ではなく `{model, effort?}` のモデルの並びです。使用上限に当たると次の候補へ進み、cooldown は `接続|モデル参照` ごとに combo をまたいで共有します。全候補が使えないときは、待たずに 503 (`no available combo members`) を返します。Combo は `compose.model` に名前を書いた alias か Console の選択で使い、`/v1/chat/completions` の `model` に名前で直接は呼べず、`/v1/models` にも出さず、client の `aliases` にも書けません。`delegates` に書けるのも alias だけです。
- **管理 API**: `GET /admin/components/catalog` は `engines[]` を `models[]` (`model_ref`・`label`・`sources`・place ごとの接続) に、`pools[]` を `combos[]` に替えました。`/admin/engines` は `/admin/models/{model_ref}` (参照は URL エンコード) になり、`POST /admin/models/refresh` が API のモデル一覧を取り直します。`GET /admin/pools/state` の鍵は `接続|モデル参照` です。`selection` の `engine` は `model` と `effort` に、セッション設定とプロジェクトの `engine` は `model` に替わりました (旧列は読みません)。
- **MCP**: `compose` の引数は `{model, effort?, toolset?, place, approval?}` です。`engine` だけを渡すと `model` への置き換えを案内するエラーになります。`list_agents` のカードは `engine` をやめて `model` を持ち、`team.engines` は `team.models` (`model_ref`・`label`・`cost`・`description`・`efforts`) になりました。
- **`run_target` イベント**: 管理者のターンは、実行先を決めた時点で `run_target` (`model_ref`、`connection`、`combo`) を 1 回流します。client 向けのストリームには流れません。
- **承認プリセットの表示順**: 読むだけ → すべて確認 → 編集まで自動 → 編集は自動・ほかは確認 → 全許可。既定は `edit-auto-ask` のままです。

### アップグレード / ロールバック時の注意

- **`engines` は出荷されていません**: `engines` は 2.2 の開発中にだけあり、リリースされた版にはありません。2.2.0 の `config.yml` に `engines` を書くことはできず、本番の設定と DB に移行は要りません。`pools` は候補の形が変わりました (alias 名からモデル参照へ)。本番の設定は `pools` が空なので影響しません。候補のある `pools` を使っている設定は、候補をモデル参照へ書き直してください。

- **ロールバック前の SQL 実行**: 本版のスキーマ変更により `kotoyose.interactions.provider` が NULL 許容になりました。`2.1.x` へダウングレードする前に、PostgreSQL 上で次の SQL を参考に、NULL の行に適切な provider を設定してください。例の `claude` は仮の値です。pool によっては `codex` や `agy` の行も含まれます。

```sql
UPDATE kotoyose.interactions SET provider='claude' WHERE provider IS NULL;
```
- **2.1 が読めなくなる設定**: `config.yml` に `models`、`toolsets`、`places` のいずれか、`compose` 形式の alias、または alias の `approval_preset` があると、2.1.x は未知のキーとして設定を拒否し、起動しません。`models` の `cost`、`toolsets` と alias の `team` も同じで、2.1.x は拒否します。2.2 の管理 API (Console を含む) は、こうした設定を初めて書く前に、元の `config.yml` を同じディレクトリの `config.yml.v2.1.bak` (権限 `0600`) へ一度だけ複製します。既にあるときは上書きしません。ロールバックでは `config.yml.v2.1.bak` を `config.yml` に戻してから 2.1.x を起動してください。退避後に行った設定変更は失われます。`config.yml` を手で編集して部品を追加した場合は退避が作られないため、自分で複製してください。
- **データベース**: 2.2 の追加はすべて `IF NOT EXISTS` による追加で、プロジェクト、タグ、最近使ったフォルダ、取り込み元 (`library_sources`) の各テーブルと、プロジェクトの列 (`projects.model`、`projects.effort`)、セッション設定の列 (`project`、`alias`、`model`、`toolset`、`place`、`approval`、`approval_grants`) です。`projects.model` と `projects.effort` も `ADD COLUMN IF NOT EXISTS` で足され、2.1.x は読みません。2.1.x は読まないため、ロールバックで削除する必要はありません。上の `provider` の SQL は引き続き必要です。
- **v2.1 の設定から部品へ移す補助**: `kotoyose-cli suggest-components <config.yml>` は、既存の alias からモデル・place・toolset と、alias ごとの `compose` の案を YAML で標準出力へ出します。ファイルは書き換えません。名前は機械的に付けるため、必要に応じて手で直してください。alias を `compose` 形式へ書き換えなくても、既存の alias はそのまま動きます。

### Console Chat とデタッチ実行

- **接続から切り離したターン実行**: Console の Chat は `X-Kotoyose-Detach: 1` でターンを起動し、別の会話や他の Console 画面へ移動してもサーバー側で実行を継続します。画面へ戻ると `GET /admin/chat/turns/{turn_id}/events?after_seq=...` で記録済みイベントを再生してライブ配信に再接続します。完了・失敗後のイベント履歴は **60 秒間** 保持されます。
- **Stop と二重実行の防止**: 最初のイベントが届く前に `Stop` を押した場合でも、ターン ID 受領後に `POST /admin/chat/turns/{turn_id}/cancel` を送信して停止できます。同一会話でターン実行中に別のターンを開始しようとすると `409` (`turn_in_progress`) を返します。サイドバーには実行中・承認待ち・未読完了・失敗の状態バッジを表示し、別画面や非表示タブではブラウザ通知を出します。
- **Chat / Trajectory / Context タブとステータスバー**: 上部に `Chat` / `Trajectory` / `Context` の 3 タブを追加しました（選択状態は会話ごとに保持）。`Trajectory` ではターン単位の時系列イベントと詳細を確認でき、`Context` ではコンテキスト占有率と内訳（System prompt / Skills / Sandbox note / MCP servers / Conversation and CLI internals）を表示します。下部のステータスバーにはターン数、ツールステップ数、`tok/s`、合計・キャッシュ済みトークン数、キャッシュヒット率、コンテキスト占有率を表示します。
- **セッション設定と会話削除**: `PUT /admin/sessions/settings` で会話ごとの `cwd` と `reasoning_effort` を保存し、ヘッダーのチップ表示と再読込後の復元に対応しました。`DELETE /admin/sessions/{key}` は所有者をまたいで会話全体とランタイムセッションキャッシュを完全に削除します（物理削除のため元に戻せません。同じ会話でターンが実行中の間は `409 turn_in_progress` を返します）。`?runtime_session_id=…` を指定すると対象グループだけを削除し、ランタイムの再開マッピングを保持します。Console はこのクエリを使用しません。
- **履歴と再接続**: 遅い購読者もすべての保存済みイベントを順番に受信し、回線断の再試行には上限があります。実行失敗を停止と区別し、停止時刻とコンテキスト内訳を履歴に保存します。provider 未確定の行は同じ会話の最新 provider グループにまとめます。
- **Console**: Codex / OpenAI のキャッシュ済みトークンの重複計上を修正しました。停止要求が拒否された場合は再試行でき、狭い画面で会話を再表示した際は最新メッセージまで移動します。チャットと alias の設定画面で同じ推論 effort を選べます。ターン開始時に無効な Console の effort を指定すると `422` を返します。

### イベント・ツール可視化・プロバイダー拡張

- **ツールの入出力と差分**: `TurnEvent::ToolCall` に `input`、`TurnEvent::ToolResult` に `output`（テキスト・差分・`truncated` フラグ）、`TurnEvent::Usage` に `context_tokens` / `context_window` を追加しました。全文字列は既存の `output_guard` による伏せ字処理とサイズ上限（入力・出力の各文字列 64 KiB、シリアライズ済み入力・差分それぞれの合計 256 KiB）を適用し、ライブ表示と履歴表示の両方で差分・折りたたみ付き出力を描画します。Child の上限を超えるフレームはツールの詳細を省略して実行を続けます。`timeline.js` のイベント照合キー不整合と `thinking_delta` の分割表示も修正しました。
- **Claude の context window**: Claude ドライバは CLI の結果の `modelUsage` にある `contextWindow` を `context_window` として流します。選んだモデルの項目が無く項目が 1 つだけならその値を使い、無ければ従来どおり `models` の上書きと同梱カタログで補います。Child 実行で値が出るには Child の更新が必要です。Child 実行の Context の内訳では、Child へ送る skill の prompt の大きさを Host で見積もって Skills に数えます (展開先は `skills/<name>` と仮定)。
- **テキストブロック境界**: `TurnEvent::TextDelta` に任意フィールド `block` を追加し、拡張ストリームではブロック切替時に `event: kotoyose` の `text_block_start` フレームを配信します。`/v1/chat/completions` の標準 OpenAI チャンク形式は従来どおり変わりません。

### コンポーネント (モデル / toolset / place) と承認プリセット

- **設定の部品**: `config.yml` に `models` (モデル参照ごとの上書き。`label`、既定の `effort`、選べる `efforts`、`context_window`、`cost`、`connections`)、`toolsets` (prompt、MCP、skill、`skills_mode`、`delegates`、既定の `approval` プリセット)、`places` (`on: host` または `child:<name>`、`isolation`、`cwd`、`roots`) を追加しました。alias は従来の平たい形のままでも、`compose: {model, effort?, toolset?, place, approval?}` の形でも書けます。`compose` の alias は `description`、`timeout_seconds`、`fixed_conversation_key` だけを併記でき、平たい項目とは混在できません。メモリ上で平たい alias に展開するため、`/v1` の呼び出し名と挙動は変わりません。Console の Models / Combos / Toolsets / Places ページと Aliases の編集フォームから編集できます。
- **接続の選び方**: `models.<参照>.connections` があれば、その順で place の機械に合う最初の接続を使います。省略時は、`connection.provider` (なければ driver 名) がモデル参照の provider と等しく、place の機械に合う接続が 1 つだけのときにそれを使います。0 件または複数のときは候補の名前を付けたエラーになります。`host` は接続の `on: local` / `isolated`、`child:<name>` は `on: child:<name>` に対応します。`child` の place は `isolation: isolated` にできません。
- **承認プリセット**: 固定の 5 つ (`read-only`、`edit-auto`、`edit-auto-ask`、`ask-all`、`full`) から選びます。既定は `edit-auto-ask` です。alias には `approval_preset` を直接書け、書いたときは `surface` と `approval` より優先します。道具は read (`read`、`search`、`think`)、edit (`edit`、`write`、`delete`、`move`)、execute (`execute`)、other (それ以外。MCP や web を含む) の 4 分類で、分類ごとに許可・確認・拒否が決まります。プリセットの上限 (`ceiling`) は、従来の `surface` と同じ位置でサンドボックスと client の `max_surface` / `allow_full` に使われます。
- **Codex の `approvalPolicy`**: プリセットではすべて許可のとき `never`、read の確認があるとき `on-request`、それ以外 (拒否や read 以外の確認がある) は `untrusted` を渡します。`untrusted` では runtime が規則から許可・拒否を答えるため、拒否も強制されます。`workspace-write` の Codex で承認したコマンドはネットワークなしで動きます。ネットワークが必要なセッションは `full` を選んでください。
- **「このセッション中は許可」**: 承認カードに `Allow for this session` を追加しました (`POST /admin/chat/approvals/{id}` の `decision: "allow_for_session"`)。その分類の「確認」だけを許可に変え、拒否や上限は広げません。許可はセッション設定の `approval_grants` に保存され、そのセッションのプリセットを変えると消えます。`/v1/chat/approvals/{id}` は `allow_for_session` を `422` で拒否し、旧形式の alias のターンへの `allow_for_session` も `422` です。Child のターンでは Host が許可・拒否を判断し、確認だけを Child に回します。`allow_for_session` は Child には `allow_once` として渡すため、Child の更新は不要です。
- **Console の組み合わせ**: `POST /admin/chat/completions` の `selection` (`model`、`effort`、`toolset`、`place`、`approval`、`project`) で、保存していない組み合わせをそのターンだけ実行できます。サーバーは `adhoc:<モデル参照>/<toolset または ->/<place>` という一時 alias をそのリクエストの設定にだけ作り、保存も client への公開もしません。モデル、toolset、place を変えると同じ会話でも新しいランタイムセッションになります。`model` を指定せずに `approval` だけ送ると、選んだ alias (combo を指す alias を含む) の承認プリセットを上書きします。`/v1/chat/completions` は `selection` を無視します。解決できない組み合わせは、理由を付けた `422` を返します。
- **コンポーネントの管理 API**: `GET /admin/components/catalog` (プリセット表、道具の分類、effort の段階、モデル × place の解決結果、タグの上限)、`/admin/models`、`/admin/toolsets`、`/admin/places` の一覧と `PUT` / `DELETE`。

- **ACP エージェントのモデルと effort の発見 (v2.2 T8)**: `driver: acp` の Host 接続 (antigravity、cursor、grok の CLI) は、CLI を `session/new` まで起動して、agent が報告するモデルと thought level を一覧に足します (`sources: ["agent"]`、prompt は送りません)。報告された thought level はそのモデルの effort の選択肢になり、Chat・プロジェクト・combo の検証もその値を使います。ACP の turn は、選んだ effort を agent の `thought_level` の選択へ渡します。成功は 1 時間、失敗は 5 分キャッシュし、catalog は待たずに裏で取得、`POST /admin/models/refresh` は取り直しを待ちます。`child:` の接続は対象外です。

### モデルの並び・価格・接続の選択 (v2.2 T9)

- **並び**: `GET /admin/components/catalog` の `models` は、provider 順 → 系列の最新版 (出力価格の高い順) → それ以前の版 (価格の高い順) で返します。追加項目は `family`、`latest_in_family`、`released`、`price`、`connections` (`{name, auth, places}`、秘密やパスは含みません)。
- **価格と cost (挙動の変更)**: 同梱の `assets/model-prices.json` から API 価格を引き、出力価格から `cost` を 1〜5 の 5 段階にします。`cost` は `"low"` / `"medium"` / `"high"` の文字列から数値になりました (`costs` は `[1,2,3,4,5]`、委譲先カードの `cost` も数値)。設定の `models.<参照>.cost` は 1〜5 と旧表記を受け付け、保存時は数値にします。`models.<参照>.price {input, output}` も書けます。
- **接続の選択 (挙動の変更)**: 同じ機械に同じ provider の接続が複数あっても `ambiguous connection` にならず、`models.<参照>.connections` の順、なければ subscription → api_key → その他 → 名前順で選びます (combo・委譲も同じ)。`selection.connection` で接続を指定でき、受け付けない接続・その place で動かない接続は `422` です。接続を変えると別の会話として始まります。選んだ接続は `session_settings.connection` に保存します (列を追加するだけで、ロールバックしても無害です)。

### Console の入力欄・プロジェクト・タグ

- **入力欄の選択列**: 入力欄は Cursor 風の配置にしました。左上に `フォルダ · 場所` のチップ、左下に `+` (添付)・alias の札・Toolset、右下にモデル + effort のチップ・Approval のチップ・`↑` 送信 (実行中は `■` 停止) を置きます。選択が解決できないときは理由を表示して送信を止めます。ログインのない provider は一覧に出さず、「N providers need a login on <machine>」の 1 行だけを表示します。狭い画面ではチップを横にスクロールし、サイドバーはドロワーになります。ヘッダーの `⋯` メニューに `Rename`、`Move to project`、`Delete` をまとめました。
- **フォルダの選択**: Folder は最近使ったフォルダ (`GET /admin/places/{name}/folders/recent`) と、place の `roots` の内側を辿る一覧 (`GET /admin/places/{name}/folders?path=...`) と新規作成 (`POST /admin/places/{name}/folders`) から選びます。`roots` のない place は一覧と作成を `409` で拒否します (最近のフォルダは取得できます)。`roots` の外へはたどれません。
- **プロジェクト**: 名前、ラベル、place、フォルダ、既定のモデル・toolset・承認、ピン留め、並び順を持ちます (`GET /admin/projects`、`PUT` / `DELETE /admin/projects/{name}`)。保存時にフォルダが無ければ place の `roots` の内側に作ります。削除してもセッションは消えず、プロジェクトから外れるだけです。サイドバーはプロジェクトごとにまとめ、ピン留めを上の `Pinned` に出します。
- **タグ**: MCP、prompt、skill、toolset、alias に自由なタグを付けられ、一覧の絞り込みと並べ替えに使えます (`GET /admin/tags`、`PUT /admin/tags/{kind}/{name}`)。1 件 1〜32 文字、カンマと制御文字は不可、1 項目 16 件まで、大文字小文字を区別せず重複を除きます。項目の削除と MCP・prompt・skill の改名にはタグが追従します。`config.yml` を手で編集して alias 名を変えた場合は、タグが残らず付け直しになります。
- **MCP・prompt・skill の改名**: toolset が参照している名前を改名しても、同じ設定の書き込みで `toolsets` の参照を書き換えるため、拒否されません。
- **設定の書き込み**: すべての設定の書き込みは、展開、検証、バックアップ、保存を 1 つの経路で行います。`GET /admin/config` は `compose` の alias に、展開後の平たい形を読み取り専用の `expanded` で付けます。

### 委譲 (v2.2 T3)

- **ACP の stdio ブリッジ**: ホスト実行では、HTTP MCP に対応していない ACP エージェントも委譲 MCP を利用できます。

- **`POST /v1/mcp`**: 委譲の道具 `list_agents`、`ask_agent`、`start_agent`、`agent_status`、`cancel_agent` を、MCP (Streamable HTTP、JSON 応答のみ、protocolVersion `2025-06-18`) で公開します。認証は、親の turn のためにサーバーが発行する `kyd_` の grant か、Client API キー (`kys_`) です。管理セッションは受け付けません。`GET` は 405、道具の失敗は `isError: true` の結果に 1 文で返します。
- **自動の組み込み**: alias に `delegates` か `team` があり、デタッチ実行で、Host (`local` / `isolated`) の turn には、サーバーが `kotoyose` の MCP を足します。URL は `http://127.0.0.1:<PORT>/v1/mcp` で、全アドレスとループバックに bind したときは `127.0.0.1` に固定します。委譲された子には渡しません (深さ 1)。`[::1]` だけに bind したサーバーには、この URL は届きません。接続したままの `/v1/chat/completions` の turn と、Child の place の orchestrator (v2.3) には渡しません。
- **チームの枠 (`team`)**: toolset または flat な alias に `team: {models, toolsets, places, max_approval}` を書くと、orchestrator はその範囲内で `compose: {model, effort?, toolset?, place, approval?}` を組み立てて頼めます。`max_approval` の既定は `edit-auto-ask` で、組み立ての承認はこれと同じか厳しい必要があります (比較は道具の分類ごと)。`"*"` と未知の名前は検証が拒否します。`delegates` の名前付きの対象は枠で制限しません。組み立ては管理者の turn だけです。Console の Toolsets に「Team frame」の編集があります。
- **モデルの `cost`**: `models.<参照>.cost` (または同梱カタログの値) に `low` / `medium` / `high` を書けます。`list_agents` のカードとチームの一覧に出て、選ぶときの相対的な目安になります。得意分野は `tags` と `description` で表します。Console の Models で編集できます。
- **委譲の道具は承認の対象外**: 組み込みの `kotoyose` MCP の道具は、親の承認プリセット (`read-only` を含む) に関係なく確認なしで使えます。Claude と ACP は道具名で、Codex は MCP の承認モードで許可します。子の実行は委譲先・枠・上限と子の側の承認で守ります。
- **委譲ごとの effort**: `ask_agent` / `start_agent` の `effort` で、子の推論の強さを選べます。値は `list_agents` の `efforts` にあるものだけです。
- **作業フォルダと排他**: `cwd` は相手の place の `roots` の内側に限ります。書き込める子は、そのマシンのそのフォルダを独占し (1 フォルダ 1 書き手)、読み取りだけの子は独占しません。
- **上限**: 親の turn ごとに同時 4 件・1 時間に 32 件、API キーごとに非同期 4 件です。親の turn が終わると、その子はすべて取り消されます。
- **Console**: 委譲した子は、親のチャットの中に入れ子の行で出ます。道具の題と状態だけを表示し、子のセッションはサイドバーに出ず、親の行から開きます。子の承認は親のチャットで答え、承認カードの題は `<子の名前>: <道具>` で始まります。組み立てた子の行の `Save as alias` で、その組み合わせを alias として保存できます。
- **伏せ字**: `kyd_` の grant の token を、出力の伏せ字の対象に加えました。
- **Claude Code から使う**: `claude mcp add --transport http kotoyose http://<host>:<port>/v1/mcp --header "Authorization: Bearer kys_…"` で、Client API キーで `/v1/mcp` に直接つなげます (名前付きの対象だけ)。`kotoyose-delegation` の skill を v2 の道具に合わせて書き直しました。

### Child

- **フォルダ参照**: Child のプロトコル (`2` のまま) に機能 `folders/1` と `folder_list` / `folder_create` のフレームを追加しました。Host はこの機能を申告した Child にだけ送ります。古い Child への参照は `409` になり、Console は「Update the Child to browse folders」と表示して、パスの手入力を使います。フォルダを辿れるのは Child の `workspace_roots` と place の `roots` の両方の内側です。

### Library の取り込み元 (Sources, v2.2 T4)

- **取り込み元の追跡**: Console に `Sources` ページ (`#/sources`) を追加しました。GitHub (公開・私有リポジトリのサブフォルダ)、Claude marketplace (`.claude-plugin/marketplace.json` のプラグイン)、npm パッケージ、ローカルフォルダから skill と MCP の下書きを取り込めます。取り込んだ skill は管理型の skill になり、取り込み元の記録 (取得した版・各 skill のダイジェスト) を `kotoyose.library_sources` に保存します。Skills / MCPs の一覧には取り込み元のチップを表示し、手動で登録した MCP にも npm / GitHub の出所を宣言できます。
- **新しいテーブル `kotoyose.library_sources`**: 取り込み元の記録を保存する PostgreSQL のテーブルです。起動時に `CREATE TABLE IF NOT EXISTS` で作成します。既存のテーブルは変更しません。PostgreSQL を設定していない場合、記録はメモリにだけ保持され、再起動で失われます (Console に警告を表示します)。`2.1.x` へ戻した場合、このテーブルは使われずに残ります。
- **接続先**: Kotoyose が接続するのは `api.github.com`、`codeload.github.com`、`registry.npmjs.org` (いずれも HTTPS・443 番ポート、公開 IP アドレスのみ) です。リダイレクト先も同じ許可規則で検査します。GitHub の token (Secrets の名前で指定) は `api.github.com` にだけ送ります。`git` / `npm` / `node` は実行せず、取得した内容も実行しません。npm は registry から tarball を取得するだけで、install script の実行も依存パッケージの導入もしません。
- **自動更新はしない**: 更新の有無は Console の `Check` / `Check all for updates` を押したときにだけ確認します。タイマーによる定期確認も自動適用もありません。結果 (最新 / 更新あり / 版未固定 / 確認失敗) は確認時刻とともに記録に残ります。更新は手動の `Update` で、Library で編集済みの skill がある場合は `Keep` (手元の版を残す) か `Overwrite` を選びます。
- **plugin の MCP は下書き**: marketplace の plugin に含まれる MCP サーバーは設定へ入れず、取り込み元の記録に下書きとして保存します。Console の MCPs にも `Draft` として表示され、警告 (`${VAR}` の置換、runtime が必要なコマンドなど) を確認して `Enable` した時点で初めて MCP になります。どの alias にも接続されません。
- **取り込まないもの**: plugin の commands / agents / hooks / output styles / LSP servers、skill 以外のファイル種別 (リンク・特殊ファイル・UTF-8 でないファイル・大きすぎる/深すぎるファイル) は取り込みません。プレビューに一覧を表示します。

### skill のサイズ上限とバイナリファイル (v2.2 T11A)

- `settings.skill_limits` (`file_bytes` / `skill_bytes`、既定 2 MiB / 16 MiB) で skill のサイズ上限を変えられます。Console の Settings › Limits と `GET` / `PUT /admin/settings/skill-limits` から設定し、Sources・Library・実行時に再起動なしで反映します。範囲外は検証エラー (API は 422) です。
- skill のファイルにバイナリ (画像など) を含められます。Sources は UTF-8 でないファイルをバイナリのまま取り込み、Library は `binary` として一覧し、実行時は元のバイト列で書き出します。`SKILL.md` は UTF-8 テキストが必要です。テキストファイルのハッシュは変わりません。
- Postgres の `library_documents` に `content_bytes bytea` 列を追加します (起動時に自動適用)。
- **大きな skill を Child へ (v2.2 T11B、Child の更新が必要)**: Child が hello で `skill-cache/1` を広告すると、Host は skill をダイジェスト指定で先に送って Child のキャッシュに置き、ターンには `skill_refs` (名前・ダイジェスト・説明) だけを載せます。これで 1 MiB を超える skill とバイナリのファイルが Child でも使えます。送信は 512 KiB ずつの `skill_put` で、Child が全体のダイジェストと構造を検証してから保存します。Child 側の上限は 1 ファイル 64 MiB、1 skill 256 MiB、キャッシュ全体 1 GiB で、使われない項目は 7 日で消えます。更新前の Child と、転送に失敗したターンは従来の `skill_folders` (約 1 MiB まで) か `SKILL.md` の本文だけに戻ります。Child のバイナリは更新が必要です (Child の版番号は変えず、ビルド ID で更新を配ります)。

## 2.1.0 (2026-12-02)

隔離実行の境界をプロンプトにも正しく伝えるようにし、隔離実行の認証は Kotoyose 専用の `config_dir` を標準にしました。Child のローカル画面は Console と同じ部品で作り直しています。Linux 向けには Host のビルド済みバイナリを配布し、Host と Child を musl の静的リンクにしました。設定ファイル名が変わるため、更新前に「破壊的変更」を確認してください。

### 破壊的変更

- **設定ファイル名**: 既定の設定ファイルを `config.v2.yml` から `config.yml` に、暗号化 secret の既定の保存先を `secrets.v2.json` から `secrets.json` に変えました。旧名は読みません。更新時は `config.v2.yml` を `config.yml` に、`secrets.v2.json` を `secrets.json` にリネームし、`KOTOYOSE_CONFIG` や `KOTOYOSE_SECRETS_PATH` で旧名を指定している場合は書き換えてください。設定見本も `config.example.yml` になりました。
- **v1 からの移行の廃止**: `kotoyose-cli migrate-config` を削除しました。v1 の設定を移行する場合は、2.0.x の `kotoyose-cli` で変換してから更新してください。

### 隔離実行

- **Codex のネットワーク**: Linux Host の隔離 turn では Codex 内蔵 sandbox を無効にし、作業ディレクトリの権限とネットワークを `bwrap` に委ねます。
- **実行環境節**: Linux Host の隔離 turn の system prompt に、作業ディレクトリの権限、skill などの読み取り専用マウント、一時領域、ネットワークの扱いを記載します。
- **認証ディレクトリの警告**: 隔離実行のサブスク接続に `config_dir` がない場合、`kotoyose-cli validate` と Console の provider 宣言ページに警告を表示します。

### Child UI

- **Console と部品を共有**: Child UI を ES モジュールに分け、Console と同じ表示部品を使うようにしました。
- **アプリ内の確認**: 切断、終了、未保存ポリシーの破棄を画面内で確認し、未保存の変更があるときは画面移動の前に確認します。
- **設定エディター**: MCP、Local LLM、環境変数、作業ルートを画面から編集できます。
- **Linux のログイン状態**: 公式 CLI の実際のログイン状態を表示します。
- **ブラウザーでの検証**: モックサーバーを使い、Child の 4 画面と未保存時の画面移動を確認する smoke test を追加しました。

### 配布

- **Host のビルド済みバイナリ**: Linux x64 向けの `kotoyose-<版>-linux-x64.tar.gz` と `.sha256` を Release に添付します。サーバー、CLI、設定見本、systemd unit の見本、ライセンスを同梱します。
- **Linux の静的リンク**: Linux 版の Host と Child を musl で静的リンクし、glibc の版に依存せず起動できるようにしました。NSS モジュールによる mDNS の `.local` 名や LDAP / SSSD のユーザー解決には対応しません。接続先には IP アドレスまたは DNS 名を使用してください。
- **公開 workflow の分割**: Release の作成、Windows インストーラーのビルド、Linux パッケージのビルドと添付を別ジョブに分けました。apt によるインストールをジョブごとにまとめ、制限時間を延長しました。

## 2.0.1 (2026-12-02)

Windows の Child インストーラーを修正しました。2.0.0 の Release にはインストーラーが添付されていないため、Windows の Child は 2.0.1 を使ってください。

### Child

- **新規インストール**: インストール先のフォルダがまだ存在しないと、Setup が「ドライブ直下は選べません」と判定して中断していました。新規インストールでも、選んだフォルダにインストールできます。
- **公開物**: Windows インストーラーと Linux 版パッケージ (それぞれ SHA-256 付き) を Release に添付します。

## 2.0.0 (2026-12-01)

Host・Child・CLI を単一の Cargo workspace に統合し、**Pure Rust** で作り直しました。Python ランタイムと同梱 Python は不要になり、管理コンソールも共通部品で全面的に作り直しています。prompt と skill を Kotoyose で管理できる **Library**、MCP の **Secrets 参照と接続状態の確認** を追加しました。

### Pure Rust への移行

- **単一 workspace**: `kotoyose-server`・`kotoyose-cli`・`kotoyose-child-app`・`kotoyose-runtime`・`kotoyose-storage`・`kotoyose-protocol`・`kotoyose-domain` を 1 つの Cargo workspace にまとめました。TLS は `rustls` を使い、OpenSSL に依存しません。
- **driver と保存**: Claude / Codex / ACP / OpenAI 互換の driver、PostgreSQL、会話の取り込みを Rust に移しました。
- **quota**: Claude / Codex / Grok Build / Antigravity の quota probe を Host と Child の両方で Rust 実装にしました。Cursor は status probe に対応します。
- **Host の ACP**: Host で使う ACP CLI の起動コマンドを provider 宣言から組み立てるようにしました (Cursor は `agent acp`、Grok は宣言の引数)。

### 管理コンソール

- **作り直し**: `assets/console/` から埋め込むネイティブ Console を `/admin/ui` で提供します。共通部品 (`js/core`・`js/components`・`js/pages/<page>`) と分割 CSS で全ページを作り直し、見出し・カード・空表示・削除確認の見た目と操作を揃えました。
- **未保存の編集の保護**: 編集中のパネルからの移動・戻る・閉じる操作の前に確認を出します。`window.confirm` は使いません。
- **Aliases**: 入力を選択式とセクションに整理し、prompt / skill / MCP の参照順を保持して並べ替えられるようにしました。

### Library (prompt・skill・MCP)

- **管理型とリンク型**: prompt と skill は、本文を Kotoyose が保存する管理型 (PostgreSQL の `kotoyose.library_documents`) を既定とし、外部ファイルを正本にするものは `path` を残すリンク型にできます。Console から本文と skill のファイル (`references/` など) を編集でき、リンク型は管理型へ取り込めます。
- **skill の渡し方**: alias の `skills_mode` で選びます。`index` (既定) は skill を Kotoyose のデータ領域へ読み取り専用で展開し、名前・説明・`SKILL.md` の場所だけを渡します。`inline` は `SKILL.md` の本文を渡します。v1 から移行した alias は `inline` です。
- **MCP の Secrets 参照**: headers / env の値に `secret:NAME`、header には `Bearer secret:NAME` の形でも Secrets を参照できます。実行時に解決し、出力からは除去します。
- **MCP の管理**: 一覧で接続状態 (Connected / Auth error / Unreachable / Error) を確認できます。保存前の定義での接続確認、名前変更 (参照している alias も更新)、選択したキーの Secrets への移行に対応しました。

### Child

- **Pure Rust の子機**: `kotoyose-child-app` 2.0.0 は Windows / Linux のネイティブエージェントです。Windows インストーラーは 14 MB で Python を同梱しません。mTLS WebSocket (`:8443`)、`app-update/1`、turn / status / quota / 会話収集に対応します。
- **provider の管理**: 公式インストーラーを既定とし、固定版のバイナリやカスタムパスも選べます。未使用の固定版バイナリは画面から削除できます。v1 の SDK パッケージ管理・自動修復の画面は削除しました。
- **skill の展開**: 対応する Child には skill のツリーを送り、Child 側で展開します。

### セキュリティと実行時の保護

- **隔離実行**: Linux の `bwrap` (`--unshare-all --share-net --cap-drop ALL`) で、Host の secret を含まない読み取り専用の bind だけを公開します。Codex 公式インストーラーの実行ファイルにも対応しました。
- **権限**: `Surface::Full` の明示的な認可と Child 側の unrestricted 承認を検査します。client の `workspace_roots` はリクエストで指定された `cwd` だけを制限します (v1 と同じ)。
- **秘密値の保護**: `/admin/settings` と `/admin/config` をマスクし、`output_guard` で出力中の secret を除去します。`/admin/browse` と `/admin/imports/run` は allowed-roots を強制します。
- **データ方針**: Host で `no_training` 以外の接続は、workspace・MCP・skill・個別承認を外して `surface: read` に固定します。

### 移行と検証

- **設定の移行**: `kotoyose-cli migrate-config config.yml --out config.v2.yml` で v1 の設定を移行し、`kotoyose-cli validate --config config.v2.yml` で検証します。
- **検証手順**: `cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`、`node --test tests/*.mjs 'assets/console/js/**/*.test.mjs'`。稼働中の Host に対する E2E スモーク (`tests/smoke/e2e-v2.mjs`) を追加しました。
- **API の範囲**: 現行のルーターは `/v1/executions` と `/v1/capabilities` を公開しません。

### 既知の制限

- **ネットワーク**: `place: isolated` はネットワークを Host と共有します。v1 の宛先制限 (egress relay) は 2.0 にありません。通信の制限が必要な場合は別途用意してください。
- **skill の index 方式**: エージェントが作業ディレクトリの外 (skill の展開先) を読む必要があります。作業ディレクトリ外の読み取りを禁じるプロンプトを持つ alias は `inline` にしてください。
- **隔離実行の認証**: 利用者の普段の CLI のホームは sandbox に見せません。隔離用の接続には Kotoyose 専用の `config_dir` を指定し、公式 CLI でログインしてください。

## v1 の履歴

以下は当時の実装と配布形態の記録です。
v2 の手順は [利用ガイド](docs/usage-guide.md) を参照してください。

## 1.5.1 (2026-11-29)

Chat 画面 (`#/chat`) の操作性・ビジュアルを改善しました。

### Chat UI の使い勝手・ダークテーマ改善

- **ダークスクロールバー対応**: コンソール全体の `:root` に `color-scheme: dark` とダークテーマ用スクロールバースタイルを追加し、Chat／Markdown 内の未定義トークン (`--bg`) を `--page` へ修正しました。
- **モデル選択・Options・`+` 添付をコンポーザー欄へ集約**: モデル／コンボ選択と `Options`（`cwd` / `reasoning_effort`）を下部の角丸コンポーザーボックス内へ移設し、添付ボタンをコンパクトな `+` ボタンへ変更しました。上部ヘッダーはタイトル・Rename・Executions リンクのみに整理しています。
- **会話リストのスクロール位置保持**: 左ペインで会話を選択・切り替えても一覧のスクロール位置や追加読み込み済み件数がリセットされないように修正しました。

## 1.5.0 (2026-11-29)

管理コンソールに軽量・ゼロ依存の **Chat 画面 (`#/chat`)** を追加し、外部フロントエンド向けに従来の `/v1/chat/completions` と組み合わせて使える **会話一覧 API (`GET /v1/sessions`)** を追加しました。あわせて未利用の旧 `/playground` を整理・削除しています。

### 管理コンソール Chat 画面 (`#/chat`) と `/admin/chat/*`

- **独立 Chat ページ & `Executions` 連携**: サイドバー上部に **Chat** を追加し、左にサーバー検索付き会話リスト、右にマルチターン会話＋コンポーザーを配置しました。`Executions` のセッション詳細からも **Open in Chat** でそのまま開けます。
- **ストリーミング Markdown・ツール活動ログ・インライン承認**:
  - ゼロ依存・DOM 生成（`innerHTML` 不使用）の軽量 Markdown レンダラー（見出し・リスト・引用・表・コピーボタン付きコードブロック・安全な `http(s)` リンク）を搭載。
  - `POST /admin/chat/completions` / `POST /admin/chat/approvals/{request_id}` を追加し、`/v1/chat/completions` と同一の実行経路・SSE イベント (`X-Kotoyose-Events: 1`, `X-Kotoyose-Approvals: 1`) でツール実行タイムライン・インライン **Allow once / Reject once** 承認・途中キャンセル (**Stop**) に対応しました。
- **実行オプション・添付・別モデル引き継ぎ (Fork)**:
  - `cwd`（ホストはディレクトリピッカー、子機は許可ルートワンクリック選択）・`reasoning_effort` 指定に対応。
  - 画像添付（`image_url`、非対応ドライバ選択時は事前警告）とテキスト／コードファイル添付（全モデル・子機対応）、および日本語 IME 誤送信防止に対応。
  - 取り込み履歴 (`import:...`) やモデル切替時は既存の `handoff-preview` / `continue` 経由でそのまま **Fork & Send** できます。

### 外部フロントエンド向け API (`GET /v1/sessions`) と旧 `/playground` 削除

- **`GET /v1/sessions`**: API キー認証で呼び出し元キー自身が作成した会話一覧（検索 `q`・ページング対応）を取得できるようにし、`GET /v1/sessions/{conversation_key}` にもタイトル情報を付与しました。
- **旧 `/playground` 削除**: 単発専用だった `routes/playground.py` と関連テストを削除しました。

## 1.4.5 (2026-11-28)

Cursor CLI (`2026.11.22`) の未ログイン状態が誤って「ログイン済み」と判定される問題と、Windows 子機の汎用 ACP 環境変数を修正しました。

### Cursor ログイン状態判定 & Windows ACP 環境変数の修正

- **Cursor `status --format json` の厳密判定**: Cursor CLI は未ログインでも終了コード `0` で `{"status": "unauthenticated", "isAuthenticated": false}` を返すため、`kotoyose.provider-data/1` 宣言では `isAuthenticated === true` を要求するように修正しました（組み込み `cursor` プロファイルにも `signed_out_pattern` を追加）。これにより、子機 UI とホストプローブで未ログインを正しく `Not signed in` として検知し、サインインを促せるようになります。
- **Windows 汎用 `unrestricted` ACP 環境変数の統一**: `acp_data_env` でも `data_env` と同様に `HOME` / `USERPROFILE` / `LOCALAPPDATA` を OS アカウントフォルダから明示設定するように修正しました。
- **ACP 失敗時の診断ログ**: `acp.turn_failed` に JSON-RPC エラーコードと短縮メッセージを記録するようにしました。

## 1.4.4 (2026-11-28)

`kotoyose.provider-data/1` 経由の Cursor (`cursor-cli`) が ACP セッション開始時に `401 authentication_failed` になる不具合を修正しました。

### Cursor ACP 認証ハンドシェイク修正

- **`acp.home_auth_methods` サポート**: `kotoyose.provider-data/1` の `acp` オブジェクトに `home_auth_methods`（`["cursor_login"]`）を追加し、ACP セッション初期化時に `authenticate(methodId="cursor_login")` を実行すると同時に `NO_OPEN_BROWSER=1` を適用するようにしました。
- **同梱プリセット更新**: `cursor-cli.json` に `"home_auth_methods": ["cursor_login"]` を追加しました。

## 1.4.3 (2026-11-28)

Windows x64 子機で **Antigravity (`v1.5.18`)** と **Cursor (`v2026.11.22-e9042b2`)** を Grok Build と同様に導入・承認・実行できるようにしました。

### Windows x64 での Antigravity & Cursor 対応

- **`zip` バンドル展開 & `entrypoint_args` 対応**: `kotoyose.provider-data/1` に `format: "zip"` と `entrypoint_args` を追加し、展開前 SHA-256 検証・パス脱出／symlink 拒否・展開後の実行ファイルおよび引数ファイル（例: Cursor の `node.exe` + `index.js`）のハッシュ検証を実装しました。
- **Windows `unrestricted` 承認の一般化**: Grok Build 専用だった Windows `unrestricted` 制約を汎用 `cli.acp` 宣言へ広げ、同じ 60 秒確認・明示チェック・ホスト側 `allow.full: true` ガードで他製品も安全に承認できるようにしました。子機 UI の確認文言も製品名を表示するように改善しています。
- **同梱プリセット更新**:
  - **Antigravity (`agy-cli.json`)**: `v1.5.18` へ更新し、`linux-x64` (`tar.gz`) に加えて `windows-x64` (`raw` `agy.exe`) を追加。
  - **Cursor (`cursor-cli.json`)**: `v2026.11.22-e9042b2` へ更新し、`linux-x64` (`tar.gz`) に加えて `windows-x64` (`zip` `dist-package` / `node.exe` + `index.js`) を追加。
- **Host フォームビルダー拡張**: `zip` 形式と `entrypoint_args`、`windows-x64` 用 `unrestricted_argv` の往復編集に対応しました。

## 1.4.2 (2026-11-28)

子機向けのオプション CLI プロバイダー管理をワンクリック配信・Web UI フォームビルダー・全製品共通のバージョン更新（SHA-256 自動計算）へ刷新し、Grok Build に加えて Antigravity / Cursor の同梱プリセットと `tar.gz` 展開に対応しました。あわせて子機の不要なブラウザー自動起動の抑止と承認画面の UI を改善しています。

### オプション CLI プロバイダー管理の刷新（Host & `provider-data/1`）

- **同梱プリセット 3 種をワンクリック配信**: Grok Build (`linux-x64` / `windows-x64`)、Antigravity (`agy-cli`, `linux-x64`)、Cursor (`cursor-cli`, `linux-x64`) をパッケージに同梱し、管理コンソールの **Providers → Optional CLI providers for children** からワンクリックで子機へ配信・更新・削除できるようにしました (`GET /admin/provider-declarations` `bundled`、`POST /admin/provider-declarations/bundled/{provider}`)。
- **Web UI フォームビルダー & JSON エディタ**: 生の JSON ファイルアップロードだけでなく、複数テンプレート選択・2 列フォーム入力（`tar.gz` レイアウトやドライバに応じた条件付き表示）・同期 JSON エディタ・`.json` インポートをダークテーマ統一 UI で提供します。
- **全製品共通の `Bump version`（SHA-256 自動計算）**: 各プロバイダー行の **Bump version** から新バージョンを指定すると、宣言済みの公式 `download_hosts` から各 OS の成果物を安全取得して SHA-256 を自動計算し、検証済み JSON をプレビューまたは即時反映できます (`POST /admin/provider-declarations/{provider}/bump-version`)。
- **`tar.gz` アーカイブ展開対応**: `kotoyose.provider-data/1` で単一ファイル抽出 (`member`) とディレクトリバンドル (`directory` + `entrypoint`) の両方を上限・パス検証・展開後ハッシュ検証付きでサポートしました。

### 子機アプリのブラウザー自動起動抑止と Providers UI 改善

- **バックグラウンド重複起動の静音化 & オープン理由ログ**: `kotoyose-child-background.exe` が `--open-settings` なしで重複起動された場合は既存プロセスにブラウザーを開かせず静かに終了するようにし、設定画面を開いた理由を `child.log` (`settings opened (...)`) へ記録するようにしました。
- **子機 Providers UI 修正**: `Review unrestricted approval` の警告・確認チェック・承認／キャンセルボタンを専用の縦組みパネルに整理してエラー時の固まりを修正し、現在 OS 非対応の宣言（Windows 上の Linux 専用プリセット等）は空カードではなく `Not available on this child` へ分類するようにしました。各宣言カードには 4 段階の手順ガイドを表示します。

## 1.4.1 (2026-11-27)

1.4.0 の実機運用で判明した Windows 子機の更新・インストーラー互換性の修正に加え、Codex の圧縮済み履歴 (`.jsonl.zst`) の取り込み、管理コンソールの会話タイトル表示・手動リネーム、サーバー側全件検索に対応しました。

### 会話タイトルの取り込み・自動見出し・手動リネーム

**Executions** 画面で `import:codex:...` などの内部キーではなく、人間が読める会話タイトルを見出しとして表示するようにしました。表示は **手動リネーム ＞ ツール固有のネイティブタイトル ＞ 先頭ユーザープロンプト 1 行目** の優先順で決まり、すでに DB にある過去のライブ・取り込みセッションにも再インポートなしで反映されます。

- **ネイティブタイトル取り込み**: Claude (`custom-title` / `ai-title` / `summary`)、Codex (`~/.codex/session_index.jsonl` の `thread_name`)、Cursor (`store.db` の `meta.name`、汎用名 `"New Agent"` 等は除外)、Grok (`summary.json` の `generated_title`) から抽出し、秘匿化処理を通して `metadata.session_title` へ保存します。
- **手動リネーム**: 管理コンソールの **Executions** 詳細画面から **Rename** で任意のタイトルを設定・リセットできます (`PUT /admin/sessions/title`、`kotoyose.session_titles` テーブル)。

### Codex `.jsonl.zst` 圧縮ロールアウト対応と Executions 全件検索

- **Codex `.jsonl.zst` 対応**: `~/.codex/sessions/**/*.jsonl.zst` を `zstandard`（256 MiB 展開上限ガード付きストリーミング解凍）でそのまま取り込めるようにしました。Windows 子機ランタイムにも `zstandard` wheel を同梱します。
- **Executions 全件検索と Load more**: `GET /admin/sessions` にサーバー側検索 `q`（タイトル・会話キー・モデル・プロバイダ・`source_machine`・`origin_hint`・先頭プロンプトを横断検索）を追加し、画面側も先頭 100 件固定のクライアント絞り込みからサーバー側全件検索＋ **Load more** ページネーションへ刷新しました。

### Windows 子機インストーラー・アプリ内更新・子機 Web UI の改善

- **子機 Web UI にセッション収集設定を追加**: **Workspace → Session history collection** から、収集許可ソース (`claude` / `codex` / `antigravity` / `cursor` / `grok`) と `Origin label` (`personal` / `work`) を `policy.json` を直接編集せずに設定できるようにしました。
- **Windows Setup の `ExecWait` フォールバック**: 企業 PC の EDR / ポリシー等で `nsExec` が起動失敗または `0xC0000005` 等の負の NTSTATUS を返した場合に、NSIS 組み込みの `ExecWait` へ自動フォールバックし、必要に応じて `autostart` もレジストリ直接登録へフォールバックするようにしました。あわせて `%LOCALAPPDATA%\kotoyose-child\logs\setup.log` へ進行ログを記録します。
- **Windows アプリ内更新のステージング先改善**: `%LOCALAPPDATA%` 配下での一時 `.exe` 実行が制限される環境でもワンクリック更新できるよう、更新インストーラーを現在のインストール先ルートへ優先配置し、失敗時は `child.log` へ診断理由を記録します。
- **`session_collect` エラーフレーム修正**: 子機が busy またはフレーム検証失敗時に正しい `session_collect_error` 形式で返すよう修正しました。

## 1.4.0 (2026-11-27)

**どのモデルでも、どの環境でも会話を途切れさせない**ための基盤として、ローカル CLI の会話履歴取り込み、別モデルへの会話引き継ぎ (Fork)、子機からのマルチマシン収集、および読み取り専用 Export API を追加しました。

### ローカル会話履歴の取り込み (5 プロバイダ対応)

Kotoyose を経由せずにローカル CLI で行った過去の会話を、`kotoyose.interactions` へ統一形式で冪等に取り込めます。`kotoyose import-sessions` CLI (`--dry-run` 対応) と管理コンソールの **Imports** 画面のどちらからでも実行できます。

| ソース | 既定の探索先 | 主な正規化・保護 |
|---|---|---|
| `claude` | `~/.claude/projects/**/*.jsonl` | `thinking`・ツール生ダンプ・`isMeta`・ハーネス注入行を除外 |
| `codex` | `~/.codex/sessions/**/*.jsonl` | `reasoning`・ツール生ログ・前置きを除外、子スレッドに `is_subagent` を付与 |
| `antigravity` | `~/.gemini/antigravity-cli/brain/*/.system_generated/logs/transcript.jsonl` | `thinking` を除外しユーザー発言とモデル応答を抽出 |
| `cursor` | `~/.cursor/chats/*/*/store.db` | SQLite を読み取り専用で走査、`reasoning`・ツール生ログを除外 |
| `grok` | `~/.grok/sessions/*/*/chat_history.jsonl` | `reasoning`・ツール出力を除外し、`summary.json` / `usage.json` から時刻とトークンを補完 |

取り込み時には認証情報（API キー、Bearer トークン、PEM 秘密鍵ブロック等）を `[REDACTED]` へ置換し、64 KiB 超の本文を UTF-8 境界で安全に切り詰めます。すでに Kotoyose 経由でライブ記録されているセッションは自動で重複回避し、増分台帳 (`kotoyose.session_import_files`) により変更のないファイルは次回からスキップします。

### 別モデルへの会話引き継ぎ (Cross-Model Continue / Fork)

取り込み履歴や過去のライブ会話を、プロバイダやモデルを切り替えて新しい `fork:` セッションとして継続できます。元のセッションは変更せず、親子関係をメタデータ (`parent_conversation_key`) で保持します。

管理コンソールの **Executions** 詳細画面から送信先モデルを選んでそのまま継続できるほか、Client API (`POST /v1/sessions/continue`、`sessions:continue` スコープ) と管理 API (`POST /admin/sessions/continue`、`POST /admin/sessions/handoff-preview`) を用意しました。業務由来 (`origin_hint=work`) の会話は、`data_policy=no_training` 以外のモデルへ引き継げない fail-closed 保護が働きます。

### Child 端末からのマルチマシン収集

mTLS WebSocket 上の `session-collect/1` により、接続中の Windows / Linux 子機から過去の会話履歴をホストへ収集できます。子機の `policy.json` で `session_import_sources` を明示許可した場合のみ動作し（既定は無効）、資格情報の除去と `thinking` 除外は**子機側で送信前に完了**します。

管理コンソールの **Imports** 画面（**Remote Machines (Children)**）から端末ごとに `origin_hint` (`personal` / `work`) を固定でき、子機側とホスト側のどちらかが `work` なら常に `work` を優先します。

### 読み取り専用 Export API と観測面の整理

下流の記憶基盤などから未処理ターンを安全に Pull できるよう、専用スコープ `sessions:export` 付きの `GET /v1/sessions/export` を追加しました。`(completed_at, id)` の決定論的カーソル、ソフト削除行の本文マスク (`deleted: true`)、1 レスポンスあたり `limit <= 100`・2 MiB 上限で有界化しています。

あわせて、`/admin/stats` のトークン・リクエスト統計は既定でインポート行を除外（`include_imported=true` で包含可）し、委譲・サブエージェントの内部ログ (`delegate:` / `is_subagent`) も一覧・Export・**Executions** 画面の既定表示から隠せるようにしました（画面トグルおよび `include_subagents=true` で閲覧可）。

## 1.3.3 (2026-11-26)

- 設定画面からの更新で、受け取った割合・検証・作業の終わり待ち・インストールを順に表示する。アプリがインストールのために終了するときは、古いタブに、設定画面が別のウィンドウで開き直すことを表示する。
- Windows と Linux の子アプリを更新すると、前の版に入っていて子機の方針で許可された provider を起動時に自動で再インストールするようにした。進捗と結果は **Providers** に表示され、失敗した provider は **Repair** から再試行できる。

## 1.3.2 (2026-11-26)

- Windows のセットアップとアンインストーラーが子機の実行状態を直接確認するようにした。一時フォルダーからの EXE 実行が制限される環境でも、子機が停止済みならインストールやアプリ内更新を続行できる。状態の確認や停止に失敗した場合は、エラーコードやタイムアウトの理由を表示する。

## 1.3.1 (2026-11-26)

- 公開リポジトリの CI を GitHub hosted の runner で動く `public-ci.yml` に分けた。非公開リポジトリの self-hosted runner を使う `ci.yml` は公開しない。
- 公開の手順 (release) が self-hosted runner でも動くように、`jq` と `rsync` に頼らないようにした。
- 遅い runner でも実行 API の試験が時間切れにならないよう、状態を待つ上限を広げた。

## 1.3.0 (2026-11-26)

- 公開の GitHub Release に、Windows のインストーラーに加えて Ubuntu/Linux x64 の tar.gz と SHA-256 も添付する。
- Ubuntu/Linux x64 の子機を tar.gz からユーザー単位で導入できるようにした。端末からの起動と systemd ユーザーサービスに対応し、更新時は直前の版を残す。
- Windows と Linux のパッケージ版の子機を **Settings** から更新できるようにした。ホストが同じプラットフォームの成果物を相互ピン留め済みのリンクで配信し、子機は実行中と待機中の仕事が終わってから適用する。

- 子機の **Restart** は、更新を保留した場合か、インストール済みのビルドへの切り替えが必要な場合に表示する。更新後は子機が再接続し、設定画面を開く。

- Windows の child の Claude と Codex にも元の SKILL.md で skill を渡し、Claude の alias が道具を絞っていても Skill の道具を残すようにした。
- skill の束で skills/<名前> や plugin 自体が symlink のとき (共有の skill リポジトリへのリンク)、child への skill のフォルダーの配信が断られていたのを直した。
- 子機所有者が許可した名前付きループバック接続を `openai.chat` で使えるようにした。既定は無効。
- Linux の子機 alias が `host:kotoyose` でホストの組み込み委譲を使い、許可したホスト alias へ `list_agents` と `ask_agent` で頼めるようにした。委譲トークンはホストに残り、範囲外、再入、取消、利用枠超過はホストが拒否する。
- child の Codex が、承認済みの MCP (host から中継したものと child に登録したもの) の道具を呼べなかったのを直した (default_tools_approval_mode=approve)。
- Linux の子機 alias で、ホストが公開した stdio MCP をホスト上で起動して中継し、同じ alias の `local:` stdio と並べて使えるようにした。プロセスは子機リンクあたり 2 個までとし、空の作業ディレクトリと制限した環境で動かし、再起動時に残ったプロセスグループを止める。承認画面には引数、cwd、環境変数の名前を出す。
- Linux の子機 alias で `host:` / `local:` MCP 参照を指定し、ホストが公開して子機所有者が版を承認した HTTP MCP を中継できるようにした。
- 固定の Linux x64 Grok Build でセッション専用のネイティブスキル配置を使い、alias にリポジトリスキルの探索設定を追加した。

- ホストと対応する子機で alias のスキルをフォルダーごと配信し、ACP・print CLI からセッション専用の添付ファイルを参照できるようにした。
- ホストの ACP・print CLI と対応する子機のデータ宣言 CLI で、alias のスキル本文を実スキル名付きで毎 turn の入力に前置するようにした。
- ホストと子機の Codex alias で、選択したスキルをセッション内の探索ルートに登録し、毎 turn で呼び出せるようにした。
- 対応する Linux 子機の Claude・Codex alias で、ホストと同じ順のプロンプトと、実スキル名・frontmatter を含む `SKILL.md` を SDK に渡すようにした。
- 子アプリの宣言カードは、有効にしたあと「In use on this child」と止めるボタンを出すようにした。
- Windows のセットアップとアンインストールで、確認後に実行中の Kotoyose Child を終了できるようにした。サイレント実行では自動で終了する。
- Windows の unrestricted の Grok で、シェルの道具が PowerShell や git を見つけられるよう PATH などコマンドに要る環境変数を渡すようにした。
- 子アプリの宣言カードの Use on this child が driver 名を保存して断られていたのを直し、ホストの宣言の欄を Providers の下に移して説明を足した。
- Windows の child で、管理者アカウントのプロファイル (Administrators / SYSTEM が所有者) でも宣言を保存できるようにし、child home 直下のファイルのアクセス権も締め直すようにした。
- Windows の子機ホームが LocalAppData から継承した余分な ACE を子機自身の保護 DACL に置き換え、宣言の保存失敗と次の操作を Providers の同じカードに出すようにした。
- Windows x64 child の Grok Build に、子機での明示的な `unrestricted` 承認、公式 EXE の導入、ローカルログインを追加した。
- Grok の MCP の確認で、session id が付く前に届く空の一覧 (Grok 1.0.89 の実際の順序) を受け入れるようにした。
- Linux の子アプリ (Rust) が hello で `provider-data-mcp/1` を通知していなかったため、Grok の MCP turn がホストで断られていたのを直した。
- Linux child の Grok Build で、子機所有者が MCP を承認し、書き込み alias が Workspace の登録名を指定した場合に MCP を使えるようにした。
- 子機のエージェント alias は Client の `places` に `child` または `child:<名前>` が必要になった。従来 `host` で利用していた Client は該当する値を追加する。
- child の Grok で、Ubuntu の既定 (user private group と umask 002) で作られた 775 の `~/.grok` を受け入れるようにした。
- Linux child の Grok Build で、子機所有者と alias が明示的に許可した場合に限り、作業フォルダー内の書き込みとネットワークを使わないコマンド実行に対応した。
- ホストコンソールに子機の作業フォルダーと Codex sandbox 上限を表示し、alias の cwd 許可ルートや sandbox 要求が子機の方針と合わない場合に警告するようにした。
- ホストコンソールで子機の切断を最後の heartbeat からの経過時間付きで表示し、初回接続待ち、登録取り消し、アダプター未有効、ログイン状態と区別するようにした。
- 子アプリのプロバイダーカードに Install・Repair と操作結果を表示し、Windows セットアップの修復ログを `logs\repair.log` に保存するようにした。
- 保存済みのデータ宣言が無効な場合は起動時に依存する alias だけを外し、宣言の検証理由と除外内容をコンソールに表示するようにした。
- child の Grok Build の読み取りを Grok の `read-only` sandbox で守るようにし、ACP client が agent の内部応答 (文字列 id) で turn を失敗させないようにした。
- Linux x64 child で Grok Build の固定配布物を宣言から導入し、ローカルのデバイスログインで読み取り専用の ACP alias を使えるようにした。
- データ宣言 `kotoyose.provider-data/1` をホストから子機へ配信し、子機の所有者が承認した宣言だけを既存の CLI 実行経路で使えるようにした。
- 子機の Providers、インストーラーの依存関係と修復、ログインと状態確認、ホストの CLI 接続案内を組み込みプロバイダー宣言から生成するようにした。
- 子アプリの接続状態と詳細をサイドバー下部に移し、有効なプロバイダーのログイン状態を残量共有の設定にかかわらずホストに表示するようにした。
- Claude / Codex の子機 turn を、プロバイダー宣言に基づく共通の設定投影と起動経路に移した。
- 子アプリの設定を Home、Providers、Workspace、Settings に再編し、Claude / Codex のローカルログインと Codex sandbox 上限の設定を追加した。
- 子アプリのローカルログインにキャンセルと認証コードの再入力を追加した。リンクが停止した場合は Home の登録フォームの上に理由を表示する。
- `codex.app-server` の child alias で、子のローカルログインを使った Codex のチャットを実行できるようにした。
- Windows child のセットアップと設定画面を英語化し、インストール先の選択と、Components からの Claude / Codex パッケージ管理を追加した。版の更新では前の版の provider を新しいピンから入れ直し、届かない場合は Repair に残す。
- Windows 向けに、トレイ起動とサインイン時の自動起動を設定し、実行部品を公式 PyPI から取得するユーザー単位のインストーラーを追加した。
- Rust 版 child の設定画面をホストコンソールに揃え、英語のログ、ダブルクリックでの起動と初回登録、`ui` プレビュー、同梱 Python の自動検出に対応した。
- Windows の Rust 版 child にタスクトレイ、登録・方針・ログを扱うローカル設定画面、サインイン時の自動起動を追加した。
- Rust 版の child Link app が host との接続を常時維持し、turn・ログイン・残量確認を受けたときに Python Runner を起動するようにした。
- child の `policy.json` に、エクスプローラーからコピーした Windows の path をエスケープせずに貼れるようにした (`\t` などが別の文字に化けない)。
- `openai.chat` で、Bearer 認証の OpenAI 互換 endpoint に同期・SSE のテキストチャットを送れるようにした。
- `kotoyose-acp` が会話履歴をローカルに保存し、ACP の `session/load` と `session/list` で再開・一覧表示できるようにした。
- Linux child の公式 CLI に console からログインでき、接続中の child から subscription の残量を取得できるようにしました。
- `approval: client` を設定した Claude Agent SDK と `cli.acp` のチャットで、ツールの許可要求に ACP クライアントから回答できるようにしました。
- Windows の child で、Claude SDK の turn を Job Object で止め、ログオン時の task から `kotoyose-child` を起動できるようにした。task は XML で登録し、実行時間の上限は無く、バッテリーでも動く。
- 委譲中の子の進捗を、親チャットの SSE (`X-Kotoyose-Events: 1`) と隔離実行の `delegation_progress` に出す。ホストのチャットと API キーでは `start_agent` / `agent_status` / `cancel_agent` で非同期に頼める。
- チャットの `service_tier: priority` で、対応する alias の Fast をその turn だけ選べるようにした。`/v1/models` と `kotoyose-acp` にも出した。
- child を `kotoyose-child enroll` / `run` で host に相互 pin で登録し、hello と heartbeat と revoke をコンソールから見られるようにした。
- `on: child:<名前>` の alias で、登録済みの child に chat の turn を流し、cwd と adapter と MCP の名は child の方針で狭めるようにした。

## 1.2.0 (2026-11-22)

- SDK の新しい runtime session には、それまでの会話を先頭に付けて渡すようにした。
- チャットの `reasoning_effort` で、対応する alias の effort をその turn だけ上書きできるようにした。`/v1/models` と `kotoyose-acp` にも、その alias が対応する effort を出した。
- 組み込み MCP の `list_agents` と `ask_agent` で、許可された別の alias にチャットを委譲できるようにした。
- 隔離された Claude / Codex の実行から、同じワークスペースを読み取り専用で開く alias に委譲できるようにした。
- alias の `delegable: false` で、その alias を委譲の先から外せるようにした。
- 委譲の取扱説明書の skill `kotoyose-delegation` を追加した。
- Kotoyose の alias を ACP クライアントから選べる `kotoyose-acp` コマンドを追加した。
- `X-Kotoyose-Events: 1` を指定したチャット SSE にツールイベントを追加した。
- `kotoyose-acp` は API キーを持ち主だけが読めるファイル (`KOTOYOSE_API_KEY_FILE`) から読める。
- 使える effort を起動時と以後 4 時間ごとに取得し、再起動のあとも `/v1/models` と `kotoyose-acp` に出す。

### Removed

- `agent_refs` / `agents` / `agent_definitions` を削除した。別 alias への委譲は `mcp_refs: [kotoyose]` と `delegates` を使う。Claude の Task / Agent ツールは常に無効。

## 1.1.0 (2026-11-21)

- コンソールから Antigravity CLI 1.5.13、Cursor Agent 2026.11.19-f005e9d、Grok Build 1.0.89 の公式配布物を固定ハッシュで検証して導入できるようにした (Linux x86_64)。
- Claude Code は Claude Agent SDK の同梱 CLI を既定で使い、ログインと接続プローブでも同じ実行ファイルを使用する。
- agy、Cursor CLI、Grok Build を明示的な `cli.acp` route で実行できるようにした。専用ログイン home と既存の jail・egress 設定を共用する。
- ACP のホストチャットで会話セッションの再利用と再開、MCP の受け渡し、tool call と許可判定のイベント、取消に対応した。
- ACP の turn の使用量を記録する。Grok Build は拡張の欄から token 数と費用も読む (Cursor の ACP は使用量を返さない)。

### Removed

- `antigravity.agy` ドライバーを削除した。agy は `cli.acp` で実行する。

## 1.0.1 (2026-11-21)

- Grok Build を公式配布の実行ファイルから直接導入するようにした (sha256 を固定して照合、node 不要)。
- 導入時に node を PATH から探すよう修正。
- CI の安定化。

## 1.0.0 (2026-11-21)

- Claude、Codex、Cursor、Antigravity、Grok Build の公式 CLI または SDK に対応。
- alias ごとにプロンプト、スキル、MCP、ツール、実行場所を構成。jail では外向き通信を許可リストで制限する。
- 接続ごとにデータ利用方針を宣言し、必要な場合は同意を求める。対応する接続では利用枠を取得できる。
- コンソールで接続、モデル、alias、利用枠を管理し、対応 CLI をバージョン固定と整合性検証付きで導入できる。
- OpenAI 互換チャット API と、タスクオーケストレーター向けの実行 API v1 を提供する。
