import { connectionLogin } from "./login-ui.js";
import { el } from "../../core/dom.js";
export function cliConfigDirSection(conn) {
  const commands = { claude: "claude auth login", anthropic: "claude auth login", codex: "codex login", grok: "grok login", cursor: "agent login", antigravity: "agy login" };
  return el("div", { class: "sub-section" }, el("h3", {}, "CLI login"),
    el("p", {}, "Run on the connection's Host or Child, using its configured login home:"),
    el("code", { class: "mono" }, commands[conn.provider] || `${conn.provider} login`),
    conn.config_dir ? el("p", { class: "small" }, `Config directory: ${conn.config_dir}`) : null,
    el("p", { class: "hint" }, "After signing in, use Check now or Refresh All."));
}

/** widget と CLI の代替手順をまとめ、drawer 用の teardown と状態更新を返す。 */
export function connectionAuthSection(conn, onSuccess) {
  const login = connectionLogin(conn, onSuccess);
  return { node: el("div", { class: "sub-section" }, login.node, cliConfigDirSection(conn)), teardown: login.teardown, update: login.update };
}
