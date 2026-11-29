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
  "build
restart" "$(plan_steps "" 1)"

assert_eq "ソース変更ではビルドして再起動する" \
  "build
restart" "$(plan_steps "crates/kotoyose-server/src/router.rs" 0)"

assert_eq "Cargo.toml の変更で build が入る" \
  "build
restart" "$(plan_steps "Cargo.toml" 0)"

assert_eq "Cargo.lock の変更でも build が入る" \
  "build
restart" "$(plan_steps "Cargo.lock" 0)"

assert_eq "その他の変更でもビルドして再起動する" \
  "build
restart" "$(plan_steps "docs/Cargo.toml" 0)"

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

# ── 差分の基点 ──────────────────────────────────────────────────────────
# 「pull の前後」ではなく「前回配備した SHA から HEAD まで」で測るための判定。

assert_eq "記録が無ければ全件扱い" \
  "unknown" "$(resolve_base "" 0)"

assert_eq "記録があっても履歴に届かなければ全件扱い" \
  "unknown" "$(resolve_base "deadbeef" 0)"

assert_eq "記録が履歴に届けばそれを基点にする" \
  "deadbeef" "$(resolve_base "deadbeef" 1)"

# 記録の読み書きは XDG_STATE_HOME 配下で完結し、作業ツリーを汚さないこと。
_state_dir="$(mktemp -d)"
XDG_STATE_HOME="$_state_dir" record_deployed_sha "1234567890abcdef"
assert_eq "書いた SHA を読み戻せる" \
  "1234567890abcdef" "$(XDG_STATE_HOME="$_state_dir" read_deployed_sha)"
assert_eq "記録先はリポジトリの外" \
  "1" "$(XDG_STATE_HOME="$_state_dir" deployed_sha_file | grep -c "^$_state_dir/")"
assert_eq "記録が無ければ空を返す" \
  "" "$(XDG_STATE_HOME="$(mktemp -d)" read_deployed_sha)"
rm -rf "$_state_dir"

# ── 稼働中セッションの門 ────────────────────────────────────────────────
# task-hub と違い block はしない。active_sessions は実行中の turn ではなく
# TTL 内で保持している会話の数で、待っても減らないため。

assert_eq "セッションが無ければそのまま進む" \
  "ok" "$(guard_active_sessions 0 0)"

assert_eq "セッションがあれば警告する (止めない)" \
  "warn" "$(guard_active_sessions 3 0)"

assert_eq "--force なら警告も出さない" \
  "ok" "$(guard_active_sessions 3 1)"

assert_eq "数えられなければ黙って進む" \
  "ok" "$(guard_active_sessions unknown 0)"

# ── /health の解釈 ──────────────────────────────────────────────────────
# curl を差し替えて、応答の形ごとの読み取りを確かめる。

curl() { printf '%s' '{"status":"ok","active_sessions":7}'; }
assert_eq "health から active_sessions を読む" \
  "7" "$(count_active_sessions)"

curl() { printf '%s' '{"status": "ok", "active_sessions" : 0}'; }
assert_eq "空白の揺れを許容する" \
  "0" "$(count_active_sessions)"

curl() { return 7; }
assert_eq "health へ届かなければ unknown" \
  "unknown" "$(count_active_sessions)"

curl() { printf '%s' '{"status":"ok"}'; }
assert_eq "active_sessions が無ければ unknown" \
  "unknown" "$(count_active_sessions)"

unset -f curl

if (( failures > 0 )); then
  echo "$failures test(s) failed"
  exit 1
fi
echo "all tests passed"
