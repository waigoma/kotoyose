import { api } from "../../core/api.js";
import { dot } from "../../components/badge.js";
import { el, preservingFocus } from "../../core/dom.js";
import { emptyState, errorLine } from "../../components/states.js";
import { count, timeLabel } from "../../core/format.js";
import { chatHash, enc, replaceChatHash } from "./helpers.js";
import { mergeProvisionalSessions, sidebarLiveStatuses } from "./session-events.js";
import { panelBadge } from "./agents-model.js";
import { turnStore, TURN_STATUS_META } from "./turn-store.js";

import { groupSessions, pinnedPositionChanges, projectSelection } from "./projects-model.js";
import { openMoveProjectDialog, openProjectDialog } from "./project-dialog.js";

import { createSidebarDrawer } from "./sidebar-drawer.js";

const SESSION_LIMIT = 50;
const SEARCH_DEBOUNCE_MS = 200;
let sidebarQuery = "";
let cachedSessions = [];
let cachedSessionsTotal = 0;
let cachedSidebarQuery = "";
let cachedSidebarScrollTop = 0;
function chatHref(session) {
  const key = session.conversation_key || "";
  if (!session.provider && !session.runtime_session_id) return chatHash(key);
  return `${chatHash(key)}/${enc(session.provider || "~")}/${enc(session.runtime_session_id || "~")}`;
}

export function mountSidebar(chat) {
  let projects = [];
  let closeDialog;
  let openMenu = null;
  let projectWritePending = false;
  const projectStatus = el("p", { class: "hint chat-project-status", role: "status" });
  const drawer = createSidebarDrawer();

  function updateProject(project) {
    if (!chat.isAlive()) return;
    projects = [...projects.filter(({ name }) => name !== project.name), project];
    chat.renderSessionList();
  }

  function editProject(project, trigger) {
    closeDialog?.();
    closeDialog = openProjectDialog(chat.main, {
      catalog: chat.catalog, project, trigger, onSave: updateProject,
    });
  }

  async function putProject(project, changes) {
    const { name, ...fields } = project;
    const result = await api.putProject(name, { ...fields, ...changes });
    updateProject(result.project);
  }

  async function reorder(pinned, index, direction) {
    const applied = [];
    try {
      for (const { project, position } of pinnedPositionChanges(pinned, index, direction)) {
        await putProject(project, { position });
        applied.push(project);
      }
    } catch (error) {
      const rollbackErrors = [];
      for (const project of applied.reverse()) {
        try { await putProject(project, { position: project.position }); }
        catch (rollbackError) { rollbackErrors.push(rollbackError.message); }
      }
      if (rollbackErrors.length) {
        throw new Error(`${error.message}. Could not restore project order: ${rollbackErrors.join("; ")}`);
      }
      throw error;
    }
  }

  function newProjectChat(project) {
    drawer.close();
    if (location.hash !== chatHash()) replaceChatHash();
    chat.resetToNewChat(projectSelection(project));
  }

  function section(group, pinned, renderSession) {
    const { project, title, subtitle } = group;
    const heading = [title, subtitle].filter(Boolean).join(" · ");
    const index = pinned.indexOf(project);
    const actions = project && el("details", { class: "chat-project-menu" });
    const trigger = actions && el("summary", { "aria-label": `Actions for ${title}`, "data-project": project.name }, "⋯");
    if (actions) {
      const action = (label, run, disabled = false) => el("button", {
        class: "chat-selection-option", type: "button", disabled,
        onclick: async () => {
          if (projectWritePending) return;
          projectWritePending = true;
          actions.open = false;
          trigger.focus();
          projectStatus.textContent = "";
          try { await run(); }
          catch (err) { projectStatus.textContent = err.message; }
          finally { projectWritePending = false; }
        },
      }, label);
      trigger.addEventListener("click", () => {
        if (openMenu !== actions) {
          if (openMenu) openMenu.open = false;
          openMenu = actions;
        }
      });
      actions.addEventListener("keydown", (event) => {
        if (event.key !== "Escape" || !actions.open) return;
        event.preventDefault();
        actions.open = false;
        trigger.focus();
      });
      actions.append(trigger, el("div", { class: "chat-project-menu-items" },
        action("Edit", () => editProject(project, trigger)),
        action(project.pinned ? "Unpin" : "Pin", () => putProject(project, {
          pinned: !project.pinned,
          ...(!project.pinned && { position: Math.max(-1, ...pinned.map((p) => p.position ?? 0)) + 1 }),
        })),
        action("Move up", () => reorder(pinned, index, -1), index <= 0),
        action("Move down", () => reorder(pinned, index, 1), index < 0 || index >= pinned.length - 1)));
    }
    return el("section", { class: "chat-project-group", "aria-label": heading },
      el("div", { class: "chat-project-head" },
        el("h3", { title: heading }, heading),
        project && el("button", {
          class: "btn btn-sm", type: "button", "aria-label": `New chat in ${title}`,
          onclick: () => newProjectChat(project),
        }, "+"), actions),
      group.sessions.map(renderSession));
  }

  let loadingMore = false;
  let sessionsTotal = 0;
  let sessions = [];
  let agentSummaries = {};
  let sidebarFetchSeq = 0;
  let searchTimer = null;

  function agentBadgesEqual(a, b) {
    const keysA = Object.keys(a || {}).filter((k) => panelBadge(a[k]).count > 0);
    const keysB = Object.keys(b || {}).filter((k) => panelBadge(b[k]).count > 0);
    if (keysA.length !== keysB.length) return false;
    for (const k of keysA) {
      const ba = panelBadge(a[k]);
      const bb = panelBadge(b[k]);
      if (ba.count !== bb.count || ba.tone !== bb.tone) return false;
    }
    return true;
  }

  function setAgentSummaries(nextSummaries = {}) {
    const next = nextSummaries && typeof nextSummaries === "object" ? nextSummaries : {};
    if (agentBadgesEqual(agentSummaries, next)) return;
    agentSummaries = next;
    if (chat.isAlive()) chat.renderSessionList();
  }
  // ── Left sidebar: sessions list ───────────────────────────────────────
  const newChatBtn = el("button", { type: "button", class: "btn btn-sm btn-primary" }, "+ New chat");
  const searchInput = el("input", {
    class: "input",
    type: "search",
    value: sidebarQuery,
    placeholder: "Search chats…",
    "aria-label": "Search chats",
  });
  const listWrap = el("div", { class: "chat-sidebar-list" });
  const listFooter = el("div", { class: "chat-sidebar-foot", hidden: true });

  listWrap.addEventListener("scroll", () => { cachedSidebarScrollTop = listWrap.scrollTop; });

  chat.renderSessionList = function() {
    const scrollTop = listWrap.scrollTop;
    listFooter.replaceChildren();
    listFooter.hidden = true;
    const displaySessions = mergeProvisionalSessions(sessions, turnStore.provisionalSessions(), sidebarQuery);
    if (!displaySessions.length && !projects.length) {
      listWrap.replaceChildren(emptyState(
        sidebarQuery.trim() ? `No matches for "${sidebarQuery.trim()}".` : "No conversations yet."));
      return;
    }
    const liveStatuses = sidebarLiveStatuses(displaySessions, turnStore.statuses(), (key) => turnStore.get(key));
    const focusedProject = document.activeElement?.getAttribute("data-project");
    preservingFocus(listWrap, () => {
      function renderSession(item) {
        const selected = Boolean(chat.conversationKey && item.conversation_key === chat.conversationKey
          && (!chat.sourceRuntimeSessionId || item.runtime_session_id === chat.sourceRuntimeSessionId));
        const liveStatus = liveStatuses.get(item);
        const statusMeta = liveStatus ? TURN_STATUS_META[liveStatus] : null;
        const showStatus = Boolean(statusMeta?.badge);
        const statusDot = showStatus ? dot(statusMeta.tone) : null;
        if (statusDot) statusDot.setAttribute("title", statusMeta.label);
        const statusCue = showStatus && statusMeta.badgeLabel
          ? el("span", { class: `chat-session-status is-${statusMeta.tone}`, "aria-hidden": "true" }, statusMeta.badgeLabel)
          : null;
        const srStatus = showStatus
          ? el("span", { class: "sr-only" }, ` (${statusMeta.label})`)
          : null;
        const agentSummary = item.conversation_key ? agentSummaries[item.conversation_key] : null;
        const agentBadge = agentSummary ? panelBadge(agentSummary) : null;
        const showAgents = Boolean(agentBadge && agentBadge.count > 0);
        const agentCue = showAgents
          ? el("span", {
              class: `chat-session-agents${agentBadge.tone === "attention" ? " is-attention" : ""}`,
              title: agentBadge.tone === "attention"
                ? `${agentBadge.count} background ${agentBadge.count === 1 ? "agent" : "agents"} awaiting approval`
                : `${agentBadge.count} background ${agentBadge.count === 1 ? "agent" : "agents"} running`,
            }, dot(agentBadge.tone === "attention" ? "warning" : "ring-positive"), String(agentBadge.count))
          : null;
        const link = el("a", {
          class: "chat-session-item",
          href: chatHref(item),
          "aria-current": selected ? "true" : null,
        },
        el("div", { class: "chat-session-head" },
          statusDot,
          el("span", { class: item.title ? "chat-session-title" : "chat-session-title mono" },
            item.title || item.conversation_key || "—"),
          agentCue,
          statusCue,
          srStatus),
        el("div", { class: "chat-session-meta small muted" },
          item.model || "—",
          item.last_seen_at ? ` · ${timeLabel(item.last_seen_at)}` : ""));
        link.addEventListener("click", () => {
          cachedSidebarScrollTop = listWrap.scrollTop;
          drawer.close();
        });
        return link;
      }
      const { pinned: pinnedGroups, unpinned } = groupSessions(displaySessions, projects);
      const pinned = pinnedGroups.map(({ project }) => project);
      const renderGroup = (group) => section(group, pinned, renderSession);
      listWrap.replaceChildren(
        ...(pinned.length ? [el("section", { "aria-label": "Pinned" },
          el("h3", { class: "chat-project-pinned" }, "Pinned"), pinnedGroups.map(renderGroup))] : []),
        ...unpinned.map(renderGroup),
      );
    });
    if (focusedProject) {
      Array.from(listWrap.querySelectorAll("summary"))
        .find((node) => node.getAttribute("data-project") === focusedProject)?.focus();
    }
    if (sessions.length < sessionsTotal) {
      const btn = el("button", { type: "button", class: "btn btn-sm", disabled: loadingMore },
        loadingMore ? "Loading…" : `Load more (${count(sessionsTotal - sessions.length)})`);
      btn.addEventListener("click", () => chat.loadSessions({ append: true }));
      listFooter.append(btn);
      listFooter.hidden = false;
    }
    listWrap.scrollTop = scrollTop;
  };

  chat.loadSessions = async function({ append = false } = {}) {
    const seq = ++sidebarFetchSeq;
    const isUnfilteredReload = !append && !sidebarQuery.trim();
    const reloadSnapshot = isUnfilteredReload
      ? turnStore.captureReloadSnapshot()
      : null;
    if (append) {
      loadingMore = true;
      chat.renderSessionList();
    }
    try {
      const res = await api.sessions(append ? SESSION_LIMIT : Math.max(SESSION_LIMIT, cachedSessions.length), append ? sessions.length : 0, { q: sidebarQuery });
      if (!chat.isAlive() || seq !== sidebarFetchSeq) return null;
      const items = (res && res.items) || [];
      sessions = append ? [...sessions, ...items] : items;
      sessionsTotal = typeof res?.total === "number" ? res.total : sessions.length;
      cachedSessions = sessions;
      cachedSessionsTotal = sessionsTotal;
      cachedSidebarQuery = sidebarQuery;
      if (reloadSnapshot) {
        turnStore.clearCompletedProvisionals(items, reloadSnapshot);
      }
      return isUnfilteredReload
        ? new Set(items.map((item) => item?.conversation_key).filter(Boolean))
        : null;
    } catch {
      // Keep existing list on transient error.
      return null;
    } finally {
      if (chat.isAlive() && seq === sidebarFetchSeq) {
        loadingMore = false;
        chat.renderSessionList();
      }
    }
  };

  searchInput.addEventListener("input", () => {
    sidebarQuery = searchInput.value;
    if (searchTimer) clearTimeout(searchTimer);
    searchTimer = setTimeout(() => chat.loadSessions({ append: false }), SEARCH_DEBOUNCE_MS);
  });

  newChatBtn.addEventListener("click", () => {
    drawer.close();
    const baseHash = chatHash();
    if (location.hash === baseHash) {
      chat.resetToNewChat();
    } else {
      location.hash = baseHash;
    }
  });

  const unsubscribeStatuses = turnStore.onStatusChange(() => {
    if (chat.isAlive()) chat.renderSessionList();
  });

  const newProject = el("button", {
    class: "btn btn-sm", type: "button", disabled: true, onclick: () => editProject(null, newProject),
  }, "New project");
  const sidebar = el("aside", { id: "chat-sidebar", class: "card chat-sidebar", "aria-label": "Conversations" },
    el("div", { class: "card-head chat-sidebar-head" },
      el("h2", { class: "card-title" }, "Chats"),
      el("div", { class: "inline-form" }, newProject, newChatBtn), drawer.closeButton),
    el("div", { class: "chat-sidebar-search" }, searchInput),
    projectStatus, listWrap, listFooter);
  drawer.bind(sidebar, searchInput);

  function restore() {
    if (cachedSessions.length && cachedSidebarQuery === sidebarQuery) {
      sessions = cachedSessions;
      sessionsTotal = cachedSessionsTotal;
      const scrollTop = cachedSidebarScrollTop;
      chat.renderSessionList();
      listWrap.scrollTop = scrollTop;
      if (typeof globalThis.requestAnimationFrame === "function") {
        globalThis.requestAnimationFrame(() => {
          if (chat.isAlive()) listWrap.scrollTop = cachedSidebarScrollTop;
        });
      }
    }

  }
  function cleanup() {
    cachedSidebarScrollTop = listWrap.scrollTop;
    if (searchTimer) clearTimeout(searchTimer);
    unsubscribeStatuses();
    drawer.cleanup();
    closeDialog?.();
  }
  async function loadProjects() {
    if (!chat.isAlive()) return;
    newProject.disabled = false;
    try {
      const result = await api.projects();
      if (!chat.isAlive()) return;
      projects = result.projects ?? [];
      chat.renderSessionList();
    } catch (err) {
      if (chat.isAlive()) projectStatus.textContent = err.message;
    }
  }

  function moveSession(key) {
    if (!key || chat.loadingSelection) {
      chat.errorArea.replaceChildren(errorLine("Wait for the chat to finish loading before moving it."));
      return;
    }
    closeDialog?.();
    closeDialog = openMoveProjectDialog(chat.main, {
      projects, project: chat.selection.project,
      onMove: async (project) => {
        if (chat.conversationKey !== key) throw new Error("The active chat changed. Reopen Move to project.");
        if (!await chat.moveToProject(project)) throw new Error("The chat changed before the move could be saved.");
        if (chat.isAlive()) {
          sessions = sessions.map((item) => item.conversation_key === key ? { ...item, project } : item);
          cachedSessions = sessions;
          chat.renderSessionList();
          void chat.loadSessions();
        }
        return true;
      },
    });
  }

  return { node: sidebar, drawerToggle: drawer.toggle, backdrop: drawer.backdrop, loadProjects, moveSession, setAgentSummaries, restore, cleanup };
}
