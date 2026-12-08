import { append, el } from "../core/dom.js";

function displayVersion(version) {
  return version ? `v${version.replace(/^v/, "")}` : "";
}

const updatePhases = new Set(["available", "downloading", "ready", "waiting"]);

export function renderAccountMenu({ host, session, onSignOut }) {
  const tile = el("span", { class: "account-tile", "aria-hidden": "true" });
  const identity = el("span", { class: "account-identity" });
  const heading = el("div", { class: "account-heading" });
  const update = el("a", {
    class: "nav-link account-update", href: "#/settings/updates", "data-menu": "update", onclick: close,
  });
  const trigger = el("button", {
    type: "button", class: "nav-link account-trigger", "aria-expanded": "false",
    "aria-controls": "console-account-menu", onclick: () => setOpen(popup.hidden),
  }, tile, identity);

  const popup = el("div", {
    class: "account-popup", id: "console-account-menu", role: "group", "aria-label": "Host menu", hidden: true,
  },
    heading,
    el("a", { class: "nav-link", href: "#/settings/general", "data-menu": "settings", onclick: close },
      "Settings", el("kbd", { class: "small muted" }, "Ctrl ,")),
    update,
    session?.user && el("button", {
      class: "nav-link", type: "button", "data-menu": "signout",
      onclick: () => { close(); return onSignOut?.(); },
    }, "Sign out"));
  const node = el("div", {
    class: "account-menu",
    onfocusout: (event) => {
      if (!node.contains(event.relatedTarget)) close();
    },
  }, trigger, popup);

  function setHost(view) {
    const running = view?.running;
    const name = running?.hostname || "Host";
    const version = displayVersion(running?.version);
    const platform = running?.platform;
    const system = [platform && (platform[0].toUpperCase() + platform.slice(1)), running?.arch].filter(Boolean).join(" ");
    const available = view?.supported !== false && updatePhases.has(view?.phase) && view.latest?.version;
    tile.textContent = name[0].toUpperCase();
    identity.textContent = "";
    append(identity, [name, version && el("span", { class: "small muted" }, `Running · ${version}`)]);
    heading.textContent = "";
    append(heading, [
      name,
      el("div", { class: "small muted" }, ["Host", version, system].filter(Boolean).join(" · ")),
      session?.user && el("div", { class: "small muted" }, `Signed in as ${session.user}`),
    ]);
    if (!available && document.activeElement === update) trigger.focus();
    update.hidden = !available;
    update.textContent = available ? `Update to ${displayVersion(available)}` : "";
  }
  setHost(host);

  function outside(event) {
    if (!node.contains(event.target)) close();
  }

  function escape(event) {
    if (popup.hidden || event.key !== "Escape") return;
    event.preventDefault();
    event.stopPropagation();
    trigger.focus();
    close();
  }

  function close() {
    setOpen(false);
  }

  function setOpen(open) {
    popup.hidden = !open;
    trigger.setAttribute("aria-expanded", String(open));
    if (open) {
      document.addEventListener("click", outside, true);
      document.addEventListener("keydown", escape, true);
    } else {
      document.removeEventListener("click", outside, true);
      document.removeEventListener("keydown", escape, true);
    }
  }

  return { node, close, setHost };
}
