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
# __REPO_ROOT__ / __SERVICE_PATH__ をこのスクリプトが実値に置換してから
# /etc/ へ配置する。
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
      -e "s|__SERVICE_PATH__|${SERVICE_PATH}|g" \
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

# unit は systemd から起動されるためログインシェルの PATH を引き継がない。
# spawn される agent 子プロセスはこの PATH でツールを探すため、在処を決め打ちに
# すると環境ごとに黙って壊れる。install 時に実体を探して埋め込む。
# harness 本体は .venv の uvicorn で動くため、ここで探すのは agent 用のツール。

# 引数のコマンドが置かれているディレクトリを絶対パスで返す。
bin_dir_of() { cd "$(dirname "$1")" && pwd; }

# 候補を優先順に並べ、実在するものだけを重複なく連結して PATH を組み立てる。
build_service_path() {
  # システム標準は既定の優先順のまま末尾へ固定する。探索結果がこの中に当たった
  # ときに前へ繰り上げてしまうと (node が /usr/bin にある環境など)、
  # /usr/local/bin へ置いた新しい実装を覆い隠すことになる。
  local system_dirs=(/usr/local/sbin /usr/local/bin /usr/sbin /usr/bin /bin /snap/bin)
  local system_list
  printf -v system_list ':%s' "${system_dirs[@]}"
  system_list+=':'

  local found_dirs=() dir tool found out=""
  # agent が呼ぶ開発ツール。未導入のものは黙って飛ばす
  for tool in pnpm uv node; do
    found="$(command -v "$tool" 2>/dev/null)" || continue
    found_dirs+=("$(bin_dir_of "$found")")
  done
  # claude / codex の置き場。未導入でも将来入る場所として常に通しておく
  found_dirs+=("$DEPLOY_HOME/.local/bin")

  for dir in "${found_dirs[@]}"; do
    [[ -d "$dir" ]] || continue
    case "$system_list" in *":${dir}:"*) continue ;; esac
    case ":${out}:" in *":${dir}:"*) continue ;; esac
    out="${out:+${out}:}${dir}"
  done
  for dir in "${system_dirs[@]}"; do
    [[ -d "$dir" ]] || continue
    case ":${out}:" in *":${dir}:"*) continue ;; esac
    out="${out:+${out}:}${dir}"
  done
  printf '%s' "$out"
}
SERVICE_PATH="$(build_service_path)"

echo "==> agent へ渡す PATH"
echo "    ${SERVICE_PATH}"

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
sudo systemctl enable harness.service
# enable --now では稼働中のサービスに対して start が no-op になり、差し替えた unit が
# 実プロセスへ届かない (daemon-reload は systemd に読み直させるだけで、既存プロセスの
# 環境変数は変わらない)。restart なら停止中でも起動し、稼働中なら新しい unit で
# 起動し直すため、どちらの状態から実行しても結果が同じになる。
sudo systemctl restart harness.service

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
