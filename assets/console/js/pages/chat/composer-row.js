// 入力欄の選択チップとポップオーバー。
import { folderChipLabel } from "./selection/folder-model.js";
import { folderPicker } from "./folder-picker.js";
import { el } from "../../core/dom.js";
import {
  SELECTION_MODE, allowedPresets, chipLabels, chooseAlias, chooseApproval, chooseEffort, chooseEngine, choosePlace, chooseToolset,
  effortStepsFor, engineGroups, providerLabel, savedGroups,
} from "./selection/selection-model.js";

const TITLES = { engine: "Engine", toolset: "Toolset", place: "Place", folder: "Folder", approval: "Approval" };

function option(label, selected, onClick, { reason, disabled } = {}) {
  return el("button", {
    type: "button", class: "chat-selection-option", role: "radio", "aria-checked": String(selected),
    disabled, onclick: onClick,
  }, label, reason && el("small", { class: "muted" }, reason));
}

function group(title, options) {
  return options.length ? el("section", {}, el("div", { class: "chat-selection-group" }, title), options) : null;
}

function enginePicker(chat, apply) {
  const { selection, catalog, tags } = chat;
  const search = el("input", { type: "search", class: "input", placeholder: "Search models", "aria-label": "Search models" });
  const list = el("div", { class: "chat-selection-list", role: "radiogroup", "aria-label": "Models" });
  const groups = engineGroups(catalog, selection.place);
  const visible = groups.filter(({ engines }) => engines.some((engine) => !engine.disabled));
  const hidden = groups.length - visible.length;
  const machine = catalog.places?.find(({ name }) => name === selection.place)?.on ?? selection.place;
  const saved = savedGroups(catalog, tags);

  function renderList() {
    const query = search.value.trim().toLowerCase();
    const matches = (...values) => values.some((value) => value.toLowerCase().includes(query));
    const savedSections = saved.map(({ tag, items }) => group(tag, items
      .filter(({ name }) => matches(name, tag))
      .map(({ name }) => option(name, selection.alias === name, () => apply(chooseAlias, name))))).filter(Boolean);
    list.replaceChildren(
      ...[savedSections.length && group("Saved", savedSections)].filter(Boolean),
      ...visible.map(({ provider, engines }) => group(providerLabel(provider), engines
        .filter(({ label, name }) => matches(label, name, provider))
        .map(({ name, label, reason, disabled }) => option(label, selection.engine === name,
          () => apply(chooseEngine, name), { reason, disabled })))).filter(Boolean),
    );
  }
  search.addEventListener("input", renderList);
  // The popover sits inside the chat form: Enter in the search box must not send the message or stop a stream.
  search.addEventListener("keydown", (event) => {
    if (event.key !== "Enter" || event.isComposing) return;
    event.preventDefault();
    event.stopPropagation();
  });
  renderList();
  const steps = effortStepsFor(catalog, selection.alias ?? selection.engine);
  return {
    initialFocus: search,
    content: [
      search, list,
      hidden ? el("p", { class: "small muted" }, `${hidden === 1 ? "1 provider needs" : `${hidden} providers need`} a login on ${machine}`) : null,
      steps.length ? el("div", { class: "chat-selection-effort", role: "radiogroup", "aria-label": "Reasoning effort" },
        el("span", { class: "muted" }, "Effort"),
        steps.map((step) => option(step, selection.effort === step, () => apply(chooseEffort, step)))) : null,
    ],
  };
}

function radioPicker(title, options) {
  return { content: el("div", { role: "radiogroup", "aria-label": title }, options) };
}

const PICKERS = {
  engine: enginePicker,
  toolset({ catalog, selection }, apply) {
    if (selection.mode === SELECTION_MODE.ALIAS) {
      return radioPicker(TITLES.toolset, [option(chipLabels(selection, catalog).toolset, true, null, { disabled: true })]);
    }
    return radioPicker(TITLES.toolset, [option("No toolset", !selection.toolset, () => apply(chooseToolset, null)),
      ...(catalog.toolsets ?? []).map(({ name }) => option(name, selection.toolset === name, () => apply(chooseToolset, name)))]);
  },
  place({ catalog, selection }, apply) {
    return radioPicker(TITLES.place, (catalog.places ?? [])
      .map(({ name }) => option(name, selection.place === name, () => apply(choosePlace, name))));
  },
  folder: folderPicker,
  approval({ catalog, selection }, apply) {
    return radioPicker(TITLES.approval, allowedPresets(catalog)
      .map(({ id, label }) => option(label, selection.approval === id, () => apply(chooseApproval, id))));
  },
};

export function mountSelectionRow(chat, onChange) {
  const row = el("div", { class: "chat-selection-row" });
  row.addEventListener("scroll", () => { if (active) positionPopup(); });
  const chips = {};
  let active = null;

  function isSheet(panel) {
    return globalThis.getComputedStyle?.(panel)?.getPropertyValue("--chat-popup-sheet").trim() === "1";
  }

  function onPageScroll() {
    // The chip may already be off screen: return focus without scrolling the page back to it.
    if (active && !isSheet(active.panel)) dismiss()?.focus({ preventScroll: true });
  }

  function positionPopup() {
    const { panel, slot } = active;
    // CSS owns the mobile breakpoint and switches the popup to a fixed bottom sheet.
    if (isSheet(panel)) {
      panel.style.removeProperty("left");
      return;
    }
    const anchor = slot.getBoundingClientRect?.();
    if (!anchor) return;
    const stage = row.closest(".chat-stage").getBoundingClientRect();
    const viewport = document.documentElement;
    const leftBound = Math.max(0, stage.left) + 8;
    const rightBound = Math.min(viewport.clientWidth, stage.right) - 8;
    const above = anchor.top - Math.max(0, stage.top) - 8;
    const below = Math.min(viewport.clientHeight, stage.bottom) - anchor.bottom - 8;
    panel.style.setProperty("--chat-popup-width", `${Math.max(0, rightBound - leftBound)}px`);
    panel.style.maxHeight = "";
    const { width, height } = panel.getBoundingClientRect();
    const openBelow = (active.placement === "roomiest" || height > above) && below > above;
    const availableHeight = openBelow ? below : above;
    panel.style.maxHeight = `min(380px, 50vh, ${Math.max(0, availableHeight)}px)`;
    panel.style.top = openBelow ? `${anchor.bottom + 8}px` : "auto";
    panel.style.bottom = openBelow ? "auto" : `${viewport.clientHeight - anchor.top + 8}px`;
    const preferredLeft = anchor.left + width > rightBound ? anchor.right - width : anchor.left;
    panel.style.left = `${Math.max(leftBound, Math.min(preferredLeft, rightBound - width))}px`;
  }

  function onOutsidePointer(event) {
    if (!active.slot.contains(event.target)) dismiss();
  }

  function dismiss() {
    if (!active) return null;
    const { chip, panel } = active;
    active = null;
    document.removeEventListener("pointerdown", onOutsidePointer, true);
    globalThis.removeEventListener?.("resize", positionPopup);
    globalThis.removeEventListener?.("scroll", onPageScroll);
    panel.remove();
    chip.setAttribute("aria-expanded", "false");
    return chip;
  }

  function close() {
    dismiss()?.focus();
  }

  function toggle(key, chip, slot) {
    const wasOpen = active?.chip === chip;
    close();
    if (wasOpen) return;

    const apply = (choose, value) => {
      const next = choose(chat.selection, chat.catalog, value);
      close();
      return onChange(next);
    };
    const { initialFocus, placement, content } = PICKERS[key](chat, apply);
    const panel = el("div", { class: "chat-selection-popup", role: "dialog", "aria-label": TITLES[key], tabindex: "-1" },
      el("strong", {}, TITLES[key]), content);
    panel.addEventListener("keydown", (event) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation?.();
        close();
      }
    }, true);
    panel.addEventListener("keydown", (event) => {
      if (!["ArrowDown", "ArrowUp", "ArrowLeft", "ArrowRight"].includes(event.key)) return;
      if (event.target?.type === "search" && ["ArrowLeft", "ArrowRight"].includes(event.key)) return;
      const buttons = Array.from(panel.querySelectorAll("button")).filter((button) => !button.disabled && button.getAttribute("role") === "radio");
      if (!buttons.length) return;
      event.preventDefault();
      const current = buttons.indexOf(document.activeElement);
      const forward = ["ArrowDown", "ArrowRight"].includes(event.key);
      const index = current < 0 ? (forward ? 0 : buttons.length - 1) : current + (forward ? 1 : -1);
      buttons[(index + buttons.length) % buttons.length].focus();
    });
    panel.addEventListener("focusout", (event) => {
      if (active?.panel === panel && event.relatedTarget && !slot.contains(event.relatedTarget)) dismiss();
    });
    slot.append(panel);
    active = { placement, chip, panel, slot };
    positionPopup();
    document.addEventListener("pointerdown", onOutsidePointer, true);
    globalThis.addEventListener?.("resize", positionPopup);
    globalThis.addEventListener?.("scroll", onPageScroll);
    chip.setAttribute("aria-expanded", "true");
    const enabled = Array.from(panel.querySelectorAll("button")).filter((button) => !button.disabled);
    (initialFocus ?? panel.querySelector("input") ?? enabled.find((button) => button.getAttribute("aria-checked") === "true") ?? enabled[0] ?? panel).focus();
  }

  for (const key of Object.keys(TITLES)) {
    const picker = PICKERS[key];
    const chip = el("button", {
      class: "chat-selection-chip", type: "button", "data-selection": key,
      "aria-haspopup": picker ? "dialog" : null, "aria-expanded": picker ? "false" : null,
      disabled: !picker,
    });
    const slot = el("div", { class: "chat-selection-slot" }, chip);
    if (picker) {
      chip.addEventListener("click", () => toggle(key, chip, slot));
      chip.addEventListener("keydown", (event) => {
        if (event.key === "Escape" && active?.chip === chip) {
          event.preventDefault();
          close();
        }
      });
    }
    chips[key] = chip;
    row.append(slot);
  }
  chat.closeSelectionPopup = close;
  chat.syncSelectionRow = () => {
    close();
    const labels = chipLabels(chat.selection, chat.catalog);
    for (const [key, chip] of Object.entries(chips)) {
      chip.disabled = Boolean(chat.loadingSelection || !PICKERS[key]);
      const label = key === "folder" ? folderChipLabel(labels[key]) : labels[key];
      chip.textContent = `${label} ▾`;
      chip.setAttribute("aria-label", `${TITLES[key]}: ${labels[key]}`);
      chip.setAttribute("title", labels[key]);
    }
  };
  return row;
}
