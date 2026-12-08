export const PROVIDER_NAME_TABLE = {
  claude: ["Claude Code", "Anthropic"],
  codex: ["Codex", "OpenAI"],
  openai_compat: ["OpenAI-compatible API", "Any endpoint"],
  antigravity: ["Antigravity", "Google"],
  cursor: ["Cursor", ""],
  grok: ["Grok Build", "xAI"],
};

export const PROVIDER_NAME_ALIASES = {
  agy: "antigravity",
  "agy-cli": "antigravity",
  "antigravity-cli": "antigravity",
  "grok-cli": "grok",
  "grok-build": "grok",
  "cursor-cli": "cursor",
  anthropic: "claude",
  "claude-cli": "claude",
  "codex-cli": "codex",
};

export function canonicalProviderId(id) {
  const key = id?.toLowerCase();
  return Object.hasOwn(PROVIDER_NAME_ALIASES, key) ? PROVIDER_NAME_ALIASES[key] : key;
}

export function providerName(id, { displayName } = {}) {
  const key = canonicalProviderId(id);
  const [product, vendor] = Object.hasOwn(PROVIDER_NAME_TABLE, key)
    ? PROVIDER_NAME_TABLE[key]
    : [displayName || id, "Custom"];
  return { product, vendor };
}
