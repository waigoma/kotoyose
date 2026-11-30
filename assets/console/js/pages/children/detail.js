// Children: the detail shown in the side peek (status, platform, providers, workspace policy, actions).

import { el } from "../../core/dom.js";
import { confirmButton } from "../../components/confirm.js";
import { workspacePolicyFields, workspaceWarnings } from "../../components/child-workspace.js";

export const childState = (child) => child.state || child.child_state;

export function childPlatform(child) {
  return child.info?.platform || "";
}

export function mcpNames(child) {
  return (child.mcp || []).map((item) => (typeof item === "string" ? item : item.name || "")).filter(Boolean);
}

function providerNames(child) {
  return (child.info?.providers || []).map((provider) =>
    typeof provider === "string" ? provider : provider.name || provider.id || provider.provider || "Unknown");
}

function section(title, ...content) {
  return el("section", { class: "sub-section" }, el("h3", { class: "sub-title" }, title), ...content);
}

function kv(rows) {
  return el("dl", { class: "kv" }, rows.filter(([, value]) => value).flatMap(([label, value]) =>
    [el("dt", {}, label), el("dd", {}, value)]));
}

function chips(values) {
  return el("div", { class: "chips" }, values.map((value) => el("span", { class: "chip" }, value)));
}

function actions(child, { api, back }) {
  const revoked = child.revoked === true;
  const status = el("p", { class: "error", role: "alert" });
  const note = el("p", { class: "hint", role: "status" });
  const controls = [];
  if (!revoked) {
    const push = el("button", { class: "btn", type: "button", disabled: !child.connected }, "Push declarations");
    push.addEventListener("click", async (event) => {
      const button = event?.currentTarget || push;
      button.disabled = true;
      status.textContent = "";
      note.textContent = "";
      try {
        await api.pushChildDeclarations(child.name);
        note.textContent = "Declarations sent.";
      } catch (error) {
        status.textContent = error.message;
      } finally {
        button.disabled = !child.connected;
      }
    });
    controls.push(push);
  }
  controls.push(confirmButton({
    label: revoked ? "Delete" : "Revoke",
    confirmLabel: revoked ? "Confirm delete" : "Confirm revoke",
    status,
    onConfirm: async () => {
      await api.deleteChild(child.name, revoked ? { purge: true } : {});
      location.hash = back;
    },
  }));
  return section("Actions",
    el("p", { class: "hint" }, revoked
      ? "Revoked. Delete removes the record and frees the name."
      : "Revoke disconnects this child and invalidates its credentials; it must be enrolled again."),
    el("div", { class: "form-actions" }, note, controls), status);
}

export function childPeekBody(child, context) {
  const info = child.info;
  const localLlms = Object.entries(child.local_llm || {});
  const providers = providerNames(child);
  const mcp = mcpNames(child);
  return el("div", { class: "page-stack" },
    section("Status", kv([
      ["Version", child.version || "no hello"],
      ["Build", child.build_id],
      ["Update", child.update_offer ? `${child.update_offer.version} (${child.update_offer.build_id}) available` : null],
      ["Last heartbeat", child.last_heartbeat],
    ])),
    section("Platform",
      kv([["Platform", childPlatform(child) || "Not reported"], ["Features", (info?.features || []).join(", ")]]),
      el("p", { class: "small muted" }, "Adapters"),
      (child.adapters || []).length ? chips(child.adapters) : el("p", { class: "hint" }, "No adapters")),
    section("Providers", providers.length ? chips(providers) : el("p", { class: "hint" }, "None reported")),
    section("Workspace",
      el("dl", { class: "kv" }, workspacePolicyFields(child.workspace_policy)),
      info?.workspace_roots?.length ? kv([["Workspace roots", info.workspace_roots.join(", ")]]) : null,
      workspaceWarnings(child.alias_warnings)),
    mcp.length ? section("MCP", chips(mcp)) : null,
    localLlms.length ? section("Local LLMs", el("ul", { class: "small" }, localLlms.map(([name, models]) =>
      el("li", {}, el("code", {}, name), " · ", models.join(", "))))) : null,
    actions(child, context));
}
