// Sources ページ (`#/sources`): 取り込み元の一覧、詳細パネル (side peek)、追加・更新ウィザード。

import { api, encodeSegment } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { timeLabel } from "../../core/format.js";
import { card } from "../../components/card.js";
import { listRow } from "../../components/list.js";
import { pageHeader } from "../../components/page.js";
import { openPeek, updatePeekBadge } from "../../components/peek.js";
import { emptyState, errorLine, errorState, loadingState, notice } from "../../components/states.js";
import { createAddFlow, createUpdateFlow } from "./add-flow.js";
import { sourceDetailBody, updateStatusChip } from "./detail.js";
import {
  applyCheckAllResults,
  applyCheckResult,
  applyDraftDiscarded,
  applyDraftEnabled,
  itemsSummary,
  sortSources,
  sourceLabel,
} from "./model.js";

const BACK = "#/sources";
const SUBTITLE = "Where imported skills, plugins and MCP servers came from. Kotoyose never updates them on its own.";
const MEMORY_WARNING = "Sources are kept in memory only and are lost when the server restarts — configure PostgreSQL to persist them.";

export const sourceHash = (id) => `${BACK}/${encodeSegment(id)}`;
export const sourceUpdateHash = (id) => `${BACK}/${encodeSegment(id)}/update`;

function sourceRow(source, selected) {
  const checkedAt = source.check?.checked_at
    ? el("span", { class: "small muted source-checked", title: source.check.checked_at }, timeLabel(source.check.checked_at))
    : null;
  return listRow({
    title: sourceLabel(source),
    titleMono: true,
    sub: itemsSummary(source),
    meta: [
      source.version ? el("span", { class: "chip" }, source.version) : null,
      updateStatusChip(source.check),
      checkedAt,
    ],
    href: sourceHash(source.id),
    selected,
  });
}

export async function renderSources(main, { rest = [], refresh = async () => {}, notice: flash = null } = {}) {
  const selected = rest[0] || null;
  const subAction = rest[1] || null;
  const onClose = () => { location.hash = BACK; };

  let sources = [];
  let storage = null;
  let loaded = false;
  let checkingAll = false;
  let detailHost = null;

  const findControl = (container, attr, value = null) => {
    for (const tag of ["input", "button", "a"]) {
      const match = Array.from(container.querySelectorAll(tag)).find((node) => (
        value === null ? node.getAttribute(attr) !== null : node.getAttribute(attr) === value
      ));
      if (match) return match;
    }
    return null;
  };

  const FOCUS_TARGETS = {
    check: (host) => findControl(host, "data-source-action", "check"),
    draft: (host) => findControl(host, "data-source-draft-input") || findControl(host, "data-source-action", "check"),
    none: () => null,
  };

  const navigateToSource = async (id) => {
    const target = sourceHash(id);
    if (location.hash === target) await refresh();
    else location.hash = target;
  };

  const checkAllBtn = el("button", { class: "btn", type: "button", disabled: true }, "Check all for updates");
  const addLink = (className) => el("a", { class: className, href: `${BACK}/new` }, "Add source");
  const noticeSlot = el("div", { class: "sources-notice-slot" });
  const checkError = errorLine();
  const listSlot = el("div", { class: "sources-list-slot" },
    card({ title: "All sources", flush: true, body: loadingState() }));

  main.append(
    pageHeader({
      title: "Sources",
      subtitle: SUBTITLE,
      actions: [checkAllBtn, addLink("btn btn-primary")],
    }),
    noticeSlot,
    checkError,
    listSlot,
  );

  const syncCheckAllButton = () => {
    checkAllBtn.disabled = !loaded || checkingAll || sources.length === 0;
    checkAllBtn.textContent = checkingAll ? "Checking…" : "Check all for updates";
  };

  const drawList = () => {
    noticeSlot.replaceChildren(...(storage === "memory" ? [notice(MEMORY_WARNING)] : []));
    syncCheckAllButton();
    listSlot.replaceChildren(card({
      title: "All sources",
      count: sources.length,
      ariaLabel: "Sources list",
      className: "sources-list",
      flush: true,
      body: sources.length === 0
        ? emptyState("No sources imported yet.", addLink("btn btn-sm"))
        : el("div", { class: "rows" }, sources.map((source) =>
          sourceRow(source, source.id === selected && subAction !== "update"))),
    }));
  };

  const buildDetailContent = (source, detailNotice = null) => sourceDetailBody(source, {
    noticeText: detailNotice,
    onChecked: (check) => {
      if (!main.isConnected) return;
      sources = applyCheckResult(sources, source.id, check);
      drawList();
      renderDetailInPlace(source.id, { focusMode: "check" });
    },
    onUpdate: (target) => {
      location.hash = sourceUpdateHash(target.id);
    },
    onForgotten: (id) => {
      if (!main.isConnected) return;
      sources = sources.filter((item) => item.id !== id);
      drawList();
    },
    onDraftEnabled: async (draftName, enabledName) => {
      const message = `Enabled MCP server "${enabledName}".`;
      sources = applyDraftEnabled(sources, source.id, draftName, enabledName);
      await refresh({ notice: message });
      if (main.isConnected) {
        drawList();
        renderDetailInPlace(source.id, { detailNotice: message, focusMode: "draft" });
      }
    },
    onDraftDiscarded: (draftName) => {
      if (!main.isConnected) return;
      sources = applyDraftDiscarded(sources, source.id, draftName);
      drawList();
      renderDetailInPlace(source.id, { focusMode: "draft" });
    },
  });

  const renderDetailInPlace = (sourceId, { detailNotice = null, focusMode = "none" } = {}) => {
    if (!detailHost) return;
    const current = sources.find((item) => item.id === sourceId);
    if (!current) return;
    updatePeekBadge(updateStatusChip(current.check));
    detailHost.replaceChildren(buildDetailContent(current, detailNotice));
    const target = FOCUS_TARGETS[focusMode]?.(detailHost);
    target?.focus({ preventScroll: true });
  };

  const openSelectedPeek = (detailNotice = null) => {
    detailHost = null;
    if (!selected) return;
    if (selected === "new") {
      const flow = createAddFlow({
        onSaved: (saved) => {
          if (saved?.id) navigateToSource(saved.id);
        },
      });
      openPeek({
        title: "Add source",
        subtitle: "Import skills, plugins, or MCP drafts",
        body: flow.node,
        isDirty: flow.isDirty,
        onDispose: flow.dispose,
        onClose,
      });
      return;
    }
    const source = sources.find((item) => item.id === selected);
    if (!source) {
      openPeek({
        title: selected,
        titleMono: true,
        body: errorState(`Source "${selected}" not found.`),
        onClose,
      });
      return;
    }
    if (subAction === "update") {
      const backToDetail = () => { location.hash = sourceHash(source.id); };
      if (source.kind === "declared") {
        openPeek({
          title: `Update ${sourceLabel(source)}`,
          titleMono: true,
          body: notice("Declared MCP origins cannot be updated by re-importing.", {
            tone: "info",
            action: el("a", { class: "btn btn-sm", href: sourceHash(source.id) }, "Back to details"),
          }),
          onClose: backToDetail,
        });
        return;
      }
      const flow = createUpdateFlow({
        source,
        onSaved: (saved) => {
          navigateToSource(saved?.id || source.id);
        },
      });
      openPeek({
        title: `Update ${sourceLabel(source)}`,
        titleMono: true,
        subtitle: "Preview changes before updating",
        body: flow.node,
        isDirty: flow.isDirty,
        onDispose: flow.dispose,
        onClose: backToDetail,
      });
      return;
    }
    detailHost = el("div", { class: "source-detail-host" }, buildDetailContent(source, detailNotice));
    openPeek({
      title: sourceLabel(source),
      titleMono: true,
      subtitle: source.kind === "declared" ? "Declared origin" : "Imported source",
      badge: updateStatusChip(source.check),
      onClose,
      onDispose: () => { detailHost = null; },
      body: detailHost,
    });
  };

  checkAllBtn.addEventListener("click", async () => {
    if (checkAllBtn.disabled) return;
    checkingAll = true;
    checkError.textContent = "";
    syncCheckAllButton();
    try {
      const result = await api.checkAllSources();
      if (!main.isConnected) return;
      sources = applyCheckAllResults(sources, result?.checks);
      drawList();
      if (selected && selected !== "new" && subAction !== "update") {
        renderDetailInPlace(selected, { focusMode: "none" });
      }
    } catch (error) {
      if (!main.isConnected) return;
      checkError.textContent = error.message;
    } finally {
      checkingAll = false;
      syncCheckAllButton();
    }
  });

  const load = async () => {
    loaded = false;
    syncCheckAllButton();
    listSlot.replaceChildren(card({ title: "All sources", flush: true, body: loadingState() }));
    let payload;
    try {
      payload = await api.sources();
    } catch (error) {
      if (!main.isConnected) return;
      const retry = el("button", { class: "btn btn-sm", type: "button", onclick: () => { load(); } }, "Retry");
      listSlot.replaceChildren(card({ title: "All sources", flush: true, body: errorState(error.message, retry) }));
      return;
    }
    if (!main.isConnected) return;
    storage = payload?.storage || null;
    sources = sortSources(payload?.sources || []);
    loaded = true;
    drawList();
    openSelectedPeek(flash);
  };

  await load();
}
