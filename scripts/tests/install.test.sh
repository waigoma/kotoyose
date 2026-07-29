#!/usr/bin/env bash
#
# scripts/tests/install.test.sh
#
# install.sh の PATH 組み立てロジック compose_service_path() の単体テスト。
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

if [[ "$failures" -eq 0 ]]; then
  echo "all tests passed"
  exit 0
fi

echo "$failures test(s) failed"
exit 1
