// The fake DOM every console unit test runs on: just enough of Element / document for js/core/dom.js `el()`, the
// components and the pages. Call installFakeDom() before importing console modules (they read the globals lazily,
// but the tests import them dynamically after this anyway).
//
// Events: `fire(name, event)` runs the element's listeners (synchronously started, awaited together), then bubbles to
// the parent when `event.bubbles` is set and no listener stopped it (`stopped`, or a real Event's `cancelBubble`).
// It returns a promise, so tests can `await node.fire("click")` and see async handlers finish.
// Queries match tag names only: `querySelectorAll("button")`, `closest("a, button")`.

/** ブラウザの NodeList 互換オブジェクト。Array 専用メソッド (.find / .filter / .map 等) は持たない。 */
export class FakeNodeList {
  constructor(items) {
    this._items = items;
    this.length = items.length;
    for (let i = 0; i < items.length; i += 1) this[i] = items[i];
  }

  item(index) { return this._items[index] ?? null; }
  forEach(callback, thisArg) { this._items.forEach(callback, thisArg); }
  entries() { return this._items.entries(); }
  keys() { return this._items.keys(); }
  values() { return this._items.values(); }
  [Symbol.iterator]() { return this._items[Symbol.iterator](); }
}

/** A text node: an element with tag "#text" whose `text` is its content. */
function textNode(text) {
  return Object.assign(new FakeElement("#text"), { text: String(text) });
}

function classList() {
  const names = new Set();
  return {
    add: (...items) => { for (const item of items) names.add(item); },
    remove: (...items) => { for (const item of items) names.delete(item); },
    contains: (item) => names.has(item),
    toggle: (item, force) => {
      const on = force === undefined ? !names.has(item) : Boolean(force);
      if (on) names.add(item); else names.delete(item);
      return on;
    },
  };
}

function listenerKey(name, options) {
  return (typeof options === "boolean" ? options : options?.capture) ? `capture:${name}` : name;
}

function removeListener(listeners, key, callback) {
  if (listeners[key]) listeners[key] = listeners[key].filter((item) => item !== callback);
}

export class FakeElement {
  constructor(tag) {
    this.tag = tag;
    this.tagName = String(tag).toUpperCase();
    this.attributes = {};
    this.children = [];
    this.listeners = {};
    this.parent = null;
    this.text = "";
    this.value = "";
    this.selectionStart = 0;
    this.selectionEnd = 0;
    this.hidden = false;
    this.disabled = false;
    this.checked = false;
    this.open = false;
    this.className = "";
    this.scrollTop = 0;
    this.scrollHeight = 100;
    this.clientHeight = 100;
    this.style = {
      setProperty(name, value) { this[name] = value; },
      removeProperty(name) { delete this[name]; },
    };
    this.classList = classList();
  }

  set innerHTML(_value) { throw new Error("innerHTML is forbidden in the console"); }

  get parentNode() { return this.parent; }
  get parentElement() { return this.parent; }
  get isConnected() { return this === globalThis.document?.body || Boolean(this.parent?.isConnected); }
  get textContent() { return this.text + this.children.map((child) => child.textContent).join(""); }
  set textContent(text) {
    this.text = text === null || text === undefined ? "" : String(text);
    this.replaceChildren();
  }

  append(...children) {
    for (const item of children) {
      const child = item instanceof FakeElement ? item : textNode(item);
      if (child.parent) child.parent.children = child.parent.children.filter((node) => node !== child);
      child.parent = this;
      this.children.push(child);
    }
  }

  prepend(...children) {
    for (const item of children.reverse()) {
      this.append(item);
      this.children.unshift(this.children.pop());
    }
  }

  replaceChildren(...children) {
    for (const child of this.children) child.parent = null;
    this.children = [];
    this.scrollTop = 0;
    this.append(...children);
  }

  remove() {
    if (!this.parent) return;
    this.parent.children = this.parent.children.filter((child) => child !== this);
    this.parent = null;
  }

  // Browser semantics: inserting a node before itself is a no-op (it stays where it is).
  before(...items) {
    const parent = this.parent;
    if (!parent) return;
    for (const item of items) {
      if (item === this) continue;
      const child = item instanceof FakeElement ? item : textNode(item);
      if (child.parent) child.parent.children = child.parent.children.filter((node) => node !== child);
      child.parent = parent;
      parent.children.splice(parent.children.indexOf(this), 0, child);
    }
  }

  // replaceWith(this, ...) keeps this node in place: items before it go in front, items after it go behind it.
  replaceWith(...items) {
    const parent = this.parent;
    if (!parent) return;
    const selfAt = items.indexOf(this);
    if (selfAt < 0) {
      this.before(...items);
      this.remove();
      return;
    }
    this.before(...items.slice(0, selfAt));
    const following = items.slice(selfAt + 1);
    const next = parent.children[parent.children.indexOf(this) + 1] ?? null;
    for (const item of following) {
      if (item === this) continue;
      const child = item instanceof FakeElement ? item : textNode(item);
      if (child.parent) child.parent.children = child.parent.children.filter((node) => node !== child);
      child.parent = parent;
      const at = next ? parent.children.indexOf(next) : parent.children.length;
      parent.children.splice(at, 0, child);
    }
  }

  contains(node) {
    for (let current = node; current; current = current.parent) if (current === this) return true;
    return false;
  }

  setAttribute(name, value) {
    this.attributes[name] = value;
    if (name === "value") this.value = value;
    if (name === "checked" || name === "hidden" || name === "disabled") this[name] = true;
  }

  getAttribute(name) { return this.attributes[name] ?? null; }

  removeAttribute(name) {
    delete this.attributes[name];
    if (name === "checked" || name === "hidden" || name === "disabled") this[name] = false;
  }

  setRangeText(text, start, end, selectionMode) {
    this.value = this.value.slice(0, start) + text + this.value.slice(end);
    if (selectionMode === "end") this.selectionStart = this.selectionEnd = start + text.length;
  }

  focus() { globalThis.document.activeElement = this; }
  click() { return this.fire("click"); }
  addEventListener(name, callback, options) {
    (this.listeners[listenerKey(name, options)] ??= []).push(callback);
  }

  removeEventListener(name, callback, options) {
    removeListener(this.listeners, listenerKey(name, options), callback);
  }

  dispatchEvent(event) { return this.fire(event.type, event); }

  async fire(name, event = {}) {
    const path = [this];
    for (let parent = this.parent; parent; parent = parent.parent) path.push(parent);
    const run = (node, key) => Promise.all((node.listeners[key] || []).slice().map((callback) => callback(event)));
    const stopped = () => event.stopped || event.cancelBubble;
    for (const node of [...path].reverse()) {
      for (const callback of (node.listeners[`capture:${name}`] ?? []).slice()) await callback(event);
      if (stopped()) return;
    }
    for (const node of path) {
      await run(node, name);
      if (stopped() || !event.bubbles) return;
    }
  }

  /** テスト用の配列返却ヘルパ。本番コードが使う querySelectorAll は NodeList 互換を返す。 */
  all(tag) {
    return this.children.flatMap((child) => [...(child.tag === tag ? [child] : []), ...child.all(tag)]);
  }

  querySelectorAll(tag) {
    return new FakeNodeList(this.all(tag));
  }

  querySelector(tag) { return this.all(tag)[0] ?? null; }

  closest(selector) {
    const tags = selector.split(",").map((part) => part.trim());
    for (let node = this; node; node = node.parent) if (tags.includes(node.tag)) return node;
    return null;
  }
}

/**
 * Install the fake `Node`, `document` and `window` globals.
 * @param {object} [options]
 * @param {object} [options.window] the `window` object (default `{}`); tests add what they need
 * @returns {{ document: object, body: FakeElement }}
 */
export function installFakeDom({ window = {} } = {}) {
  const listeners = {};
  const body = new FakeElement("body");
  const document = {
    body,
    activeElement: null,
    createElement: (tag) => new FakeElement(tag),
    createElementNS: (_ns, tag) => new FakeElement(tag),
    createTextNode: (text) => textNode(text),
    addEventListener: (name, callback, options) => { (listeners[listenerKey(name, options)] ??= []).push(callback); },
    removeEventListener: (name, callback, options) => removeListener(listeners, listenerKey(name, options), callback),
    /** Run the document-level listeners (Esc on the side peek, …). */
    fire: async (name, event = {}) => {
      for (const callback of (listeners[`capture:${name}`] ?? []).slice()) await callback(event);
      if (event.stopped || event.cancelBubble) return;
      await Promise.all((listeners[name] || []).slice().map((callback) => callback(event)));
    },
    querySelector: () => null,
    getElementById: (id) => {
      const search = (node) => {
        if (node.attributes?.id === id) return node;
        for (const child of node.children) {
          const found = search(child);
          if (found) return found;
        }
        return null;
      };
      return search(body);
    },
  };
  globalThis.Node = FakeElement;
  globalThis.document = document;
  globalThis.window = window;
  return { document, body };
}

/** Let pending promise callbacks and timers of zero delay run. */
export const flush = () => new Promise((resolve) => setImmediate(resolve));
