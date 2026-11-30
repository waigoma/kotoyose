// Imports: bring past Claude Code / Codex sessions into the session history, from this host or a connected child.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { card } from "../../components/card.js";
import { field, pathField, selectInput, textInput } from "../../components/form.js";
import { listRow } from "../../components/list.js";
import { pageHeader } from "../../components/page.js";
import { emptyState, errorState, loadingState } from "../../components/states.js";

const SOURCES = { claude: "Claude Code", codex: "Codex" };

function turns(count) {
  const value = Number(count) || 0;
  return `${value} ${value === 1 ? "turn" : "turns"}`;
}

/** A readable line for an import response, with the raw JSON kept one click away. */
function resultSummary(data, describe) {
  return el("div", { class: "result-summary", role: "status" },
    el("p", { class: "success-note" }, describe(data)),
    el("details", { class: "raw-details" },
      el("summary", { class: "small muted" }, "Raw response"),
      el("pre", { class: "raw-json mono small" }, JSON.stringify(data, null, 2))));
}

function failure(message) {
  return el("p", { class: "error", role: "alert" }, message);
}

function hostImportCard() {
  const source = selectInput("claude", Object.keys(SOURCES), { "aria-label": "Source" });
  for (const option of source.children) option.textContent = SOURCES[option.value] || option.value;
  const path = textInput("", { required: true, "aria-label": "Path", placeholder: "/home/me/.claude/projects/…" });
  const result = el("div", { class: "result-slot" });
  const submit = el("button", { class: "btn btn-primary", type: "submit" }, "Run import");
  const form = el("form", { class: "form", onsubmit: async (event) => {
    event.preventDefault();
    if (submit.disabled) return;
    submit.disabled = true;
    result.replaceChildren();
    try {
      const data = await api.runImport({ path: path.value.trim(), source_kind: source.value });
      result.replaceChildren(resultSummary(data, (body) => `Imported ${turns(body.imported)} from ${SOURCES[source.value]}.`),
        el("a", { class: "small", href: "#/executions" }, "Open Executions"));
    } catch (error) {
      result.replaceChildren(failure(error.message));
    } finally {
      submit.disabled = false;
    }
  } },
  field("Source", source),
  pathField("Path", path, {
    hint: el("span", { class: "hint" },
      "A session file or folder under ~/.claude, ~/.codex, ~/.local/share/kotoyose, or a folder in KOTOYOSE_IMPORT_ROOTS."),
  }),
  el("div", { class: "form-actions" }, result, submit));
  return card({ title: "Import from this host", body: form });
}

/** The child's row and, under it, the result of its last collection. */
function childRows(child) {
  const result = el("div", { class: "row-detail" });
  const collect = el("button", { class: "btn btn-sm", type: "button", onclick: async () => {
    if (collect.disabled) return;
    collect.disabled = true;
    result.replaceChildren();
    try {
      const data = await api.collectChildSessions(child.name, {});
      const batches = Number(data?.batches) || 0;
      result.replaceChildren(resultSummary(data, (body) =>
        `Imported ${turns(body?.imported)}${batches ? ` in ${batches} ${batches === 1 ? "batch" : "batches"}` : ""}.`));
    } catch (error) {
      result.replaceChildren(failure(error.message));
    } finally {
      collect.disabled = false;
    }
  } }, "Collect");
  return [listRow({ title: child.name, titleMono: true, sub: "Collects the sessions recorded on this child.", meta: collect }), result];
}

async function childrenCard(slot, main) {
  slot.replaceChildren(card({ title: "Connected children", flush: true, body: loadingState() }));
  try {
    const { children = [] } = await api.children();
    if (!main.isConnected) return;
    const connected = children.filter((child) => child.connected);
    slot.replaceChildren(card({
      title: "Connected children",
      count: connected.length,
      flush: true,
      body: connected.length === 0
        ? emptyState("No child is connected right now.", el("a", { class: "btn btn-sm", href: "#/children" }, "Open Children"))
        : el("div", { class: "rows" }, connected.flatMap(childRows)),
    }));
  } catch (error) {
    if (!main.isConnected) return;
    const retry = el("button", { class: "btn btn-sm", type: "button", onclick: () => childrenCard(slot, main) }, "Retry");
    slot.replaceChildren(card({ title: "Connected children", flush: true, body: errorState(error.message, retry) }));
  }
}

export async function renderImports(main) {
  const childrenSlot = el("div", { class: "page-stack" });
  main.append(
    pageHeader({
      title: "Imports",
      subtitle: "Bring past Claude Code and Codex sessions into the session history shown in Executions.",
    }),
    hostImportCard(),
    childrenSlot,
  );
  await childrenCard(childrenSlot, main);
}
