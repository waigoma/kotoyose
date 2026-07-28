#!/usr/bin/env bash
#
# scripts/install.sh
#
# 初回セットアップ。一般ユーザーで実行し、root が要る工程だけ内部で sudo を呼ぶ。
# 再実行しても壊れない。
#
#   ./scripts/install.sh
#
# 初回以降のデプロイに sudo は要らない (scripts/deploy.sh を使うこと)。
#
# infra/ 配下の *.in ファイルはテンプレート。__DEPLOY_USER__ / __DEPLOY_HOME__ /
# __REPO_ROOT__ をこのスクリプトが実値に置換してから /etc/ へ配置する。
# 置換漏れがあれば配置前に検知して中断する (下記 guard_rendered を参照)。

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

DEPLOY_USER="$(id -un)"
DEPLOY_HOME="$HOME"

require_cmd() {
  command -v "$1" >/dev/null 2>&1 || { echo "$1 が見つかりません。" >&2; exit 2; }
}

RENDERED_FILES=()
trap 'rm -f "${RENDERED_FILES[@]}"' EXIT

# テンプレートを一時ファイルへ展開し、そのパスを返す。
render() {
  local src="$1" dest
  dest="$(mktemp)"
  RENDERED_FILES+=("$dest")
  sed -e "s|__DEPLOY_USER__|${DEPLOY_USER}|g" \
      -e "s|__DEPLOY_HOME__|${DEPLOY_HOME}|g" \
      -e "s|__REPO_ROOT__|${REPO_ROOT}|g" \
      "$src" > "$dest"
  echo "$dest"
}

# 番人: レンダリング後のファイルに未置換のトークンや旧プレースホルダが
# 残っていないか検査する。1 つでも見つかったら、何も配置せずに終了コード 2 で落ちる。
guard_rendered() {
  local file="$1" label="$2"
  local bad=0

  if grep -nE '__[A-Z_]+__' "$file" >/dev/null 2>&1; then
    echo "==> [番人] ${label}: 未置換のトークンが残っています" >&2
    grep -nE '__[A-Z_]+__' "$file" >&2
    bad=1
  fi

  if grep -nE '/path/to/your/dir|User=username' "$file" >/dev/null 2>&1; then
    echo "==> [番人] ${label}: 旧プレースホルダが残っています" >&2
    grep -nE '/path/to/your/dir|User=username' "$file" >&2
    bad=1
  fi

  if [[ "$bad" -ne 0 ]]; then
    echo "==> 番人がテンプレートの不備を検出したため、配置を中止します (${label})" >&2
    exit 2
  fi
}

echo "==> 前提チェック"
[[ -f .env ]] || { echo ".env がありません。先に作成してください。" >&2; exit 2; }
require_cmd python3
require_cmd systemctl
require_cmd sudo
require_cmd curl

echo "==> venv と依存の導入"
[[ -d .venv ]] || python3 -m venv .venv
.venv/bin/python -m pip install --upgrade pip
.venv/bin/python -m pip install -e .

echo "==> unit と polkit ルールのレンダリングと検査"
rendered_rules="$(render infra/polkit/49-harness-manage.rules.in)"
guard_rendered "$rendered_rules" "49-harness-manage.rules"

rendered_harness_service="$(render infra/systemd/harness.service.in)"
guard_rendered "$rendered_harness_service" "harness.service"

rendered_deploy_harness_service="$(render infra/systemd/deploy-harness.service.in)"
guard_rendered "$rendered_deploy_harness_service" "deploy-harness.service"

echo "==> unit と polkit ルールの配置 (sudo のパスワードを求められます)"
sudo install -m 644 "$rendered_harness_service" \
  /etc/systemd/system/harness.service
sudo install -m 644 "$rendered_deploy_harness_service" \
  /etc/systemd/system/deploy-harness.service
sudo install -m 644 "$rendered_rules" \
  /etc/polkit-1/rules.d/49-harness-manage.rules

echo "==> systemd への反映"
sudo systemctl daemon-reload
sudo systemctl enable --now harness.service

echo "==> 起動確認"
systemctl is-active harness.service

for _ in $(seq 1 20); do
  if curl -fsS "http://127.0.0.1:8000/health" >/dev/null 2>&1; then
    echo "health OK (port 8000)"
    echo
    echo "セットアップ完了。以後の更新は ./scripts/deploy.sh で行えます (sudo 不要)。"
    exit 0
  fi
  sleep 1
done

echo "health エンドポイントに到達できませんでした (port 8000)。" >&2
echo "journalctl -u harness -n 50 --no-pager で確認してください。" >&2
exit 1
