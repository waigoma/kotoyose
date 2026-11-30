import { api } from "../../core/api.js";

/**
 * 返す関数で section を登録する。一覧を描き直す前に `show` へ全順序と表示順を渡す。
 * `busy` の間 (drag・保存中) は描き直さない。
 */
export function providerReorder(list, status) {
  const sections = new Map();
  let orderedIds = [];
  let visibleIds = [];
  let saving = false;
  let drag = null;

  function dropTarget(event) {
    const target = document.elementFromPoint(event.clientX, event.clientY)?.closest("[data-provider]");
    return target?.parentNode === list ? target : null;
  }

  async function move(id, index, handle) {
    const from = visibleIds.indexOf(id);
    if (saving || index < 0 || index >= visibleIds.length || from === index) return;
    const nextVisible = visibleIds.slice();
    nextVisible.splice(from, 1);
    nextVisible.splice(index, 0, id);
    const visible = new Set(visibleIds);
    let cursor = 0;
    const nextOrder = orderedIds.map((key) => visible.has(key) ? nextVisible[cursor++] : key);
    saving = true;
    status.textContent = "";
    try {
      await api.saveProviderOrder(nextOrder);
      orderedIds = nextOrder;
      visibleIds = nextVisible;
      if (!list.isConnected) return;
      const restoreFocus = document.activeElement === handle;
      list.replaceChildren(...visibleIds.map((key) => sections.get(key)));
      if (restoreFocus) handle.focus({ preventScroll: true });
    } catch (failure) {
      status.textContent = `Could not save provider order: ${failure.message}`;
    } finally {
      saving = false;
    }
  }

  function register(id, section, handle) {
    sections.set(id, section);
    handle.addEventListener("keydown", (event) => {
      if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
      event.preventDefault();
      const direction = event.key === "ArrowUp" ? -1 : 1;
      return move(id, visibleIds.indexOf(id) + direction, handle);
    });
    handle.addEventListener("pointerdown", (event) => {
      if (saving || drag || event.button !== 0 || visibleIds.length < 2) return;
      handle.setPointerCapture(event.pointerId);
      drag = { id, pointerId: event.pointerId, target: null };
      handle.classList.add("is-dragging");
    });
    const ownsPointer = (event) => drag?.id === id && drag.pointerId === event.pointerId;
    handle.addEventListener("pointermove", (event) => {
      if (!ownsPointer(event)) return;
      const target = dropTarget(event);
      const next = target === sections.get(id) ? null : target;
      if (next === drag.target) return;
      drag.target?.classList.remove("is-drop-target");
      next?.classList.add("is-drop-target");
      drag.target = next;
    });
    const finishDrag = (event) => {
      if (!ownsPointer(event)) return;
      drag.target?.classList.remove("is-drop-target");
      drag = null;
      handle.classList.remove("is-dragging");
      if (event.type !== "pointerup") return;
      const targetId = dropTarget(event)?.getAttribute("data-provider");
      return move(id, visibleIds.indexOf(targetId), handle);
    };
    handle.addEventListener("pointerup", finishDrag);
    handle.addEventListener("pointercancel", finishDrag);
    handle.addEventListener("lostpointercapture", finishDrag);
  }

  register.show = (nextOrdered, nextVisible) => {
    orderedIds = nextOrdered;
    visibleIds = nextVisible;
    sections.clear();
  };
  register.order = () => orderedIds;
  register.busy = () => saving || drag !== null;
  return register;
}
