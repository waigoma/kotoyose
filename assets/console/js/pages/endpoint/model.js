// Endpoint: constants and pure helpers for clients.

import { encodeSegment } from "../../core/api.js";
import { count } from "../../core/format.js";

export const NEW_CLIENT = "__new__";
export const CLIENT_NAME_RE = /^[a-z0-9][a-z0-9-]{0,63}$/;

export const PLACE_LABELS = [
  ["local", "Host"],
  ["isolated", "Jail"],
];
export const SURFACE_OPTIONS = [
  ["read", "Read"],
  ["write", "Write"],
  ["full", "Full"],
];
const SURFACE_LABELS = Object.fromEntries(SURFACE_OPTIONS);

export function clientHash(name) {
  return `#/settings/endpoint/clients/${encodeSegment(name)}`;
}

export function formatPlace(place) {
  const found = PLACE_LABELS.find(([value]) => value === place);
  return found ? found[1] : place;
}

export function clientSummaryParts(client) {
  const models = (client.aliases || []).includes("*")
    ? "All models"
    : ((client.aliases || []).join(", ") || "no models");
  const places = (client.places || []).map(formatPlace).join(", ") || "none";
  const surface = client.max_surface ? (SURFACE_LABELS[client.max_surface] || client.max_surface) : "Unrestricted";
  const roots = client.workspace_roots || [];
  const workspaces = roots.length === 0 ? "chat only" : `${count(roots.length)} workspace${roots.length === 1 ? "" : "s"}`;
  return [`Models: ${models}`, `Places: ${places}`, `Max permission: ${surface}`, workspaces];
}

/** Child places a client may use that no enrolled child provides. `enrolled` is null when children could not be loaded. */
export function unenrolledPlaces(client, enrolled) {
  if (enrolled === null) return [];
  return (client.places || []).filter((place) => place.startsWith("child:") && !enrolled.has(place));
}
