import assert from "node:assert/strict";
import { pathToFileURL } from "node:url";
import { join } from "node:path";

class Element {
  constructor(tag) {
    this.tag = tag;
    this.attributes = {};
    this.children = [];
    this.listeners = {};
    this.text = "";
    this.value = "";
    this.hidden = false;
    this.disabled = false;
    this.open = false;
    this.className = "";
    this.style = {};
    this.scrollTop = 0;
    this.scrollHeight = 100;
    this.clientHeight = 100;
    this.classList = {
      _set: new Set(),
      add(...cls) { cls.forEach((c) => this._set.add(c)); },
      remove(...cls) { cls.forEach((c) => this._set.delete(c)); },
      contains(c) { return this._set.has(c); },
    };
  }
  get parentNode() { return this.parent; }
  get isConnected() { return this === document.body || Boolean(this.parent?.isConnected); }
  get textContent() { return this.text + this.children.map((c) => c.textContent).join(""); }
  set textContent(v) { this.text = String(v); this.replaceChildren(); }
  append(...children) {
    for (const c of children) {
      c.parent = this;
      this.children.push(c);
    }
  }
  replaceChildren(...children) {
    for (const c of this.children) c.parent = null;
    this.children = [];
    this.append(...children);
  }
  setAttribute(k, v) {
    this.attributes[k] = v;
    if (k === "value") this.value = v;
    if (k === "hidden" || k === "disabled") this[k] = true;
  }
  getAttribute(k) { return this.attributes[k] ?? null; }
  focus() { document.activeElement = this; }
  click() { return this.fire("click"); }
  addEventListener(k, fn) { (this.listeners[k] ??= []).push(fn); }
  dispatchEvent(ev) { return this.fire(ev.type, ev); }
  async fire(name, ev = {}) {
    await Promise.all((this.listeners[name] || []).map((fn) => fn(ev)));
  }
  querySelectorAll(tag) {
    return this.children.flatMap((c) => [...(c.tag === tag ? [c] : []), ...c.querySelectorAll(tag)]);
  }
}

globalThis.Node = Element;
globalThis.document = {
  body: new Element("body"),
  createElement: (tag) => new Element(tag),
  createElementNS: (_ns, tag) => new Element(tag),
  createTextNode: (text) => Object.assign(new Element("#text"), { text }),
  addEventListener() {},
  removeEventListener() {},
  querySelector: () => null,
};
globalThis.window = {};
globalThis.location = { hash: "#/chat", pathname: "/admin/ui", search: "", assign() {} };
const historyUrls = [];
globalThis.history = { replaceState(_s, _t, url) { historyUrls.push(url); } };

const consoleDir = process.argv[2] || join(process.cwd(), "src/kotoyose/static/console");
const load = (mod) => import(pathToFileURL(join(consoleDir, "js", mod)));
const { api } = await load("api.js");
const { el } = await load("dom.js");
const { renderChat } = await load("pages/chat.js");

const flush = () => new Promise((r) => setImmediate(r));
const main = el("main");
document.body.append(main);

const config = {
  models: {
    "local-claude": { route: "r-claude", on: "local", cwd: "/tmp/ws" },
    "win-cursor": { route: "r-cursor", on: "child:win", cwd_allowed_roots: ["D:\\Programming\\ai\\tmp"] },
  },
  routes: {
    "r-claude": { driver: "claude.agent-sdk" },
    "r-cursor": { driver: "cli.acp" },
  },
  pools: { "combo-1": { candidates: ["local-claude"] } },
};

// Mock sessions & streaming SSE with tool event + permission_request + text delta
api.sessions = async () => ({
  items: [
    { conversation_key: "chat:existing", title: "Existing Chat", model: "local-claude", turn_count: 1, is_active: true },
  ],
  total: 1,
});
const approvalCalls = [];
api.decideChatApproval = async (id, decision) => { approvalCalls.push([id, decision]); };

const streamCalls = [];
api.chatStream = async (body, opts) => {
  streamCalls.push({ body, opts });
  const encoder = new TextEncoder();
  const chunks = [
    `data: ${JSON.stringify({ object: "kotoyose.event", kind: "tool_call", tool_call_id: "t1", tool_kind: "read", title: "read README.md", status: "in_progress" })}\n\n`,
    `data: ${JSON.stringify({ object: "kotoyose.event", kind: "permission_request", request_id: "req-42", tool_call_id: "t1", tool_kind: "execute", title: "Run tests" })}\n\n`,
    `data: ${JSON.stringify({ object: "kotoyose.event", kind: "tool_call_update", tool_call_id: "t1", status: "completed" })}\n\n`,
    `data: ${JSON.stringify({ choices: [{ delta: { content: "Hello **world**!" } }] })}\n\n`,
    "data: [DONE]\n\n",
  ].map((s) => encoder.encode(s));
  let idx = 0;
  return {
    headers: new Map([["x-session-event", "created"]]),
    body: {
      getReader() {
        return {
          async read() {
            if (idx >= chunks.length) return { done: true, value: undefined };
            return { done: false, value: chunks[idx++] };
          },
        };
      },
    },
  };
};

// 1. Render new chat, verify IME Enter does NOT submit, normal Enter DOES submit
const cleanup1 = await renderChat(main, { config, rest: [] });
await flush();

const textarea = main.querySelectorAll("textarea")[0];
assert.ok(textarea, "Missing chat textarea");
textarea.value = "Test prompt";
await textarea.fire("input");

// IME Enter must be ignored
await textarea.fire("keydown", { key: "Enter", shiftKey: false, isComposing: true, preventDefault() {} });
assert.equal(streamCalls.length, 0, "IME composition Enter must not submit");

// Normal Enter submits
await textarea.fire("keydown", { key: "Enter", shiftKey: false, isComposing: false, preventDefault() {} });
await flush();
assert.equal(streamCalls.length, 1);
assert.equal(streamCalls[0].body.model, "local-claude");
assert.equal(streamCalls[0].body.stream, true);
assert.ok(streamCalls[0].opts.conversationKey.startsWith("chat:"));
assert.ok(historyUrls.some((u) => u.startsWith("#/chat/chat%3A")));

// Verify markdown rendered + tool timeline + approval button works
assert.ok(main.textContent.includes("Hello world!"));
assert.ok(main.querySelectorAll("strong").some((n) => n.textContent === "world"));
assert.ok(main.textContent.includes("read README.md"));
const allowBtn = main.querySelectorAll("button").find((b) => b.textContent === "Allow once");
assert.ok(allowBtn, "Missing Allow once button");
await allowBtn.fire("click");
await flush();
assert.deepEqual(approvalCalls, [["req-42", "allow_once"]]);
cleanup1();

// 2. Imported session opens with fork banner & submits via continueSession
api.sessionDetail = async () => ({
  title: "Imported Session",
  custom_title: null,
  turns: [{ id: 7, prompt: "Old question", response: "Old answer", model: "local-claude" }],
});
api.handoffPreview = async () => ({
  handoff_turns_included: 1,
  handoff_turns_total: 1,
  preview_bytes: 512,
  handoff_truncated: false,
  policy_blocked_reason: null,
});
const continueCalls = [];
api.continueSession = async (body) => {
  continueCalls.push(body);
  return { conversation_key: "fork:new-1", response: "Forked reply" };
};

main.replaceChildren();
const cleanup2 = await renderChat(main, { config, rest: ["import:claude:abc", "claude", "abc"] });
await flush();
assert.ok(main.textContent.includes("Imported conversation"));
const sendBtn = main.querySelectorAll("button").find((b) => b.textContent === "Fork & Send");
assert.ok(sendBtn, "Expected Fork & Send button on imported session");
const ta2 = main.querySelectorAll("textarea")[0];
ta2.value = "Continue this";
await ta2.fire("input");
await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
await flush();
assert.equal(continueCalls.length, 1);
assert.equal(continueCalls[0].source_conversation_key, "import:claude:abc");
assert.equal(continueCalls[0].message, "Continue this");
assert.ok(main.textContent.includes("Forked reply"));
cleanup2();

console.log("Console chat tests passed");
