import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { childHomeFolderLoader } from "../../components/place-folder-loader.js";
import { pathPicker } from "../../components/path-picker.js";
import { field, textInput, validateName, selectInput, setSelectChoices } from "../../components/form.js";
import { deleteControl } from "../../components/confirm.js";
import { connectionHash, connectionProviderId } from "../../components/provider-connections.js";
import { NEW_CONNECTION } from "./helpers.js";

export function suggestConnectionId(provider, kind, claudeAuthMode, connections) {
  const base = (provider || "connection").trim().toLowerCase().replace(/[^a-z0-9-]+/g, "-") || "connection";
  const method = kind === "api_key" ? "apikey"
    : kind === "endpoint" ? "endpoint"
      : base === "claude" && claudeAuthMode === "secret" ? "token" : "cli";
  const taken = new Set((connections || []).map((item) => (typeof item === "string" ? item : item?.id)));
  const id = `${base}-${method}`;
  if (!taken.has(id)) return id;
  let n = 2;
  while (taken.has(`${id}-${n}`)) n += 1;
  return `${id}-${n}`;
}

// Where a connection runs: this machine (shared or isolated login) or an enrolled Child.
const HOST_MACHINES = [
  { value: "local", label: "This machine" },
  { value: "isolated", label: "This machine · isolated login" },
];

const machineLabel = (on) => (on.startsWith("child:") ? `${on.slice("child:".length)} (not enrolled)` : on);

/** Adds the enrolled Children to the machine choices; revoked ones are left out, offline ones stay (marked). */
export async function loadMachineChoices(select, loadChildren = () => api.children()) {
  let children = [];
  try { children = (await loadChildren()).children || []; } catch { return; /* This machine stays choosable. */ }
  const childChoices = children.filter((child) => !child.revoked).map((child) => ({
    value: `child:${child.name}`, label: child.connected === false ? `${child.name} · offline` : child.name,
  }));
  setSelectChoices(select, [...HOST_MACHINES, ...childChoices], { staleLabel: machineLabel });
}

export function connectionForm(conn, isNew, secretNames, connections, refresh, tracker, { onError = null, defaultProvider = "", backHash = "#/providers" } = {}) {
  const start = conn || {};
  const auth = start.auth || { kind: "subscription" };
  const provider = isNew ? (start.provider || start.profile || defaultProvider || "claude") : (Object.hasOwn(start, "profile") ? (start.profile ?? "") : (start.provider ?? ""));
  const id = textInput(isNew ? suggestConnectionId(provider, auth.kind, "config_dir", connections) : start.id, { required: true, disabled: !isNew, "aria-label": "Connection ID" });
  const driver = selectInput(start.driver || ({ claude: "claude", codex: "codex", openai: "openai", openai_compat: "openai" }[provider] || "acp"), ["claude", "codex", "acp", "openai"]);
  const profile = textInput(provider, { "aria-label": "Provider declaration" });
  const placement = selectInput(start.on || "local", HOST_MACHINES, { required: true, "aria-label": "Machine" },
    { staleLabel: machineLabel });
  loadMachineChoices(placement);
  const kind = selectInput(auth.kind, ["subscription", "api_key", "local_llm"]);
  const configDir = textInput(auth.config_dir || "");
  const home = textInput(auth.home || "");
  const secret = textInput(auth.secret || "", { list: "connection-secret-names", autocomplete: "off" });
  const env = textInput(auth.env || "", { placeholder: "API_KEY_ENV_NAME" });
  const baseUrl = textInput(auth.base_url || "", { placeholder: "https://api.example.com/v1" });
  const dataPolicy = selectInput(start.data_policy === "trains" ? "training_allowed" : start.data_policy || "no_training", ["no_training", "training_allowed", "unknown"]);
  const showQuota = el("input", { type: "checkbox", checked: start.show_quota !== false });
  const pathFields = [["Config directory", configDir], ["Home directory", home]].map(([label, input]) => {
    input.setAttribute("aria-label", label);
    const caption = el("span", { class: "field-label" }, label);
    return { input, caption, node: el("div", { class: "field" }) };
  });
  let pickerMachine;
  const syncPathPickers = () => {
    const machine = placement.value;
    if (machine === pickerMachine) return;
    pickerMachine = machine;
    const options = { directories: true };
    if (machine.startsWith("child:")) {
      const name = machine.slice("child:".length);
      Object.assign(options, {
        loader: childHomeFolderLoader(name),
        title: `Folders on ${name}`,
        browseWhere: `folders on ${name}`,
        recover: { label: "Go to home folder", path: "" },
        initialPath: "",
      });
    }
    for (const { input, caption, node } of pathFields) {
      node.replaceChildren(caption, pathPicker(input, options));
    }
  };
  placement.addEventListener("change", syncPathPickers);
  syncPathPickers();
  const keyFields = [field("Secret name", secret), field("Environment variable", env)];
  const endpointField = field("Base URL", baseUrl);
  const sync = () => {
    pathFields.forEach(({ node }) => { node.hidden = kind.value !== "subscription"; });
    keyFields.forEach((node) => { node.hidden = kind.value !== "api_key"; });
    endpointField.hidden = kind.value === "subscription";
    baseUrl.required = kind.value === "local_llm";
  };
  // 自動入力は名前に追従させ、利用者が消去・編集した値は尊重する。
  let suggestedDir = "";
  let configDirEdited = Boolean(configDir.value);
  const syncConfigDir = () => {
    if (!isNew || configDirEdited || configDir.value !== suggestedDir) return;
    const name = id.value.trim();
    const eligible = !home.value.trim() && ["claude", "codex", "acp"].includes(driver.value)
      && kind.value === "subscription" && placement.value.trim() === "isolated";
    suggestedDir = eligible && name ? `~/.local/share/kotoyose/auth/${name}` : "";
    configDir.value = suggestedDir;
  };
  configDir.addEventListener("input", () => { configDirEdited = true; });
  home.addEventListener("input", syncConfigDir);
  id.addEventListener("input", syncConfigDir);
  driver.addEventListener("change", syncConfigDir);
  placement.addEventListener("input", syncConfigDir);
  placement.addEventListener("change", syncConfigDir);
  kind.addEventListener("change", () => {
    sync();
    syncConfigDir();
  });
  sync();
  syncConfigDir();
  const status = el("p", { class: "error", role: "alert" });
  const save = el("button", { class: "btn btn-primary", type: "submit" }, isNew ? "Create connection" : "Save changes");
  const remove = isNew ? null : deleteControl({ label: "Delete connection", onDelete: () => api.deleteConnection(start.id), status, backHash, onDeleted: () => tracker.markClean(), setBusy: (busy) => { save.disabled = busy; } });
  const form = el("form", { class: "form", onsubmit: async (event) => {
    event.preventDefault();
    if (save.disabled) return;
    const target = validateName(id.value, isNew);
    const fail = (message) => { status.textContent = message; onError?.(); };
    if (target.error || target.name === NEW_CONNECTION) { fail(target.error || '"new" is reserved.'); return; }
    if (!/^(local|isolated|child:[A-Za-z0-9_.-]+)$/.test(placement.value.trim())) { fail("Choose a machine."); return; }
    const optional = (input) => input.value.trim() || null;
    const authBody = kind.value === "subscription" ? { kind: "subscription", config_dir: optional(configDir), home: optional(home) }
      : kind.value === "api_key" ? { kind: "api_key", secret: optional(secret), env: optional(env), base_url: optional(baseUrl) }
        : { kind: "local_llm", base_url: baseUrl.value.trim() };
    save.disabled = true;
    status.textContent = "";
    try {
      const body = {
        driver: driver.value, provider: optional(profile), on: placement.value.trim(),
        auth: authBody, data_policy: dataPolicy.value, show_quota: showQuota.checked,
      };
      await api.putConnection(target.name, body);
      tracker.markClean();
      if (isNew) location.hash = connectionHash(target.name, connectionProviderId(body));
      else await refresh();
    } catch (error) { fail(error.message); }
    finally { save.disabled = false; }
  } }, el("div", { class: "form-grid" }, field("Connection ID", id), field("Driver", driver), field("Provider declaration", profile), field("Machine", placement), field("Authentication", kind), ...pathFields.map(({ node }) => node), ...keyFields, endpointField, field("Data policy", dataPolicy), field("Show quota on Dashboard", showQuota)),
    el("datalist", { id: "connection-secret-names" }, secretNames.map((name) => el("option", { value: name }))),
    status, el("div", { class: "form-actions" }, remove, save));
  tracker.attach(form);
  return form;
}
