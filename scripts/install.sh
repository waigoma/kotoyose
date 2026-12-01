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
# __DEPLOY_UID__ / __REPO_ROOT__ / __SERVICE_PATH__ を実値に置換してから
# /etc/ へ配置する。
# 置換漏れがあれば配置前に検知して中断する (下記 guard_rendered を参照)。
#
# 副作用を伴う工程は main() に閉じてあり、source しても走らない。
# scripts/tests/install.test.sh が UID / PATH / unit のレンダリングを検証する。

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

DEPLOY_USER="$(id -un)"
DEPLOY_HOME="$HOME"

# システム標準の bin。PATH の末尾へ既定の優先順のまま置く。
# テストから差し替えられるよう、配列変数として外に出してある。
SYSTEM_BIN_DIRS=(/usr/local/sbin /usr/local/bin /usr/sbin /usr/bin /bin /snap/bin)

require_cmd() {
  command -v "$1" >/dev/null 2>&1 || { echo "$1 が見つかりません。" >&2; exit 2; }
}

# User= と同じユーザーの既存 user bus を指す。呼び出し元の XDG/DBUS は使わない。
# 数値だけに限定し、unit のパスへ未検証の値を埋め込まない。
resolve_deploy_uid() {
  local uid
  uid="$(id -u "$DEPLOY_USER")" || {
    echo "deploy ユーザーの UID を取得できません。" >&2
    return 2
  }
  if [[ ! "$uid" =~ ^[0-9]+$ ]]; then
    echo "deploy ユーザーの UID が数値ではありません。" >&2
    return 2
  fi
  printf '%s' "$uid"
}

# 引数のコマンドが置かれているディレクトリを絶対パスで返す。
bin_dir_of() { cd "$(dirname "$1")" && pwd; }

# 引数のディレクトリを与えられた順に、続けて SYSTEM_BIN_DIRS を連結して PATH を返す。
# 実在しないディレクトリと重複は落とす。
#
# 引数の中に SYSTEM_BIN_DIRS と同じものがあっても前へは繰り上げない。node が
# /usr/bin にある環境で /usr/bin が先頭へ来ると、/usr/local/bin へ置いた新しい実装を
# 覆い隠してしまうため。
#
# 副作用を持たない純関数として切り出してあり、scripts/tests/install.test.sh が
# これだけを source して検証する。
compose_service_path() {
  local system_list
  printf -v system_list ':%s' "${SYSTEM_BIN_DIRS[@]}"
  system_list+=':'

  local dir out=""
  for dir in "$@"; do
    [[ -d "$dir" ]] || continue
    case "$system_list" in *":${dir}:"*) continue ;; esac
    case ":${out}:" in *":${dir}:"*) continue ;; esac
    out="${out:+${out}:}${dir}"
  done
  for dir in "${SYSTEM_BIN_DIRS[@]}"; do
    [[ -d "$dir" ]] || continue
    case ":${out}:" in *":${dir}:"*) continue ;; esac
    out="${out:+${out}:}${dir}"
  done
  printf '%s' "$out"
}

# 実行環境からツールの在処を集めて compose_service_path へ渡す。
# Rust サーバーから起動する agent 用のツールを探す。
# spawn される agent 子プロセスはこの PATH でツールを探す。
discover_service_path() {
  local found_dirs=() tool found
  # agent が呼ぶ開発ツール。未導入のものは黙って飛ばす
  for tool in pnpm cargo node; do
    found="$(command -v "$tool" 2>/dev/null)" || continue
    found_dirs+=("$(bin_dir_of "$found")")
  done
  # claude / codex の置き場。未導入でも将来入る場所として常に通しておく
  found_dirs+=("$DEPLOY_HOME/.local/bin")
  compose_service_path "${found_dirs[@]}"
}

# テンプレートを一時ファイルへ展開し、そのパスを返す。
render() {
  local src="$1" dest
  dest="$(mktemp)"
  RENDERED_FILES+=("$dest")
  sed -e "s|__DEPLOY_USER__|${DEPLOY_USER}|g" \
      -e "s|__DEPLOY_HOME__|${DEPLOY_HOME}|g" \
      -e "s|__DEPLOY_UID__|${DEPLOY_UID}|g" \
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

main() {
  cd "$REPO_ROOT"

  RENDERED_FILES=()
  trap 'rm -f "${RENDERED_FILES[@]}"' EXIT

  echo "==> 前提チェック"
  [[ -f .env ]] || { echo ".env がありません。先に作成してください。" >&2; exit 2; }
  require_cmd cargo
  require_cmd systemctl
  require_cmd sudo
  require_cmd curl

  # 名前から解決し、サービスと同じ UID の既存 user manager だけを使う。
  DEPLOY_UID="$(resolve_deploy_uid)"

  # unit は systemd から起動されるためログインシェルの PATH を引き継がない。
  # ツールの在処を決め打ちにすると環境ごとに黙って壊れるため、実体を探して埋め込む。
  SERVICE_PATH="$(discover_service_path)"

  echo "==> agent へ渡す PATH"
  echo "    ${SERVICE_PATH}"

  echo "==> Rust サーバーのビルド"
  cargo build --release -p kotoyose-server
  # 既存設定は上書きしない。移行は明示的に実行する:
  # cargo run -p kotoyose-cli -- migrate-config config.yml --out config.v2.yml

  echo "==> unit と polkit ルールのレンダリングと検査"
  local rendered_rules rendered_harness_service rendered_deploy_harness_service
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
  echo "journalctl -u harness.service -n 50 --no-pager で確認してください。" >&2
  exit 1
}

# source されたときは main を走らせない (テストが純粋な helper だけを使うため)
if [[ "${BASH_SOURCE[0]}" == "${0}" ]]; then
  main "$@"
fi
