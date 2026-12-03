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
    assert.equal(main.querySelectorAll("header")[0].querySelectorAll("select").length, 0);
    const trigger = chip("engine");
    await trigger.fire("click");
    const dialog = main.querySelectorAll("div").find((node) => node.getAttribute("role") === "dialog");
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

  const ta = main.querySelectorAll("textarea")[0];
  ta.value = "First prompt";
  await ta.fire("input");
  await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  assert.ok(main.textContent.includes("First prompt"));
  assert.ok(main.textContent.includes("Reply 1"));

  ta.value = "Second prompt";
  await ta.fire("input");
  await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();

  assert.ok(main.textContent.includes("First prompt"), "First user prompt must stay on screen");
  assert.ok(main.textContent.includes("Reply 1"), "First assistant reply must stay on screen");
  assert.ok(main.textContent.includes("Second prompt"), "Second user prompt must appear");
  assert.ok(main.textContent.includes("Reply 2"), "Second assistant reply must appear");

  // Switching models after Turn 1/2 must trigger shouldForkOnSend -> "Fork & Send"
  await chip("engine").fire("click");
  await button("win-cursor").fire("click");
  await flush();
  const forkBtn = main.querySelectorAll("button").find((b) => b.className.includes("chat-send-btn"));
  assert.equal(forkBtn.textContent, "Fork & Send");
  cleanup();
});

const catalog = {
  aliases: [{ name: "local-claude" }, { name: "win-cursor" }],
  engines: [
    { name: "sol", provider: "Codex", effort: "low", efforts: ["low", "high"], places: { host: { connection: "c" }, win: { connection: "w" } } },
    { name: "fast", provider: "Codex", places: { host: { connection: "c" } } },
    { name: "mini", provider: "Codex", places: { host: { error: "Server says no connection" } } },
    { name: "other", provider: "Offline", places: {} },
  ],
  toolsets: [{ name: "coding" }],
  places: [{ name: "host", browse: "host", cwd: "/host" }, { name: "win", browse: "child", cwd: "C:/work" }],
  presets: [...["read", "edit", "safe"].map((id) => ({ id, label: id, ceiling: "write" })), { id: "ask", label: "Ask", ceiling: "write" }, { id: "full", label: "Allow everything", ceiling: "full" }],
  default_preset: "ask",
};

const chip = (name) => main.querySelectorAll("button").find((b) => b.getAttribute("data-selection") === name);
const button = (label) => main.querySelectorAll("button").find((b) => b.textContent === label);
const send = () => main.querySelectorAll("button").find((b) => b.className.includes("chat-send-btn"));

function composerTest(name, run, settings = { engine: "sol", place: "host", cwd: "/custom" }, model = null) {
  test(name, async () => {
    resetChatMocks();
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
  assert.deepEqual(main.querySelectorAll("button").map((b) => b.getAttribute("data-selection")).filter(Boolean),
    ["engine", "toolset", "place", "folder", "approval"]);
  assert.equal(send().textContent, "Send");
  await chip("approval").fire("click");
  assert.equal(main.querySelectorAll("button").filter((b) => b.className === "chat-selection-option").length, 4);
  assert.ok(button("Ask"));
  assert.equal(button("Allow everything"), undefined);
});

composerTest("engine_popover_groups_by_provider_with_effort_segment", async () => {
  assert.ok(chip("engine"), "Engine chip exists");
  await chip("engine").fire("click");
  assert.match(main.textContent, /Codex/);
  assert.match(main.textContent, /1 provider needs a login on host/);
  assert.match(main.textContent, /Server says no connection/);
  assert.equal(main.querySelectorAll("button").find((b) => b.textContent.startsWith("mini")).disabled, true);
  assert.equal(button("low").getAttribute("aria-checked"), "true");
  assert.ok(button("high"));
});

composerTest("saved_group_selects_alias_mode", async () => {
  assert.ok(chip("engine"), "Engine chip exists");
  await chip("engine").fire("click");
  assert.match(main.textContent, /Saved.*daily/);
  const patches = [];
  api.putSessionSettings = async (body) => { patches.push(body); };
  await button("local-claude").fire("click");
  await flush();
  assert.equal(patches[0].alias, "local-claude");
  assert.equal(patches[0].engine, null);
});

composerTest("place_change_switches_folder_options", async () => {
  api.recentFolders = async (place) => ({ folders: [{ path: `recent-${place}` }] });
  assert.match(chip("folder")?.textContent ?? "", /custom/);
  await chip("folder").fire("click");
  await flush();
  assert.ok(button("recent-host"));
  await chip("place").fire("click");
  await button("win").fire("click");
  assert.match(chip("folder").getAttribute("title"), /C:\/work/);
  await chip("folder").fire("click");
  await flush();
  assert.ok(button("recent-win"));
  assert.equal(button("recent-host"), undefined);
});

composerTest("send_blocked_with_reason_when_invalid", async () => {
  const ta = main.querySelectorAll("textarea")[0];
  ta.value = "Invalid";
  await ta.fire("input");
  assert.match(main.textContent, /Server says no connection/);
  assert.equal(send().disabled, true);
  let sends = 0;
  api.chatStream = async () => { sends++; };
  await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();
  assert.equal(sends, 0);
}, { engine: "mini", place: "host" });

composerTest("send_body_contains_selection", async () => {
  let body;
  api.chatStream = async (payload) => {
    body = payload;
    const sse = createControlledSse();
    sse.close();
    return sse.response;
  };
  const ta = main.querySelectorAll("textarea")[0];
  ta.value = "Run";
  await ta.fire("input");
  await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
  await flush();
  assert.deepEqual(body?.selection, { engine: "sol", toolset: "coding", place: "host", approval: "ask", project: null });
  assert.equal(body.model, "adhoc:sol/coding/host");
  assert.equal(body.cwd, "/custom");
  assert.equal(body.reasoning_effort, "low");
}, { engine: "sol", toolset: "coding", place: "host", cwd: "/custom" });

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
  assert.match(main.querySelectorAll("header")[0].textContent, /\/custom/);
  api.putSessionSettings = async () => { throw new Error("Invalid directory"); };
  await chip("engine").fire("click");
  await button("high").fire("click");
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
    assert.equal(main.querySelectorAll("button").filter((b) => b.className === "chat-selection-option").length, 5);
    await button("Allow everything").fire("click");
    assert.deepEqual(patches, []);
    const ta = main.querySelectorAll("textarea")[0];
    ta.value = "Start";
    await ta.fire("input");
    await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
    await flush();
    assert.deepEqual(patches, []);
    assert.equal(body.selection.approval, "full");
  } finally {
    cleanup();
  }
});

const previousCompose = { engine: "sol", place: "host", cwd: "/custom" };
for (const [key, value, forks] of [
  ["engine", "fast", true], ["place", "win", true],
  ["toolset", "coding", false], ["approval", "read", false], ["engine", "high", false],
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
    await button(value).fire("click");
    assert.equal(send().textContent, forks ? "Fork & Send" : "Send");
    if (!forks) {
      assert.equal(preview, undefined);
      return;
    }
    const expected = { engine: value === "fast" ? "fast" : "sol", place: value === "win" ? "win" : "host",
      toolset: null, approval: "ask", project: null };
    assert.deepEqual(preview.selection, expected);
    const ta = main.querySelector("textarea");
    ta.value = "Fork this";
    await ta.fire("input");
    await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
    assert.deepEqual(fork.selection, expected);
  }, previousCompose, "adhoc:sol/-/host");
}

composerTest("changing_alias_forks", async () => {
  await chip("engine").fire("click");
  await button("win-cursor").fire("click");
  assert.equal(send().textContent, "Fork & Send");
}, { alias: "local-claude" }, "local-claude");

composerTest("alias_place_change_keeps_conversation: an alias carries its own place, so picking a place does not fork", async () => {
  await chip("place").fire("click");
  await button("win").fire("click");
  assert.equal(send().textContent, "Send");
}, { alias: "local-claude" }, "local-claude");

composerTest("engine_search_enter_does_not_send: Enter in the model search stays in the popover", async () => {
  let sends = 0;
  api.chatStream = async () => { sends++; };
  await chip("engine").fire("click");
  const search = main.querySelectorAll("input").find((node) => node.getAttribute("aria-label") === "Search models");
  let prevented = false;
  let stopped = false;
  await search.fire("keydown", { key: "Enter", preventDefault() { prevented = true; }, stopPropagation() { stopped = true; } });
  assert.ok(prevented && stopped, "the form never sees the Enter");
  assert.equal(sends, 0);
  assert.equal(chip("engine").getAttribute("aria-expanded"), "true");
});

composerTest("engine_popover_headings_capitalise_the_provider", async () => {
  catalog.engines[0].provider = "codex";
  try {
    await chip("engine").fire("click");
    const headings = main.querySelectorAll("div").filter((node) => node.className === "chat-selection-group").map((node) => node.textContent);
    assert.ok(headings.includes("Codex"), `headings: ${headings}`);
    assert.ok(!headings.includes("codex"));
  } finally {
    catalog.engines[0].provider = "Codex";
  }
});

composerTest("folder_chip_applies_typed_path_without_forking", async () => {
  let patch;
  api.putSessionSettings = async (body) => { patch = body; };
  await chip("folder").fire("click");
  const input = main.querySelectorAll("input").find((node) => node.getAttribute("aria-label") === "Folder path");
  input.value = " /typed ";
  await button("Apply").fire("click");
  assert.match(chip("folder").textContent, /typed/);
  assert.deepEqual(patch, { conversation_key: "chat:selection", cwd: "/typed" });
  assert.equal(send().textContent, "Send");
}, previousCompose, "adhoc:sol/-/host");

composerTest("list_focuses_checked_radio_and_dismisses_on_outside_pointer", async () => {
  const trigger = chip("place");
  await trigger.fire("click");
  assert.equal(document.activeElement, button("win"));
  assert.equal(button("win").getAttribute("role"), "radio");
  assert.equal(button("win").getAttribute("aria-checked"), "true");
  assert.ok(main.querySelectorAll("div").some((node) => node.getAttribute("role") === "radiogroup"));
  await document.fire("pointerdown", { target: button("win") });
  assert.equal(trigger.getAttribute("aria-expanded"), "true");
  await document.fire("pointerdown", { target: main });
  assert.equal(trigger.getAttribute("aria-expanded"), "false");
}, { engine: "sol", place: "win" });

test("catalog_failure_preserves_config_alias_fallback", async () => {
  resetChatMocks();
  api.componentsCatalog = async () => { throw new Error("catalog unavailable"); };
  const cleanup = await renderChat(main, { config, rest: [] });
  try {
    assert.match(main.textContent, /Could not load selection catalog: catalog unavailable/);
    await chip("engine").fire("click");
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
  await button("read").fire("click");
  await chip("approval").fire("click");
  await button("Ask").fire("click");
  assert.deepEqual(patches, [
    { conversation_key: "chat:selection", toolset: "coding" },
    { conversation_key: "chat:selection", toolset: "coding", approval: "read" },
    { conversation_key: "chat:selection", approval: "ask" },
  ]);
});

composerTest("popup_flips_and_clamps_to_stage_bounds", async () => {
  const trigger = chip("toolset");
  const slot = trigger.parentElement;
  const row = slot.parentElement;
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
  assert.equal(button("Browse…").getAttribute("aria-label"), "Browse folders on win");
  await button("Browse…").fire("click");
  await flush();
  assert.deepEqual(calls, [["win", null]]);
  await main.querySelectorAll("button").find((b) => b.textContent.startsWith("Work")).fire("click");
  await flush();
  assert.match(main.textContent, /C:\/work/);
  await button("Use this folder").fire("click");
  assert.deepEqual(patches, [{ conversation_key: "chat:selection", cwd: "C:/work" }]);
  assert.equal(send().textContent, "Send");
}, { engine: "sol", place: "win", cwd: "C:/old" }, "adhoc:sol/-/win");

for (const [status, message] of [[409, "This place needs a root"], [403, "Path denied by server"]]) {
  composerTest(`folder_browse_${status}_shows_server_text_and_keeps_typed_path`, async () => {
    api.placeFolders = async () => { throw Object.assign(new Error(message), { status }); };
    await chip("folder").fire("click");
    await button("Browse…").fire("click");
    await flush();
    assert.ok(main.querySelectorAll("p").some((p) => p.textContent === message));
    assert.equal(button("Use this folder"), undefined);
    assert.equal(button("New folder"), undefined);
    const input = main.querySelectorAll("input").find((n) => n.getAttribute("aria-label") === "Folder path");
    input.value = "/typed";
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
  await button("Browse…").fire("click");
  await flush();
  await main.querySelectorAll("button").find((b) => b.textContent.startsWith("Work")).fire("click");
  await flush();
  await button("New folder").fire("click");
  const input = main.querySelectorAll("input").find((n) => n.getAttribute("aria-label") === "New folder name");
  input.value = "..";
  await button("Create").fire("click");
  await flush();
  assert.ok(main.querySelectorAll("p").some((p) => p.textContent === "Name already exists"));
  input.value = "notes";
  await button("Create").fire("click");
  await flush();
  assert.deepEqual(calls, [["win", "C:\\work\\.."], ["win", "C:\\work\\notes"]]);
  assert.ok(main.querySelectorAll("p").some((p) => p.textContent === "C:\\work\\notes"));
}, { engine: "sol", place: "win" });

test("approval_card_allow_for_session", async () => {
  const { buildApprovalCard } = await load("pages/chat/timeline.js");
  const calls = [];
  const event = { request_id: "approval-id" };
  const action = (card) => card.querySelectorAll("button").find((b) => b.textContent === "Allow for this session");
  const card = buildApprovalCard(event, async (...args) => {
    calls.push(args);
    if (calls.length === 1) throw new Error("Session approval rejected");
  });
  assert.ok(action(card));
  await action(card).fire("click");
  assert.ok(card.querySelectorAll("span").some((n) => n.textContent === "Session approval rejected"));
  await action(card).fire("click");
  assert.deepEqual(calls, [["approval-id", "allow_for_session"], ["approval-id", "allow_for_session"]]);
  assert.equal(action(card), undefined);
});

composerTest("header_menu_has_rename_move_delete", async () => {
  const trigger = button("⋯");
  assert.ok(trigger);
  await trigger.fire("click");
  const items = main.querySelectorAll("button").filter((b) => b.getAttribute("role") === "menuitem");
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

composerTest("folder_picker_focuses_typed_path_without_browse", async () => {
  const place = catalog.places[0];
  const browse = place.browse;
  place.browse = "none";
  try {
    await chip("folder").fire("click");
    assert.equal(button("Browse…"), undefined);
    assert.equal(document.activeElement.getAttribute("aria-label"), "Folder path");
  } finally {
    place.browse = browse;
  }
});

test("header_menu_registered_move_and_outside_pointer", async () => {
  const { mountConversation } = await load("pages/chat/conversation.js");
  const chat = { conversationKey: "chat:selection" };
  mountConversation(chat);
  const trigger = chat.headerMenu.querySelector("button");
  const move = () => chat.headerMenu.querySelectorAll("button").find((b) => b.textContent === "Move to project");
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
    await chip("engine").fire("click");
    await button("fast").fire("click");
    const ta = main.querySelector("textarea");
    ta.value = "Fork this";
    await ta.fire("input");
    let previewCalls = 0;
    api.handoffPreview = async () => { previewCalls++; return denial; };
    await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
    assert.equal(send().disabled, true);
    assert.ok(main.textContent.includes(denial.policy_blocked_reason ?? denial.detail));
    await main.querySelectorAll("form").at(-1).fire("submit", { preventDefault() {} });
    assert.equal(previewCalls, 1);
    assert.equal(ta.value, "Fork this");
  }, previousCompose, "adhoc:sol/-/host");
}

composerTest("fork preview preserves edits to the next draft", async () => {
  api.handoffPreview = async () => ({ allowed: true });
  await chip("engine").fire("click");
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
  const form = main.querySelectorAll("form").at(-1);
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
    assert.deepEqual(savedModels, ["fast"]);
  } finally {
    delete globalThis.sessionStorage;
  }
  assert.equal(ta.value, "Next draft");
  assert.match(sent, /sent\.txt/);
  assert.doesNotMatch(sent, /next\.txt|Next draft/);
  const draftAttachments = main.querySelectorAll("div").find((node) => node.className === "chat-attachments");
  assert.match(draftAttachments.textContent, /next\.txt/);
  assert.doesNotMatch(draftAttachments.textContent, /sent\.txt/);
}, previousCompose, "adhoc:sol/-/host");

composerTest("Escape in the folder browser closes the selection popup", async () => {
  api.placeFolders = async () => ({ directories: [{ name: "Work", path: "C:/work" }] });
  const trigger = chip("folder");
  await trigger.fire("click");
  await button("Browse…").fire("click");
  await flush();
  const entry = main.querySelectorAll("button").find((b) => b.textContent.startsWith("Work"));
  assert.ok(entry);
  await entry.fire("keydown", { bubbles: true, key: "Escape", preventDefault() {}, stopPropagation() { this.stopped = true; } });
  assert.equal(trigger.getAttribute("aria-expanded"), "false");
  assert.equal(document.activeElement, trigger);
}, { engine: "sol", place: "win", cwd: "C:/old" }, "adhoc:sol/-/win");

composerTest("folder chip shows its basename and keeps the accessible path", async () => {
  const trigger = chip("folder");
  assert.equal(trigger.textContent, "old ▾");
  assert.equal(trigger.getAttribute("title"), "C:/parent/old");
  assert.equal(trigger.getAttribute("aria-label"), "Folder: C:/parent/old");
  await trigger.fire("click");
  const input = main.querySelectorAll("input").find((node) => node.getAttribute("aria-label") === "Folder path");
  assert.equal(input.getAttribute("placeholder"), "Type a path");
}, { engine: "sol", place: "win", cwd: "C:/parent/old" }, "adhoc:sol/-/win");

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
    const trigger = chip("engine");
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
