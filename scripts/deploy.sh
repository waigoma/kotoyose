#!/usr/bin/env bash
#
# scripts/deploy.sh
#
# git pull → 依存の再同期 (必要時のみ) → サービス再起動。
#
#   ./scripts/deploy.sh            差分があるときだけ再起動する
#   ./scripts/deploy.sh --force    差分がなくても再起動する
#   ./scripts/deploy.sh --dry-run  実行せず、行う工程だけを表示する
#
# 依存同期は uv を使う。実機の .venv は uv が作ったもの (.venv/pyvenv.cfg に
# uv のバージョンが記録されている) で pip が入っていない。2026-08-25、
# claude-agent-sdk 0.2.144 への更新がこの工程で
# "No module named pip" のまま止まり、依存も再起動も行われなかった。
# uv が無い環境のために pip へ落ちる道は残してある。
# unit の ExecStart が .venv/bin/uvicorn を直接指すため、同期先は必ず .venv。

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SERVICE_UNIT="harness.service"

# 再起動後の生存確認。unit の ExecStart が --port 8000 を直に指すため既定も 8000。
# 試験から差し替えられるよう環境変数で上書きできる。
HEALTH_TIMEOUT="${KOTOYOSE_HEALTH_TIMEOUT:-40}"
HEALTH_PORT="${KOTOYOSE_HEALTH_PORT:-8000}"

# 変更ファイル一覧から実行すべき工程を決める。
# 副作用を持たない純関数として切り出してあり、scripts/tests/deploy.test.sh が
# これだけを source して検証する。
plan_steps() {
  local changed="$1"
  local force="${2:-0}"

  if [[ -z "$changed" && "$force" != "1" ]]; then
    echo "no-change"
    return
  fi

  if grep -qE '^(pyproject\.toml|uv\.lock)$' <<<"$changed"; then
    echo "sync-deps"
  fi
  echo "restart"
}

# ── 前回配備した地点 ────────────────────────────────────────────────────
#
# 差分を「pull の前後」で測ると、pull が持ち込んだ分しか見えない。すでに手元で
# pull 済みだったり、upstream より先へ進んでいたりすると git pull は
# 「Already up to date」と答え、未反映でも変更なしと判定される。
# 2026-08-26、PR をマージした後に手で git pull していたため deploy が no-change を
# 返し、古いコードと古い SDK のまま素通りしかけた。
#
# 代わりに「前回配備した SHA から HEAD まで」で測る。pull で降りてきた分も、
# 手元で積んだ分も、同じ物差しで拾える。
#
# 記録はリポジトリの外に置く — main() は未コミットの変更があると中止するため、
# 作業ツリーに未追跡のファイルを増やしたくない。
deployed_sha_file() {
  echo "${XDG_STATE_HOME:-$HOME/.local/state}/agent-harness-server/deployed-sha"
}

read_deployed_sha() {
  local f
  f="$(deployed_sha_file)"
  [[ -r "$f" ]] || return 0
  tr -d '[:space:]' < "$f"
}

record_deployed_sha() {
  local f
  f="$(deployed_sha_file)"
  mkdir -p "$(dirname "$f")"
  printf '%s\n' "$1" > "$f"
}

# 差分の基点を決める。副作用を持たない純関数。
#   $1 = 記録されている SHA (無ければ空)
#   $2 = その SHA が今の履歴に届くか (1/0)
#
# 記録が無い (初回) か届かない (履歴を作り直した) ときは "unknown" を返す。
# 呼び手はそれを「全ファイルが変わった」とみなす。sync-deps は再実行しても
# 安全なので、判らないときは多めに流す方へ倒す。
resolve_base() {
  local recorded="$1" reachable="$2"
  if [[ -z "$recorded" || "$reachable" != "1" ]]; then
    echo "unknown"
  else
    echo "$recorded"
  fi
}

# ── 稼働中のセッション ──────────────────────────────────────────────────
#
# 数え先は /health の active_sessions。DB ではなく HTTP を引くのは、Kotoyose の
# セッションが原則プロセス内キャッシュで、DB には会話履歴しか無いためである。
#
# 答えられないときは "unknown" を返し、判断は呼び出し側へ委ねる。
count_active_sessions() {
  local out
  out="$(curl -fsS --max-time 5 "$(health_url)" 2>/dev/null)" || { echo "unknown"; return 0; }
  out="$(sed -n 's/.*"active_sessions"[[:space:]]*:[[:space:]]*\([0-9]\{1,\}\).*/\1/p' <<<"$out")"
  [[ "$out" =~ ^[0-9]+$ ]] || { echo "unknown"; return 0; }
  echo "$out"
}

# 稼働中のセッションを見て、配備を続けてよいかを決める。
# 副作用を持たない純関数として切り出してあり、試験がこれだけを source して検証する。
#
# task-hub と違い block はしない。Kotoyose の active_sessions は「実行中の turn」では
# なく「TTL 内で保持している会話」の数で、待っても TTL (既定 30 分) が切れるまで
# 減らない。ここで止めると --force が常態化し、門が読まれなくなる。
# また Postgres を設定していれば会話は再起動を跨いで継続する。
guard_active_sessions() {
  local count="$1" force="${2:-0}"
  if [[ "$force" == "1" || "$count" == "unknown" ]]; then
    echo "ok"
    return 0
  fi
  if [[ "$count" -gt 0 ]]; then
    echo "warn"
    return 0
  fi
  echo "ok"
}

health_url() {
  echo "http://127.0.0.1:${HEALTH_PORT}/health"
}

# 再起動の直後、uvicorn が app を読み込むまで数秒かかる。unit は Type=simple の
# ため systemctl はプロセスを起こした時点で戻り、まだ一つも応答できない状態で
# 「成功」になる。--no-block を避けたのと同じ懸念が、systemd のジョブ完了までしか
# 届いていなかった。応答できるところまで延ばす。
wait_until_healthy() {
  local url i code
  url="$(health_url)"
  for ((i = 1; i <= HEALTH_TIMEOUT; i++)); do
    code="$(curl -s -o /dev/null -w '%{http_code}' "$url" || true)"
    if [[ "$code" == "200" ]]; then
      echo "    health 200 (${i}s)"
      return 0
    fi
    sleep 1
  done
  echo "${HEALTH_TIMEOUT} 秒待っても health が 200 を返しませんでした (最後の応答: ${code:-なし})。" >&2
  return 1
}

# 1 工程を実行する。失敗したら 1 を返す。
#
# set -e はコマンド自身の終了コードでスクリプトを抜けるため、そのままでは
# systemctl の 5 などが外へ漏れ、「1 = 実行時失敗」という約束が破れる。
# ここで 1 に揃える。
run_step() {
  local step="$1"
  case "$step" in
    no-change) echo "変更はありません。再起動しません。" ;;
    sync-deps) if command -v uv >/dev/null 2>&1; then
                 echo "==> uv pip install -e . (.venv へ)"
                 VIRTUAL_ENV="$REPO_ROOT/.venv" uv pip install -e "$REPO_ROOT" || return 1
               elif "$REPO_ROOT/.venv/bin/python" -m pip --version >/dev/null 2>&1; then
                 echo "==> pip install -e ."
                 "$REPO_ROOT/.venv/bin/python" -m pip install -e . || return 1
               else
                 echo "依存を同期できません: uv も .venv の pip も見つかりません" >&2
                 return 1
               fi ;;
    restart)   echo "==> restart $SERVICE_UNIT"
               # --no-block にしない: ジョブ投入だけで返ると、再起動後に
               # サービスが起動失敗しても終了コード 0 になり、UI が偽の成功を
               # 表示する。巻き添えは deploy 専用の独立 cgroup が防いでいるため、
               # ブロッキングで待っても deadlock は起きない。
               systemctl restart "$SERVICE_UNIT" || return 1
               wait_until_healthy || return 1 ;;
    *)         echo "不明な工程: $step" >&2; return 1 ;;
  esac
}

main() {
  local force=0 dry=0 arg
  for arg in "$@"; do
    case "$arg" in
      --force) force=1 ;;
      --dry-run) dry=1 ;;
      *) echo "不明なオプション: $arg" >&2; exit 2 ;;
    esac
  done

  cd "$REPO_ROOT"

  if [[ -n "$(git status --porcelain)" ]]; then
    echo "作業ツリーに未コミットの変更があります。中止します。" >&2
    exit 2
  fi

  # 稼働中のセッションを知らせる。止めはしない (guard_active_sessions の注記参照)。
  local active verdict
  active="$(count_active_sessions)"
  verdict="$(guard_active_sessions "$active" "$force")"
  if [[ "$verdict" == "warn" ]]; then
    echo "==> 稼働中のセッションが ${active} 本あります。Postgres 未設定なら再起動で会話が失われます。" >&2
  fi

  # upstream があれば取得する。無ければ飛ばす — 手元だけで進める場合もあるため。
  if git rev-parse --abbrev-ref --symbolic-full-name '@{upstream}' >/dev/null 2>&1; then
    if ! git pull --ff-only; then
      echo "git pull --ff-only に失敗しました (履歴が分岐している可能性があります)。" >&2
      exit 2
    fi
  else
    echo "==> upstream がありません。取得を飛ばします。" >&2
  fi

  local recorded reachable base changed
  recorded="$(read_deployed_sha)"
  reachable=0
  if [[ -n "$recorded" ]] && git cat-file -e "${recorded}^{commit}" 2>/dev/null; then
    reachable=1
  fi
  base="$(resolve_base "$recorded" "$reachable")"

  # 案内は標準エラーへ。--dry-run の標準出力を工程一覧だけに保つため。
  if [[ "$base" == "unknown" ]]; then
    echo "==> 前回の配備が不明なため、全工程を流します。" >&2
    changed="$(git ls-files)"
  else
    echo "==> $(git rev-parse --short "$base") から HEAD までの差分で判断します。" >&2
    changed="$(git diff --name-only "$base"..HEAD)"
  fi

  local steps step
  steps="$(plan_steps "$changed" "$force")"

  if [[ "$dry" == "1" ]]; then
    echo "$steps"
    return 0
  fi

  while IFS= read -r step; do
    run_step "$step" || exit 1
  done <<<"$steps"

  # 全工程が通ったときだけ控える。途中で倒れたら記録は前のままにしておき、
  # 次回に同じ差分をもう一度流させる。
  record_deployed_sha "$(git rev-parse HEAD)"
}

# source されたときは main を走らせない (テストが純関数だけを使うため)
if [[ "${BASH_SOURCE[0]}" == "${0}" ]]; then
  main "$@"
fi
