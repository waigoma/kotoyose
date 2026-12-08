import { el } from "../core/dom.js";

function displayVersion(version) {
  return version ? `v${version.replace(/^v/, "")}` : "";
}

function updateVersion(host) {
  if (host?.supported === false) return null;
  const version = (value) => /^v?(\d+)\.(\d+)\.(\d+)$/.exec(value)?.slice(1).map(Number);
  const running = version(host?.running?.version);
  const latest = version(host?.latest?.version);
  if (!running || !latest) return null;
  const firstDifference = latest.findIndex((part, index) => part !== running[index]);
  return latest[firstDifference] > running[firstDifference] ? host.latest.version : null;
}

export function renderAccountMenu({ host, session, onSignOut }) {
  const running = host?.running;
  const name = running?.hostname || "Host";
  const version = displayVersion(running?.version);
  const platform = running?.platform;
  const system = [platform && (platform[0].toUpperCase() + platform.slice(1)), running?.arch].filter(Boolean).join(" ");
  const update = updateVersion(host);
  const trigger = el("button", {
    type: "button", class: "nav-link account-trigger", "aria-expanded": "false",
    "aria-controls": "console-account-menu", onclick: () => setOpen(popup.hidden),
  },
  el("span", { class: "account-tile", "aria-hidden": "true" }, name[0].toUpperCase()),
  el("span", { class: "account-identity" }, name,
    version && el("span", { class: "small muted" }, `Running · ${version}`)));

  const popup = el("div", { class: "account-popup", id: "console-account-menu", hidden: true },
    el("div", { class: "account-heading" },
      name,
      el("div", { class: "small muted" }, ["Host", version, system].filter(Boolean).join(" · ")),
      session?.user && el("div", { class: "small muted" }, `Signed in as ${session.user}`)),
    el("a", { class: "nav-link", href: "#/settings/general", "data-menu": "settings", onclick: close },
      "Settings", el("kbd", { class: "small muted" }, "Ctrl ,")),
    update && el("a", {
      class: "nav-link account-update", href: "#/settings/updates", "data-menu": "update", onclick: close,
    }, `Update to ${displayVersion(update)}`),
    session?.user && el("button", {
      class: "nav-link", type: "button", "data-menu": "signout",
      onclick: () => { close(); return onSignOut?.(); },
    }, "Sign out"));
  const node = el("div", { class: "account-menu" }, trigger, popup);

  function outside(event) {
    if (!node.contains(event.target)) close();
  }

  function escape(event) {
    if (event.key !== "Escape") return;
    event.preventDefault();
    event.stopImmediatePropagation();
    close();
    trigger.focus();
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

  return { node, close };
}
