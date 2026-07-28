#!/usr/bin/env bash
#
# scripts/tests/deploy.test.sh
#
# deploy.sh の工程決定ロジック plan_steps() の単体テスト。

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=/dev/null
source "$SCRIPT_DIR/../deploy.sh"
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

assert_eq "差分なしなら再起動しない" \
  "no-change" "$(plan_steps "" 0)"

assert_eq "--force なら差分なしでも再起動する" \
  "restart" "$(plan_steps "" 1)"

assert_eq "ソースのみの変更では依存同期をしない" \
  "restart" "$(plan_steps "src/harness/routes/admin.py" 0)"

assert_eq "pyproject.toml の変更で sync-deps が入る" \
  "sync-deps
restart" "$(plan_steps "pyproject.toml" 0)"

assert_eq "uv.lock の変更でも sync-deps が入る" \
  "sync-deps
restart" "$(plan_steps "uv.lock" 0)"

assert_eq "入れ子のパスは依存ファイル扱いしない" \
  "restart" "$(plan_steps "docs/pyproject.toml" 0)"

# ── run_step の終了コード ────────────────────────────────────────────────
# シェル関数は外部コマンドより優先される。これを使って失敗する systemctl に
# 差し替え、終了コードが 1 に揃うことを確かめる。
systemctl() { return 5; }

assert_eq "no-change は成功で返る" \
  "0" "$(run_step no-change >/dev/null 2>&1; echo $?)"

assert_eq "systemctl が 5 で倒れても run_step は 1 を返す" \
  "1" "$(run_step restart >/dev/null 2>&1; echo $?)"

assert_eq "未知の工程は 1 を返す" \
  "1" "$(run_step bogus >/dev/null 2>&1; echo $?)"

# 差し替えを戻す。この後にテストを追記しても、偽の systemctl が効いたままに
# ならないようにするため。
unset -f systemctl

if (( failures > 0 )); then
  echo "$failures test(s) failed"
  exit 1
fi
echo "all tests passed"
