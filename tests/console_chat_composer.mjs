import assert from "node:assert/strict";
import { test as nodeTest } from "node:test";
import { withChatCatalog } from "./support/chat-catalog.mjs";
import { pathToFileURL } from "node:url";
import { join } from "node:path";
import { installFakeDom } from "./support/fake-dom.mjs";

installFakeDom();
globalThis.location = { hash: "#/chat", pathname: "/admin/ui", search: "", assign() {} };
const historyUrls = [];
globalThis.history = { replaceState(_s, _t, url) { historyUrls.push(url); } };

const consoleDir = process.argv[2] || join(process.cwd(), "assets/console");
const load = (mod) => import(pathToFileURL(join(consoleDir, "js", mod)));
const { api } = await load("core/api.js");
const realPutPlace = api.putPlace;
const { el } = await load("core/dom.js");
const { renderChat } = await load("pages/chat/index.js");
const { turnStore } = await load("pages/chat/turn-store.js");

const flush = () => new Promise((r) => setImmediate(r));
const main = el("main");
document.body.append(main);

const config = {
  aliases: {
    "local-claude": { connection: "r-claude", place: "local", cwd: "/tmp/ws" },
    "win-cursor": { connection: "r-cursor", place: "child:win", cwd_allowed_roots: ["D:\\Programming\\ai\\tmp"] },
  },
  connections: {
    "r-claude": { driver: "claude.agent-sdk" },
    "r-cursor": { driver: "cli.acp" },
  },
  pools: { "combo-1": { candidates: ["local-claude"] } },
};
const test = withChatCatalog(nodeTest, api, config);

function createControlledSse(headers = new Map()) {
  const encoder = new TextEncoder();
  const queue = [];
  let waiting = null;
  let closed = false;
  const push = (text) => {
    if (closed) return;
    const bytes = encoder.encode(text);
    if (waiting) {
      const resolve = waiting;
      waiting = null;
      resolve({ done: false, value: bytes });
    } else {
      queue.push(bytes);
    }
  };
  const close = () => {
    closed = true;
    if (waiting) {
      const resolve = waiting;
      waiting = null;
      resolve({ done: true, value: undefined });
    }
  };
  const response = {
    headers,
    body: {
      getReader() {
        return {
          async read() {
            if (queue.length) return { done: false, value: queue.shift() };
            if (closed) return { done: true, value: undefined };
            return new Promise((resolve) => { waiting = resolve; });
          },
        };
      },
    },
  };
  return { response, push, close };
}

function resetChatMocks() {
  turnStore._resetForTest();
  api.componentsCatalog = async () => ({
    aliases: Object.keys(config.aliases).sort().map((name) => ({ name })),
    pools: Object.keys(config.pools).map((name) => ({ name })),
  });
  api.tags = async () => ({});
  api.recentFolders = async () => ({ folders: [] });
  api.sessions = async () => ({ items: [], total: 0 });
  api.sessionDetail = async () => ({ title: "Chat", turns: [] });
  api.chatTurns = async () => ({ turns: [] });
  api.attachTurn = async () => createControlledSse().response;
  api.cancelTurn = async () => ({ cancelled: true });
  api.deleteSession = async () => null;
  api.putSessionSettings = async () => ({});
  api.handoffPreview = async () => ({ handoff_turns_included: 0, handoff_turns_total: 0, preview_bytes: 0, handoff_truncated: false });
}

test("engine_popup_keyboard_and_header_placement", async () => {
  resetChatMocks();
  const cleanup = await renderChat(main, { config, rest: [] });
  try {
    assert.equal(main.all("header")[0].all("select").length, 0);
    const trigger = chip("model");
    await trigger.fire("click");
    const dialog = main.all("div").find((node) => node.getAttribute("role") === "dialog");
    assert.equal(trigger.getAttribute("aria-expanded"), "true");
    assert.equal(document.activeElement.getAttribute("aria-label"), "Search models");
    await dialog.fire("keydown", { key: "ArrowDown", preventDefault() {} });
    assert.equal(document.activeElement.textContent, "local-claude");
    await dialog.fire("keydown", { key: "Escape", preventDefault() {} });
    assert.equal(trigger.getAttribute("aria-expanded"), "false");
    assert.equal(document.activeElement, trigger);
  } finally {
    cleanup();
  }
});

test("two_sends_in_fresh_chat_preserve_first_turn", async () => {
  resetChatMocks();
  let turnNum = 0;
  api.chatStream = async (body, opts) => {
    const n = ++turnNum;
    const sse = createControlledSse(new Map([["x-kotoyose-turn-id", `t-multi-${n}`]]));
    sse.push(`id: 0\ndata: ${JSON.stringify({ object: "kotoyose.event", kind: "turn_started", turn_id: `t-multi-${n}`, interaction_id: 200 + n, conversation_key: opts.conversationKey })}\n\n`);
    sse.push(`id: 1\ndata: ${JSON.stringify({ choices: [{ delta: { content: `Reply ${n}` } }] })}\n\n`);
    sse.push("id: 2\ndata: [DONE]\n\n");
    sse.close();
    return sse.response;
  };

  const cleanup = await renderChat(main, { config, rest: [] });
  await flush();

  const ta = main.all("textarea")[0];
  ta.value = "First prompt";
  await ta.fire("input");
  await main.all("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  assert.ok(main.textContent.includes("First prompt"));
  assert.ok(main.textContent.includes("Reply 1"));

  ta.value = "Second prompt";
  await ta.fire("input");
  await main.all("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  assert.ok(main.textContent.includes("First prompt"), "First user prompt must stay on screen");
  assert.ok(main.textContent.includes("Reply 1"), "First assistant reply must stay on screen");
  assert.ok(main.textContent.includes("Second prompt"), "Second user prompt must appear");
  assert.ok(main.textContent.includes("Reply 2"), "Second assistant reply must appear");

  // Switching models after Turn 1/2 must trigger shouldForkOnSend -> "Fork & Send"
  await chip("model").fire("click");
  await button("win-cursor").fire("click");
  await flush();
  const forkBtn = main.all("button").find((b) => b.className.includes("chat-send-btn"));
  assert.equal(forkBtn.textContent, "↑");
  cleanup();
});

const catalog = {
  aliases: [{ name: "local-claude", compose: { model: "codex/sol", place: "host" } }, { name: "win-cursor", form: "flat", model_ref: "codex/sol", place: "win" }],
  models: [
    { model_ref: "codex/sol", label: "sol", provider: "Codex", effort: "low", efforts: ["low", "high"], places: { host: { connection: "c" }, win: { connection: "w" } } },
    { model_ref: "codex/fast", label: "fast", provider: "Codex", places: { host: { connection: "c" } } },
    { model_ref: "codex/mini", label: "mini", provider: "Codex", places: { host: { error: "Server says no connection" } } },
    { model_ref: "codex/other", label: "other", provider: "Offline", places: {} },
  ],
  toolsets: [{ name: "coding" }],
  places: [
    { name: "host", on: "host", browse: "host", cwd: "/host", roots: ["/host", "/custom"] },
    { name: "win", on: "child:win", browse: "child", cwd: "C:/work", roots: ["C:/work", "C:/win", "C:/old", "C:/parent"] },
  ],
  presets: ["read-only", "ask-all", "edit-auto", "edit-auto-ask", "full"].map((id) => ({ id, label: id })),
  default_preset: "ask-all",
};

const chip = (name) => main.all("button").find((b) => b.getAttribute("data-selection") === name);
const button = (label) => main.all("button").find((b) => b.textContent === label || (b.getAttribute("title") === label && b.getAttribute("role") === "radio"));
const send = () => main.all("button").find((b) => b.className.includes("chat-send-btn"));
/** A row's › button, named by its aria-label ("sol settings", "Folders on win"). */
const more = (label) => main.all("button").find((b) => b.getAttribute("aria-label") === label);
/** A popup row by its label alone (its text also holds a muted detail such as the remembered effort). */
const row = (label) => main.all("button").find((b) => b.getAttribute("role") === "radio" && b.children[0]?.textContent === label);
const popup = () => main.all("div").find((node) => node.getAttribute("role") === "dialog");
const side = () => main.all("div").find((node) => node.className === "chat-selection-side");
/** A machine row of the folder popup ("This machine", a Child), by its label. */
const machine = (label) => main.all("button").find((b) => b.className === "chat-selection-option" && b.getAttribute("role") === null && b.children[0]?.textContent === label);
const pathField = () => main.all("input").find((n) => n.getAttribute("aria-label") === "Current folder");
const hover = (node) => node.fire("pointerover", { target: node, bubbles: true });
const key = (node, name) => node.fire("keydown", { key: name, target: node, bubbles: true, preventDefault() {}, stopPropagation() { this.stopped = true; } });

function composerTest(name, run, settings = { model: "codex/sol", place: "host", cwd: "/custom" }, model = null) {
  test(name, async () => {
    resetChatMocks();
    api.children = async () => ({ children: [{ name: "win", status: "online", connected: true }] });
    api.componentsCatalog = async () => catalog;
    api.tags = async () => ({ tags: { alias: { "local-claude": ["daily"] } } });
    api.sessionDetail = async () => ({ turns: model ? [{ model, status: "completed", prompt: "Previous" }] : [], settings });
    const cleanup = await renderChat(main, { config, rest: ["chat:selection"] });
    try {
      await run();
    } finally {
      cleanup();
    }
  });
}

composerTest("selection_row_renders_five_chips_and_send", async () => {
  assert.deepEqual(main.all("button").map((b) => b.getAttribute("data-selection")).filter(Boolean),
    ["folder", "toolset", "model", "approval"]);
  assert.equal(send().getAttribute("aria-label"), "Send");
  assert.equal(send().getAttribute("title"), "Send");
  assert.equal(send().textContent, "↑");
  await chip("approval").fire("click");
  assert.deepEqual(main.all("button").filter((b) => b.className === "chat-selection-option").map((b) => b.textContent), ["Read only", "Ask all", "Auto edit", "Auto edit, ask"]);
  assert.ok(button("Ask all"));
  assert.equal(button("Full"), undefined);
});

composerTest("model popover groups by provider and opens a model's effort beside its row", async () => {
  await chip("model").fire("click");
  assert.equal(popup().all("strong").length, 0, "the popover has no title row");
  assert.equal(popup().all("details").length, 0, "no disclosure rows");
  assert.equal(popup().all("input")[0].getAttribute("placeholder"), "Search models");
  assert.match(main.textContent, /Codex/);
  assert.match(main.textContent, /Offline/);
  assert.match(main.textContent, /Server says no connection/);
  assert.equal(row("mini").disabled, true);
  assert.equal(more("mini settings"), undefined, "a disabled model has no settings");
  assert.equal(more("fast settings"), undefined, "a model without efforts has no settings");
  assert.equal(popup().all("a").find((a) => a.textContent === "Manage models").getAttribute("href"), "#/models");
  assert.equal(side(), undefined);
  assert.equal(row("sol").getAttribute("aria-keyshortcuts"), "ArrowRight");
  assert.equal(row("sol").getAttribute("aria-expanded"), "false");
  assert.equal(more("sol settings").getAttribute("aria-haspopup"), null);
  await more("sol settings").fire("click");
  assert.equal(more("sol settings").getAttribute("aria-expanded"), "true");
  assert.equal(row("sol").getAttribute("aria-expanded"), "true");
  assert.equal(row("sol").getAttribute("aria-controls"), side().getAttribute("id"));
  const heading = side().all("div").find((n) => n.className === "chat-selection-group");
  assert.equal(heading.textContent, "Effort");
  const efforts = side().all("div").find((n) => n.getAttribute("role") === "radiogroup");
  assert.equal(efforts.getAttribute("aria-labelledby"), heading.getAttribute("id"));
  assert.deepEqual(side().all("button").map((node) => node.textContent), ["Default", "Low", "High"]);
  assert.equal(button("Default").getAttribute("aria-checked"), "true");
  assert.equal(document.activeElement, button("Default"));
  assert.equal(chip("model").textContent, "sol");
  await button("High").fire("click");
  assert.equal(chip("model").textContent, "sol High");
  await chip("model").fire("click");
  assert.equal(row("sol").textContent, "solHigh", "the row shows its effort as muted text");
  await more("sol settings").fire("click");
  assert.equal(button("High").getAttribute("aria-checked"), "true");
});

composerTest("hovering a row's › previews its side panel without moving focus", async () => {
  await chip("model").fire("click");
  const search = document.activeElement;
  await more("sol settings").fire("pointerenter");
  assert.ok(side());
  assert.equal(document.activeElement, search);
  search.value = "fa";
  await search.fire("input", { bubbles: true });
  assert.equal(side(), undefined, "searching rebuilds the rows and closes the panel");
  assert.ok(row("fast"));
  assert.equal(row("sol"), undefined);
});

composerTest("keyboard: ↓ walks the rows, → opens the side panel, ← and Escape close it, Escape closes the popover", async () => {
  const trigger = chip("model");
  await trigger.fire("click");
  await key(document.activeElement, "ArrowDown");
  assert.equal(document.activeElement, row("sol"));
  await key(row("sol"), "ArrowRight");
  assert.ok(side());
  assert.equal(document.activeElement, button("Default"));
  await key(document.activeElement, "ArrowDown");
  assert.equal(document.activeElement, button("Low"));
  await key(document.activeElement, "ArrowLeft");
  assert.equal(side(), undefined);
  assert.equal(document.activeElement, row("sol"));
  await key(row("sol"), "ArrowRight");
  await key(document.activeElement, "Escape");
  assert.equal(side(), undefined);
  assert.equal(trigger.getAttribute("aria-expanded"), "true", "the first Escape only closes the side panel");
  assert.equal(document.activeElement, row("sol"));
  await key(row("sol"), "ArrowDown");
  assert.equal(document.activeElement, row("fast"));
  await key(row("fast"), "ArrowRight");
  assert.equal(side(), undefined, "fast has no settings");
  await key(row("fast"), "Escape");
  assert.equal(trigger.getAttribute("aria-expanded"), "false");
  assert.equal(document.activeElement, trigger);
});

composerTest("on a narrow screen the side panel drills in with a Back button", async () => {
  globalThis.getComputedStyle = () => ({ getPropertyValue: () => "1" });
  try {
    await chip("model").fire("click");
    await more("sol settings").fire("pointerenter");
    assert.equal(side(), undefined, "hover does not drill in");
    await more("sol settings").fire("click");
    assert.equal(popup().getAttribute("data-drilled"), "");
    assert.equal(document.activeElement, button("Default"));
    await button("‹ Back").fire("click");
    assert.equal(side(), undefined);
    assert.equal(popup().getAttribute("data-drilled"), null);
    assert.equal(document.activeElement, row("sol"));
  } finally {
    delete globalThis.getComputedStyle;
  }
});

composerTest("a resize keeps the side panel unless the popup switches between sheet and beside", async () => {
  let sheet = true;
  globalThis.getComputedStyle = () => ({ getPropertyValue: () => sheet ? "1" : "" });
  const page = new EventTarget();
  globalThis.addEventListener = page.addEventListener.bind(page);
  globalThis.removeEventListener = page.removeEventListener.bind(page);
  try {
    await chip("model").fire("click");
    await more("sol settings").fire("click");
    assert.equal(document.activeElement, button("Default"));
    page.dispatchEvent(new Event("resize"));
    assert.ok(side(), "the on-screen keyboard resizing the sheet keeps the drill-in");
    sheet = false;
    page.dispatchEvent(new Event("resize"));
    assert.equal(side(), undefined);
    assert.equal(document.activeElement, row("sol"), "focus leaves the closed panel for its row");
    await chip("model").fire("click");
  } finally {
    delete globalThis.getComputedStyle;
    delete globalThis.addEventListener;
    delete globalThis.removeEventListener;
  }
});

test("loading a conversation or changing another part does not count as using an effort", async () => {
  resetChatMocks();
  api.componentsCatalog = async () => catalog;
  api.sessionDetail = async () => ({ turns: [], settings: { model: "codex/sol", place: "host", reasoning_effort: "high" } });
  const stored = new Map([["kotoyose.chat.modelEfforts", JSON.stringify({ "codex/sol": "low", "retired/model": "high" })]]);
  const previous = globalThis.localStorage;
  globalThis.localStorage = { getItem: (name) => stored.get(name) ?? null, setItem: (name, value) => stored.set(name, value) };
  const cleanup = await renderChat(main, { config, rest: ["chat:selection"] });
  try {
    assert.equal(chip("model").textContent, "sol High");
    assert.deepEqual(JSON.parse(stored.get("kotoyose.chat.modelEfforts")), { "codex/sol": "low" }, "models gone from the catalog are forgotten");
    await chip("toolset").fire("click");
    await button("coding").fire("click");
    await chip("model").fire("click");
    await button("local-claude").fire("click");
    assert.deepEqual(JSON.parse(stored.get("kotoyose.chat.modelEfforts")), { "codex/sol": "low" });
    await chip("model").fire("click");
    await row("fast").fire("click");
    await chip("model").fire("click");
    await row("sol").fire("click");
    assert.equal(chip("model").textContent, "sol Low", "sol comes back with the effort last picked for it, not the loaded one");
  } finally {
    cleanup();
    globalThis.localStorage = previous;
  }
});

composerTest("saved_group_selects_alias_mode", async () => {
  assert.ok(chip("model"), "Engine chip exists");
  await chip("model").fire("click");
  assert.equal(popup().all("details").length, 0, "Saved is always open");
  const headings = popup().all("div").filter((node) => node.className.startsWith("chat-selection-group")).map((node) => node.textContent);
  assert.deepEqual(headings.slice(-3), ["Saved", "daily", "No tag"]);
  assert.equal(row("win-cursor").parentElement.parentElement.parentElement.children[0].textContent, "No tag");
  const patches = [];
  api.putSessionSettings = async (body) => { patches.push(body); };
  await button("local-claude").fire("click");
  await flush();
  assert.equal(patches[0].alias, "local-claude");
  assert.equal(patches[0].model, null);
});

composerTest("place_change_switches_folder_options", async () => {
  const recentCalls = [];
  api.recentFolders = async (place) => {
    recentCalls.push(place);
    return { folders: [{ path: `recent-${place}` }] };
  };
  const patches = [];
  api.putSessionSettings = async (body) => { patches.push(body); };
  assert.match(chip("folder")?.textContent ?? "", /custom/);
  await chip("folder").fire("click");
  await flush();
  assert.ok(button("recent-host"));
  assert.equal(button("recent-host").textContent, "recent-hosthost", "with two places a recent folder names its place");
  const headings = popup().all("div").filter((node) => node.className === "chat-selection-group").map((node) => node.textContent);
  assert.deepEqual(headings, ["Recent", "Workspaces"]);
  assert.equal(machine("This machine").textContent, "This machinehost", "the current machine names the current place");
  assert.equal(machine("win").textContent, "win");
  await more("Folders on this machine").fire("click");
  assert.deepEqual(side().all("div").filter((node) => node.className === "chat-selection-group").map((node) => node.textContent), ["Places", "Recent"]);
  assert.equal(row("custom").getAttribute("aria-checked"), "true", "the current folder leads the machine's folders");
  assert.equal(row("custom").children[1].textContent, "host", "a place's root is named by the place");
  assert.equal(row("custom").getAttribute("title"), "/custom");
  assert.equal(row("host").getAttribute("aria-checked"), "false");
  await more("Folders on win").fire("click");
  assert.equal(row("win").children[1].textContent, "C:/work", "a place shows its root");
  await row("win").fire("click");
  assert.match(chip("folder").getAttribute("title"), /C:\/work/, "the place row selects the place with its default folder");
  assert.deepEqual(patches, [{ conversation_key: "chat:selection", place: "win", cwd: null }]);
  await chip("folder").fire("click");
  await flush();
  assert.ok(button("recent-win"));
  assert.equal(button("recent-host").getAttribute("role"), "radio");
  assert.equal(machine("win").textContent, "winwin");
  await more("Folders on win").fire("click");
  assert.equal(row("win").getAttribute("aria-checked"), "true");
  assert.deepEqual(recentCalls, ["host", "win"]);
});

composerTest("send_blocked_with_reason_when_invalid", async () => {
  const ta = main.all("textarea")[0];
  ta.value = "Invalid";
  await ta.fire("input");
  assert.match(main.textContent, /Server says no connection/);
  assert.equal(send().disabled, true);
  let sends = 0;
  api.chatStream = async () => { sends++; };
  await main.all("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();
  assert.equal(sends, 0);
}, { model: "codex/mini", place: "host" });

composerTest("send_body_contains_selection", async () => {
  let body;
  api.chatStream = async (payload) => {
    body = payload;
    const sse = createControlledSse();
    sse.close();
    return sse.response;
  };
  const ta = main.all("textarea")[0];
  ta.value = "Run";
  await ta.fire("input");
  await main.all("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();
  assert.deepEqual(body?.selection, { model: "codex/sol", toolset: "coding", place: "host", approval: "ask-all", project: null });
  assert.equal(body.model, "adhoc:codex/sol/coding/host");
  assert.equal(body.cwd, "/custom");
  assert.equal(body.selection.effort, undefined);
}, { model: "codex/sol", toolset: "coding", place: "host", cwd: "/custom" });

composerTest("selection_saved_as_merge_patch", async () => {
  const patches = [];
  api.putSessionSettings = async (body) => { patches.push(body); };
  assert.ok(chip("toolset"), "Toolset chip exists");
  await chip("toolset").fire("click");
  await button("coding").fire("click");
  await flush();
  await chip("toolset").fire("click");
  await button("coding").fire("click");
  assert.deepEqual(patches, [{
    conversation_key: "chat:selection", toolset: "coding",
  }]);
});

composerTest("persisted_folder_renders_in_header_and_selection_save_errors_surface", async () => {
  assert.match(main.all("header")[0].textContent, /\/custom/);
  api.putSessionSettings = async () => { throw new Error("Invalid directory"); };
  await chip("model").fire("click");
  await more("sol settings").fire("click");
  await button("High").fire("click");
  assert.match(main.textContent, /Invalid directory/);
});

test("fresh_selection_is_sent_without_a_settings_put", async () => {
  resetChatMocks();
  api.componentsCatalog = async () => ({ ...catalog, allow_full: true });
  const patches = [];
  let body;
  api.putSessionSettings = async (body) => { patches.push(body); };
  api.chatStream = async (payload) => {
    body = payload;
    const sse = createControlledSse();
    sse.close();
    return sse.response;
  };
  const cleanup = await renderChat(main, { config, rest: [] });
  try {
    await chip("approval").fire("click");
    assert.equal(main.all("button").filter((b) => b.className === "chat-selection-option").length, 5);
    await button("Full").fire("click");
    assert.deepEqual(patches, []);
    const ta = main.all("textarea")[0];
    ta.value = "Start";
    await ta.fire("input");
    await main.all("form").at(-1).fire("submit", { preventDefault() {} });
    await flush();
    assert.deepEqual(patches, []);
    assert.equal(body.selection.approval, "full");
  } finally {
    cleanup();
  }
});

const previousCompose = { model: "codex/sol", place: "host", cwd: "/custom" };
for (const [key, value, forks] of [
  ["model", "fast", true], ["folder", "win", true],
  ["toolset", "coding", false], ["approval", "Read only", false], ["model", "high", false],
]) {
  composerTest(`choose_${value}_${forks ? "forks" : "keeps_conversation"}`, async () => {
    let preview;
    let fork;
    api.handoffPreview = async (body) => { preview = body; return {}; };
    api.continueSession = () => assert.fail("Fork must stream");
    api.chatStream = async (body) => {
      fork = body;
      const sse = createControlledSse();
      sse.close();
      return sse.response;
    };
    await chip(key).fire("click");
    if (value === "high") await more("sol settings").fire("click");
    if (value === "win") await more("Folders on win").fire("click");
    await (value === "win" ? row("win") : button(value === "high" ? "High" : value)).fire("click");
    assert.equal(Boolean(preview), forks);
    if (!forks) {
      assert.equal(preview, undefined);
      return;
    }
    const expected = { model: value === "fast" ? "codex/fast" : "codex/sol", place: value === "win" ? "win" : "host",
      toolset: null, approval: "ask-all", project: null };
    assert.deepEqual(preview.selection, expected);
    const ta = main.querySelector("textarea");
    ta.value = "Fork this";
    await ta.fire("input");
    await main.all("form").at(-1).fire("submit", { preventDefault() {} });
    assert.deepEqual(fork.selection, expected);
  }, previousCompose, "adhoc:codex/sol/-/host");
}

composerTest("changing_alias_forks", async () => {
  await chip("model").fire("click");
  await button("win-cursor").fire("click");
  assert.equal(send().textContent, "↑");
}, { alias: "local-claude" }, "local-claude");

composerTest("changing a saved part marks the alias and switches to compose", async () => {
  let preview;
  api.handoffPreview = async (body) => { preview = body; return {}; };
  await chip("model").fire("click");
  await button("local-claude").fire("click");
  assert.match(main.textContent, /local-claude×/);
  await chip("toolset").fire("click");
  await button("coding").fire("click");
  assert.match(main.textContent, /local-claude \(changed\)/);
  assert.equal(preview, undefined, "A toolset-only edit does not fork");
  assert.equal(send().getAttribute("aria-label"), "Send");
  await chip("model").fire("click");
  assert.equal(button("local-claude").getAttribute("aria-checked"), "false");
  await button("fast").fire("click");
  assert.equal(preview.selection.model, "codex/fast");
  assert.equal(preview.selection.toolset, "coding");
  assert.equal(send().getAttribute("aria-label"), "Fork & send");
  assert.equal(send().getAttribute("title"), "Fork & send");
  assert.match(main.textContent, /Run target changed \(sol → fast\)/);
  await main.all("button").find((b) => b.getAttribute("aria-label") === "Remove alias").fire("click");
  assert.equal(main.all("span").find((node) => node.className.includes("chat-alias-tag")).hidden, true);
}, { alias: "local-claude" }, "local-claude");

composerTest("engine_search_enter_does_not_send: Enter in the model search stays in the popover", async () => {
  let sends = 0;
  api.chatStream = async () => { sends++; };
  await chip("model").fire("click");
  const search = main.all("input").find((node) => node.getAttribute("aria-label") === "Search models");
  let prevented = false;
  let stopped = false;
  await search.fire("keydown", { key: "Enter", preventDefault() { prevented = true; }, stopPropagation() { stopped = true; } });
  assert.ok(prevented && stopped, "the form never sees the Enter");
  assert.equal(sends, 0);
  assert.equal(chip("model").getAttribute("aria-expanded"), "true");
});

composerTest("engine_popover_headings_capitalise_the_provider", async () => {
  catalog.models[0].provider = "codex";
  try {
    await chip("model").fire("click");
    const headings = main.all("div").filter((node) => node.className === "chat-selection-group").map((node) => node.textContent);
    assert.ok(headings.includes("Codex"), `headings: ${headings}`);
    assert.ok(!headings.includes("codex"));
  } finally {
    catalog.models[0].provider = "Codex";
  }
});

composerTest("folder search offers Use <path> for a typed absolute path, without forking", async () => {
  let patch;
  api.putSessionSettings = async (body) => { patch = body; };
  await chip("folder").fire("click");
  assert.equal(button("Apply"), undefined);
  assert.equal(button("Use default folder"), undefined);
  const input = main.all("input").find((node) => node.getAttribute("aria-label") === "Search folders");
  input.value = "typed";
  await input.fire("input");
  assert.equal(main.all("button").find((b) => b.textContent.startsWith("Use ")), undefined, "a relative word only searches");
  input.value = " /custom/typed ";
  await input.fire("input");
  assert.equal(button("Use /custom/typed").getAttribute("title"), "/custom/typed on this machine");
  await button("Use /custom/typed").fire("click");
  assert.match(chip("folder").textContent, /typed/);
  assert.deepEqual(patch, { conversation_key: "chat:selection", cwd: "/custom/typed" }, "inside a place: no new place");
  assert.equal(send().getAttribute("aria-label"), "Send");
}, previousCompose, "adhoc:codex/sol/-/host");

composerTest("list_focuses_checked_radio_and_dismisses_on_outside_pointer", async () => {
  const trigger = chip("approval");
  await trigger.fire("click");
  assert.equal(document.activeElement, row("Ask all"));
  assert.equal(row("Ask all").getAttribute("role"), "radio");
  assert.equal(row("Ask all").getAttribute("aria-checked"), "true");
  assert.ok(main.all("div").some((node) => node.getAttribute("role") === "radiogroup"));
  await document.fire("pointerdown", { target: row("Ask all") });
  assert.equal(trigger.getAttribute("aria-expanded"), "true");
  await document.fire("pointerdown", { target: main });
  assert.equal(trigger.getAttribute("aria-expanded"), "false");
}, { model: "codex/sol", place: "win" });

test("catalog_failure_preserves_config_alias_fallback", async () => {
  resetChatMocks();
  api.componentsCatalog = async () => { throw new Error("catalog unavailable"); };
  const cleanup = await renderChat(main, { config, rest: [] });
  try {
    assert.match(main.textContent, /Could not load selection catalog: catalog unavailable/);
    await chip("model").fire("click");
    assert.ok(button("local-claude"));
  } finally {
    cleanup();
  }
});

composerTest("next_settings_patch_includes_changes_from_failed_save", async () => {
  const patches = [];
  api.putSessionSettings = async (body) => {
    patches.push(body);
    if (patches.length === 1) throw new Error("Temporary failure");
  };
  await chip("toolset").fire("click");
  await button("coding").fire("click");
  await chip("approval").fire("click");
  await button("Read only").fire("click");
  await chip("approval").fire("click");
  await button("Ask all").fire("click");
  assert.deepEqual(patches, [
    { conversation_key: "chat:selection", toolset: "coding" },
    { conversation_key: "chat:selection", toolset: "coding", approval: "read-only" },
    { conversation_key: "chat:selection", approval: "ask-all" },
  ]);
});

composerTest("popup_flips_and_clamps_to_stage_bounds", async () => {
  const trigger = chip("toolset");
  const slot = trigger.parentElement;
  const row = slot.parentElement.parentElement;
  const originalCreate = document.createElement;
  const originalViewport = document.documentElement;
  let anchor = { left: 535, right: 605, top: 150, bottom: 170 };
  slot.getBoundingClientRect = () => anchor;
  row.closest = () => ({ getBoundingClientRect: () => ({ left: 250, right: 630, top: 0, bottom: 600 }) });
  document.documentElement = { clientWidth: 650, clientHeight: 550 };
  document.createElement = (tag) => {
    const node = originalCreate(tag);
    node.getBoundingClientRect = () => ({ width: 320, height: 240 });
    return node;
  };
  try {
    await trigger.fire("click");
    const popup = () => slot.querySelector("div");
    assert.equal(popup().style.left, "285px");
    assert.equal(popup().style.top, "178px");
    await trigger.fire("click");
    anchor = { left: 250, right: 320, top: 520, bottom: 540 };
    await trigger.fire("click");
    assert.equal(popup().style.left, "258px");
    assert.equal(popup().style.bottom, "38px");
  } finally {
    document.createElement = originalCreate;
    document.documentElement = originalViewport;
  }
});

composerTest("folder_picker_recent_and_browse", async () => {
  const calls = [];
  const patches = [];
  api.putSessionSettings = async (body) => { patches.push(body); };
  api.recentFolders = async (place) => ({ folders: [{ path: `C:/${place}/recent` }] });
  api.placeFolders = async (...args) => {
    calls.push(args);
    return args[1] === null
      ? { directories: [{ name: "Work", path: "C:/work" }] }
      : { path: "C:/work", directories: [] };
  };
  await chip("folder").fire("click");
  await flush();
  assert.ok(button("C:/win/recent"));
  assert.equal(button("Open folder…"), undefined, "the browser lives in the machine's side panel");
  await more("Folders on win").fire("click");
  assert.equal(document.activeElement.getAttribute("aria-label"), "Search win");
  assert.ok(side().all("button").some((b) => b.getAttribute("title") === "C:/win/recent"));
  assert.equal(button("Open folder…").getAttribute("aria-label"), "Browse folders on win");
  await button("Open folder…").fire("click");
  await flush();
  assert.deepEqual(calls, [["win", null]]);
  await main.all("button").find((b) => b.textContent.startsWith("Work")).fire("click");
  await flush();
  assert.equal(pathField().value, "C:/work", "a clicked folder becomes the current one");
  assert.equal(button("Use").getAttribute("title"), "In win", "inside a place it is used, not added");
  await button("Use").fire("click");
  assert.deepEqual(patches, [{ conversation_key: "chat:selection", cwd: "C:/work" }]);
  assert.equal(send().getAttribute("aria-label"), "Send");
}, { model: "codex/sol", place: "win", cwd: "C:/old" }, "adhoc:codex/sol/-/win");

for (const [status, message] of [[409, "This place needs a root"], [403, "Path denied by server"]]) {
  composerTest(`folder_browse_${status}_shows_server_text_and_keeps_typed_path`, async () => {
    const browsed = [];
    api.browse = async (path) => { browsed.push(path); throw Object.assign(new Error(message), { status }); };
    await chip("folder").fire("click");
    await more("Folders on this machine").fire("click");
    assert.equal(button("Open folder…").getAttribute("aria-label"), "Browse folders on this machine");
    await button("Open folder…").fire("click");
    await flush();
    assert.deepEqual(browsed, [""], "this machine browses the Host from its home folder");
    assert.ok(main.all("p").some((p) => p.textContent === message));
    assert.equal(button("Use"), undefined);
    assert.equal(button("Add"), undefined);
    assert.equal(button("New folder"), undefined);
    const input = main.all("input").find((n) => n.getAttribute("aria-label") === "Search this machine");
    input.value = "/host/typed";
    await input.fire("keydown", { key: "Enter", preventDefault() {}, stopPropagation() {} });
    assert.match(chip("folder").textContent, /typed/);
  });
}

composerTest("folder_picker_creates_folder_and_reopens_it", async () => {
  const calls = [];
  api.placeFolders = async (_place, path) => path === null
    ? { directories: [{ name: "Work", path: "C:\\work" }] }
    : { path, directories: [] };
  api.createPlaceFolder = async (...args) => {
    calls.push(args);
    if (calls.length === 1) throw new Error("Name already exists");
    return { path: args[1] };
  };
  await chip("folder").fire("click");
  await more("Folders on win").fire("click");
  await button("Open folder…").fire("click");
  await flush();
  await main.all("button").find((b) => b.textContent.startsWith("Work")).fire("click");
  await flush();
  await button("New folder").fire("click");
  const input = main.all("input").find((n) => n.getAttribute("aria-label") === "New folder name");
  input.value = "..";
  await button("Create").fire("click");
  await flush();
  assert.ok(main.all("p").some((p) => p.textContent === "Name already exists"));
  input.value = "notes";
  await button("Create").fire("click");
  await flush();
  assert.deepEqual(calls, [["win", "C:\\work\\.."], ["win", "C:\\work\\notes"]]);
  assert.equal(pathField().value, "C:\\work\\notes");
}, { model: "codex/sol", place: "win" });

test("approval_card_allow_for_session", async () => {
  const { buildApprovalCard } = await load("pages/chat/timeline.js");
  const calls = [];
  const event = { request_id: "approval-id" };
  const action = (card) => card.all("button").find((b) => b.textContent === "Allow for this session");
  const card = buildApprovalCard(event, async (...args) => {
    calls.push(args);
    if (calls.length === 1) throw new Error("Session approval rejected");
  });
  assert.ok(action(card));
  await action(card).fire("click");
  assert.ok(card.all("span").some((n) => n.textContent === "Session approval rejected"));
  await action(card).fire("click");
  assert.deepEqual(calls, [["approval-id", "allow_for_session"], ["approval-id", "allow_for_session"]]);
  assert.equal(action(card), undefined);
});

composerTest("header_menu_has_rename_move_delete", async () => {
  const trigger = button("⋯");
  assert.ok(trigger);
  await trigger.fire("click");
  const items = main.all("button").filter((b) => b.getAttribute("role") === "menuitem");
  assert.deepEqual(items.map((b) => b.textContent), ["Rename", "Move to project", "Delete"]);
  assert.equal(items[1].getAttribute("aria-disabled"), null);
  await items[0].fire("click");
  assert.equal(document.activeElement.getAttribute("aria-label"), "Chat title");
});

composerTest("header_menu_keyboard_navigation_and_escape", async () => {
  const trigger = button("⋯");
  assert.ok(trigger);
  assert.equal(trigger.getAttribute("aria-haspopup"), "menu");
  const key = (node, key) => node.fire("keydown", { key, preventDefault() {}, stopPropagation() {} });
  await key(trigger, "ArrowDown");
  assert.equal(document.activeElement, button("Rename"));
  const menu = button("Rename").parentElement;
  await key(menu, "ArrowUp");
  assert.equal(document.activeElement, button("Delete"));
  await key(menu, "ArrowDown");
  await key(menu, "ArrowDown");
  assert.equal(document.activeElement, button("Move to project"));
  await key(menu, "End");
  assert.equal(document.activeElement, button("Delete"));
  await key(menu, "Home");
  assert.equal(document.activeElement, button("Rename"));
  await key(menu, "Escape");
  assert.equal(trigger.getAttribute("aria-expanded"), "false");
  assert.equal(document.activeElement, trigger);
});

composerTest("a Child without a folder browser opens a typed folder, adding a place for a new one in one step", async () => {
  const place = catalog.places[1];
  const browse = place.browse;
  place.browse = "child_unsupported";
  const puts = [];
  api.putPlace = async (...args) => { puts.push(args); throw new Error("Place roots must exist"); };
  try {
    await chip("folder").fire("click");
    assert.equal(document.activeElement.getAttribute("aria-label"), "Search folders");
    await more("Folders on win").fire("click");
    const open = button("Open folder…");
    assert.equal(open.getAttribute("aria-expanded"), "false");
    await open.fire("click");
    const input = main.all("input").find((n) => n.getAttribute("aria-label") === "Folder path on win");
    assert.equal(document.activeElement, input);
    input.value = "D:/Programming/My App";
    await input.fire("input");
    assert.equal(button("Add").getAttribute("title"), "New place my-app", "outside every place it is added");
    await button("Add").fire("click");
    await flush();
    assert.deepEqual(puts.map(([name, body]) => [name, body.on, body.roots]), [["my-app", "child:win", ["D:/Programming/My App"]]]);
    assert.match(side().textContent, /Place roots must exist/, "a refused place says why in the panel");
    input.value = "C:/win/sub";
    await input.fire("input");
    assert.equal(button("Use").getAttribute("title"), "In win");
    assert.doesNotMatch(side().textContent, /Place roots must exist/, "typing again drops it");
  } finally {
    place.browse = browse;
  }
});

test("header_menu_registered_move_and_outside_pointer", async () => {
  const { mountConversation } = await load("pages/chat/conversation.js");
  const chat = { conversationKey: "chat:selection" };
  mountConversation(chat);
  const trigger = chat.headerMenu.querySelector("button");
  const move = () => chat.headerMenu.all("button").find((b) => b.textContent === "Move to project");
  const calls = [];
  chat.registerMoveToProject((key) => calls.push(key));
  await trigger.fire("click");
  assert.equal(move().getAttribute("aria-disabled"), null);
  await move().fire("click");
  assert.deepEqual(calls, ["chat:selection"]);
  await trigger.fire("click");
  await document.fire("pointerdown", { target: main });
  assert.equal(trigger.getAttribute("aria-expanded"), "false");
});

for (const denial of [
  { policy_blocked_reason: "Destination denied" },
  { allowed: false, detail: "Destination disabled" },
]) {
  composerTest(`send-time fork denial keeps Send disabled (${Object.keys(denial)[0]})`, async () => {
    api.handoffPreview = async () => ({ allowed: true });
    await chip("model").fire("click");
    await button("fast").fire("click");
    const ta = main.querySelector("textarea");
    ta.value = "Fork this";
    await ta.fire("input");
    let previewCalls = 0;
    api.handoffPreview = async () => { previewCalls++; return denial; };
    await main.all("form").at(-1).fire("submit", { preventDefault() {} });
    assert.equal(send().disabled, true);
    assert.ok(main.textContent.includes(denial.policy_blocked_reason ?? denial.detail));
    await main.all("form").at(-1).fire("submit", { preventDefault() {} });
    assert.equal(previewCalls, 1);
    assert.equal(ta.value, "Fork this");
  }, previousCompose, "adhoc:codex/sol/-/host");
}

composerTest("fork preview preserves edits to the next draft", async () => {
  api.handoffPreview = async () => ({ allowed: true });
  await chip("model").fire("click");
  await button("fast").fire("click");
  const ta = main.querySelector("textarea");
  ta.value = "Fork this";
  await ta.fire("input");
  let resolvePreview;
  api.handoffPreview = () => new Promise((resolve) => { resolvePreview = resolve; });
  let sent;
  api.chatStream = async (body) => {
    sent = body.messages[0].content;
    const sse = createControlledSse();
    sse.close();
    return sse.response;
  };
  const form = main.all("form").at(-1);
  const attach = async (name) => {
    await form.fire("drop", { preventDefault() {}, dataTransfer: { files: [new File(["notes"], name)] } });
    await flush();
  };
  await attach("sent.txt");
  const sending = form.fire("submit", { preventDefault() {} });
  ta.value = "Next draft";
  await ta.fire("input");
  await attach("next.txt");
  resolvePreview({ handoff_summary: "Context" });
  const savedModels = [];
  globalThis.sessionStorage = { setItem: (_key, name) => savedModels.push(name) };
  try {
    await sending;
    assert.deepEqual(savedModels, ["codex/fast"]);
  } finally {
    delete globalThis.sessionStorage;
  }
  assert.equal(ta.value, "Next draft");
  assert.match(sent, /sent\.txt/);
  assert.doesNotMatch(sent, /next\.txt|Next draft/);
  const draftAttachments = main.all("div").find((node) => node.className === "chat-attachments");
  assert.match(draftAttachments.textContent, /next\.txt/);
  assert.doesNotMatch(draftAttachments.textContent, /sent\.txt/);
}, previousCompose, "adhoc:codex/sol/-/host");

composerTest("Escape in the folder browser closes the side panel, then the popup", async () => {
  api.placeFolders = async () => ({ directories: [{ name: "Work", path: "C:/work" }] });
  const trigger = chip("folder");
  await trigger.fire("click");
  await more("Folders on win").fire("click");
  await button("Open folder…").fire("click");
  await flush();
  const entry = main.all("button").find((b) => b.textContent.startsWith("Work"));
  assert.ok(entry);
  await key(entry, "Escape");
  assert.equal(side(), undefined, "Escape first closes the machine's panel");
  assert.equal(document.activeElement, machine("win"));
  await key(machine("win"), "Escape");
  assert.equal(trigger.getAttribute("aria-expanded"), "false");
  assert.equal(document.activeElement, trigger);
}, { model: "codex/sol", place: "win", cwd: "C:/old" }, "adhoc:codex/sol/-/win");

composerTest("folder chip shows its basename and keeps the accessible path", async () => {
  const trigger = chip("folder");
  assert.equal(trigger.textContent, "old · win");
  assert.equal(trigger.getAttribute("title"), "C:/parent/old");
  assert.equal(trigger.getAttribute("aria-label"), "Folder: C:/parent/old · win");
  await trigger.fire("click");
  assert.equal(main.all("input").find((node) => node.getAttribute("aria-label") === "Folder path"), undefined);
  assert.equal(popup().all("input")[0].getAttribute("placeholder"), "Search folders");
}, { model: "codex/sol", place: "win", cwd: "C:/parent/old" }, "adhoc:codex/sol/-/win");

composerTest("page scroll dismisses the desktop selection popup and removes its listener", async () => {
  const page = new EventTarget();
  let sheet = false;
  globalThis.getComputedStyle = () => ({ getPropertyValue: () => sheet ? "1" : "" });
  const remove = [];
  globalThis.addEventListener = page.addEventListener.bind(page);
  globalThis.removeEventListener = (...args) => {
    remove.push(args[0]);
    page.removeEventListener(...args);
  };
  try {
    const trigger = chip("model");
    await trigger.click();
    page.dispatchEvent(new Event("scroll"));
    assert.equal(trigger.getAttribute("aria-expanded"), "false");
    assert.equal(document.activeElement, trigger);
    assert.ok(remove.includes("scroll"));

    sheet = true;
    await trigger.click();
    page.dispatchEvent(new Event("scroll"));
    assert.equal(trigger.getAttribute("aria-expanded"), "true");
    await trigger.click();
  } finally {
    delete globalThis.getComputedStyle;
    delete globalThis.addEventListener;
    delete globalThis.removeEventListener;
  }
});

test("stale localStorage engine preference quietly falls back to the default model", async () => {
  resetChatMocks();
  api.componentsCatalog = async () => catalog;
  const previous = globalThis.localStorage;
  globalThis.localStorage = { getItem: () => "retired-engine" };
  const cleanup = await renderChat(main, { config, rest: [] });
  try {
    assert.equal(chip("model").textContent, "sol");
    assert.doesNotMatch(main.textContent, /retired-engine/);
  } finally {
    cleanup();
    globalThis.localStorage = previous;
  }
});


composerTest("flat aliases explain what a part change drops", async () => {
  await chip("model").fire("click");
  assert.equal(button("win-cursor").getAttribute("aria-checked"), "true");
  const note = popup().all("p").find((node) => node.className === "chat-menu-note");
  assert.equal(note.textContent, "Editing drops this alias's prompts and tools.");
  assert.match(note.getAttribute("title"), /starts from the model only/);
}, { alias: "win-cursor" });

test("each model remembers its last effort, and a stale one falls back to Default", async () => {
  resetChatMocks();
  const deep = { model_ref: "codex/deep", label: "deep", provider: "Codex", efforts: ["low", "medium", "high"], places: { host: { connection: "c" } } };
  api.componentsCatalog = async () => ({ ...catalog, models: [...catalog.models, deep] });
  api.sessionDetail = async () => ({ turns: [], settings: { model: "codex/sol", place: "host" } });
  const stored = new Map([["kotoyose.chat.modelEfforts", JSON.stringify({ "codex/deep": "xhigh", "codex/fast": 7 })]]);
  const previous = globalThis.localStorage;
  globalThis.localStorage = { getItem: (name) => stored.get(name) ?? null, setItem: (name, value) => stored.set(name, value) };
  const pick = async (label, effort) => {
    await chip("model").fire("click");
    if (!effort) return row(label).fire("click");
    await more(`${label} settings`).fire("click");
    await button(effort).fire("click");
  };
  let cleanup = await renderChat(main, { config, rest: ["chat:selection"] });
  try {
    await chip("model").fire("click");
    assert.equal(row("deep").textContent, "deep", "a stale stored effort is not shown");
    await chip("model").fire("click");
    await pick("sol", "High");
    assert.equal(chip("model").textContent, "sol High");
    await pick("deep");
    assert.equal(chip("model").textContent, "deep", "xhigh is not offered any more, so deep starts at Default");
    await pick("deep", "Medium");
    await pick("sol");
    assert.equal(chip("model").textContent, "sol High", "sol comes back with its own effort");
    await pick("deep");
    assert.equal(chip("model").textContent, "deep Medium");
    await pick("sol", "Default");
    assert.deepEqual(JSON.parse(stored.get("kotoyose.chat.modelEfforts")), { "codex/deep": "medium", "codex/fast": 7 });
    cleanup();
    cleanup = await renderChat(main, { config, rest: ["chat:selection"] });
    await chip("model").fire("click");
    assert.equal(row("deep").textContent, "deepMedium", "the memory outlives the page");
  } finally {
    cleanup();
    globalThis.localStorage = previous;
  }
});

/**
 * A chat on codex/sol, which two connections run at host (one at win). The conversation's settings store
 * `connection` as the server does; `memory` is this browser's per-model choice.
 */
function connectionTest(name, run, { connection, memory }) {
  test(name, async () => {
    resetChatMocks();
    const connections = [
      { name: "claude-token", auth: "subscription", places: ["host", "win"] },
      { name: "claude-apikey", auth: "api_key", places: ["host"] },
    ];
    api.componentsCatalog = async () => ({ ...catalog, models: [
      { ...catalog.models[0], latest_in_family: true, connections },
      { ...catalog.models[1], latest_in_family: true },
      { model_ref: "codex/sol-old", label: "sol old", provider: "Codex", latest_in_family: false, places: { host: { connection: "c" } } },
      ...catalog.models.slice(2),
    ] });
    api.sessionDetail = async () => ({
      turns: [{ model: "adhoc:codex/sol/-/host", status: "completed", prompt: "Previous" }],
      settings: { model: "codex/sol", place: "host", connection },
    });
    const sent = { bodies: [], preview: undefined };
    api.handoffPreview = async (body) => { sent.preview = body; return {}; };
    api.chatStream = async (body) => {
      sent.bodies.push(body);
      const sse = createControlledSse();
      sse.close();
      return sse.response;
    };
    const stored = new Map([["kotoyose.chat.modelConnections", JSON.stringify({ "codex/sol": memory, "gone/model": "x" })]]);
    const previous = globalThis.localStorage;
    globalThis.localStorage = { getItem: (key) => stored.get(key) ?? null, setItem: (key, value) => stored.set(key, value) };
    let cleanup = await renderChat(main, { config, rest: ["chat:selection"] });
    try {
      await run({ sent, stored, reopen: async (rest) => { cleanup(); cleanup = await renderChat(main, { config, rest }); } });
    } finally {
      cleanup();
      globalThis.localStorage = previous;
    }
  });
}

const sendText = async (text) => {
  const ta = main.querySelector("textarea");
  ta.value = text;
  await ta.fire("input");
  await main.all("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();
};
const chooseConnection = async (label) => {
  await chip("model").fire("click");
  await more("sol settings").fire("click");
  await button(label).fire("click");
};
const groupTitles = () => side().all("div").filter((n) => n.className === "chat-selection-group").map((n) => n.textContent);

connectionTest("a conversation reopens on the connection it ran with, sends it and forks on a change", async ({ sent, stored }) => {
  assert.deepEqual(JSON.parse(stored.get("kotoyose.chat.modelConnections")), { "codex/sol": "claude-token" }, "pruned after the catalog loads");
  assert.equal(chip("model").textContent, "sol· API", "the stored API key wins over this browser's memory");
  assert.equal(chip("model").all("span")[1].className, "chat-chip-note");
  assert.equal(chip("model").getAttribute("aria-label"), "Model: sol · API");

  await chip("model").fire("click");
  const items = popup().all("div").find((node) => node.className === "chat-menu-items" && node.textContent.includes("sol old"));
  assert.deepEqual(items.children.map((node) => node.className === "chat-menu-divider" ? `-${node.textContent}-` : node.all("button")[0].children[0].textContent),
    ["sol", "fast", "mini", "-Older-", "sol old"], "older models follow a divider");
  await more("sol settings").fire("click");
  assert.deepEqual(groupTitles(), ["Effort", "Connection"]);
  assert.equal(button("API key · claude-apikey").getAttribute("aria-checked"), "true");
  await chip("model").fire("click");

  await sendText("Run");
  assert.equal(sent.bodies[0].selection.connection, "claude-apikey", "the resume key stays the same");
  assert.equal(sent.preview, undefined);

  await chooseConnection("Subscription · claude-token");
  assert.equal(chip("model").textContent, "sol");
  assert.equal(sent.preview?.selection.connection, "claude-token", "a connection change forks like a model change");
  assert.match(main.textContent, /sol · claude-apikey → sol · claude-token/);
  assert.deepEqual(JSON.parse(stored.get("kotoyose.chat.modelConnections")), { "codex/sol": "claude-token" });

  await chip("folder").fire("click");
  await more("Folders on win").fire("click");
  await row("win").fire("click");
  assert.equal(chip("model").textContent, "sol", "at win only the subscription runs sol");
  await chip("model").fire("click");
  await more("sol settings").fire("click");
  assert.deepEqual(groupTitles(), ["Effort"], "one connection is no choice");
}, { connection: "claude-apikey", memory: "claude-token" });

connectionTest("a conversation that ran on the default keeps sending none, and choosing the default by name forks", async ({ sent, reopen }) => {
  assert.equal(chip("model").textContent, "sol", "no stored connection: this browser's API key choice does not apply");
  await reopen([]);
  assert.equal(chip("model").textContent, "sol· API", "a new chat starts from this browser's choice");
  await reopen(["chat:selection"]);
  await sendText("Run");
  assert.equal(Object.hasOwn(sent.bodies[0].selection, "connection"), false);
  assert.equal(sent.preview, undefined);
  await chooseConnection("Subscription · claude-token");
  assert.equal(sent.preview?.selection.connection, "claude-token", "naming the default changes the resume key");
  assert.match(main.textContent, /sol · default → sol · claude-token/);
}, { connection: null, memory: "claude-apikey" });

composerTest("the message box grows with its text up to 40% of the window and resets after send", async () => {
  api.chatStream = async () => {
    const sse = createControlledSse();
    sse.close();
    return sse.response;
  };
  const previous = globalThis.innerHeight;
  globalThis.innerHeight = 1000;
  try {
    const ta = main.all("textarea")[0];
    assert.equal(ta.getAttribute("rows"), "2");
    ta.value = "one\ntwo\nthree";
    ta.scrollHeight = 150;
    await ta.fire("input");
    assert.equal(ta.style.height, "150px");
    ta.scrollHeight = 900;
    await ta.fire("input");
    assert.equal(ta.style.height, "400px");
    await main.all("form").at(-1).fire("submit", { preventDefault() {} });
    await flush();
    assert.equal(ta.value, "");
    assert.equal(ta.style.height, "");
  } finally {
    globalThis.innerHeight = previous;
  }
});

composerTest("a compose target can continue under an alias at the same place", async () => {
  await chip("model").fire("click");
  await button("local-claude").fire("click");
  assert.equal(send().getAttribute("aria-label"), "Send");
  assert.doesNotMatch(main.textContent, /adhoc:/);
  await chip("model").fire("click");
  await button("win-cursor").fire("click");
  assert.equal(send().getAttribute("aria-label"), "Fork & send");
  assert.doesNotMatch(main.textContent, /adhoc:/);
}, { model: "codex/sol", place: "host" }, "adhoc:codex/sol/-/host");

/** The chat with a catalog that has no places (production's legacy setup), and the requests it makes. */
async function withoutPlaces(run, { children = [], settings = { model: "codex/sol" } } = {}) {
  resetChatMocks();
  const empty = { ...catalog, places: [], models: catalog.models.map((model) => ({ ...model, places: {} })) };
  const calls = { catalogs: 0, patches: [], children: 0 };
  api.putPlace = realPutPlace;
  let current = empty;
  api.componentsCatalog = async () => { calls.catalogs++; return current; };
  api.children = async () => { calls.children++; return { children }; };
  api.putSessionSettings = async (body) => { calls.patches.push(body); };
  api.sessionDetail = async () => ({ turns: [], settings });
  const cleanup = await renderChat(main, { config, rest: ["chat:selection"] });
  try {
    await run({ calls, setCatalog: (next) => { current = next; } });
  } finally {
    cleanup();
  }
}

const composerBox = () => main.all("div").find((node) => node.className === "chat-composer-box");
const tab = () => main.all("p").find((node) => node.className === "chat-composer-tab");

test("a blocked Send names its reason in a tab on the box's top edge, never below the box", async () => {
  await withoutPlaces(async () => {
    const box = composerBox();
    assert.equal(box.children[0], tab(), "the tab leads the box, so CSS lifts it onto the top border");
    assert.equal(tab().textContent, "Choose a place");
    assert.equal(tab().hidden, false);
    assert.equal(tab().getAttribute("role"), "status");
    assert.equal(box.children.at(-1).className, "chat-selection-row", "nothing follows the controls row");
    assert.equal(main.all("p").filter((node) => /error/.test(node.className) && box.contains(node)).length, 0);
    const ta = main.all("textarea")[0];
    ta.value = "Hello";
    await ta.fire("input");
    assert.equal(send().disabled, true);
  });
  await withoutPlaces(async () => {
    assert.equal(tab().hidden, true, "a valid selection hides the tab");
  }, { settings: { alias: "local-claude" } });
});

test("folder popup without places still lists this machine and every Child", async () => {
  const children = [
    { name: "win", status: "online", connected: true },
    { name: "mac-mini", status: "disconnected", connected: false },
    { name: "old", status: "revoked", revoked: true },
  ];
  await withoutPlaces(async ({ calls }) => {
    await chip("folder").fire("click");
    await flush();
    const headings = popup().all("div").filter((node) => node.className === "chat-selection-group").map((node) => node.textContent);
    assert.deepEqual(headings, ["Workspaces"], "no Recent group without places, but never a bare search box");
    assert.deepEqual(popup().all("button").filter((b) => b.className === "chat-selection-option").map((b) => b.textContent),
      ["This machine", "win", "mac-minioffline"]);
    assert.ok(more("Folders on this machine"));
    const offline = popup().all("button").find((b) => b.textContent === "mac-minioffline");
    assert.equal(offline.disabled, true, "an offline Child's row opens nothing");
    assert.equal(offline.getAttribute("title"), "mac-mini is offline");
    assert.equal(more("Folders on mac-mini"), undefined, "and has no chevron");
    await more("Folders on this machine").fire("click");
    assert.match(side().textContent, /No folders opened here yet/);
    assert.ok(button("Open folder…"));
    await chip("folder").fire("click");
    await chip("folder").fire("click");
    await flush();
    assert.equal(calls.children, 2, "each opening asks for the Children again: they come and go");
  }, { children });
});

test("opening a folder outside every place adds a place for it, reloads the catalog and selects both", async () => {
  await withoutPlaces(async ({ calls, setCatalog }) => {
    const requests = [];
    const previousFetch = globalThis.fetch;
    globalThis.fetch = async (url, init) => {
      requests.push({ url, ...init });
      return { ok: true, status: 200, text: async () => JSON.stringify({ status: "ok", name: "proj" }) };
    };
    api.browse = async () => ({ current: "/srv/me/proj", parent: "/srv/me", directories: [] });
    try {
      await chip("folder").fire("click");
      await more("Folders on this machine").fire("click");
      await button("Open folder…").fire("click");
      await flush();
      assert.ok(button("Home"), "the Host browser starts from home");
      assert.equal(button("Use"), undefined, "one action only");
      assert.equal(button("Add").getAttribute("title"), "New place proj");
      assert.ok(side().all("span").some((node) => node.className === "path-choose-note" && node.textContent === "New place proj"));
      assert.equal(requests.length, 0, "nothing is created before Add");
      setCatalog({
        ...catalog,
        places: [{ name: "proj", on: "host", browse: "host", isolation: "local", cwd: "/srv/me/proj", roots: ["/srv/me/proj"] }],
        models: catalog.models.map((model) => ({ ...model, places: { proj: { connection: "c" } } })),
      });
      const before = calls.catalogs;
      await button("Add").fire("click");
      await flush();
      assert.equal(requests.length, 1);
      const [request] = requests;
      assert.equal(request.url, "/admin/places/proj");
      assert.equal(request.method, "PUT");
      assert.equal(request.headers["X-Kotoyose-Admin"], "1");
      assert.equal(request.headers["Content-Type"], "application/json");
      assert.deepEqual(JSON.parse(request.body),
        { on: "host", isolation: "local", cwd: "/srv/me/proj", roots: ["/srv/me/proj"], description: null });
      assert.equal(calls.catalogs, before + 1, "the catalog is reloaded once");
      assert.equal(popup(), undefined);
      assert.equal(chip("folder").textContent, "proj · proj");
      assert.deepEqual(calls.patches, [{ conversation_key: "chat:selection", place: "proj", cwd: "/srv/me/proj" }]);
      assert.equal(tab().hidden, true, "the place unblocks Send");
    } finally {
      globalThis.fetch = previousFetch;
    }
  });
});

composerTest("a typed path outside every place adds it in one step, named after the folder and unique", async () => {
  const puts = [];
  api.putPlace = async (...args) => { puts.push(args); throw new Error("Place roots must exist"); };
  await chip("folder").fire("click");
  const input = main.all("input").find((node) => node.getAttribute("aria-label") === "Search folders");
  input.value = "/srv/Host";
  await input.fire("input");
  const add = row("Add /srv/Host") ?? main.all("button").find((b) => b.children[0]?.textContent === "Add /srv/Host");
  assert.equal(add.children[1].textContent, "New place host-2", "host is taken, so the new place is host-2");
  await add.fire("click");
  await flush();
  assert.deepEqual(puts.map(([name, body]) => [name, body.on, body.roots]), [["host-2", "host", ["/srv/Host"]]]);
  assert.match(popup().textContent, /Place roots must exist/, "a refused place says why and stays open");
  assert.equal(add.disabled, false);
  input.value = "/host/inside";
  await input.fire("input");
  assert.doesNotMatch(popup().textContent, /Place roots must exist/, "typing again drops it");
  assert.ok(main.all("button").find((b) => b.children[0]?.textContent === "Use /host/inside"), "inside a place it is used");
});

composerTest("the model side panel follows the pointer and closes on rows without settings", async () => {
  const deep = { model_ref: "codex/deep", label: "deep", provider: "Codex", efforts: ["low", "high"], places: { host: { connection: "c" } } };
  catalog.models.push(deep);
  try {
    await chip("model").fire("click");
    const search = document.activeElement;
    await hover(row("sol"));
    assert.equal(side(), undefined, "a passing pointer opens nothing");
    await hover(row("fast"));
    await new Promise((resolve) => setTimeout(resolve, 150));
    assert.equal(side(), undefined, "resting on a row without settings opens nothing");
    await hover(row("sol"));
    await new Promise((resolve) => setTimeout(resolve, 150));
    assert.equal(side().getAttribute("aria-label"), "sol settings", "resting on a row with settings opens its panel");
    assert.equal(document.activeElement, search);
    await hover(row("deep"));
    assert.equal(side().getAttribute("aria-label"), "deep settings", "another row with settings takes the panel");
    assert.equal(more("deep settings").getAttribute("aria-expanded"), "true");
    assert.equal(more("sol settings").getAttribute("aria-expanded"), "false");
    assert.equal(document.activeElement, search, "hovering never moves focus");
    await hover(row("fast"));
    assert.equal(side(), undefined, "a row without settings closes it");
    await more("sol settings").fire("pointerenter");
    await hover(row("local-claude"));
    assert.equal(side(), undefined, "a saved alias closes it");
    await more("sol settings").fire("pointerenter");
    await popup().fire("pointerleave");
    await popup().fire("pointerenter");
    await new Promise((resolve) => setTimeout(resolve, 260));
    assert.ok(side(), "coming back in time keeps it");
    await popup().fire("pointerleave");
    await new Promise((resolve) => setTimeout(resolve, 260));
    assert.equal(side(), undefined, "leaving popup and panel closes it shortly after");
    await more("sol settings").fire("click");
    await popup().fire("pointerleave");
    await new Promise((resolve) => setTimeout(resolve, 260));
    assert.ok(side(), "a panel holding focus stays");
  } finally {
    catalog.models.pop();
  }
});

test("an open picker hides the reason tab, and nothing selected reads Choose folder", async () => {
  await withoutPlaces(async () => {
    assert.equal(chip("folder").textContent, "Choose folder", "the chip names the action, the tab says why");
    assert.equal(chip("folder").getAttribute("aria-label"), "Folder: none");
    assert.equal(tab().hidden, false);
    await chip("folder").fire("click");
    assert.equal(tab().hidden, true, "the open picker is where the reason gets fixed");
    await chip("folder").fire("click");
    assert.equal(tab().hidden, false);
    const ta = main.all("textarea")[0];
    ta.value = "Hello";
    await ta.fire("input");
    await chip("model").fire("click");
    assert.equal(send().disabled, true, "a hidden tab still blocks Send");
  });
});

composerTest("the folder popup lists five recent folders over a fixed row of machines", async () => {
  api.recentFolders = async (place) => ({ folders: Array.from({ length: 4 }, (_, i) => ({ path: `/${place}/r${i}` })) });
  await chip("folder").fire("click");
  await flush();
  const list = popup().all("div").find((node) => node.getAttribute("aria-label") === "Folders");
  const footer = popup().all("div").find((node) => node.className === "chat-folder-machines");
  assert.equal(list.all("button").filter((b) => b.getAttribute("role") === "radio").length, 5);
  assert.equal(footer.parentElement, list.parentElement, "the machines sit beside the list, not in its scroll");
  assert.ok(footer.contains(machine("This machine")));
  const search = main.all("input").find((node) => node.getAttribute("aria-label") === "Search folders");
  search.value = "r";
  await search.fire("input");
  assert.equal(list.all("button").filter((b) => b.getAttribute("role") === "radio").length, 8, "a search lists every match");
});

composerTest("Open folder turns the machine panel into the folder browser, and Places turns it back", async () => {
  api.browse = async () => ({ current: "/srv/me", parent: "/srv", directories: [{ name: "proj", path: "/srv/me/proj", is_dir: true }] });
  await chip("folder").fire("click");
  await more("Folders on this machine").fire("click");
  const view = side().all("div").find((node) => node.className === "chat-folder-panel");
  const back = view.all("button").find((b) => b.className === "chat-folder-back");
  const list = view.all("div").find((node) => node.getAttribute("aria-label") === "Folders on this machine");
  assert.equal(back.hidden, true);
  await button("Open folder…").fire("click");
  await flush();
  assert.notEqual(view.getAttribute("data-browsing"), null, "the browser replaces the list");
  assert.equal(list.hidden, true);
  assert.equal(back.hidden, false);
  const tools = view.all("div").find((node) => node.className === "path-picker-tools");
  assert.deepEqual(tools.all("button").map((b) => b.textContent), ["Home", "Parent directory", "Add"]);
  const folder = button("proj");
  assert.equal(folder.className, "folder-row", "the folders follow the toolbar");
  assert.equal(folder.querySelector("span").className, "folder-row-icon");
  assert.equal(pathField().value, "/srv/me");
  await back.fire("click");
  assert.equal(view.getAttribute("data-browsing"), null);
  assert.equal(list.hidden, false);
  assert.equal(button("Open folder…").getAttribute("aria-expanded"), "false");
  assert.equal(document.activeElement.getAttribute("aria-label"), "Search this machine");
});

composerTest("the folder browser's path is a field: Enter opens a typed path, one that fails says so in place", async () => {
  const listings = {
    "": { current: "/srv/me", parent: "/srv", directories: [{ name: "proj", path: "/srv/me/proj", is_dir: true }] },
    "/host/app": { current: "/host/app", parent: "/host", directories: [] },
  };
  const browsed = [];
  api.browse = async (path) => {
    browsed.push(path);
    if (listings[path]) return listings[path];
    throw Object.assign(new Error("No such folder"), { status: 404 });
  };
  await chip("folder").fire("click");
  await more("Folders on this machine").fire("click");
  await button("Open folder…").fire("click");
  await flush();
  const field = pathField();
  const error = side().all("span").find((node) => node.className === "path-picker-error");
  field.value = "/nowhere";
  await key(field, "Enter");
  await flush();
  assert.equal(error.textContent, "No such folder");
  assert.equal(field.getAttribute("aria-invalid"), "true");
  assert.ok(button("proj"), "the listing stays while the typed path fails");
  await field.fire("input");
  assert.equal(error.textContent, "", "typing clears it");
  field.value = "/host/app";
  await key(field, "Enter");
  await flush();
  assert.deepEqual(browsed, ["", "/nowhere", "/host/app"]);
  assert.equal(field.value, "/host/app");
  assert.equal(button("proj"), undefined);
  assert.equal(button("Use").getAttribute("title"), "In host", "inside a place the action is Use");
  await button("Use").fire("click");
  assert.equal(popup(), undefined);
  assert.match(chip("folder").textContent, /app · host/);
});

test("a lone untagged Saved group lists its aliases without a No tag heading", async () => {
  resetChatMocks();
  api.componentsCatalog = async () => catalog;
  api.tags = async () => ({ tags: {} });
  api.sessionDetail = async () => ({ turns: [], settings: { model: "codex/sol", place: "host" } });
  const cleanup = await renderChat(main, { config, rest: ["chat:selection"] });
  try {
    await chip("model").fire("click");
    const headings = popup().all("div").filter((node) => /chat-selection-(sub)?group/.test(node.className)).map((node) => node.textContent);
    assert.ok(headings.includes("Saved"));
    assert.ok(!headings.includes("No tag"));
    assert.ok(row("local-claude"));
    assert.ok(row("win-cursor"));
  } finally {
    cleanup();
  }
});

composerTest("an alias steps back the chips it fixes", async () => {
  await chip("model").fire("click");
  await row("local-claude").fire("click");
  await flush();
  for (const key of ["model", "toolset", "approval"]) assert.ok(chip(key).classList.contains("is-from-alias"), key);
  assert.ok(!chip("folder").classList.contains("is-from-alias"));
});

composerTest("a side panel ends level with the popup, never over the composer below it", async () => {
  const originalCreate = document.createElement;
  const originalViewport = document.documentElement;
  document.documentElement = { clientWidth: 1200, clientHeight: 800 };
  try {
    await chip("model").fire("click");
    popup().getBoundingClientRect = () => ({ left: 300, right: 580, top: 300, bottom: 600, width: 280, height: 300 });
    row("sol").parentElement.getBoundingClientRect = () => ({ left: 304, right: 576, top: 570, bottom: 596 });
    document.createElement = (tag) => {
      const node = originalCreate(tag);
      node.getBoundingClientRect = () => ({ width: 150, height: 120 });
      return node;
    };
    await more("sol settings").fire("click");
    assert.equal(side().style.maxHeight, "420px");
    assert.equal(side().style.top, "480px", "pulled up so its bottom meets the popup's (600), not the row's top");
    assert.equal(side().style.left, "584px");
  } finally {
    document.createElement = originalCreate;
    document.documentElement = originalViewport;
  }
});

composerTest("a side panel without room on the right moves the popup left instead of flipping", async () => {
  const originalCreate = document.createElement;
  const originalViewport = document.documentElement;
  document.documentElement = { clientWidth: 1000, clientHeight: 800 };
  try {
    await chip("model").fire("click");
    popup().style.left = "700px";
    popup().getBoundingClientRect = () => ({ left: 700, right: 948, top: 300, bottom: 600, width: 248, height: 300 });
    row("sol").parentElement.getBoundingClientRect = () => ({ left: 704, right: 944, top: 400, bottom: 426 });
    document.createElement = (tag) => {
      const node = originalCreate(tag);
      node.getBoundingClientRect = () => ({ width: 200, height: 120 });
      return node;
    };
    await more("sol settings").fire("click");
    // 948 + 4 + 200 overflows 992 by 160: the popup moves to 540 and the panel opens at its right edge (788 + 4).
    assert.equal(popup().style.left, "540px");
    assert.equal(side().style.left, "792px");
  } finally {
    document.createElement = originalCreate;
    document.documentElement = originalViewport;
  }
});

test("the status bar waits for the first turn", async () => {
  const { mountStatusBar } = await load("pages/chat/status-bar.js");
  const bar = mountStatusBar();
  bar.update({ turnCount: 0, stepCount: 0, totalTokens: null, tokensPerSecond: null, cacheHitPercent: null, context: null });
  assert.equal(bar.node.hidden, true);
  bar.update({ turnCount: 1, stepCount: 0, totalTokens: 10, tokensPerSecond: null, cacheHitPercent: null, context: null });
  assert.equal(bar.node.hidden, false);
});

test("the status bar marks only estimated generation rates as estimated", async () => {
  const { mountStatusBar } = await load("pages/chat/status-bar.js");
  const bar = mountStatusBar();
  bar.update({
    turnCount: 1, stepCount: 0, totalTokens: 10, cacheHitPercent: null, context: null,
    ttftMs: 1200, tokensPerSecond: 42, estimated: true,
  });
  const speed = bar.node.all("span").find((n) => n.getAttribute("data-metric") === "speed");
  assert.equal(speed.textContent, "TTFT 1.2s · ≈ 42 tok/s");
  assert.equal(speed.getAttribute("title"), "Estimated from characters (≈4 per token)");
  const est = speed.all("span").find((n) => n.className === "chat-status-estimated");
  assert.equal(est?.textContent, "≈ 42 tok/s");

  bar.update({
    turnCount: 1, stepCount: 0, totalTokens: 10, cacheHitPercent: null, context: null,
    ttftMs: 1200, tokensPerSecond: 42.3, estimated: false,
  });
  const measured = bar.node.all("span").find((n) => n.getAttribute("data-metric") === "speed");
  assert.equal(measured.textContent, "TTFT 1.2s · 42.3 tok/s");
  assert.equal(measured.all("span").find((n) => n.className === "chat-status-estimated"), undefined);
});

test("on a phone the toolset (or, while one holds, the alias) moves up beside the folder", async () => {
  resetChatMocks();
  api.componentsCatalog = async () => catalog;
  api.sessionDetail = async () => ({ turns: [], settings: { model: "codex/sol", place: "host" } });
  const previous = globalThis.matchMedia;
  globalThis.matchMedia = () => ({ matches: true, addEventListener() {} });
  const cleanup = await renderChat(main, { config, rest: ["chat:selection"] });
  try {
    const top = chip("folder").parentElement.parentElement;
    assert.equal(chip("toolset").parentElement.parentElement, top, "four chips do not fit beside + and Send");
    await chip("model").fire("click");
    await row("local-claude").fire("click");
    await flush();
    const tag = main.all("span").find((node) => node.className === "chip chat-alias-tag");
    assert.equal(tag.parentElement, top, "the alias takes the toolset's place up top");
    assert.notEqual(chip("toolset").parentElement.parentElement, top);
  } finally {
    globalThis.matchMedia = previous;
    cleanup();
  }
});
