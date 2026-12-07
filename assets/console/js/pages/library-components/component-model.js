// Models, Toolsets and Places: DOM-free data for their forms. The server owns the rules (names, reasons, what a
// place can browse); this module only reads the catalog and shapes the PUT bodies from the values the form holds.

export const TEAM_COMPONENTS = Object.freeze([
  ["models", "Team models"], ["toolsets", "Team toolsets"], ["places", "Team places"],
]);

/** Where a place's machine is. Isolation is a host choice; a child place is always local to its Child. */
export const ISOLATION_CHOICES = Object.freeze([
  Object.freeze({ value: "local", label: "local (this host)" }),
  Object.freeze({ value: "isolated", label: "isolated (sandboxed on this host)" }),
]);

/** Trimmed text, or null when empty (the API stores absent optional text as null). */
export function orNull(text) {
  const value = String(text ?? "").trim();
  return value === "" ? null : value;
}

/** Compose aliases whose `compose[field]` is `name` (`field` is "model", "toolset" or "place"), sorted by name. */
export function composeUsers(catalog, field, name) {
  return (catalog?.aliases || [])
    .filter((alias) => alias.form === "compose" && alias.compose?.[field] === name)
    .map((alias) => alias.name)
    .sort();
}

/**
 * Effort steps a model's form offers. A known model uses its driver's steps from the catalog; a model whose
 * driver is mixed (no single driver) uses the effective list the catalog gives. A new model has no driver yet, so
 * it offers none until it is saved.
 */
export function modelEffortSteps(catalog, name) {
  const entry = (catalog?.models || []).find((model) => model.model_ref === name);
  if (!entry) return [];
  return entry.driver ? (catalog.effort_steps?.[entry.driver] || []) : (entry.efforts || []);
}

/** The machine value a place stores: "host" or "child:<name>". */
export function isChildMachine(on) {
  return String(on ?? "").startsWith("child:");
}

/** Machine choices: the host, then every enrolled Child (`/admin/children`). */
export function machineChoices(children = []) {
  return [
    { value: "host", label: "Host (this machine)" },
    ...children.map((child) => ({ value: `child:${child.name}`, label: `Child · ${child.name}` })),
  ];
}

/**
 * PUT body of a model. `form` holds the values as the controls show them; empty text becomes null and the lists
 * keep the order given.
 */
export function modelBody(form) {
  return {
    label: orNull(form.label),
    description: orNull(form.description),
    effort: orNull(form.effort),
    efforts: [...form.efforts],
    context_window: form.context_window ?? null,
    connections: [...form.connections],
    ...(form.cost ? { cost: form.cost } : {}),
    ...(form.price ? { price: { ...form.price } } : {}),
  };
}

const DEFAULT_AUTO_WAKE = 30;
const DEFAULT_CHILD_TIMEOUT_MINUTES = 60;

function parseOptionalNumber(raw) {
  if (typeof raw === "number") return Number.isFinite(raw) ? raw : null;
  const text = String(raw ?? "").trim();
  if (text === "") return null;
  const num = Number(text);
  return Number.isFinite(num) ? num : null;
}

function teamBody(form) {
  if (!form?.enabled) return null;
  const { models, toolsets, places, max_approval } = form;
  return { models, toolsets, places, ...(max_approval ? { max_approval } : {}) };
}

function backgroundBody(form) {
  if (!form || typeof form !== "object") return null;
  const autoWake = parseOptionalNumber(form.auto_wake);
  const timeoutMinutes = parseOptionalNumber(form.timeout_minutes);
  if (autoWake === null && timeoutMinutes === null) return null;
  return {
    auto_wake: autoWake ?? DEFAULT_AUTO_WAKE,
    timeout_minutes: timeoutMinutes ?? DEFAULT_CHILD_TIMEOUT_MINUTES,
  };
}

/** PUT body of a toolset. */
export function toolsetBody(form) {
  const team = teamBody(form.team);
  const background = backgroundBody(form.background);
  return {
    description: orNull(form.description),
    prompts: [...form.prompts],
    mcps: [...form.mcps],
    skills: [...form.skills],
    skills_mode: form.skills_mode,
    delegates: [...form.delegates],
    approval: orNull(form.approval),
    ...(team ? { team } : {}),
    ...(background ? { background } : {}),
  };
}

/** PUT body of a place. `isolation` is sent for the host only; a child place keeps the default (local). */
export function placeBody(form) {
  const body = { on: form.on };
  if (!isChildMachine(form.on)) body.isolation = form.isolation;
  return { ...body, cwd: orNull(form.cwd), roots: [...form.roots], description: orNull(form.description) };
}

/**
 * Approval preset choices from the catalog: the empty "Default" choice first (it names the catalog's default), then
 * every preset. A null catalog (it failed to load) leaves only the default.
 */
export function presetChoices(catalog) {
  return [
    { value: "", label: `Default (${catalog?.default_preset ?? "the server's default"})` },
    ...(catalog?.presets || []).map((preset) => ({ value: preset.id, label: preset.label })),
  ];
}

/** Where a folder button's folders are, for its name ("Browse server paths for …", "Browse folders on win for …"). */
export function machineBrowsePhrase(on) {
  return isChildMachine(on) ? `folders on ${String(on).slice("child:".length)}` : "server paths";
}

/** Heading of a place's folder picker: the machine its folders are on ("host" or "child:<name>"). */
export function machineFolderTitle(on) {
  return isChildMachine(on) ? `Folders on ${String(on).slice("child:".length)}` : "Folders on this machine";
}
