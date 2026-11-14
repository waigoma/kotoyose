// Routes: the list, and a detail/edit panel for the selected route. Uses the existing /admin/routes endpoints.

import { api } from "../api.js";
import { dot, el } from "../dom.js";
import { sanctionOf } from "../format.js";

// `new` is the create form's address, so no route can be opened under that name.
const NEW = "new";
const modelCache = new Map();

export function routeHash(name) {
  return `#/routes/${encodeURIComponent(name)}`;
}

/** route name → aliases that point at it (defaults included). */
export function aliasesByRoute(config) {
  const map = new Map();
  const presets = { defaults: config.defaults || {}, ...(config.models || {}) };
  for (const [alias, preset] of Object.entries(presets)) {
    if (!preset || !preset.route) continue;
    if (!map.has(preset.route)) map.set(preset.route, []);
    map.get(preset.route).push(alias);
  }
  return map;
}

/** Copy the route as stored, then overwrite the fields this form edits. Unknown fields (model_provider) survive. */
export function routeBody(base, values) {
  const body = { ...base };
  body.driver = values.driver;
  body.model = values.model.trim();
  body.credential = values.credential.trim();
  assignOptional(body, "endpoint", values.endpoint.trim());
  assignOptional(body, "pool", values.pool.trim());
  if (values.subscriptionOnly) body.subscription_only = true;
  else delete body.subscription_only;
  return body;
}

function assignOptional(body, key, value) {
  if (value) body[key] = value;
  else delete body[key];
}

function credentialEnvName(credential) {
  return credential && credential.startsWith("env:") ? credential.slice(4) : "";
}

/** Model suggestions for a provider. Cached per request shape; a failed lookup is not cached. */
export function suggestionsFor(provider, endpoint, credential) {
  const params = { endpoint_base_url: endpoint, endpoint_api_key_env: credentialEnvName(credential) };
  const key = JSON.stringify([provider, params]);
  if (!modelCache.has(key)) {
    const pending = api.providerModels(provider, params);
    modelCache.set(key, pending);
    pending.catch(() => modelCache.delete(key));
  }
  return modelCache.get(key);
}

function routeRow(name, route, sanction, aliases, selected) {
  const status = sanctionOf(sanction && sanction.sanction);
  return el("a", {
    class: "row route-row",
    href: routeHash(name),
    "aria-current": selected ? "true" : null,
  },
  el("div", { class: "row-main" },
    el("span", { class: "row-title mono" }, name),
    el("span", { class: "row-sub" }, `${route.driver} · ${route.model}`),
    aliases.length ? el("div", { class: "chips chips-top" }, aliases.map((alias) => el("span", { class: "chip" }, alias))) : null),
  el("span", { class: "row-status" }, dot(status.tone), status.label));
}

function listCard(config, selected, aliases) {
  const names = Object.keys(config.routes || {}).sort();
  const sanctions = config.route_sanctions || {};
  return el("section", { class: "card", "aria-label": "Route list" },
    el("div", { class: "card-head" },
      el("h2", { class: "card-title" }, "All routes"),
      el("span", { class: "mono small muted" }, String(names.length))),
    names.length === 0
      ? el("p", { class: "card-body muted" }, "No routes yet. Create one to connect an alias to a model.")
      : el("div", { class: "rows" }, names.map((name) => routeRow(
        name, config.routes[name], sanctions[name], aliases.get(name) || [], name === selected))));
}

function field(label, control, { wide = false, hint = null } = {}) {
  return el("label", { class: `field${wide ? " wide" : ""}` },
    el("span", { class: "field-label" }, label),
    control,
    hint);
}

function textInput(value, props = {}) {
  return el("input", { class: "input input-mono", type: "text", value: value || "", ...props });
}

function ackBox(name, sanction, refresh) {
  if (!sanction || sanction.sanction === "official") {
    return el("div", { class: "ack-box" },
      el("span", { class: "secondary" }, "Official route. No acknowledgement is needed."));
  }
  const acknowledged = sanction.sanction === "acknowledged";
  const reasons = acknowledged ? (sanction.ack && sanction.ack.reasons) || [] : sanction.sanction_reasons || [];
  const error = el("p", { class: "error", role: "alert" });
  const toggle = el("button", {
    type: "button",
    class: "switch",
    role: "switch",
    "aria-checked": acknowledged ? "true" : "false",
    "aria-label": "Acknowledged risk",
  });
  toggle.addEventListener("click", async () => {
    toggle.disabled = true;
    error.textContent = "";
    try {
      if (acknowledged) await api.revokeRouteAck(name);
      else await api.ackRoute(name);
      await refresh();
    } catch (failure) {
      error.textContent = failure.message;
      toggle.disabled = false;
    }
  });
  return el("div", { class: "ack-box" },
    el("div", { class: "ack-row" },
      el("div", { class: "ack-text" },
        el("span", {}, "Acknowledged risk"),
        el("span", { class: "small muted" }, acknowledged
          ? "Calls through this route are allowed for this version."
          : "Calls through this route are blocked until you acknowledge the risk.")),
      toggle),
    reasons.length ? el("ul", { class: "reasons" }, reasons.map((reason) => el("li", {}, reason))) : null,
    sanction.ack_stale
      ? el("p", { class: "error" }, "The route changed after it was acknowledged, so that acknowledgement no longer applies.")
      : null,
    sanction.ack
      ? el("span", { class: "small muted" },
        `Acknowledged by ${sanction.ack.acknowledged_by} · ${sanction.ack.at}${sanction.ack.note ? ` · ${sanction.ack.note}` : ""}`)
      : null,
    error);
}

function deleteControl(name, setBusy, status) {
  let armed = false;
  const button = el("button", { class: "btn btn-danger", type: "button" }, "Delete route");
  button.addEventListener("click", async () => {
    if (!armed) {
      armed = true;
      button.textContent = "Confirm delete";
      status.textContent = "";
      return;
    }
    status.textContent = "";
    setBusy(true);
    try {
      await api.deleteRoute(name);
      location.hash = "#/routes";
    } catch (failure) {
      status.textContent = failure.message;
      setBusy(false);
      armed = false;
      button.textContent = "Delete route";
    }
  });
  return button;
}

function routeForm(config, name, route, refresh, secretNames = []) {
  const isNew = name === null;
  const drivers = Object.keys((config.catalog && config.catalog.drivers) || {}).sort();
  const pools = Object.keys(config.pools || {}).sort();
  const start = isNew ? {} : route;
  const status = el("p", { class: "error", role: "alert" });

  const nameInput = textInput(isNew ? "" : name, { placeholder: "route-name", "aria-label": "Route name" });
  const driverSelect = el("select", { class: "input", "aria-label": "Driver" },
    drivers.map((driver) => el("option", { value: driver }, driver)));
  driverSelect.value = start.driver || drivers[0] || "";
  const providerHint = el("span", { class: "hint" });
  const modelList = el("datalist", { id: "route-model-options" });
  const modelHint = el("span", { class: "hint" });
  const modelInput = textInput(start.model, {
    list: "route-model-options", autocomplete: "off", required: true, "aria-label": "Model",
  });
  const endpointInput = textInput(start.endpoint, { placeholder: "https://… (optional)", "aria-label": "Endpoint" });
  const credentialList = el("datalist", { id: "route-credential-options" },
    secretNames.map((secretName) => el("option", { value: `secret:${secretName}` })));
  const credentialInput = textInput(start.credential, {
    list: "route-credential-options",
    placeholder: "env:NAME or secret:NAME",
    required: true,
    "aria-label": "Credential",
  });
  const secretSelect = secretNames.length === 0 ? null : el("select", {
    class: "input",
    "aria-label": "Choose secret",
  }, [
    el("option", { value: "" }, "Choose stored secret…"),
    ...secretNames.map((secretName) => el("option", { value: `secret:${secretName}` }, `secret:${secretName}`)),
  ]);
  if (secretSelect) {
    if (String(start.credential || "").startsWith("secret:") && secretNames.includes(start.credential.slice(7))) {
      secretSelect.value = start.credential;
    }
    secretSelect.addEventListener("change", () => {
      if (secretSelect.value) {
        credentialInput.value = secretSelect.value;
      }
    });
  }
  const poolInput = textInput(start.pool, { list: "route-pool-options", placeholder: "(optional)", "aria-label": "Pool" });
  const poolList = el("datalist", { id: "route-pool-options" }, pools.map((pool) => el("option", { value: pool })));
  const subscriptionInput = el("input", { type: "checkbox", "aria-label": "Subscription only" });
  subscriptionInput.checked = Boolean(start.subscription_only);

  const values = () => ({
    driver: driverSelect.value,
    model: modelInput.value,
    endpoint: endpointInput.value,
    credential: credentialInput.value,
    pool: poolInput.value,
    subscriptionOnly: subscriptionInput.checked,
  });

  const showProvider = () => {
    const provider = ((config.catalog && config.catalog.drivers) || {})[driverSelect.value]?.provider;
    providerHint.textContent = provider ? `provider: ${provider}` : "";
    return provider;
  };
  showProvider();
  driverSelect.addEventListener("change", showProvider);

  modelInput.addEventListener("focus", async () => {
    const provider = showProvider();
    if (!provider) return;
    const current = values();
    try {
      const data = await suggestionsFor(provider, current.endpoint.trim() || null, current.credential.trim());
      modelList.replaceChildren(...(data.models || []).map((model) => {
        return el("option", { value: typeof model === "string" ? model : model.id });
      }));
      modelHint.textContent = data.warning || "";
    } catch (failure) {
      modelHint.textContent = `Suggestions unavailable: ${failure.message}`;
    }
  });

  const save = el("button", { class: "btn btn-primary", type: "submit" }, isNew ? "Create route" : "Save changes");
  const remove = isNew ? null : deleteControl(name, (busy) => setBusy(busy), status);
  const controls = [save, remove].filter(Boolean);
  const setBusy = (busy) => controls.forEach((control) => { control.disabled = busy; });

  const submit = async (event) => {
    event.preventDefault();
    status.textContent = "";
    const target = nameInput.value.trim();
    if (!target) {
      status.textContent = "Name is required.";
      return;
    }
    const body = routeBody(isNew ? {} : route, values());
    setBusy(true);
    try {
      if (isNew) {
        if (target === NEW) throw new Error("\"new\" is reserved for this form. Choose another name.");
        await api.createRoute(target, body);
        location.hash = routeHash(target);
        return;
      }
      await api.updateRoute(name, body);
      if (target !== name) {
        await api.renameRoute(name, target);
        location.hash = routeHash(target);
        return;
      }
      await refresh();
    } catch (failure) {
      status.textContent = failure.message;
      setBusy(false);
    }
  };

  const form = el("form", { class: "form", onsubmit: submit },
    el("div", { class: "form-grid" },
      field("Name", nameInput, { wide: true }),
      field("Driver", driverSelect, { hint: providerHint }),
      field("Model", el("div", { class: "field-stack" }, modelInput, modelList, modelHint)),
      field("Endpoint", endpointInput, { wide: true }),
      field("Credential", el("div", { class: "field-stack" }, credentialInput, credentialList, secretSelect)),
      field("Pool", el("div", { class: "field-stack" }, poolInput, poolList)),
      el("label", { class: "check wide" }, subscriptionInput,
        "Subscription only (this endpoint and credential are a subscription)")),
    status,
    el("div", { class: "form-actions" },
      el("span", { class: "hint" }, isNew ? null : "Changing the route makes an existing acknowledgement stale."),
      el("div", { class: "form-actions-end" }, remove, save)));
  return form;
}

function detailCard(config, selected, aliases, refresh, secretNames = []) {
  const panel = (...children) => el("aside", { class: "card", "aria-label": "Route detail" }, ...children);
  if (selected === null) {
    return panel(el("div", { class: "card-body muted" }, "Select a route to see its details, or create one."));
  }
  const isNew = selected === NEW;
  if (!isNew && !config.routes[selected]) {
    return panel(el("div", { class: "card-body stack" },
      el("p", { class: "error", role: "alert" }, `Route "${selected}" was not found.`),
      el("a", { href: "#/routes" }, "Back to routes")));
  }
  const route = isNew ? null : config.routes[selected];
  const sanction = isNew ? null : (config.route_sanctions || {})[selected];
  const usedBy = isNew ? [] : aliases.get(selected) || [];
  const sections = [routeForm(config, isNew ? null : selected, route, refresh, secretNames)];
  if (!isNew) {
    sections.push(ackBox(selected, sanction, refresh));
    sections.push(el("div", { class: "field-stack" },
      el("span", { class: "field-label" }, "Used by"),
      usedBy.length
        ? el("div", { class: "chips" }, usedBy.map((alias) => el("span", { class: "chip" }, alias)))
        : el("span", { class: "hint" }, "No alias points at this route.")));
  }
  return panel(
    el("div", { class: "card-head" },
      el("div", { class: "title-stack" },
        el("h2", { class: "card-title mono" }, isNew ? "New route" : selected),
        el("span", { class: "small muted" },
          isNew ? "A route names a driver, a model, and a credential." : sanctionOf(sanction && sanction.sanction).label))),
    el("div", { class: "card-body detail-body" }, sections));
}

export async function renderRoutes(main, { config, rest, refresh }) {
  const selected = rest[0] || null;
  const aliases = aliasesByRoute(config);
  const secretData = await api.secrets().catch(() => null);
  if (!main.isConnected) return;
  const secretNames = (secretData?.secrets || []).map((s) => s.name);
  main.append(
    el("header", { class: "page-head" },
      el("div", {},
        el("h1", { class: "page-title" }, "Routes"),
        el("p", { class: "page-sub" }, "Where a model call goes: driver, model and credential. Aliases point at a route.")),
      el("a", { class: "btn btn-primary", href: `#/routes/${NEW}` }, "New route")),
    el("div", { class: "split" },
      listCard(config, selected, aliases),
      detailCard(config, selected, aliases, refresh, secretNames)),
  );
}
