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
               systemctl restart "$SERVICE_UNIT" || return 1 ;;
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

  local before after changed
  before="$(git rev-parse HEAD)"
  if ! git pull --ff-only; then
    echo "git pull --ff-only に失敗しました (upstream が設定されていないか、履歴が分岐している可能性があります)。" >&2
    exit 2
  fi
  after="$(git rev-parse HEAD)"

  if [[ "$before" == "$after" ]]; then
    changed=""
  else
    changed="$(git diff --name-only "$before".."$after")"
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
}

if [[ "${BASH_SOURCE[0]}" == "${0}" ]]; then
  main "$@"
fi
