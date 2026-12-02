#!/usr/bin/env node
// v2 リリース前の E2E スモーク。稼働中の Host に対し、各ドライバの実 turn、ストリーミング、
// 会話の継続、skill の index 配信、MCP 付き turn、Child turn を順に通す。
// 既定の `node --test` 対象外。API キーは出力しない。
//
//   KOTOYOSE_E2E_PLAN=plan.json KOTOYOSE_E2E_API_KEY=... node tests/smoke/e2e-v2.mjs
//   KOTOYOSE_E2E_PLAN=plan.json KOTOYOSE_E2E_API_KEY_FILE=/path/to/key node tests/smoke/e2e-v2.mjs --only <alias>,<alias>
//   node tests/smoke/e2e-v2.mjs --detach --aliases claude-local,codex-local,agy-local
//
// 環境変数: KOTOYOSE_E2E_PLAN (通常実行時は必須。--detach のみなら省略可)、KOTOYOSE_E2E_API_KEY / KOTOYOSE_E2E_API_KEY_FILE
// (KOTOYOSE_E2E_PLAN を使う場合に必須)、KOTOYOSE_E2E_URL (既定 http://127.0.0.1:8000)、KOTOYOSE_E2E_TIMEOUT_MS (既定 240000)、
// KOTOYOSE_E2E_MCP_SERVERS (MCP 確認で期待するサーバー名のカンマ区切り。計画の servers より優先)、
// KOTOYOSE_E2E_DETACH_ALIASES (--aliases 省略時の既定)、KOTOYOSE_E2E_ADMIN_USER (既定 KOTOYOSE_SMOKE_USER または kotoyose-service)、
// KOTOYOSE_E2E_ADMIN_PASSWORD / KOTOYOSE_E2E_ADMIN_PASSWORD_FILE (管理認証が有効な Host 用。未設定時は
// KOTOYOSE_SMOKE_PASSWORD → KOTOYOSE_TOKEN の順にフォールバック。admin Basic 認証パスワードはサーバーのトークンと同一)、
// KOTOYOSE_E2E_READ_FILE (--detach の tool_call.input 確認で読むファイル名の目安。既定 README.md)。

import { readFileSync } from "node:fs";

function readFlagValue(flag) {
  const idx = process.argv.findIndex((arg) => arg === flag || arg.startsWith(`${flag}=`));
  if (idx < 0) return null;
  const arg = process.argv[idx];
  return arg.includes("=") ? arg.slice(flag.length + 1) : (process.argv[idx + 1] ?? "");
}

const base = (process.env.KOTOYOSE_E2E_URL || "http://127.0.0.1:8000").replace(/\/$/, "");
const baseOrigin = new URL(base).origin;
const timeoutMs = Number(process.env.KOTOYOSE_E2E_TIMEOUT_MS || 240_000);
const detachMode = process.argv.includes("--detach");
const onlyRaw = readFlagValue("--only");
const only = onlyRaw !== null ? onlyRaw.split(",").filter(Boolean) : null;
const aliasesRaw = readFlagValue("--aliases") ?? process.env.KOTOYOSE_E2E_DETACH_ALIASES ?? null;
const detachAliases = aliasesRaw !== null ? aliasesRaw.split(",").map((s) => s.trim()).filter(Boolean) : null;
const readTargetFile = readFlagValue("--read-file") || process.env.KOTOYOSE_E2E_READ_FILE || "README.md";

const key = (process.env.KOTOYOSE_E2E_API_KEY
  || (process.env.KOTOYOSE_E2E_API_KEY_FILE ? readFileSync(process.env.KOTOYOSE_E2E_API_KEY_FILE, "utf8") : "")).trim();
const planFile = process.env.KOTOYOSE_E2E_PLAN;
if (!detachMode && !planFile) {
  console.error("Set KOTOYOSE_E2E_PLAN to a plan JSON file (see tests/smoke/e2e-plan.example.json), or pass --detach.");
  process.exit(2);
}
if (planFile && !key) {
  console.error("Set KOTOYOSE_E2E_API_KEY or KOTOYOSE_E2E_API_KEY_FILE.");
  process.exit(2);
}

const adminUser = process.env.KOTOYOSE_E2E_ADMIN_USER || process.env.KOTOYOSE_SMOKE_USER || "kotoyose-service";
const adminPassword = (process.env.KOTOYOSE_E2E_ADMIN_PASSWORD
  || (process.env.KOTOYOSE_E2E_ADMIN_PASSWORD_FILE ? readFileSync(process.env.KOTOYOSE_E2E_ADMIN_PASSWORD_FILE, "utf8") : "")
  || process.env.KOTOYOSE_SMOKE_PASSWORD
  || process.env.KOTOYOSE_TOKEN
  || "").trim();

const TOKEN = "KOTOYOSE-E2E-OK";
const ping = `Reply with exactly this text and nothing else: ${TOKEN}`;

// 確認する alias と内容は環境ごとに違うため、計画は JSON ファイル (KOTOYOSE_E2E_PLAN) から読む。
// 形式は tests/smoke/e2e-plan.example.json を参照。存在しない alias は skip として報告する。
const PLAN = planFile ? JSON.parse(readFileSync(planFile, "utf8")) : [];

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

function adminHeaders(extra = {}) {
  const result = {
    "Content-Type": "application/json",
    "X-Kotoyose-Admin": "1",
    Origin: baseOrigin,
    ...extra,
  };
  if (adminPassword) {
    result.Authorization = `Basic ${Buffer.from(`${adminUser}:${adminPassword}`, "utf8").toString("base64")}`;
  }
  return result;
}

async function adminRequest(path, { method, body, extraHeaders, signal } = {}) {
  return fetch(`${base}${path}`, {
    method: method || (body ? "POST" : "GET"),
    headers: adminHeaders(extraHeaders),
    body: body ? JSON.stringify(body) : undefined,
    signal,
  });
}

function parseSseBlock(block) {
  const lines = block.replace(/\r\n?/g, "\n").split("\n");
  let id = null;
  let event = "";
  const dataLines = [];
  for (const line of lines) {
    if (!line || line.startsWith(":")) continue;
    if (line.startsWith("id:")) {
      const raw = line.slice(3).trim();
      if (/^-?\d+$/.test(raw)) id = Number(raw);
    } else if (line.startsWith("event:")) {
      event = line.slice(6).trim();
    } else if (line.startsWith("data:")) {
      dataLines.push(line.slice(5).replace(/^ /, ""));
    }
  }
  if (!dataLines.length) return null;
  return { id, event, data: dataLines.join("\n") };
}

async function readSseFrames(response, onFrame) {
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let buffer = "";
  let stopped = false;

  const emitBlock = async (block) => {
    const frame = parseSseBlock(block);
    if (!frame) return true;
    return (await onFrame(frame)) !== false;
  };

  for (;;) {
    const { value, done } = await reader.read();
    if (done) {
      buffer += decoder.decode();
      break;
    }
    buffer += decoder.decode(value, { stream: true }).replace(/\r\n/g, "\n");
    let splitIdx;
    while (!stopped && (splitIdx = buffer.indexOf("\n\n")) >= 0) {
      const block = buffer.slice(0, splitIdx);
      buffer = buffer.slice(splitIdx + 2);
      if (!(await emitBlock(block))) {
        stopped = true;
        await reader.cancel().catch(() => {});
        return;
      }
    }
  }
  buffer = buffer.replace(/\r/g, "\n");
  let splitIdx;
  while (!stopped && (splitIdx = buffer.indexOf("\n\n")) >= 0) {
    const block = buffer.slice(0, splitIdx);
    buffer = buffer.slice(splitIdx + 2);
    if (!(await emitBlock(block))) return;
  }
  if (!stopped && buffer.trim()) await emitBlock(buffer);
}

async function detachAndAttachToolCheck(alias, createdConversations) {
  const conversationKey = `e2e-detach-${alias}-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
  createdConversations.push(conversationKey);

  const initialAbort = new AbortController();
  const timeoutSignal = AbortSignal.timeout(timeoutMs);
  const startSignal = AbortSignal.any([initialAbort.signal, timeoutSignal]);

  const startRes = await adminRequest("/admin/chat/completions", {
    method: "POST",
    extraHeaders: {
      "X-Kotoyose-Detach": "1",
      "X-Kotoyose-Events": "1",
      "X-Conversation-Key": conversationKey,
    },
    body: {
      model: alias,
      stream: true,
      messages: [{
        role: "user",
        content: `Use a read-only tool to inspect ${readTargetFile} (or read/list a small file in your current working directory if ${readTargetFile} does not exist), then reply with one short line summarizing what you read.`,
      }],
    },
    signal: startSignal,
  });
  if (!startRes.ok) {
    throw new Error(`POST /admin/chat/completions failed: HTTP ${startRes.status} ${(await startRes.text()).slice(0, 200)}`);
  }
  const turnId = startRes.headers.get("x-kotoyose-turn-id");
  if (!turnId) throw new Error("missing x-kotoyose-turn-id response header");

  let lastSeq = null;
  let sawTurnStarted = false;
  const toolCalls = [];

  try {
    await readSseFrames(startRes, (frame) => {
      if (frame.id !== null) lastSeq = frame.id;
      if (frame.data === "[DONE]") return true;
      let parsed = null;
      try { parsed = JSON.parse(frame.data); } catch { return true; }
      if (parsed?.object === "kotoyose.event" && parsed?.kind === "tool_call") {
        toolCalls.push(parsed);
      }
      if (parsed?.object === "kotoyose.event" && parsed?.kind === "turn_started") {
        if (parsed.turn_id !== turnId) {
          throw new Error(`turn_started turn_id mismatch: ${parsed.turn_id} !== ${turnId}`);
        }
        sawTurnStarted = true;
        return false;
      }
      return true;
    });
  } catch (err) {
    if (!sawTurnStarted || err?.name !== "AbortError") throw err;
  } finally {
    initialAbort.abort();
  }

  if (!sawTurnStarted || lastSeq === null) {
    throw new Error("initial stream ended before turn_started with SSE id");
  }

  const attachRes = await adminRequest(
    `/admin/chat/turns/${encodeURIComponent(turnId)}/events?after_seq=${lastSeq}`,
    { method: "GET", signal: AbortSignal.timeout(timeoutMs) },
  );
  if (!attachRes.ok) {
    throw new Error(`GET /admin/chat/turns/${turnId}/events failed: HTTP ${attachRes.status} ${(await attachRes.text()).slice(0, 200)}`);
  }

  let sawDone = false;
  let streamError = null;
  let content = "";
  await readSseFrames(attachRes, (frame) => {
    if (frame.data === "[DONE]") {
      sawDone = true;
      return true;
    }
    let parsed = null;
    try { parsed = JSON.parse(frame.data); } catch { return true; }
    if (parsed?.error) {
      streamError = `${parsed.error.code || "error"}: ${parsed.error.message || ""}`.trim();
      return true;
    }
    if (parsed?.object === "kotoyose.event" && parsed?.kind === "tool_call") {
      toolCalls.push(parsed);
    }
    const delta = parsed?.choices?.[0]?.delta?.content;
    if (typeof delta === "string" && delta) content += delta;
    return true;
  });

  if (streamError) throw new Error(`attached stream received error: ${streamError}`);
  if (!sawDone) throw new Error("attached stream ended without [DONE]");
  const withInput = toolCalls.filter((ev) => ev.input !== undefined && ev.input !== null);
  if (!withInput.length) {
    throw new Error(`no tool_call event carried input (saw ${toolCalls.length} tool_call event(s))`);
  }
  return `turn=${turnId.slice(0, 8)} after_seq=${lastSeq} -> [DONE], ${withInput.length}/${toolCalls.length} tool_call(s) with input, reply=${JSON.stringify(content.slice(0, 60))}`;
}

async function detachCancelCheck(alias, createdConversations) {
  const conversationKey = `e2e-detach-cancel-${alias}-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
  createdConversations.push(conversationKey);

  const startRes = await adminRequest("/admin/chat/completions", {
    method: "POST",
    extraHeaders: {
      "X-Kotoyose-Detach": "1",
      "X-Kotoyose-Events": "1",
      "X-Conversation-Key": conversationKey,
    },
    body: {
      model: alias,
      stream: true,
      messages: [{
        role: "user",
        content: "Write a detailed 600-word essay about prime numbers, numbering each paragraph from 1 to 15.",
      }],
    },
    signal: AbortSignal.timeout(timeoutMs),
  });
  if (!startRes.ok) {
    throw new Error(`POST /admin/chat/completions failed: HTTP ${startRes.status} ${(await startRes.text()).slice(0, 200)}`);
  }
  const turnId = startRes.headers.get("x-kotoyose-turn-id");
  if (!turnId) throw new Error("missing x-kotoyose-turn-id response header");

  let cancelRequested = false;
  let sawCancelledTerminal = false;
  let sawDone = false;

  await readSseFrames(startRes, async (frame) => {
    if (frame.data === "[DONE]") {
      sawDone = true;
      return true;
    }
    let parsed = null;
    try { parsed = JSON.parse(frame.data); } catch { return true; }
    if (!cancelRequested && parsed?.object === "kotoyose.event" && parsed?.kind === "turn_started") {
      cancelRequested = true;
      const cancelRes = await adminRequest(`/admin/chat/turns/${encodeURIComponent(turnId)}/cancel`, {
        method: "POST",
        signal: AbortSignal.timeout(30_000),
      });
      if (cancelRes.status !== 202) {
        throw new Error(`POST /admin/chat/turns/${turnId}/cancel returned HTTP ${cancelRes.status}`);
      }
      const cancelJson = await cancelRes.json();
      if (cancelJson?.cancelled !== true) {
        throw new Error(`expected cancelled=true, got ${JSON.stringify(cancelJson)}`);
      }
      return true;
    }
    if (parsed?.error?.code === "cancelled" || (parsed?.kind === "error" && parsed?.code === "cancelled")) {
      sawCancelledTerminal = true;
    }
    return true;
  });

  if (!cancelRequested) throw new Error("never saw turn_started before stream ended");
  if (!sawCancelledTerminal) throw new Error("cancelled turn did not emit terminal error code=cancelled");
  if (!sawDone) throw new Error("cancelled turn ended without [DONE]");
  return `turn=${turnId.slice(0, 8)} cancelled=true -> error(cancelled) + [DONE]`;
}

const CLEANUP_DELETE_MAX_ATTEMPTS = 5;
const CLEANUP_DELETE_RETRY_DELAY_MS = 500;

async function deleteConversationWithRetry(key) {
  let lastStatus = "request-error";
  for (let attempt = 1; attempt <= CLEANUP_DELETE_MAX_ATTEMPTS; attempt += 1) {
    try {
      const res = await adminRequest(`/admin/sessions/${encodeURIComponent(key)}`, {
        method: "DELETE",
        signal: AbortSignal.timeout(10_000),
      });
      lastStatus = res.status;
      if (res.ok || res.status === 404) return true;
      if (res.status !== 409 || attempt === CLEANUP_DELETE_MAX_ATTEMPTS) break;
    } catch {
      lastStatus = "request-error";
      if (attempt === CLEANUP_DELETE_MAX_ATTEMPTS) break;
    }
    await new Promise((resolve) => setTimeout(resolve, CLEANUP_DELETE_RETRY_DELAY_MS));
  }
  console.warn(`WARN  cleanup DELETE failed for conversation ${key} (status=${lastStatus})`);
  return false;
}

async function cleanupDetachConversations(conversationKeys) {
  if (!conversationKeys.length) return;
  try {
    const turnsRes = await adminRequest("/admin/chat/turns", { method: "GET", signal: AbortSignal.timeout(10_000) });
    if (turnsRes.ok) {
      const { turns = [] } = await turnsRes.json();
      for (const turn of turns) {
        if (conversationKeys.includes(turn.conversation_key) && (turn.status === "running" || turn.status === "awaiting_approval")) {
          await adminRequest(`/admin/chat/turns/${encodeURIComponent(turn.turn_id)}/cancel`, {
            method: "POST",
            signal: AbortSignal.timeout(10_000),
          }).catch(() => {});
        }
      }
    }
  } catch { /* best-effort */ }
  for (const key of conversationKeys) {
    await deleteConversationWithRetry(key);
  }
}

const started = Date.now();
const results = [];

if (PLAN.length > 0) {
  const models = await request("/v1/models", { signal: AbortSignal.timeout(30_000) });
  if (!models.ok) {
    console.error(`GET /v1/models failed: HTTP ${models.status}`);
    process.exit(1);
  }
  const available = new Set(((await models.json())?.data || []).map((row) => row.id));
  console.log(`Host ${base}: ${available.size} model(s) visible to this key.\n`);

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
}

if (detachMode) {
  const targetAliases = (detachAliases && detachAliases.length > 0)
    ? detachAliases
    : (only && only.length > 0)
      ? only
      : [...new Set(PLAN.map((step) => step.alias).filter(Boolean))];
  if (!targetAliases.length) {
    console.error("Pass --aliases a,b,c (or set KOTOYOSE_E2E_DETACH_ALIASES or KOTOYOSE_E2E_PLAN) with --detach.");
    process.exit(2);
  }
  const probeTurns = await adminRequest("/admin/chat/turns", { method: "GET", signal: AbortSignal.timeout(15_000) });
  if (probeTurns.status === 401) {
    console.error("Admin auth required for --detach: set KOTOYOSE_E2E_ADMIN_PASSWORD or KOTOYOSE_E2E_ADMIN_PASSWORD_FILE.");
    process.exit(2);
  }
  if (!probeTurns.ok) {
    console.error(`GET /admin/chat/turns failed: HTTP ${probeTurns.status}`);
    process.exit(1);
  }

  console.log(`\nRunning --detach checks on ${base} for alias(es): ${targetAliases.join(", ")}\n`);
  const createdConversations = [];
  try {
    for (const alias of targetAliases) {
      const t0 = Date.now();
      const name = "detach + attach + tool_call.input";
      try {
        const detail = await detachAndAttachToolCheck(alias, createdConversations);
        const seconds = ((Date.now() - t0) / 1000).toFixed(1);
        results.push({ name, alias, status: "PASS", detail, seconds });
        console.log(`PASS  ${name} [${alias}] ${seconds}s — ${detail}`);
      } catch (error) {
        const seconds = ((Date.now() - t0) / 1000).toFixed(1);
        results.push({ name, alias, status: "FAIL", detail: error.message, seconds });
        console.log(`FAIL  ${name} [${alias}] ${seconds}s — ${error.message}`);
      }
    }

    const cancelAlias = targetAliases[0];
    const t0 = Date.now();
    const cancelName = "detach cancel";
    try {
      const detail = await detachCancelCheck(cancelAlias, createdConversations);
      const seconds = ((Date.now() - t0) / 1000).toFixed(1);
      results.push({ name: cancelName, alias: cancelAlias, status: "PASS", detail, seconds });
      console.log(`PASS  ${cancelName} [${cancelAlias}] ${seconds}s — ${detail}`);
    } catch (error) {
      const seconds = ((Date.now() - t0) / 1000).toFixed(1);
      results.push({ name: cancelName, alias: cancelAlias, status: "FAIL", detail: error.message, seconds });
      console.log(`FAIL  ${cancelName} [${cancelAlias}] ${seconds}s — ${error.message}`);
    }
  } finally {
    await cleanupDetachConversations(createdConversations);
  }
}

const count = (status) => results.filter((row) => row.status === status).length;
console.log(`\n${count("PASS")} passed, ${count("FAIL")} failed, ${count("SKIP")} skipped in ${((Date.now() - started) / 1000).toFixed(0)}s.`);
process.exit(count("FAIL") ? 1 : 0);
