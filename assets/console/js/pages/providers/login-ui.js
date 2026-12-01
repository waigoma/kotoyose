import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";

const ACTIVE = new Set(["starting", "awaiting_user", "awaiting_code"]);
const LABELS = { starting: "Starting…", awaiting_user: "Open sign-in link…", awaiting_code: "Waiting for code…", succeeded: "Signed in", failed: "Failed", cancelled: "Cancelled" };
const POLL_MS = 1500;

/**
 * subscription 接続のログイン UI。mount 後に操作し、除去時は teardown を呼ぶ。成功通知は 1 回だけ行う。
 * 接続状態が後から届いた場合は update でボタンの表示を合わせる。
 */
export function connectionLogin(conn, onSuccess = () => {}) {
  const child = String(conn.on || "").startsWith("child:");
  const hint = conn.on === "isolated" ? "Interactive login is unavailable for isolated connections."
    : child && conn.state?.child_state !== "online" ? "Child is offline or disconnected. Connect the Child to log in." : "";
  const token = !child && ["claude", "anthropic"].includes(conn.provider) && !conn.config_dir && !conn.auth?.config_dir && !conn.auth?.home;
  const startLabel = (current) => token ? "Set up token" : current.state?.auth === "ok" ? "Re-authenticate" : "Log in";
  const start = el("button", { type: "button", class: "btn btn-sm", disabled: Boolean(hint), title: hint },
    startLabel(conn));
  const panel = el("div", { class: "stack" });
  const codePanel = el("div");
  const error = el("p", { class: "error small", role: "alert" });
  const node = el("div", { class: "stack" }, start, hint ? el("p", { class: "hint" }, hint) : null, panel, codePanel, error);
  let snapshot = null;
  let timer = null;
  let disposed = false;
  let busy = false;
  let revision = 0;
  let notified = false;
  let codeInput = null;
  let codeForm = null;
  let codeSubmit = null;
  const stop = () => { clearTimeout(timer); timer = null; };
  const alive = () => !disposed && node.isConnected;
  const teardown = () => { disposed = true; revision++; stop(); };

  function copyButton(value, label) {
    return el("button", { type: "button", class: "btn btn-sm", onclick: async () => {
      try { await navigator.clipboard.writeText(value); }
      catch { error.textContent = "Could not copy. Select and copy the text manually."; }
    } }, label);
  }

  function render() {
    start.disabled = Boolean(hint) || busy || ACTIVE.has(snapshot?.status);
    if (!snapshot) return;
    const active = ACTIVE.has(snapshot.status);
    const parts = [el("p", { role: "status", "aria-live": "polite" }, LABELS[snapshot.status] || "Unknown login status")];
    if (snapshot.message) parts.push(el("p", { class: "small" }, snapshot.message));
    if (snapshot.error) parts.push(el("p", { class: "error", role: "alert" }, snapshot.error));
    if (typeof snapshot.url === "string" && snapshot.url.startsWith("https://")) {
      parts.push(el("a", { href: snapshot.url, target: "_blank", rel: "noopener noreferrer" }, snapshot.url), copyButton(snapshot.url, "Copy link"));
    }
    if (snapshot.user_code) parts.push(el("pre", { class: "mono" }, snapshot.user_code), copyButton(snapshot.user_code, "Copy code"));
    if (snapshot.flow === "paste_code" && snapshot.status === "awaiting_code") {
      if (!codeForm) {
        const input = codeInput = el("input", { type: "text", "aria-label": "Sign-in code", autocomplete: "off" });
        const submit = codeSubmit = el("button", { type: "submit", class: "btn btn-sm" }, "Submit code");
        codeForm = el("form", { class: "stack", onsubmit: async (event) => {
          event.preventDefault();
          if (busy || !input.value.trim()) return;
          const code = input.value.trim();
          input.value = "";
          await action(() => api.submitConnectionLoginCode(conn.id, snapshot.session_id, code));
        } }, input, submit);
      }
      codeInput.disabled = busy;
      codeSubmit.disabled = busy;
      if (!codeForm.isConnected) codePanel.replaceChildren(codeForm);
    } else {
      codePanel.replaceChildren();
    }
    if (active) parts.push(el("button", { type: "button", class: "btn btn-sm", disabled: busy, onclick: () => action(async () => {
      const result = await api.cancelConnectionLogin(conn.id, snapshot.session_id);
      return { ...snapshot, ...result };
    }) }, "Cancel"));
    panel.replaceChildren(...parts);
  }

  function schedule() {
    stop();
    if (!alive() || !ACTIVE.has(snapshot?.status)) return;
    timer = setTimeout(async () => {
      if (!alive()) return teardown();
      const current = revision;
      try {
        const result = await api.pollConnectionLogin(conn.id, snapshot.session_id);
        if (alive() && current === revision) await update(result);
      } catch (failure) {
        if (alive() && current === revision) { error.textContent = failure.message; schedule(); }
      }
    }, POLL_MS);
  }

  async function update(result) {
    snapshot = result;
    render();
    schedule();
    if (result.status === "succeeded" && !notified) {
      notified = true;
      await onSuccess();
    }
  }

  async function action(request) {
    if (busy || !alive()) return;
    busy = true;
    revision++;
    stop();
    error.textContent = "";
    render();
    try {
      const result = await request();
      if (alive()) await update(result);
    } catch (failure) {
      if (alive() && failure.status === 409 && failure.data?.session?.session_id) {
        await update(failure.data.session);
        return;
      }
      if (alive() && !snapshot?.session_id) snapshot = { status: "failed" };
      if (alive()) error.textContent = `${failure.status === 422 ? "Invalid code or login request: " : ""}${failure.message}`;
    } finally {
      busy = false;
      if (alive()) { render(); schedule(); }
    }
  }

  start.addEventListener("click", () => {
    if (hint || busy || ACTIVE.has(snapshot?.status)) return;
    notified = false;
    snapshot = { status: "starting" };
    return action(() => api.startConnectionLogin(conn.id));
  });
  const refreshStatus = (current) => { if (!snapshot) start.textContent = startLabel(current); };
  return { node, teardown, update: refreshStatus };
}
