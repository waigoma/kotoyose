import { api } from "../../api.js";
import { dot, el } from "../../dom.js";
import { authLabel, authTone } from "../../format.js";
import { field } from './helpers.js';

export function claudeTokenSection(conn, setSecretNames, refresh, tracker) {
  const isEnv = Boolean(conn.secret && conn.secret.startsWith("env:"));
  const configured = Boolean(conn.secret && !isEnv && setSecretNames.has(conn.secret));
  const section = el("div", { class: "sub-section" },
    el("div", { class: "sub-head" },
      el("h3", { class: "sub-title" }, "Claude subscription token"),
      el("span", { class: "row-status mono small" },
        dot(isEnv ? "positive" : configured ? "positive" : "warning"),
        isEnv
          ? `Env (${conn.secret})`
          : configured
            ? `Secret configured (${conn.secret})`
            : `Missing (${conn.secret || "none"})`)),
    el("p", { class: "small" },
      isEnv
        ? "Reads token from server environment."
        : "Use Issue token above to generate and store a token via the official Claude Code CLI, or paste one manually below."));

  if (isEnv) {
    section.append(el("p", { class: "hint" },
      `This connection reads ${conn.secret.slice(4)} from the server environment. Switch Secret to a store name above to manage it here.`));
    return section;
  }
  if (!conn.secret) {
    section.append(el("p", { class: "error small" }, "Configure a secret name above before saving a token."));
    return section;
  }

  const tokenInput = el("input", {
    class: "input input-mono",
    type: "password",
    autocomplete: "off",
    value: "",
    placeholder: `Paste claude setup-token value for ${conn.secret}`,
    "aria-label": "Claude setup-token value",
  });
  const feedback = el("p", { class: "small", role: "status" });
  const saveButton = el("button", { class: "btn btn-primary btn-sm", type: "submit" }, "Save token");
  const form = el("form", {
    class: "form",
    onsubmit: async (event) => {
      event.preventDefault();
      feedback.className = "small";
      feedback.textContent = "";
      const tokenValue = tokenInput.value.trim();
      if (!tokenValue) {
        feedback.className = "error small";
        feedback.textContent = "Paste a token from `claude setup-token` first.";
        return;
      }
      saveButton.disabled = true;
      tokenInput.disabled = true;
      try {
        await api.putSecret(conn.secret, tokenValue, "Claude subscription OAuth token");
        tokenInput.value = "";
        tracker.markClean();
        feedback.textContent = `Saved to secret '${conn.secret}'.`;
        await refresh();
      } catch (failure) {
        feedback.className = "error small";
        feedback.textContent = failure.message;
      } finally {
        tokenInput.value = "";
        saveButton.disabled = false;
        tokenInput.disabled = false;
      }
    },
  },
  field(`Write-only token -> secret '${conn.secret}'`, tokenInput, { wide: true }),
  feedback,
  el("div", { class: "form-actions" },
    el("span", { class: "hint" }, "Fallback (terminal): claude setup-token. Saved values are never displayed back."),
    saveButton));
  tracker.attach(form);
  section.append(form);
  return section;
}

export function cliConfigDirSection(conn, state, cli) {
  const isPrintCli = Boolean(cli?.profile);
  const terminal = cli?.terminal;
  const quote = (value) => "'" + value.replaceAll("'", `'"'"'`) + "'";
  const cmd = terminal && [
    ...Object.entries(terminal.env_paths).map(([key, path]) => {
      const resolved = path === "." ? conn.config_dir : `${conn.config_dir}/${path}`;
      return `${key}=${quote(resolved)}`;
    }),
    ...Object.entries(terminal.env).map(([key, value]) => `${key}=${quote(value)}`),
    ...terminal.argv,
  ].join(" ");
  const heading = isPrintCli ? "CLI login" : "Claude CLI login";
  const intro = isPrintCli
    ? "Click Log in above to sign in through the official CLI."
    : "Click Log in above to sign in through the official Claude Code CLI.";
  const footer = isPrintCli
    ? "The official CLI stores credentials in its dedicated login home."
    : "The official Claude Code CLI manages credentials inside its own config directory; Kotoyose only acts as a terminal for login and runs /usage.";
  const copyFeedback = el("span", { class: "hint mono", role: "status" });
  const copyBtn = el("button", {
    class: "btn btn-sm",
    type: "button",
    onclick: async () => {
      try {
        if (navigator.clipboard && navigator.clipboard.writeText) {
          await navigator.clipboard.writeText(cmd);
          copyFeedback.textContent = "Copied";
        } else {
          copyFeedback.textContent = "Clipboard unavailable";
        }
      } catch (_err) {
        copyFeedback.textContent = "Copy failed";
      }
    },
  }, "Copy");
  return el("div", { class: "sub-section" },
    el("div", { class: "sub-head" },
      el("h3", { class: "sub-title" }, heading),
      el("span", { class: "row-status mono small" },
        dot(authTone(state.auth)),
        authLabel(state))),
    el("p", { class: "small" }, intro),
    !cmd ? null : el("p", { class: "hint" },
      "Fallback (terminal): ",
      el("code", { class: "mono" }, cmd),
      terminal.follow_up ? " then " : null,
      terminal.follow_up ? el("code", { class: "mono" }, terminal.follow_up) : null,
      " ",
      copyBtn,
      " ",
      copyFeedback),
    el("p", { class: "hint" }, footer));
}
