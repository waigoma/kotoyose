// 入力欄の選択チップとポップオーバー。
import { folderChipLabel } from "./selection/folder-model.js";
import { folderPicker } from "./folder-picker.js";
import { el } from "../../core/dom.js";
import {
  clearAlias, allowedPresets, chipLabels, chooseAlias, chooseApproval, chooseEffort, chooseModel, chooseToolset,
  effortStepsFor, modelGroups, providerLabel, savedGroups,
} from "./selection/selection-model.js";

const TITLES = { folder: "Folder", toolset: "Toolset", model: "Model", approval: "Approval" };

function option(label, selected, onClick, { reason, disabled } = {}) {
  return el("button", {
    type: "button", class: "chat-selection-option", role: "radio", "aria-checked": String(selected),
    disabled, onclick: onClick,
  }, label, reason && el("small", { class: "muted chat-selection-option-detail" }, reason));
}

function group(title, options) {
  return options.length ? el("section", {}, el("div", { class: "chat-selection-group" }, title), options) : null;
}

function modelPicker(chat, apply) {
  const { selection, catalog, tags } = chat;
  const search = el("input", { type: "search", class: "input", placeholder: "Search models", "aria-label": "Search models" });
  const list = el("div", { class: "chat-selection-list", role: "radiogroup", "aria-label": "Models" });
  const steps = effortStepsFor(catalog, selection.model);
  const effort = el("div", { role: "radiogroup", "aria-label": "Reasoning effort" },
    [null, ...steps].map((step) => option(step ?? "default", selection.effort === step, () => apply(chooseEffort, step))));
  const saved = el("details", {}, el("summary", {}, "Saved"));
  const savedList = el("div");
  saved.append(savedList);
  function renderList() {
    const query = search.value.trim().toLowerCase();
    const matches = (...values) => values.some((value) => value.toLowerCase().includes(query));
    savedList.replaceChildren(...savedGroups(catalog, tags).map(({ tag, items }) => group(tag, items
      .filter(({ name }) => matches(name, tag))
      .map(({ name }) => option(name, selection.mode === "alias" && selection.alias === name, () => apply(chooseAlias, name))))).filter(Boolean));
    saved.hidden = !savedList.children.length;
    if (query) saved.open = true;
    list.replaceChildren(...modelGroups(catalog, selection.place).map(({ provider, models }) => group(providerLabel(provider), models
      .filter(({ name, label }) => matches(name, label, provider))
      .map(({ name, label, disabled, reason }) => option(label, selection.model === name,
        () => apply(chooseModel, name), { disabled, reason: reason ?? chat.lastModelEfforts.get(name) })))).filter(Boolean));
  }
  search.addEventListener("input", renderList);
  search.addEventListener("keydown", (event) => {
    if (event.key !== "Enter" || event.isComposing) return;
    event.preventDefault();
    event.stopPropagation();
  });
  renderList();
  const effortDetails = el("details", {}, el("summary", {}, "Effort ›"), effort);
  effortDetails.addEventListener("toggle", () => {
    if (effortDetails.open) effort.children[0]?.scrollIntoView?.({ block: "nearest" });
  });
  const flatAlias = selection.mode === "alias" && catalog.aliases?.some(({ name, form }) => name === selection.alias && form === "flat");
  return { initialFocus: search, content: [
    flatAlias && el("p", { class: "small muted" }, "Changing a part starts from the model only; this alias's own prompts and tools are not carried over."),
    steps.length > 0 && effortDetails,
    el("details", { open: true }, el("summary", {}, "Model ›"), search, list, saved),
  ] };
}

function radioPicker(title, options) {
  return { content: el("div", { role: "radiogroup", "aria-label": title }, options) };
}

const PICKERS = {
  model: modelPicker,
  toolset({ catalog, selection }, apply) {
    return radioPicker(TITLES.toolset, [option("No toolset", !selection.toolset, () => apply(chooseToolset, null)),
      ...(catalog.toolsets ?? []).map(({ name }) => option(name, selection.toolset === name, () => apply(chooseToolset, name)))]);
  },
  folder: (chat, apply, recent) => folderPicker(chat, apply, recent),
  approval({ catalog, selection }, apply) {
    return radioPicker(TITLES.approval, allowedPresets(catalog)
      .map(({ id, label }) => option(label, selection.approval === id, () => apply(chooseApproval, id))));
  },
};

export function mountSelectionRow(chat, onChange, { attach, send }) {
  const row = el("div", { class: "chat-selection-row" });
  const top = el("div", { class: "chat-selection-top" });
  const aliasTag = el("span", { class: "chip chat-alias-tag", hidden: true });
  const aliasLabel = el("span");
  aliasTag.append(aliasLabel, el("button", {
    type: "button", class: "chat-attach-remove", "aria-label": "Remove alias",
    onclick: () => onChange(clearAlias(chat.selection)),
  }, "×"));
  const left = el("div", { class: "chat-selection-left" }, attach, aliasTag);
  const right = el("div", { class: "chat-selection-right" });
  row.append(left, right);
  chat.lastModelEfforts = new Map();
  const recentFolders = new Map();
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
    const stage = row.closest(".chat-stage")?.getBoundingClientRect() ?? { left: 0, right: innerWidth, top: 0, bottom: innerHeight };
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
    const { initialFocus, placement, content } = PICKERS[key](chat, apply, recentFolders);
    const panel = el("div", { class: `chat-selection-popup chat-selection-popup--${key}`, role: "dialog", "aria-label": TITLES[key], tabindex: "-1" },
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
      const buttons = Array.from(panel.querySelectorAll("button")).filter((button) => !button.disabled && !button.closest?.("details:not([open])") && button.getAttribute("role") === "radio");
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
    (key === "folder" ? top : key === "toolset" ? left : right).append(slot);
  }
  right.append(send);
  chat.closeSelectionPopup = close;
  chat.syncSelectionRow = () => {
    close();
    const { alias, mode, model, effort } = chat.selection;
    if (model) chat.lastModelEfforts.set(model, effort);
    aliasTag.hidden = !alias;
    aliasLabel.textContent = alias ? alias + (mode === "compose" ? " (changed)" : "") : "";
    chips.approval.classList.toggle("chat-approval-full", chat.selection.approval === "full");
    const labels = chipLabels(chat.selection, chat.catalog);
    for (const [key, chip] of Object.entries(chips)) {
      chip.disabled = Boolean(chat.loadingSelection || !PICKERS[key]);
      const label = key === "folder" ? `${folderChipLabel(labels.folder)} · ${labels.place}` : labels[key];
      chip.textContent = `${label} ▾`;
      chip.setAttribute("aria-label", `${TITLES[key]}: ${key === "folder" ? `${labels.folder} · ${labels.place}` : labels[key]}`);
      chip.setAttribute("title", labels[key]);
    }
  };
  return { top, row };
}
