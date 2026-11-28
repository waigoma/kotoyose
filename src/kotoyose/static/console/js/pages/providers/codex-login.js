import { api } from "../../api.js";
import { el } from "../../dom.js";
import { timeLabel } from "../../format.js";

export function refreshConnectionControl(id, refresh, statusEl) {
  const button = el("button", { class: "btn btn-sm", type: "button" }, "Refresh now");
  button.addEventListener("click", async (event) => {
    event.preventDefault();
    event.stopPropagation();
    button.disabled = true;
    button.textContent = "Refreshing…";
    if (statusEl) statusEl.textContent = "";
    try {
      await api.refreshConnection(id);
      await refresh();
    } catch (failure) {
      button.disabled = false;
      button.textContent = "Refresh now";
      if (statusEl) statusEl.textContent = failure.message;
    }
  });
  return button;
}

export function codexLoginSection(conn, refresh, statusEl) {
  const host = el("div", { class: "field-stack" });
  const loginButton = el("button", { class: "btn btn-sm btn-primary", type: "button" }, "Log in");
  let pollTimer = null;
  let activeSessionId = null;

  const stopPolling = () => {
    if (pollTimer !== null) {
      clearInterval(pollTimer);
      pollTimer = null;
    }
  };

  const renderPanel = (session) => {
    host.textContent = "";
    if (!session) return;
    const statusText = el("span", { class: "mono small" }, `Status: ${session.status}`);
    const copyButton = el("button", { class: "btn btn-sm", type: "button" }, "Copy code");
    copyButton.addEventListener("click", async () => {
      try {
        await navigator.clipboard.writeText(session.user_code || "");
        copyButton.textContent = "Copied";
      } catch {
        copyButton.textContent = "Copy failed";
      }
    });
    const cancelButton = el("button", { class: "btn btn-sm btn-danger", type: "button" }, "Cancel");
    cancelButton.addEventListener("click", async () => {
      cancelButton.disabled = true;
      stopPolling();
      try {
        if (activeSessionId) {
          await api.cancelConnectionLogin(conn.id, activeSessionId);
        }
      } catch (failure) {
        if (statusEl) statusEl.textContent = failure.message;
      } finally {
        activeSessionId = null;
        loginButton.disabled = false;
        host.textContent = "";
      }
    });
    const codeRow = el("div", { class: "chips" },
      el("code", { class: "mono" }, session.user_code || ""),
      copyButton,
      session.status === "waiting" ? cancelButton : null);
    host.append(
      el("div", { class: "sub-section" },
        el("div", { class: "sub-head" },
          el("h4", { class: "sub-title" }, "Codex device-code login"),
          statusText),
        el("p", { class: "small" },
          "Open ",
          el("a", {
            href: session.verification_url,
            target: "_blank",
            rel: "noopener noreferrer",
            class: "mono",
          }, session.verification_url),
          " and enter code:"),
        codeRow,
        session.expires_at ? el("p", { class: "hint" }, `Expires: ${timeLabel(session.expires_at)}`) : null,
        session.error ? el("p", { class: "error small" }, session.error) : null),
    );
  };

  const startLogin = async () => {
    loginButton.disabled = true;
    if (statusEl) statusEl.textContent = "";
    stopPolling();
    try {
      const started = await api.startConnectionLogin(conn.id);
      activeSessionId = started.session_id;
      renderPanel({ ...started, status: "waiting", error: null });
      pollTimer = setInterval(async () => {
        if (!host.isConnected || !activeSessionId) {
          stopPolling();
          return;
        }
        try {
          const state = await api.pollConnectionLogin(conn.id, activeSessionId);
          renderPanel(state);
          if (state.status !== "waiting") {
            stopPolling();
            activeSessionId = null;
            loginButton.disabled = false;
            if (state.status === "completed") {
              await refresh();
            }
          }
        } catch (failure) {
          stopPolling();
          activeSessionId = null;
          loginButton.disabled = false;
          if (statusEl) statusEl.textContent = failure.message;
        }
      }, 2000);
    } catch (failure) {
      loginButton.disabled = false;
      if (statusEl) statusEl.textContent = failure.message;
    }
  };

  loginButton.addEventListener("click", startLogin);

  return { loginButton, panelHost: host, start: startLogin };
}
