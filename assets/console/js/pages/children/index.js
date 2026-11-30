// Children: enrollment codes, revocation, and deletion. The policy file stays on the child.

import { api } from "../../core/api.js";
import { workspacePolicyFields, workspaceWarnings } from "../../components/child-workspace.js";
import { dot } from "../../components/badge.js";
import { el } from "../../core/dom.js";
import { errorLine } from "../../components/states.js";
import { rowMeta } from "../../components/list.js";
import { childPresenceBadge } from "../../components/provider-badges.js";

export async function renderChildren(main, { refresh }) {
  const status = el("p", { class: "small muted", role: "status" });
  const name = el("input", { class: "input", required: true, pattern: "[A-Za-z0-9][A-Za-z0-9_.-]{0,63}", maxlength: 64, "aria-label": "Child name" });
  const address = el("input", {
    class: "input input-mono",
    type: "text",
    placeholder: "127.0.0.1:9443",
    "aria-label": "Address children dial",
  });
  const codeLine = el("p", { class: "mono small" });
  const issue = el("button", { class: "btn btn-sm", type: "button" }, "Issue enrollment code");
  issue.addEventListener("click", async () => {
    issue.disabled = true;
    status.className = "small muted";
    status.textContent = "";
    codeLine.textContent = "";
    try {
      if (!name.value.trim() || !/^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$/.test(name.value.trim())) throw new Error("A child name slug is required.");
      const issued = await api.enrollChild(name.value.trim(), address.value.trim());
      codeLine.textContent = issued.code;
      status.textContent = issued.expires_at ? `Expires ${issued.expires_at}` : "Enrollment code issued.";
    } catch (error) {
      status.className = "small error";
      status.textContent = error.message;
    } finally {
      issue.disabled = false;
    }
  });

  main.append(
    el("header", { class: "page-head" },
      el("div", {},
        el("h1", { class: "page-title" }, "Children"),
        el("p", { class: "page-sub" }, "Machines enrolled to this host. The policy file stays on the child."))),
    el("section", { class: "card" },
      el("div", { class: "card-body form" },
        el("label", { class: "field" }, "Child name (required)", name),
        el("label", { class: "field" },
          el("span", { class: "field-label" }, "Address in the enrollment code"),
          address),
        el("div", { class: "form-actions" }, issue, status),
        codeLine)),
  );

  let body;
  try {
    body = await api.children();
  } catch (error) {
    if (!main.isConnected) return;
    main.append(el("section", { class: "card card-body" }, errorLine(error.message)));
    return;
  }
  if (!main.isConnected) return;

  const children = body.children || [];
  if (!children.length) {
    main.append(el("section", { class: "card card-body" },
      el("p", { class: "muted" }, "No children enrolled.")));
    return;
  }

  const rows = children.map((child) => {
    const revoked = child.revoked === true;
    const remove = el("button", {
      class: "btn btn-sm btn-quiet-danger",
      type: "button",
    }, revoked ? "Delete" : "Revoke");
    remove.addEventListener("click", async () => {
      if (remove.disabled || !window.confirm(revoked ? `Delete revoked child ${child.name}?` : `Revoke ${child.name}?`)) return;
      remove.disabled = true;
      try {
        if (revoked) await api.deleteChild(child.name, { purge: true });
        else await api.deleteChild(child.name);
        if (main.isConnected) await refresh();
      } catch (error) {
        status.className = "small error";
        status.textContent = error.message;
        remove.disabled = false;
      }
    });
    const adapters = (child.adapters || []).join(", ");
    const mcp = (child.mcp || []).map((item) => typeof item === "string" ? item : item.name || "").join(", ");
    const presence = childPresenceBadge(child.state || child.child_state, child.last_heartbeat);
    const localLlms = Object.entries(child.local_llm || {});
    return el("div", { class: "row" },
      el("div", { class: "row-main" },
        el("span", { class: "row-title" }, child.name),
        rowMeta([
          presence?.label,
          child.version || "no hello",
          child.build_id ? `Build ${child.build_id}` : null,
          child.update_offer ? `Update available: ${child.update_offer.version} (${child.update_offer.build_id})` : null,
          presence?.detail || child.last_heartbeat,
        ]),
        child.info ? el("div", { class: "small" },
          rowMeta(child.info.platform, (child.info.features || []).join(", ")),
          el("p", {}, `Providers: ${(child.info.providers || []).map((provider) => typeof provider === "string" ? provider : provider.name || provider.id || provider.provider || "Unknown").join(", ")}`),
          el("p", {}, `Workspace roots: ${(child.info.workspace_roots || []).join(", ")}`)) : null,
        el("dl", { class: "kv" }, workspacePolicyFields(child.workspace_policy)),
        localLlms.length ? el("div", {},
          el("p", { class: "small muted" }, "Local LLMs"),
          el("ul", { class: "small" }, localLlms.map(([name, models]) =>
            el("li", {}, el("code", {}, name), " · ", models.join(", "))))) : null,
        workspaceWarnings(child.alias_warnings)),
      el("div", { class: "row-sub" },
        dot(presence?.tone),
        adapters ? `adapters ${adapters}` : "no adapters",
        mcp ? `mcp ${mcp}` : "no mcp"),
      revoked ? null : el("button", { class: "btn btn-sm", type: "button", disabled: !child.connected, onclick: async (event) => {
        const button = event.currentTarget;
        button.disabled = true;
        try { await api.pushChildDeclarations(child.name); status.textContent = "Declarations sent."; }
        catch (error) { status.textContent = error.message; }
        finally { button.disabled = false; }
      } }, "Push declarations"),
      remove);
  });
  main.append(el("section", { class: "card" }, el("div", { class: "rows" }, rows)));
}
