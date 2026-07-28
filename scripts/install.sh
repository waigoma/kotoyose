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

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

DEPLOY_USER="$(id -un)"

require_cmd() {
  command -v "$1" >/dev/null 2>&1 || { echo "$1 が見つかりません。" >&2; exit 2; }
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

echo "==> unit と polkit ルールの配置 (sudo のパスワードを求められます)"
rendered_rules="$(mktemp)"
trap 'rm -f "$rendered_rules"' EXIT
sed "s/__DEPLOY_USER__/${DEPLOY_USER}/g" \
  infra/polkit/49-harness-manage.rules.in > "$rendered_rules"

sudo install -m 644 infra/systemd/harness.service \
  /etc/systemd/system/harness.service
sudo install -m 644 infra/systemd/deploy-harness.service \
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
