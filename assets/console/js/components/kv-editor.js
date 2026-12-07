// Key / value rows (MCP headers, environment variables). Each value is either typed directly or a `secret:NAME`
// reference picked from the Secrets store, so credentials do not have to live in the configuration file.

import { el } from "../core/dom.js";
import { field, secretInput, segmentedControl, selectInput, textInput } from "./form.js";
import { pickerButton } from "./settings-parts.js";

const PREVIEW_MASK = "••••••••";
const SECRET_PREFIX = "secret:";
/** Header values may read `<Scheme> secret:NAME` (`Bearer secret:token`); the scheme is the "prefix". */
const SCHEME_REFERENCE = /^([A-Za-z][A-Za-z0-9._-]*) secret:(.*)$/;
const PREFIX_CHOICES = [{ value: "", label: "No prefix" }, "Bearer", "Basic", "Token"];
/** What the admin API sends in place of a stored credential; sending it back keeps the stored value. */
export const MASKED_VALUE = "***";

/** Key names that usually hold credentials, per kind of map (`secretKeyHint` values for headers and env). */
export const CREDENTIAL_KEYS = {
  headers: /^(proxy-)?authorization$|cookie|key|token|secret|password|auth/i,
  env: /key|token|secret|password|auth|credential/i,
};

/** Whether `key` matches `hint` (a RegExp or a predicate); false without either. */
export function looksSecret(hint, key) {
  if (!hint || !key) return false;
  if (hint instanceof RegExp) return hint.test(key);
  return typeof hint === "function" ? Boolean(hint(key)) : false;
}

/**
 * @param {object} options
 * @param {Record<string, string>} [options.value]
 * @param {string[]|null} [options.secretNames] names in the Secrets store; null when the store could not be listed
 *   (references are then kept as they are instead of being marked missing)
 * @param {RegExp|((key: string) => boolean)|null} [options.secretKeyHint] keys that should rather use a reference;
 *   a direct value under such a key gets a nudge
 * @param {string} [options.keyLabel]
 * @param {string} [options.addLabel]
 * @param {boolean} [options.prefixes] header mode: a secret reference may carry a scheme prefix (none / Bearer / Basic /
 *   Token) and is read as `"<Prefix> secret:NAME"`; an existing `Bearer secret:x` is split back into prefix and
 *   secret. A new reference under an `Authorization` key defaults to Bearer. Leave false for environment variables.
 * @param {boolean} [options.valueKinds=false] use compact Secret / Text controls and show a Sends preview with prefixes
 * @param {{valueLabel: string, showLabel: string, hideLabel: string, removeLabel: string, duplicateError: string}} [options.raw] Child のリテラル値を編集する設定
 * @returns {{ node: HTMLElement, read: () => Record<string, string> }} `read()` throws on a duplicate key, and on a
 *   hidden (masked) value whose key was renamed but whose value was not typed again
 */
export function kvEditor({ value = {}, secretNames = [], secretKeyHint = null, keyLabel = "Key", addLabel = "Add", prefixes = false, valueKinds = false, raw = null } = {}) {
  if (raw) return rawEditor(value, keyLabel, addLabel, raw);
  const rows = [];
  const list = el("div", { class: "kv-editor" });

  const addRow = (key = "", raw = "") => {
    const text = String(raw ?? "");
    const scheme = prefixes ? SCHEME_REFERENCE.exec(text) : null;
    const isSecret = text.startsWith(SECRET_PREFIX) || Boolean(scheme);
    const masked = text === MASKED_VALUE;
    const keyInput = textInput(key, { "aria-label": keyLabel, placeholder: keyLabel });
    let kind = isSecret ? "secret" : "value";
    const mode = valueKinds ? null : selectInput(kind,
      [{ value: "value", label: "Value" }, { value: "secret", label: "Secret" }], { "aria-label": "Value source" });
    const useSecret = () => (mode?.value ?? kind) === "secret";
    const changed = () => list.dispatchEvent(new Event("input", { bubbles: true }));
    const kindControl = mode ?? segmentedControl({
      label: "Value is",
      size: "sm",
      value: kind,
      options: [{ value: "secret", label: "Secret" }, { value: "value", label: "Text" }],
      onChange(next) {
        kind = next;
        syncMode();
        changed();
      },
    });
    const hiddenPlaceholder = valueKinds ? "hidden — leave to keep" : "set (hidden)";
    // A stored value the server hides is replaced, never shown: type a new one into a write-only input.
    const direct = masked
      ? secretInput({ "aria-label": "Value", placeholder: hiddenPlaceholder })
      : textInput(isSecret ? "" : text, { "aria-label": "Value", placeholder: "Value" });
    const current = scheme ? scheme[2] : isSecret ? text.slice(SECRET_PREFIX.length) : "";
    const listed = secretNames || [];
    const known = [...new Set([...listed, ...(current ? [current] : [])])].sort();
    const empty = secretNames ? "No secrets yet" : "Secrets unavailable";
    const secretOptions = [
      { value: "", label: known.length ? "Choose a secret" : empty },
      ...known.map((name) => ({
        value: name,
        label: !secretNames || listed.includes(name) ? name : `${name} (missing)`,
      })),
    ];
    const secret = valueKinds
      ? pickerButton({
        label: "Secret", value: current, options: secretOptions,
        onChange() {
          sync();
          changed();
        },
      })
      : selectInput(current, secretOptions, { "aria-label": "Secret" });
    const prefix = prefixes
      ? selectInput(scheme ? scheme[1] : "", PREFIX_CHOICES, { "aria-label": "Prefix" })
      : null;
    // The reference controls sit together in the value column; without prefixes the select stands alone.
    const reference = prefix ? el("div", { class: "kv-reference" }, prefix, secret) : secret;
    let prefixTouched = Boolean(scheme);
    const nudge = el("p", { class: "hint kv-hint" }, "Looks like a credential. Prefer a Secrets reference.");
    // The server keeps a hidden value only under its own key: a renamed key needs the value typed again.
    const rekeyHint = el("p", { class: "hint kv-hint" }, "Re-enter the value for the renamed key.");
    const remove = el("button", { class: "btn btn-sm btn-quiet-danger", type: "button", "aria-label": "Remove row" }, "Remove");
    const sends = valueKinds && prefixes ? el("div", { class: "kv-sends" }) : null;
    const node = el("div", { class: "kv-row kv-row--secret" },
      keyInput, kindControl, direct, reference, remove, nudge, rekeyHint, sends);
    const rekeyed = () => masked && keyInput.value.trim() !== key;
    const sync = () => {
      const secretMode = useSecret();
      direct.hidden = secretMode;
      secret.hidden = !secretMode;
      reference.hidden = !secretMode;
      if (prefix) prefix.hidden = !secretMode;
      const keepsMasked = masked && !rekeyed();
      direct.setAttribute("placeholder", keepsMasked ? hiddenPlaceholder : "Value");
      rekeyHint.hidden = secretMode || !rekeyed() || direct.value !== "";
      nudge.hidden = valueKinds || secretMode || !rekeyHint.hidden || !(direct.value || keepsMasked)
        || !looksSecret(secretKeyHint, keyInput.value.trim());
      if (sends) {
        const text = direct.value || (keepsMasked ? MASKED_VALUE : "");
        const preview = secretMode
          ? [prefix.value, PREVIEW_MASK].filter(Boolean).join(" ")
          : (masked && text) || text === MASKED_VALUE ? PREVIEW_MASK : text;
        const valuePreview = secretMode && !secret.value ? "" : preview;
        sends.textContent = `Sends: ${keyInput.value.trim()}:${valuePreview ? ` ${valuePreview}` : ""}`;
      }
    };
    const row = {
      node,
      read() {
        const name = keyInput.value.trim();
        if (!name) return null;
        if (useSecret()) {
          if (!secret.value) return [name, ""];
          return [name, `${prefix?.value ? `${prefix.value} ` : ""}${SECRET_PREFIX}${secret.value}`];
        }
        if (direct.value === "" && masked) {
          // An untouched masked value is sent back as the mask so the server keeps what it stored.
          if (!rekeyed()) return [name, MASKED_VALUE];
          throw new Error(`Re-enter the value for ${name}: the hidden value stays with ${key}.`);
        }
        return [name, direct.value];
      },
    };
    prefix?.addEventListener("change", () => {
      prefixTouched = true;
      sync();
    });
    function syncMode() {
      // Switching an Authorization header to a reference most likely wants `Bearer secret:NAME`.
      if (prefix && useSecret() && !prefixTouched && !prefix.value
        && keyInput.value.trim().toLowerCase() === "authorization") prefix.value = "Bearer";
      sync();
    }
    mode?.addEventListener("change", syncMode);
    keyInput.addEventListener("input", sync);
    direct.addEventListener("input", sync);
    remove.addEventListener("click", () => {
      rows.splice(rows.indexOf(row), 1);
      node.remove();
      list.dispatchEvent(new Event("input", { bubbles: true }));
    });
    sync();
    rows.push(row);
    list.append(node);
    return row;
  };

  for (const [key, raw] of Object.entries(value || {})) addRow(key, raw);
  const add = el("button", { class: "btn btn-sm", type: "button" }, addLabel);
  add.addEventListener("click", () => {
    addRow();
    list.dispatchEvent(new Event("input", { bubbles: true }));
  });

  return {
    node: el("div", { class: "kv-editor-wrap" }, list, el("div", {}, add)),
    read() {
      const result = {};
      for (const row of rows) {
        const entry = row.read();
        if (!entry) continue;
        const [key, text] = entry;
        if (Object.hasOwn(result, key)) throw new Error(`Duplicate key: ${key}`);
        result[key] = text;
      }
      return result;
    },
  };
}

function rawEditor(value, keyLabel, addLabel, { valueLabel, showLabel, hideLabel, removeLabel, duplicateError }) {
  const list = el("div", { class: "kv-editor" });
  const rows = new Map();
  const changed = () => list.dispatchEvent(new Event("input", { bubbles: true }));
  const addRow = (key = "", value = "") => {
    const name = textInput(key, { required: true, spellcheck: "false" });
    const secret = secretInput({ class: "input", spellcheck: "false" });
    secret.value = value;
    const reveal = el("button", { class: "btn btn-sm", type: "button" }, showLabel);
    reveal.addEventListener("click", () => {
      const hidden = secret.getAttribute("type") === "password";
      secret.setAttribute("type", hidden ? "text" : "password");
      reveal.textContent = hidden ? hideLabel : showLabel;
    });
    const remove = el("button", { class: "btn btn-sm", type: "button" }, removeLabel);
    const row = el("div", { class: "input-row" }, field(keyLabel, name), field(valueLabel, secret), reveal, remove);
    remove.addEventListener("click", () => {
      rows.delete(row);
      row.remove();
      changed();
    });
    rows.set(row, [name, secret]);
    list.append(row);
    return name;
  };
  for (const [key, initial] of Object.entries(value ?? {})) addRow(key, initial);
  const add = el("button", { class: "btn btn-sm", type: "button" }, addLabel);
  add.addEventListener("click", () => {
    addRow().focus();
    changed();
  });
  return {
    node: el("div", { class: "kv-editor-wrap" }, list, el("div", {}, add)),
    read() {
      const result = Object.create(null);
      for (const [key, value] of rows.values()) {
        if (Object.hasOwn(result, key.value)) throw new Error(duplicateError);
        result[key.value] = value.value;
      }
      return result;
    },
  };
}
