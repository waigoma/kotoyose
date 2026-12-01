// Children: machines enrolled to this host. List with state, detail in a side peek, and the enrollment-code flow.

import { api, encodeSegment } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { statusChip } from "../../components/badge.js";
import { card } from "../../components/card.js";
import { field, textInput } from "../../components/form.js";
import { listRow } from "../../components/list.js";
import { pageHeader } from "../../components/page.js";
import { openPeek } from "../../components/peek.js";
import { emptyState, errorState, loadingState } from "../../components/states.js";
import { childPresenceBadge } from "../../components/provider-badges.js";
import { childPeekBody, childPlatform, childState, mcpNames } from "./detail.js";

const BACK = "#/children";
const NAME_PATTERN = "[A-Za-z0-9][A-Za-z0-9_.-]{0,63}";

export const childHash = (name) => `${BACK}/${encodeSegment(name)}`;

/** The presence chip of a child; falls back to the connection flags when the state is not one we know. */
export function childChip(child) {
  const presence = childPresenceBadge(childState(child), child.last_heartbeat);
  if (presence) return presence;
  if (child.revoked) return { tone: "negative", label: "Revoked" };
  return child.connected ? { tone: "positive", label: "Online" } : { tone: "warning", label: "Disconnected" };
}

function enrollmentCard() {
  const name = textInput("", { required: true, pattern: NAME_PATTERN, maxlength: 64, "aria-label": "Child name" }, { mono: false });
  const address = textInput("", { placeholder: "127.0.0.1:9443", "aria-label": "Address children dial" });
  const status = el("p", { class: "hint", role: "status" });
  const code = el("p", { class: "mono", hidden: true });
  const issue = el("button", { class: "btn btn-primary", type: "button" }, "Issue enrollment code");
  issue.addEventListener("click", async () => {
    if (issue.disabled) return;
    issue.disabled = true;
    status.className = "hint";
    status.textContent = "";
    code.textContent = "";
    code.hidden = true;
    try {
      const slug = name.value.trim();
      if (!slug || !new RegExp(`^${NAME_PATTERN}$`).test(slug)) throw new Error("A child name slug is required.");
      const issued = await api.enrollChild(slug, address.value.trim());
      code.textContent = issued.code;
      code.hidden = false;
      status.textContent = issued.expires_at ? `Expires ${issued.expires_at}` : "Enrollment code issued.";
    } catch (error) {
      status.className = "error";
      status.textContent = error.message;
    } finally {
      issue.disabled = false;
    }
  });
  return card({
    title: "Enroll a child",
    body: el("div", { class: "form" },
      field("Child name", name, { hint: el("span", { class: "hint" }, "Letters, digits, dot, dash and underscore; used as the place name child:<name>.") }),
      field("Address in the enrollment code", address, { hint: el("span", { class: "hint" }, "Where the child dials this host. Leave empty to use the default.") }),
      el("div", { class: "form-actions" }, status, issue),
      code),
  });
}

function childRow(child, selected) {
  const platform = childPlatform(child);
  return listRow({
    title: child.name,
    titleMono: true,
    sub: [platform, child.version || "no hello"].filter(Boolean).join(" · "),
    chips: [...(child.adapters || []), ...mcpNames(child)],
    meta: statusChip(childChip(child)),
    href: childHash(child.name),
    selected,
  });
}

export async function renderChildren(main, { refresh = async () => {}, rest = [] } = {}) {
  const selected = rest[0] || null;
  const list = el("div", { class: "page-stack" }, card({ title: "Children", flush: true, body: loadingState() }));
  main.append(
    pageHeader({
      title: "Children",
      subtitle: "Machines enrolled to this host. Agents can run on them as child:<name>; the policy file stays on the child.",
    }),
    enrollmentCard(),
    list,
  );

  let children;
  try {
    children = (await api.children()).children || [];
  } catch (error) {
    if (!main.isConnected) return;
    list.replaceChildren(card({ title: "Children", flush: true, body: errorState(error.message) }));
    return;
  }
  if (!main.isConnected) return;

  list.replaceChildren(card({
    title: "Children",
    count: children.length,
    flush: true,
    ariaLabel: "Children list",
    body: children.length
      ? el("div", { class: "rows" }, children.map((child) => childRow(child, child.name === selected)))
      : emptyState("No children enrolled. Issue an enrollment code above, then enter it on the child."),
  }));

  if (!selected) return;
  const child = children.find((item) => item.name === selected);
  openPeek({
    title: selected,
    titleMono: true,
    badge: child ? childChip(child) : null,
    body: child ? childPeekBody(child, { api, back: BACK }) : errorState("Child not found."),
    onClose: () => { location.hash = BACK; },
  });
}
