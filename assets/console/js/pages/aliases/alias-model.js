// Alias forms: the Flat form (one connection and model) and Compose from parts (a model, a toolset and a named place
// from the library). DOM-free: the form renders these values and saves the bodies built here.

import { orNull } from "../library-components/component-model.js";

/** The two forms an alias can be edited in. */
export const ALIAS_FORMS = Object.freeze([
  Object.freeze({ value: "flat", label: "Flat" }),
  Object.freeze({ value: "compose", label: "Compose from parts" }),
]);

/** The form a saved alias opens in: Compose when it holds a compose reference, Flat otherwise. */
export function aliasFormOf(alias) {
  return alias?.compose ? "compose" : "flat";
}

/** The `compose` object of a Compose alias. An empty toolset or approval preset is left out. */
export function composeRef({ model, effort, place, toolset = null, approval = null }) {
  const ref = { model, place };
  if (effort) ref.effort = effort;
  const toolsetName = orNull(toolset);
  const preset = orNull(approval);
  if (toolsetName !== null) ref.toolset = toolsetName;
  if (preset !== null) ref.approval = preset;
  return ref;
}

/**
 * PUT body of a Compose alias: the reference and the description, timeout and fixed key. The flat fields (connection,
 * model, …) are not sent, so saving a flat alias in Compose mode drops them.
 */
export function composeAliasBody({ model, effort, place, toolset, approval, description, timeout_seconds, fixed_conversation_key }) {
  return {
    compose: composeRef({ model, effort, place, toolset, approval }),
    description,
    timeout_seconds,
    fixed_conversation_key,
  };
}

/**
 * PUT body of a Flat alias from `[key, value]` pairs. A control that reports `undefined` (its "Default" choice) is
 * left out, so the server keeps its default for that field.
 */
export function flatAliasBody(entries) {
  return Object.fromEntries(entries.filter(([, value]) => value !== undefined));
}

export function aliasComposePrefill(query) {
  const raw = query?.get("compose");
  if (!raw) return null;
  let compose;
  try {
    compose = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!compose || !["model", "place"].every((key) => typeof compose[key] === "string" && compose[key].trim())) return null;
  if (!["effort", "toolset", "approval"].every((key) => compose[key] == null || typeof compose[key] === "string")) return null;
  return composeRef(compose);
}
