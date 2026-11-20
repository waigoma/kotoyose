#!/usr/bin/env bash
#
# scripts/tests/install.test.sh
#
# install.sh の UID / PATH / service unit レンダリングの単体テスト。
# install.sh を source して関数だけを取り出すため、sudo も systemd も要らない。

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=/dev/null
source "$SCRIPT_DIR/../install.sh"
# source 先が set -e を立てるため、テスト側では解除する
set +e

failures=0

assert_eq() {
  local name="$1" expected="$2" actual="$3"
  if [[ "$expected" == "$actual" ]]; then
    echo "ok   - $name"
  else
    echo "FAIL - $name"
    echo "  expected: [$expected]"
    echo "  actual:   [$actual]"
    failures=$((failures + 1))
  fi
}

# compose_service_path は実在するディレクトリだけを残すため、実物を用意して試す。
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
mkdir -p "$TMP/user1" "$TMP/user2" "$TMP/sys1" "$TMP/sys2"

SYSTEM_BIN_DIRS=("$TMP/sys1" "$TMP/sys2")

assert_eq "候補が無ければシステム標準だけが残る" \
  "$TMP/sys1:$TMP/sys2" "$(compose_service_path)"

assert_eq "候補はシステム標準より前に、与えた順で並ぶ" \
  "$TMP/user1:$TMP/user2:$TMP/sys1:$TMP/sys2" \
  "$(compose_service_path "$TMP/user1" "$TMP/user2")"

assert_eq "重複した候補は 1 度しか現れない" \
  "$TMP/user1:$TMP/sys1:$TMP/sys2" \
  "$(compose_service_path "$TMP/user1" "$TMP/user1")"

assert_eq "実在しない候補は落ちる" \
  "$TMP/user1:$TMP/sys1:$TMP/sys2" \
  "$(compose_service_path "$TMP/user1" "$TMP/nope")"

# 探索結果がシステム標準に当たっても前へ繰り上げない。繰り上げると、
# 例えば /usr/bin が先頭に来て /usr/local/bin の新しい実装を覆い隠す。
assert_eq "システム標準と同じ候補は前へ繰り上がらない" \
  "$TMP/user1:$TMP/sys1:$TMP/sys2" \
  "$(compose_service_path "$TMP/sys2" "$TMP/user1")"

SYSTEM_BIN_DIRS=("$TMP/sys1" "$TMP/nope2" "$TMP/sys2")
assert_eq "実在しないシステム標準も落ちる" \
  "$TMP/user1:$TMP/sys1:$TMP/sys2" \
  "$(compose_service_path "$TMP/user1")"

SYSTEM_BIN_DIRS=("$TMP/sys1")
assert_eq "候補もシステム標準も 1 つずつなら区切り文字は付かない" \
  "$TMP/sys1" "$(compose_service_path "$TMP/nope")"

assert_eq "bin_dir_of はコマンドが置かれた場所を返す" \
  "$TMP/user1" "$(bin_dir_of "$TMP/user1/pnpm")"

# OS 操作をせず User= の名前を UID に解決する。呼び出し元の UID は使わない。
DEPLOY_USER="fixture-service"
ID_TEST_UID="24017"
ID_TEST_STATUS=0
id() {
  [[ "$#" -eq 2 && "$1" == "-u" && "$2" == "fixture-service" ]] || return 3
  [[ "$ID_TEST_STATUS" -eq 0 ]] || return "$ID_TEST_STATUS"
  printf '%s\n' "$ID_TEST_UID"
}
assert_eq "UID はサービスの DEPLOY_USER から解決する" "24017" "$(resolve_deploy_uid)"

for invalid_uid in "" "-1" "1000/path" '$(id)' $'1000\n2000'; do
  ID_TEST_UID="$invalid_uid"
  resolve_deploy_uid >/dev/null 2>&1
  assert_eq "数値でない UID を拒否する [$invalid_uid]" "2" "$?"
done
ID_TEST_STATUS=1
resolve_deploy_uid >/dev/null 2>&1
assert_eq "存在しないユーザーを拒否する" "2" "$?"
ID_TEST_STATUS=0

# render の一時ファイルもテスト用ディレクトリで完結する。
export TMPDIR="$TMP"
export XDG_RUNTIME_DIR="/run/user/99999"
export DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/99999/bus"
RENDERED_FILES=()
DEPLOY_HOME="/home/fixture-service"
REPO_ROOT="/srv/kotoyose-fixture"
SERVICE_PATH="/usr/bin:/bin"
for ID_TEST_UID in 1000 24017; do
  DEPLOY_UID="$(resolve_deploy_uid)"
  rendered="$(render "$SCRIPT_DIR/../../infra/systemd/harness.service.in")"
  assert_eq "User= は UID 解決元と一致する" "User=fixture-service" \
    "$(grep '^User=' "$rendered")"
  assert_eq "XDG は同じサービス UID の runtime dir を指す [$DEPLOY_UID]" \
    "Environment=XDG_RUNTIME_DIR=/run/user/$DEPLOY_UID" \
    "$(grep '^Environment=XDG_RUNTIME_DIR=' "$rendered")"
  assert_eq "DBUS は同じサービス UID の既存 bus を指す [$DEPLOY_UID]" \
    "Environment=DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/$DEPLOY_UID/bus" \
    "$(grep '^Environment=DBUS_SESSION_BUS_ADDRESS=' "$rendered")"
  assert_eq "呼び出し元の別 UID 環境を継承しない" "" "$(grep '99999' "$rendered")"
  assert_eq "既存の PATH 設定を維持する" "Environment=PATH=/usr/bin:/bin" \
    "$(grep '^Environment=PATH=' "$rendered")"
  assert_eq "既存の EnvironmentFile 設定を維持する" "EnvironmentFile=/srv/kotoyose-fixture/.env" \
    "$(grep '^EnvironmentFile=' "$rendered")"
  (guard_rendered "$rendered" "fixture harness.service") >/dev/null 2>&1
  assert_eq "unit の全トークンを置換する" "0" "$?"
done
sed 's|/run/user/24017|/run/user/__DEPLOY_UID__|g' "$rendered" > "$TMP/unrendered.service"
(guard_rendered "$TMP/unrendered.service" "unrendered fixture") >/dev/null 2>&1
assert_eq "UID の未置換トークンも配置前に拒否する" "2" "$?"
unset -f id

if [[ "$failures" -eq 0 ]]; then
  echo "all tests passed"
  exit 0
fi

echo "$failures test(s) failed"
exit 1
