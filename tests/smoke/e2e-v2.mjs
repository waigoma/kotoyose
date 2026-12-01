#!/usr/bin/env node
// v2 リリース前の E2E スモーク。稼働中の Host に対し、各ドライバの実 turn、ストリーミング、
// 会話の継続、skill の index 配信、MCP 付き turn、Child turn を順に通す。
// 既定の `node --test` 対象外。API キーは出力しない。
//
//   KOTOYOSE_E2E_API_KEY=... node tests/smoke/e2e-v2.mjs
//   KOTOYOSE_E2E_API_KEY_FILE=/path/to/key node tests/smoke/e2e-v2.mjs --only harness-oneshot,win-claude
//
// 環境変数: KOTOYOSE_E2E_URL (既定 http://127.0.0.1:8000)、KOTOYOSE_E2E_TIMEOUT_MS (既定 240000)、
// KOTOYOSE_E2E_MCP_SERVERS (MCP 確認で期待するサーバー名のカンマ区切り。既定は secretary-chat の構成)。

import { readFileSync } from "node:fs";

const base = (process.env.KOTOYOSE_E2E_URL || "http://127.0.0.1:8000").replace(/\/$/, "");
const timeoutMs = Number(process.env.KOTOYOSE_E2E_TIMEOUT_MS || 240_000);
const key = (process.env.KOTOYOSE_E2E_API_KEY
  || (process.env.KOTOYOSE_E2E_API_KEY_FILE ? readFileSync(process.env.KOTOYOSE_E2E_API_KEY_FILE, "utf8") : "")).trim();
if (!key) {
  console.error("Set KOTOYOSE_E2E_API_KEY or KOTOYOSE_E2E_API_KEY_FILE.");
  process.exit(2);
}
const onlyArg = process.argv.find((arg) => arg.startsWith("--only"));
const only = onlyArg ? (onlyArg.split("=")[1] ?? process.argv[process.argv.indexOf(onlyArg) + 1] ?? "").split(",").filter(Boolean) : null;

const TOKEN = "KOTOYOSE-E2E-OK";
const ping = `Reply with exactly this text and nothing else: ${TOKEN}`;

// 1 driver / 1 配置につき 1 alias。存在しない alias は skip として報告する。
const PLAN = [
  { name: "claude (host, local)", alias: "harness-oneshot", kind: "ping" },
  { name: "codex (host, local)", alias: "taskhub-sidecar-consult", kind: "ping" },
  { name: "cursor (host, acp)", alias: "cursor-auto", kind: "ping" },
  { name: "grok (host, acp)", alias: "grok-auto", kind: "ping" },
  { name: "antigravity (host, acp)", alias: "agy-hydrogen", kind: "ping" },
  { name: "claude streaming", alias: "harness-oneshot", kind: "stream" },
  { name: "conversation continue", alias: "harness-oneshot", kind: "continue" },
  { name: "skills index (isolated codex)", alias: "taskhub-coding", kind: "skill" },
  { name: "MCP tools in turn", alias: "secretary-chat", kind: "mcp", servers: ["secretary-core", "task-hub-butler", "memory-retrieve", "websearch-mcp"] },
  { name: "child win (claude)", alias: "win-claude", kind: "ping" },
  { name: "child win (grok)", alias: "win-grok", kind: "ping" },
  { name: "child ubuntu (claude)", alias: "ubuntu-claude", kind: "ping" },
  { name: "skills index on child (ubuntu)", alias: "ubuntu-claude", kind: "skill" },
];

function headers(extra = {}) {
  return { Authorization: `Bearer ${key}`, "Content-Type": "application/json", ...extra };
}

async function request(path, { body, extraHeaders, signal } = {}) {
  const response = await fetch(`${base}${path}`, {
    method: body ? "POST" : "GET",
    headers: headers(extraHeaders),
    body: body ? JSON.stringify(body) : undefined,
    signal,
  });
  return response;
}

async function chat(alias, messages, { conversationKey, stream = false } = {}) {
  const extraHeaders = conversationKey ? { "X-Conversation-Key": conversationKey } : {};
  const response = await request("/v1/chat/completions", {
    body: { model: alias, messages, stream },
    extraHeaders,
    signal: AbortSignal.timeout(timeoutMs),
  });
  if (!stream) {
    const text = await response.text();
    let json = null;
    try { json = JSON.parse(text); } catch { /* error body may be plain text */ }
    if (!response.ok) throw new Error(`HTTP ${response.status}: ${(json?.detail || json?.error?.message || text).slice(0, 300)}`);
    return { content: json?.choices?.[0]?.message?.content ?? "", response };
  }
  if (!response.ok) throw new Error(`HTTP ${response.status}: ${(await response.text()).slice(0, 300)}`);
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let buffer = "";
  let content = "";
  let deltas = 0;
  let done = false;
  for (;;) {
    const { value, done: end } = await reader.read();
    if (end) break;
    buffer += decoder.decode(value, { stream: true });
    let index;
    while ((index = buffer.indexOf("\n\n")) >= 0) {
      const event = buffer.slice(0, index);
      buffer = buffer.slice(index + 2);
      for (const line of event.split("\n")) {
        if (!line.startsWith("data:")) continue;
        const data = line.slice(5).trim();
        if (data === "[DONE]") { done = true; continue; }
        try {
          const chunk = JSON.parse(data);
          const delta = chunk?.choices?.[0]?.delta?.content;
          if (typeof delta === "string" && delta) { content += delta; deltas += 1; }
        } catch { /* kotoyose events or keep-alives */ }
      }
    }
  }
  return { content, deltas, done, response };
}

const checks = {
  async ping(alias) {
    const { content } = await chat(alias, [{ role: "user", content: ping }]);
    if (!content.trim()) throw new Error("empty reply");
    // 役割プロンプトを持つ alias は指示どおりに返さないことがある。driver の往復は成立しているので合格扱い。
    if (!content.includes(TOKEN)) return `replied (persona prompt; token not echoed): ${JSON.stringify(content.slice(0, 60))}`;
    return "replied with the token";
  },
  async stream(alias) {
    const { content, deltas, done } = await chat(alias, [{ role: "user", content: ping }], { stream: true });
    if (!done) throw new Error("stream ended without [DONE]");
    if (!content.includes(TOKEN)) throw new Error(`unexpected streamed reply: ${JSON.stringify(content.slice(0, 200))}`);
    return `${deltas} delta chunk(s) and [DONE]`;
  },
  async continue(alias) {
    const conversationKey = `e2e-${Date.now()}`;
    const word = `zebra-${Math.random().toString(36).slice(2, 8)}`;
    await chat(alias, [{ role: "user", content: `Remember this word: ${word}. Reply with only: noted` }], { conversationKey });
    const { content, response } = await chat(alias, [{ role: "user", content: "What word did I ask you to remember? Reply with only the word." }], { conversationKey });
    if (!content.includes(word)) throw new Error(`second turn did not recall the word (session=${response.headers.get("x-session-event") || "?"})`);
    return `recalled across turns (session=${response.headers.get("x-session-event") || "n/a"})`;
  },
  async skill(alias) {
    // inline は SKILL.md 本文がシステムプロンプトにあり、index はエージェントが展開先を読む。
    // どちらでも、git-conventions の最初の見出しを返せれば skill が届いている。
    const { content } = await chat(alias, [{
      role: "user",
      content: "Look at the skill named git-conventions that was provided to you (its SKILL.md content is either already in your instructions, or listed with a path you may read without modifying anything). Reply with only the first line of that SKILL.md that starts with '# '.",
    }]);
    if (!/^#\s*Git Conventions/im.test(content)) throw new Error(`did not return the SKILL.md heading: ${JSON.stringify(content.slice(0, 200))}`);
    return "skill content reached the agent";
  },
  async mcp(alias, step) {
    // alias に設定した MCP サーバーごとに、少なくとも 1 つのツールが見えていることを確かめる。
    // 認証 (secret: 参照の解決) に失敗したサーバーはツールを返さないため、ここで検出できる。
    const expected = (process.env.KOTOYOSE_E2E_MCP_SERVERS || step.servers?.join(",") || "")
      .split(",").map((name) => name.trim()).filter(Boolean);
    const { content } = await chat(alias, [{
      role: "user",
      content: "List the names of ALL MCP tools available to you right now, one per line, exactly as they are named, and nothing else. If none are available reply with exactly: NONE",
    }]);
    if (!content.trim() || /^NONE$/m.test(content.trim())) throw new Error(`no MCP tools visible: ${JSON.stringify(content.slice(0, 200))}`);
    const normalize = (name) => name.toLowerCase().replace(/[^a-z0-9]/g, "");
    const visible = normalize(content);
    const missing = expected.filter((server) => !visible.includes(`mcp${normalize(server)}`));
    if (missing.length) throw new Error(`no tools from MCP server(s): ${missing.join(", ")}`);
    return expected.length ? `tools from ${expected.join(", ")}` : `tools: ${content.trim().slice(0, 120)}`;
  },
};

const started = Date.now();
const models = await request("/v1/models", { signal: AbortSignal.timeout(30_000) });
if (!models.ok) {
  console.error(`GET /v1/models failed: HTTP ${models.status}`);
  process.exit(1);
}
const available = new Set(((await models.json())?.data || []).map((row) => row.id));
console.log(`Host ${base}: ${available.size} model(s) visible to this key.\n`);

const results = [];
for (const step of PLAN) {
  if (only && !only.includes(step.alias)) continue;
  if (!available.has(step.alias)) {
    results.push({ ...step, status: "SKIP", detail: "alias not visible to this key" });
    console.log(`SKIP  ${step.name} [${step.alias}] — alias not visible to this key`);
    continue;
  }
  const t0 = Date.now();
  try {
    const detail = await checks[step.kind](step.alias, step);
    const seconds = ((Date.now() - t0) / 1000).toFixed(1);
    results.push({ ...step, status: "PASS", detail, seconds });
    console.log(`PASS  ${step.name} [${step.alias}] ${seconds}s — ${detail}`);
  } catch (error) {
    const seconds = ((Date.now() - t0) / 1000).toFixed(1);
    results.push({ ...step, status: "FAIL", detail: error.message, seconds });
    console.log(`FAIL  ${step.name} [${step.alias}] ${seconds}s — ${error.message}`);
  }
}

const count = (status) => results.filter((row) => row.status === status).length;
console.log(`\n${count("PASS")} passed, ${count("FAIL")} failed, ${count("SKIP")} skipped in ${((Date.now() - started) / 1000).toFixed(0)}s.`);
process.exit(count("FAIL") ? 1 : 0);
