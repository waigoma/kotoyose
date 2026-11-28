import { api } from "../../api.js";
import { el } from "../../dom.js";
import { timeLabel } from "../../format.js";
import { field } from './helpers.js';

export function claudeAuthFlow(conn, mode, refresh, statusEl) {
  const isCliLogin = mode === "cli_login";
  const isLogin = mode === "login";
  const isSetupToken = mode === "setup_token";
  const title = isCliLogin
    ? "CLI login"
    : (isLogin ? "Claude CLI login" : "Issue Claude setup-token");
  const loadingMessage = isCliLogin ? "Starting CLI…" : "Starting Claude CLI…";
  const submittingMessage = isCliLogin ? "Submitting code to CLI…" : "Submitting code to Claude CLI…";
  const pollIntervalMs = isCliLogin ? 1500 : 3000;

  const host = el("div", { class: "field-stack" });
  const startButton = el("button", {
    class: "btn btn-sm btn-primary",
    type: "button",
  }, isSetupToken ? "Issue token" : "Log in");
  let pollTimer = null;
  let countdownTimer = null;
  let activeSessionId = null;
  let submitting = false;

  const stopCountdown = () => {
    if (countdownTimer !== null) {
      clearInterval(countdownTimer);
      countdownTimer = null;
    }
  };

  const stopPolling = () => {
    stopCountdown();
    if (pollTimer !== null) {
      clearInterval(pollTimer);
      pollTimer = null;
    }
  };

  const startApi = () => (
    isCliLogin
      ? api.startCliLogin(conn.id)
      : (isLogin ? api.startClaudeLogin(conn.id) : api.startClaudeSetupToken(conn.id))
  );
  const pollApi = (sid) => (
    isCliLogin
      ? api.pollCliLogin(conn.id, sid)
      : (isLogin ? api.pollClaudeLogin(conn.id, sid) : api.pollClaudeSetupToken(conn.id, sid))
  );
  const submitApi = (sid, code) => (
    isCliLogin
      ? api.submitCliLoginCode(conn.id, sid, code)
      : (isLogin ? api.submitClaudeLoginCode(conn.id, sid, code) : api.submitClaudeSetupTokenCode(conn.id, sid, code))
  );
  const cancelApi = (sid) => (
    isCliLogin
      ? api.cancelCliLogin(conn.id, sid)
      : (isLogin ? api.cancelClaudeLogin(conn.id, sid) : api.cancelClaudeSetupToken(conn.id, sid))
  );

  const renderLoading = (message) => {
    host.textContent = "";
    host.append(el("div", { class: "sub-section" },
      el("div", { class: "sub-head" },
        el("h4", { class: "sub-title" }, title),
        el("span", { class: "mono small" }, "Starting")),
      el("p", { class: "small muted", role: "status" }, message)));
  };

  const pollOnce = async () => {
    if (!host.isConnected || !activeSessionId || submitting) return;
    try {
      const st = await pollApi(activeSessionId);
      if (st.state !== "waiting_for_code" && st.state !== "waiting_for_browser") {
        stopPolling();
        activeSessionId = null;
        startButton.disabled = false;
        renderPanel(st);
      }
    } catch (_err) {
      stopPolling();
      activeSessionId = null;
      startButton.disabled = false;
    }
  };

  const renderPanel = (session) => {
    stopCountdown();
    host.textContent = "";
    if (!session) return;
    const stateLabel = session.state === "waiting_for_code"
      ? "Waiting for code"
      : session.state === "waiting_for_browser"
        ? "Waiting for browser sign-in"
        : session.state === "submitting"
        ? "Submitting"
        : session.state === "completed"
          ? "Completed"
          : session.state === "expired"
            ? "Expired"
            : session.state === "cancelled"
              ? "Cancelled"
              : "Failed";
    const statusText = el("span", { class: "mono small" }, `Status: ${stateLabel}`);
    const progressEl = el("p", { class: "small muted", role: "status" });
    const errorEl = el("p", { class: "error small", role: "alert" }, session.error || "");

    const bodyNodes = [];
    const cancelBtn = el("button", { class: "btn btn-sm btn-danger", type: "button" }, "Cancel");
    cancelBtn.addEventListener("click", async () => {
      cancelBtn.disabled = true;
      stopPolling();
      const sid = activeSessionId;
      activeSessionId = null;
      try {
        if (sid) await cancelApi(sid);
      } catch (failure) {
        if (statusEl) statusEl.textContent = failure.message;
      } finally {
        startButton.disabled = false;
        host.textContent = "";
      }
    });

    if (session.state === "waiting_for_browser" && session.url) {
      if (session.flow === "device_code" && session.user_code) {
        const copyBtn = el("button", { class: "btn btn-sm", type: "button" }, "Copy code");
        copyBtn.addEventListener("click", async () => {
          try {
            await navigator.clipboard.writeText(session.user_code);
            progressEl.textContent = "Code copied.";
          } catch (_err) {
            errorEl.textContent = "Could not copy code. Select the code to copy it manually.";
          }
        });
        bodyNodes.push(el("div", { class: "chips" },
          el("strong", { class: "mono" }, session.user_code), copyBtn));
      }
      bodyNodes.push(
        el("div", { class: "chips" },
          el("a", {
            class: "btn btn-sm btn-primary",
            href: session.url,
            target: "_blank",
            rel: "noopener noreferrer",
          }, "Open sign-in page"),
          cancelBtn),
        el("p", { class: "small muted", role: "status" }, "Waiting for the CLI to confirm sign-in…"),
        progressEl,
      );
    } else if (session.state === "waiting_for_code" && session.url && (!isCliLogin || (session.flow ?? "paste_code") === "paste_code")) {
      const codeInput = el("input", {
        class: "input input-mono",
        type: "text",
        autocomplete: "off",
        spellcheck: "false",
        value: "",
        placeholder: "Paste authorization code",
        "aria-label": "Authorization code",
      });
      const submitBtn = el("button", { class: "btn btn-sm btn-primary", type: "submit" }, "Submit");
      const codeForm = el("form", {
        class: "form",
        onsubmit: async (event) => {
          event.preventDefault();
          errorEl.textContent = "";
          const code = codeInput.value.trim();
          if (!code) {
            errorEl.textContent = "Paste the code shown on the sign-in page first.";
            return;
          }
          submitting = true;
          stopPolling();
          codeInput.disabled = true;
          submitBtn.disabled = true;
          statusText.textContent = "Status: Submitting";
          progressEl.textContent = submittingMessage;
          const sid = activeSessionId;
          try {
            const res = await submitApi(sid, code);
            codeInput.value = "";
            submitting = false;
            activeSessionId = null;
            startButton.disabled = false;
            renderPanel({ ...session, ...res });
          } catch (failure) {
            codeInput.value = "";
            submitting = false;
            if (failure.status === 422) {
              codeInput.disabled = false;
              submitBtn.disabled = false;
              statusText.textContent = "Status: Waiting for code";
              progressEl.textContent = "";
              errorEl.textContent = failure.message;
            } else {
              activeSessionId = null;
              startButton.disabled = false;
              renderPanel({ ...session, state: "failed", error: failure.message });
            }
          }
        },
      },
      field("Step 2: Paste code", codeInput, { wide: true }),
      el("div", { class: "chips" }, submitBtn, cancelBtn));

      let expiryHint = null;
      const expiresMs = session.expires_at ? Date.parse(session.expires_at) : NaN;
      if (isCliLogin && Number.isFinite(expiresMs)) {
        const formatCountdown = () => {
          const sec = Math.max(0, Math.ceil((expiresMs - Date.now()) / 1000));
          return `Expires in ${sec}s`;
        };
        const countdownEl = el("p", { class: "hint mono", role: "timer" }, formatCountdown());
        expiryHint = countdownEl;
        countdownTimer = setInterval(() => {
          if (!countdownEl.isConnected || !host.isConnected || !activeSessionId || submitting) {
            stopCountdown();
            return;
          }
          const sec = Math.max(0, Math.ceil((expiresMs - Date.now()) / 1000));
          countdownEl.textContent = `Expires in ${sec}s`;
          if (sec <= 0) {
            stopCountdown();
            void pollOnce();
          }
        }, 1000);
      } else if (session.expires_at) {
        expiryHint = el("p", { class: "hint" }, `Expires: ${timeLabel(session.expires_at)}`);
      }

      bodyNodes.push(
        el("p", { class: "small" },
          "Step 1: ",
          el("a", {
            class: "btn btn-sm btn-primary",
            href: session.url,
            target: "_blank",
            rel: "noopener noreferrer",
          }, "Open sign-in page")),
        expiryHint,
        codeForm,
        progressEl,
      );
    } else if (session.state === "completed") {
      const doneBtn = el("button", {
        class: "btn btn-sm btn-primary",
        type: "button",
        onclick: async () => {
          doneBtn.disabled = true;
          await refresh();
        },
      }, "Done");
      const summaryParts = [];
      if (isCliLogin) {
        summaryParts.push("Signed in.");
      } else if (isLogin) {
        summaryParts.push(session.email ? `Signed in as ${session.email}.` : "Signed in.");
        if (session.plan) summaryParts.push(`Plan: ${session.plan}.`);
        if (session.login_expires_at) summaryParts.push(`Expires: ${timeLabel(session.login_expires_at)}.`);
      } else {
        summaryParts.push(`Saved setup-token to secret '${session.secret}'.`);
        if (session.updated_at) summaryParts.push(`Updated: ${timeLabel(session.updated_at)}.`);
      }
      bodyNodes.push(
        el("p", { class: "small", role: "status" }, summaryParts.join(" ")),
        el("div", { class: "chips" }, doneBtn),
      );
    } else {
      const startAgainBtn = session.state === "expired"
        ? el("button", {
            class: "btn btn-sm btn-primary",
            type: "button",
            onclick: () => {
              void startFlow();
            },
          }, "Start again")
        : null;
      const closeBtn = el("button", {
        class: "btn btn-sm",
        type: "button",
        onclick: () => {
          host.textContent = "";
        },
      }, "Close");
      bodyNodes.push(el("div", { class: "chips" }, startAgainBtn, closeBtn));
    }

    host.append(
      el("div", { class: "sub-section" },
        el("div", { class: "sub-head" },
          el("h4", { class: "sub-title" }, title),
          statusText),
        ...bodyNodes,
        errorEl),
    );
  };

  const startFlow = async () => {
    startButton.disabled = true;
    if (statusEl) statusEl.textContent = "";
    stopPolling();
    renderLoading(loadingMessage);
    try {
      const started = await startApi();
      activeSessionId = started.session_id;
      renderPanel({ state: "waiting_for_code", ...started, error: null });
      pollTimer = setInterval(() => {
        if (!host.isConnected || !activeSessionId) {
          stopPolling();
          return;
        }
        void pollOnce();
      }, pollIntervalMs);
    } catch (failure) {
      startButton.disabled = false;
      host.textContent = "";
      if (statusEl) statusEl.textContent = failure.message;
    }
  };

  startButton.addEventListener("click", startFlow);

  return { button: startButton, panelHost: host, start: startFlow };
}
