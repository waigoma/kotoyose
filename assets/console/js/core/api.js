// Thin wrapper over the existing admin API. Sends same-origin session cookies and CSRF header.

// Event views may render without a page context, so keep the most recently loaded catalog.
export let latestComponentCatalog = null;

export class ApiError extends Error {
  constructor(status, message, data = null) {
    super(message);
    this.status = status;
    this.data = data;
  }
}

/** Encode one URL path (or hash route) segment: a name that may contain "/", spaces or "#". */
export function encodeSegment(value) {
  return encodeURIComponent(value);
}

const enc = encodeSegment;

/** Encode each segment of a relative path, keeping the "/" between them. */
export function encodePath(path) {
  return String(path).split("/").map(enc).join("/");
}

const encPath = encodePath;

function describeDetail(status, data) {
  const detail = data && data.detail;
  if (typeof detail === "string") return detail;
  if (Array.isArray(detail)) {
    return detail
      .map((item) => {
        const field = (item.loc || []).slice(1).join(".");
        return field ? `${field}: ${item.msg}` : item.msg;
      })
      .join("; ");
  }
  if (data && data.error && typeof data.error.message === "string") {
    return data.error.message;
  }
  return `Request failed (${status})`;
}

function redirectToLogin() {
  const next = `${location.pathname}${location.search}${location.hash}`;
  location.assign(`/admin/login?next=${encodeURIComponent(next)}`);
}

async function sendFetch(method, path, { accept = "application/json", headers = {}, body = undefined, raw = undefined, signal = null, redirectOnUnauthorized = true } = {}) {
  const init = {
    method,
    credentials: "same-origin",
    headers: { Accept: accept, "X-Kotoyose-Admin": "1", ...headers },
  };
  if (signal && typeof signal === "object") init.signal = signal;
  if (raw !== undefined) {
    init.headers["Content-Type"] = "application/json";
    init.body = raw;
  } else if (body !== undefined) {
    init.headers["Content-Type"] = "application/json";
    init.body = JSON.stringify(body);
  }
  let response;
  try {
    response = await fetch(path, init);
  } catch (cause) {
    if (cause && cause.name === "AbortError") throw cause;
    throw new ApiError(0, "Could not reach the server.");
  }
  if (response.status === 401) {
    if (redirectOnUnauthorized) redirectToLogin();
    throw new ApiError(401, "Authentication required");
  }
  return response;
}

async function parseJsonSafe(response) {
  const text = await response.text();
  if (!text) return null;
  try {
    return JSON.parse(text);
  } catch {
    return null;
  }
}

async function request(method, path, body, options = {}) {
  const response = await sendFetch(method, path, {
    body,
    raw: options.raw,
    signal: options.signal,
    redirectOnUnauthorized: options.redirectOnUnauthorized,
  });
  const data = await parseJsonSafe(response);
  if (!response.ok) throw new ApiError(response.status, describeDetail(response.status, data), data);
  return data;
}

async function streamRequest(method, path, { headers = {}, body = undefined, signal = null } = {}) {
  const response = await sendFetch(method, path, {
    accept: "text/event-stream",
    headers,
    body,
    signal,
  });
  if (!response.ok) {
    const data = await parseJsonSafe(response);
    throw new ApiError(response.status, describeDetail(response.status, data), data);
  }
  return response;
}

export const api = {
  session: () => request("GET", "/admin/session"),
  logout: () => request("POST", "/admin/logout"),
  reloadConfig: () => request("POST", "/admin/reload"),
  config: () => request("GET", "/admin/config"),
  tools: () => request("GET", "/admin/tools"),
  machine: () => request("GET", "/admin/machine"),
  hostUpdate: (options) => request("GET", "/admin/host-update", undefined, options),
  hostUpdateCheck: () => request("POST", "/admin/host-update/check"),
  hostUpdateDownload: () => request("POST", "/admin/host-update/download"),
  hostUpdateApply: (interrupt = false) => request("POST", "/admin/host-update/apply", { interrupt }),
  hostUpdateCancel: () => request("POST", "/admin/host-update/cancel"),
  poolState: () => request("GET", "/admin/pools/state"),
  apiKeys: () => request("GET", "/admin/api-keys"),
  clients: () => request("GET", "/admin/clients"),
  stats: () => request("GET", "/admin/stats"),
  children: () => request("GET", "/admin/children"),
  secrets: () => request("GET", "/admin/secrets"),
  providerDeclarations: () => request("GET", "/admin/provider-declarations"),
  refreshAllConnections: ({ async: asyncMode = false } = {}) =>
    request("POST", asyncMode ? "/admin/connections/refresh?async=1" : "/admin/connections/refresh", {}),
  browse: (path) => request("GET", path ? `/admin/browse?path=${enc(path)}` : "/admin/browse"),
  skillLimits: () => request("GET", "/admin/settings/skill-limits"),
  saveSkillLimits: (limits) => request("PUT", "/admin/settings/skill-limits", limits),
  saveProviderOrder: (providerOrder) => request("PUT", "/admin/settings/provider-order", { provider_order: providerOrder }),
  connections: ({ cached = false } = {}) =>
    request("GET", cached ? "/admin/connections?cached=1" : "/admin/connections"),
  putConnection: (name, body) => request("PUT", `/admin/connections/${enc(name)}`, body),
  deleteConnection: (name) => request("DELETE", `/admin/connections/${enc(name)}`),
  aliases: () => request("GET", "/admin/aliases"),
  putAlias: (name, body) => request("PUT", `/admin/aliases/${enc(name)}`, body),
  deleteAlias: (name) => request("DELETE", `/admin/aliases/${enc(name)}`),
  componentsCatalog: async () => {
    const catalog = await request("GET", "/admin/components/catalog");
    latestComponentCatalog = catalog;
    return catalog;
  },
  models: () => request("GET", "/admin/models"),
  putModel: (ref, body) => request("PUT", `/admin/models/${enc(ref)}`, body),
  deleteModel: (ref) => request("DELETE", `/admin/models/${enc(ref)}`),
  refreshModels: () => request("POST", "/admin/models/refresh"),
  toolsets: () => request("GET", "/admin/toolsets"),
  putToolset: (name, body) => request("PUT", `/admin/toolsets/${enc(name)}`, body),
  deleteToolset: (name) => request("DELETE", `/admin/toolsets/${enc(name)}`),
  places: () => request("GET", "/admin/places"),
  putPlace: (name, body) => request("PUT", `/admin/places/${enc(name)}`, body),
  deletePlace: (name) => request("DELETE", `/admin/places/${enc(name)}`),
  projects: () => request("GET", "/admin/projects"),
  putProject: (name, body) => request("PUT", `/admin/projects/${enc(name)}`, body),
  deleteProject: (name) => request("DELETE", `/admin/projects/${enc(name)}`),
  tags: () => request("GET", "/admin/tags"),
  putTags: (kind, name, tags) => request("PUT", `/admin/tags/${enc(kind)}/${enc(name)}`, { tags }),
  childHomeFolders: (name, path = null) =>
    request("GET", `/admin/children/${enc(name)}/home-folders${path ? `?path=${enc(path)}` : ""}`),
  placeFolders: (place, path = null) =>
    request("GET", path ? `/admin/places/${enc(place)}/folders?path=${enc(path)}` : `/admin/places/${enc(place)}/folders`),
  createPlaceFolder: (place, path) => request("POST", `/admin/places/${enc(place)}/folders`, { path }),
  recentFolders: (place) => request("GET", `/admin/places/${enc(place)}/folders/recent`),
  pools: () => request("GET", "/admin/pools"),
  putPool: (name, body) => request("PUT", `/admin/pools/${enc(name)}`, body),
  deletePool: (name) => request("DELETE", `/admin/pools/${enc(name)}`),
  mcps: () => request("GET", "/admin/mcps"),
  putMcp: (name, body) => request("PUT", `/admin/mcps/${enc(name)}`, body),
  deleteMcp: (name) => request("DELETE", `/admin/mcps/${enc(name)}`),
  prompts: () => request("GET", "/admin/prompts"),
  putPrompt: (name, body) => request("PUT", `/admin/prompts/${enc(name)}`, body),
  deletePrompt: (name) => request("DELETE", `/admin/prompts/${enc(name)}`),
  skills: () => request("GET", "/admin/skills"),
  putSkill: (name, body) => request("PUT", `/admin/skills/${enc(name)}`, body),
  deleteSkill: (name) => request("DELETE", `/admin/skills/${enc(name)}`),
  // Cached connection state of every MCP server (older backends answer 404), and a re-check of all or some.
  mcpStatus: () => request("GET", "/admin/mcps/status"),
  refreshMcpStatus: (names = null) => request("POST", "/admin/mcps/status/refresh", names ? { names } : {}),
  renameMcp: (name, next) => request("POST", `/admin/mcps/${enc(name)}/rename`, { name: next }),
  // Check a definition from the form without saving it; `name` (the saved name, null for a new server) lets the
  // server fill in masked values it already stores.
  checkMcpDraft: (name, server) => request("POST", "/admin/mcps/check", { name: name ?? null, server }),
  // `keys`: [{ section: "headers"|"env", key }] — only these direct values move.
  moveMcpSecrets: (name, keys) => request("POST", `/admin/mcps/${enc(name)}/move-secrets`, { keys }),
  // Library documents. `kind` is "prompts" or "skills"; a skill file path keeps its "/" separators.
  libraryList: (kind) => request("GET", `/admin/library/${enc(kind)}`),
  libraryEntry: (kind, name) => request("GET", `/admin/library/${enc(kind)}/${enc(name)}`),
  putLibraryContent: (kind, name, content) => request("PUT", `/admin/library/${enc(kind)}/${enc(name)}/content`, { content }),
  importLibraryEntry: (kind, name) => request("POST", `/admin/library/${enc(kind)}/${enc(name)}/import`, {}),
  renameLibraryEntry: (kind, name, next) => request("POST", `/admin/library/${enc(kind)}/${enc(name)}/rename`, { name: next }),
  skillFile: (name, path) => request("GET", `/admin/library/skills/${enc(name)}/files/${encPath(path)}`),
  putSkillFile: (name, path, content) => request("PUT", `/admin/library/skills/${enc(name)}/files/${encPath(path)}`, { content }),
  deleteSkillFile: (name, path) => request("DELETE", `/admin/library/skills/${enc(name)}/files/${encPath(path)}`),
  putClient: (name, body) => request("PUT", `/admin/clients/${enc(name)}`, body),
  deleteClient: (name) => request("DELETE", `/admin/clients/${enc(name)}`),
  startConnectionLogin: (id) => request("POST", `/admin/connections/${enc(id)}/login`, {}),
  pollConnectionLogin: (id, sessionId) => request("GET", `/admin/connections/${enc(id)}/login/${enc(sessionId)}`),
  submitConnectionLoginCode: (id, sessionId, code) => request("POST", `/admin/connections/${enc(id)}/login/${enc(sessionId)}/code`, { code }),
  cancelConnectionLogin: (id, sessionId) => request("DELETE", `/admin/connections/${enc(id)}/login/${enc(sessionId)}`),
  probeConnection: (name) => request("POST", `/admin/connections/${enc(name)}/probe`, {}),
  refreshConnection: (name) => request("POST", `/admin/connections/${enc(name)}/refresh`, {}),
  revokeApiKey: (name) => request("POST", `/admin/api-keys/${enc(name)}/revoke`, {}),
  childStatus: (name) => request("POST", `/admin/children/${enc(name)}/status`, {}),
  pushChildDeclarations: (name) => request("POST", `/admin/children/${enc(name)}/push-declarations`, {}),
  enrollChild: (name, address) => request("POST", "/admin/children/enroll", { name, ...(address ? { address } : {}) }),
  deleteChild: (name, { purge = false } = {}) => request("DELETE", `/admin/children/${enc(name)}${purge ? "?purge=1" : ""}`),
  collectChildSessions: (name, body) => request("POST", `/admin/children/${enc(name)}/collect`, body),
  runImport: (body) => request("POST", "/admin/imports/run", body),
  createApiKey: (name, client) => request("POST", "/admin/api-keys", { name, client }),
  deleteApiKey: (name) => request("DELETE", `/admin/api-keys/${enc(name)}`),
  interactions: (limit = 100, { includeSubagents = false } = {}) => {
    const params = new URLSearchParams({ limit: String(Number(limit)) });
    if (includeSubagents) params.set("include_subagents", "true");
    return request("GET", `/admin/interactions?${params}`);
  },
  interaction: (id) => request("GET", `/admin/interactions/${enc(id)}`),
  interactionEvents: (id, afterSeq = -1) => request("GET", `/admin/interactions/${enc(id)}/events?after_seq=${Number(afterSeq)}`),
  sessions: (limit = 100, offset = 0, { includeSubagents = false, q = "" } = {}) => {
    const params = new URLSearchParams({ limit: String(Number(limit)), offset: String(Number(offset)) });
    if (includeSubagents) params.set("include_subagents", "true");
    if (q && q.trim()) params.set("q", q.trim());
    return request("GET", `/admin/sessions?${params.toString()}`);
  },
  setSessionTitle: (conversationKey, title) => request("PUT", "/admin/sessions/title", { conversation_key: conversationKey, title }),
  putSessionSettings: (body) => request("PUT", "/admin/sessions/settings", body),
  deleteSession: (conversationKey) => request("DELETE", `/admin/sessions/${enc(conversationKey)}`),
  sessionDetail(conversationKey, { runtimeSessionId = null, provider = null, includeSubagents = false } = {}) {
    const params = new URLSearchParams();
    if (runtimeSessionId) params.set("runtime_session_id", runtimeSessionId);
    if (provider) params.set("provider", provider);
    if (includeSubagents) params.set("include_subagents", "true");
    const suffix = params.toString() ? `?${params.toString()}` : "";
    return request("GET", `/admin/sessions/${enc(conversationKey)}${suffix}`);
  },
  handoffPreview: (body) => request("POST", "/admin/sessions/handoff-preview", body),
  handoffTail: (key) => request("GET", `/admin/session-handoffs/tail?conversation_key=${enc(key)}`),
  continueSession: (body) => request("POST", "/admin/sessions/continue", body),
  hourlyStats: (hours = 24) => request("GET", `/admin/stats/hourly?hours=${Number(hours)}`),
  putSecret: (name, value, purpose = "") => request("PUT", `/admin/secrets/${enc(name)}`, { value, purpose }),
  deleteSecret: (name) => request("DELETE", `/admin/secrets/${enc(name)}`),
  installBundledProviderDeclaration: (id) => request("POST", `/admin/provider-declarations/bundled/${enc(id)}`),
  uploadProviderDeclaration: (bytes) => request("POST", "/admin/provider-declarations", undefined, { raw: bytes }),
  bumpProviderDeclarationVersion: (id, payload) => request("POST", `/admin/provider-declarations/${enc(id)}/bump-version`, payload),
  deleteProviderDeclaration: (id) => request("DELETE", `/admin/provider-declarations/${enc(id)}`),
  decideChatApproval: (requestId, decision) => request("POST", `/admin/chat/approvals/${enc(requestId)}`, { decision }),
  conversationAgents: (key) => request("GET", `/admin/chat/conversation-agents/${enc(key)}`),
  agentsSummary: () => request("GET", "/admin/chat/agents"),
  cancelAgent: (taskId) => request("POST", `/admin/chat/agents/${enc(taskId)}/cancel`),
  chatTurns: () => request("GET", "/admin/chat/turns"),
  attachTurn: (turnId, afterSeq = -1, signal = null) => {
    const seq = Number.isFinite(Number(afterSeq)) ? Number(afterSeq) : -1;
    return streamRequest("GET", `/admin/chat/turns/${enc(turnId)}/events?after_seq=${seq}`, { signal });
  },
  cancelTurn: (turnId) => request("POST", `/admin/chat/turns/${enc(turnId)}/cancel`),
  chatStream(body, { conversationKey = null, events = true, approvals = true, signal = null } = {}) {
    const headers = { "X-Kotoyose-Detach": "1" };
    if (conversationKey) headers["X-Conversation-Key"] = conversationKey;
    if (events) headers["X-Kotoyose-Events"] = "1";
    if (approvals) headers["X-Kotoyose-Approvals"] = "1";
    return streamRequest("POST", "/admin/chat/completions", { headers, body, signal });
  },
  // Sources: imported skills, plugins, MCP drafts, and declared MCP origins.
  sources: () => request("GET", "/admin/sources"),
  sourceCatalog: (location) => request("POST", "/admin/sources/catalog", { location }),
  previewSource: (origin, sourceId = null) =>
    request("POST", "/admin/sources/preview", sourceId ? { origin, source_id: sourceId } : { origin }),
  installSource: (body) => request("POST", "/admin/sources", body),
  updateSource: (id, body) => request("POST", `/admin/sources/${enc(id)}/update`, body),
  checkSource: (id) => request("POST", `/admin/sources/${enc(id)}/check`, {}),
  checkAllSources: () => request("POST", "/admin/sources/check", {}),
  forgetSource: (id) => request("DELETE", `/admin/sources/${enc(id)}`),
  enableMcpDraft: (id, draft, name = null) =>
    request("POST", `/admin/sources/${enc(id)}/drafts/${enc(draft)}/enable`, name ? { name } : {}),
  discardMcpDraft: (id, draft) => request("DELETE", `/admin/sources/${enc(id)}/drafts/${enc(draft)}`),
  putMcpOrigin: (name, origin) => request("PUT", `/admin/mcp-origins/${enc(name)}`, { origin }),
  deleteMcpOrigin: (name) => request("DELETE", `/admin/mcp-origins/${enc(name)}`),
};
