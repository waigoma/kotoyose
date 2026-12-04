import { findModel, modelLabel } from "../../components/model-label.js";
import { encodeSegment } from "../../core/api.js";
const IMAGE_UNSUPPORTED_DRIVERS = new Set(["acp", "cli.acp", "cli.print", "openai.chat"]);
const STORAGE_MODEL_KEY = "kotoyose.chat.model";
const PROMPT_TITLE_MAX_CHARS = 120;
export const enc = encodeSegment;

/** サーバー側 prompt_title と同じ規則（最初の非空行をトリムし 120 文字以内）で会話タイトルを導出する。 */
export function derivePromptTitle(text) {
  const line = String(text || "")
    .split(/\r?\n/)
    .map((part) => part.trim())
    .find((part) => part.length > 0);
  if (!line) return "";
  return Array.from(line).slice(0, PROMPT_TITLE_MAX_CHARS).join("");
}

export function chatHash(conversationKey = null) {
  return conversationKey ? `#/chat/${enc(conversationKey)}` : "#/chat";
}

export function replaceChatHash(conversationKey = null) {
  if (globalThis.history?.replaceState) {
    globalThis.history.replaceState(null, "", chatHash(conversationKey));
  }
}

export function newConversationKey() {
  const raw = globalThis.crypto?.randomUUID
    ? globalThis.crypto.randomUUID()
    : `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
  return `chat:${raw}`;
}

export function handoffBlockedReason(preview) {
  return preview.policy_blocked_reason || (preview.allowed === false
    ? preview.message || preview.detail || preview.error || ""
    : null);
}

export function parseRoute(rest) {
  if (!rest || rest.length === 0) return { conversationKey: null, provider: null, runtimeSessionId: null };
  return {
    conversationKey: rest[0] || null,
    provider: rest[1] && rest[1] !== "~" ? rest[1] : null,
    runtimeSessionId: rest[2] && rest[2] !== "~" ? rest[2] : null,
  };
}

export function executionsHref(conversationKey, provider, runtimeSessionId) {
  const key = enc(conversationKey || "");
  if (!provider && !runtimeSessionId) return `#/executions/session/${key}`;
  return `#/executions/session/${key}/${enc(provider || "~")}/${enc(runtimeSessionId || "~")}`;
}

export function aliasInfo(config, name) {
  if (!config || !name) return { kind: "unknown", driver: null, on: "local", supportsImages: true, preset: null };
  const preset = config.aliases && config.aliases[name];
  if (!preset) return { kind: "unknown", driver: null, on: "local", supportsImages: true, preset: null };
  const driver = config.connections?.[preset.connection]?.driver || null;
  const on = preset.place || "local";
  return {
    kind: "model",
    driver,
    on,
    supportsImages: !IMAGE_UNSUPPORTED_DRIVERS.has(driver),
    preset,
  };
}

export function preferredModel() {
  try {
    return globalThis.localStorage?.getItem(STORAGE_MODEL_KEY) ?? globalThis.sessionStorage?.getItem(STORAGE_MODEL_KEY) ?? null;
  } catch {
    return null;
  }
}

export function selectionInfo({ config, selection, catalog }) {
  const model = findModel(catalog, selection.model);
  const aliasName = selection.mode === "alias" ? selection.alias : null;
  const alias = catalog.aliases?.find(({ name }) => name === aliasName);
  const info = aliasInfo(config, aliasName);
  const driver = model?.driver ?? alias?.driver ?? info.driver;
  return { ...info, driver, supportsImages: !IMAGE_UNSUPPORTED_DRIVERS.has(driver) };
}

export function savePreferredModel(name) {
  try {
    if (name) (globalThis.localStorage ?? globalThis.sessionStorage)?.setItem(STORAGE_MODEL_KEY, name);
  } catch {
    // Ignore storage errors.
  }
}


export function runTargetLabel(target, catalog) {
  if (!target?.model_ref) return null;
  const model = findModel(catalog, target.model_ref);
  const label = model ? modelLabel(model) : target.model_ref;
  return target.combo ? `${target.combo} → ${label}` : label;
}
