import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { childHomeFolderLoader } from "../../components/place-folder-loader.js";
import { pathPicker } from "../../components/path-picker.js";
import { field, textInput, validateName, selectInput, setSelectChoices } from "../../components/form.js";
import { createDirtyTracker } from "../../components/peek.js";
import { editorHeader, moreMenu } from "../../components/settings-parts.js";
import { errorLine } from "../../components/states.js";
import { CONNECTION_AUTH_LABELS, connectionHash, connectionProviderId } from "../../components/provider-connections.js";
import { NEW_CONNECTION } from "./helpers.js";

const CONNECTION_ID_SUFFIX = { subscription: "sub", api_key: "apikey", local_llm: "endpoint" };
const AUTH_CHOICES = Object.keys(CONNECTION_ID_SUFFIX).map((kind) => ({ value: kind, label: CONNECTION_AUTH_LABELS[kind] }));

export function suggestConnectionId(provider, kind, connections) {
  const base = (provider || "connection").trim().toLowerCase().replace(/[^a-z0-9-]+/g, "-") || "connection";
  const method = CONNECTION_ID_SUFFIX[kind];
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

export function connectionForm(conn, { secrets, connections, refresh, defaultProvider, backHash, badge }) {
  const isNew = conn === null;
  const start = conn || {};
  const provider = isNew
    ? (defaultProvider === "openai_compat" ? "openai" : defaultProvider || "claude")
    : (Object.hasOwn(start, "profile") ? start.profile : start.provider) ?? "";
  const driverId = start.driver || ({ claude: "claude", codex: "codex", openai: "openai", openai_compat: "openai" }[provider] || "acp");
  const auth = start.auth || { kind: isNew && driverId === "openai" ? "api_key" : "subscription" };
  let suggestedId = isNew ? suggestConnectionId(provider, auth.kind, connections) : null;
  const id = textInput(suggestedId ?? start.id, { required: true, disabled: !isNew, "aria-label": "Connection ID" });
  const driver = selectInput(driverId, ["claude", "codex", "acp", "openai"], { "aria-label": "Driver" });
  const profile = textInput(provider, { "aria-label": "Provider declaration" });
  const placement = selectInput(start.on || "local", HOST_MACHINES, { required: true, "aria-label": "Machine" },
    { staleLabel: machineLabel });
  loadMachineChoices(placement);
  const kind = selectInput(auth.kind, AUTH_CHOICES, { "aria-label": "Authentication" });
  const configDir = textInput(auth.config_dir || "");
  const home = textInput(auth.home || "");
  const savedReference = auth.secret || "";
  const secretName = savedReference.replace(/^secret:/, "");
  const secretChoices = secrets.map(({ name, set }) => ({
    value: name === secretName ? savedReference : name,
    label: set === false ? `${name} (not set)` : name,
  }));
  const defaultSecret = isNew ? secrets.find(({ set }) => set === true)?.name : null;
  const secret = selectInput(defaultSecret || savedReference, [
    ...secretChoices, { value: "", label: "Environment variable…" },
  ], { "aria-label": "Secret name" }, {
    staleLabel: (reference) => reference.startsWith("env:")
      ? `env: ${reference.slice(4)}` : `${secretName} (not set)`,
  });
  const env = textInput(auth.env || "", { placeholder: "API_KEY_ENV_NAME", "aria-label": "Environment variable" });
  const baseUrl = textInput(auth.base_url || "", { placeholder: "https://api.example.com/v1" });
  const dataPolicy = selectInput(start.data_policy === "trains" ? "training_allowed" : start.data_policy || "no_training", ["no_training", "training_allowed", "unknown"], { "aria-label": "Data policy" });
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
  const secretField = field("Secret name", secret);
  const manageSecrets = el("div", { class: "wide" }, el("a", { href: "#/settings/secrets" }, "Manage Secrets"));
  const envField = field("Environment variable", env);
  const endpointField = field("Base URL", baseUrl);
  const sync = () => {
    pathFields.forEach(({ node }) => { node.hidden = kind.value !== "subscription"; });
    secretField.hidden = manageSecrets.hidden = kind.value !== "api_key";
    envField.hidden = kind.value !== "api_key" || Boolean(secret.value);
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
  secret.addEventListener("change", sync);
  configDir.addEventListener("input", () => { configDirEdited = true; });
  home.addEventListener("input", syncConfigDir);
  id.addEventListener("input", syncConfigDir);
  driver.addEventListener("change", syncConfigDir);
  placement.addEventListener("input", syncConfigDir);
  placement.addEventListener("change", syncConfigDir);
  kind.addEventListener("change", () => {
    if (isNew && id.value === suggestedId) {
      suggestedId = suggestConnectionId(provider, kind.value, connections);
      id.value = suggestedId;
    }
    sync();
    syncConfigDir();
  });
  sync();
  syncConfigDir();
  const formId = "provider-connection-form";
  const status = errorLine();
  const save = el("button", { class: "btn btn-primary", type: "submit", form: formId }, isNew ? "Create" : "Save");
  const unsaved = el("span", { class: "unsaved", role: "status" }, "Unsaved");
  const optional = (input) => input.value.trim() || null;
  let savedAuth = auth;
  const readKeyAuth = () => {
    const reference = secret.value || null;
    const fallback = reference === savedAuth.secret ? savedAuth.env : undefined;
    return {
      kind: "api_key", secret: reference,
      ...(!reference ? { env: optional(env) } : fallback != null ? { env: fallback } : {}),
      base_url: optional(baseUrl),
    };
  };
  const readBody = () => ({
    driver: driver.value, provider: optional(profile), on: placement.value.trim(),
    auth: kind.value === "subscription" ? { kind: "subscription", config_dir: optional(configDir), home: optional(home) }
      : kind.value === "api_key" ? readKeyAuth() : { kind: "local_llm", base_url: baseUrl.value.trim() },
    data_policy: dataPolicy.value, show_quota: showQuota.checked,
  });
  const snapshot = (body) => JSON.stringify([id.value.trim(), body]);
  let baseline = snapshot(readBody());
  let busy = false;
  const tracker = createDirtyTracker(null, { isChanged: () => snapshot(readBody()) !== baseline });
  const syncActions = () => {
    const dirty = tracker.isDirty();
    save.disabled = busy || (!isNew && !dirty);
    unsaved.hidden = !dirty;
  };
  tracker.onChange(syncActions);
  const setBusy = (value) => { busy = value; syncActions(); };
  const remove = isNew ? null : moreMenu([{
    label: "Delete",
    danger: true,
    onSelect: async () => {
      if (busy) throw new Error("A save is in progress.");
      setBusy(true);
      try {
        await api.deleteConnection(start.id);
        tracker.release();
        location.hash = backHash;
      } finally {
        setBusy(false);
      }
    },
  }]);
  const header = editorHeader({
    name: el("h2", { class: "editor-name mono" }, isNew ? "New connection" : start.id),
    badge,
    status,
    actions: [unsaved, save, remove],
  });
  const form = el("form", { id: formId, class: "form", onsubmit: async (event) => {
    event.preventDefault();
    if (save.disabled) return;
    const target = validateName(id.value, isNew);
    if (target.error || target.name === NEW_CONNECTION) {
      status.textContent = target.error || '"new" is reserved.';
      return;
    }
    const body = readBody();
    if (!/^(local|isolated|child:[A-Za-z0-9_.-]+)$/.test(body.on)) {
      status.textContent = "Choose a machine.";
      return;
    }
    const submitted = snapshot(body);
    setBusy(true);
    status.textContent = "";
    try {
      await api.putConnection(target.name, body);
      savedAuth = body.auth;
      baseline = submitted;
      if (!form.isConnected) return;
      if (isNew) {
        tracker.release();
        location.hash = connectionHash(target.name, connectionProviderId(body));
      } else if (!tracker.isDirty()) {
        await refresh();
      }
    } catch (error) {
      status.textContent = error.message;
    } finally {
      setBusy(false);
    }
  } }, el("div", { class: "form-grid" },
    isNew ? field("Connection ID", id) : null, field("Driver", driver), field("Provider declaration", profile),
    field("Machine", placement), field("Authentication", kind), ...pathFields.map(({ node }) => node),
    secretField, envField, manageSecrets, endpointField, field("Data policy", dataPolicy),
    field("Show quota on Dashboard", showQuota)));
  tracker.attach(form);
  syncActions();
  return { form, header, isDirty: tracker.isDirty };
}
