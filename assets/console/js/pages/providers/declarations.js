import { api, encodeSegment } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { statusChip } from "../../components/badge.js";
import { confirmButton } from "../../components/confirm.js";
import { errorLine, errorState } from "../../components/states.js";
import { declarationSummary, installationLabel } from "./declaration-view.js";

export function declarationCatalogNotices(catalog) {
  const warnings = catalog?.startup_warnings || [];
  return [
    catalog?.error ? errorState(catalog.error) : null,
    warnings.length ? el("div", { class: "error", role: "status" },
      el("h3", {}, "Configuration warnings"),
      el("ul", {}, warnings.map((warning) => el("li", {}, warning))),
      el("p", {}, "Review skipped entries and configuration advisories listed above. After editing config.yml, use ",
        el("a", { href: "#/settings/general" }, "Reload config.yml in Settings → General"), ".")) : null,
  ].filter(Boolean);
}

export function declarationEditorHash(id) {
  return `#/providers/custom/${encodeSegment(id)}${id === "new" ? "?edit=1" : ""}`;
}

export function declarationRows(catalog, {
  onRemove, onOffer, onBump, name = (item) => item.display_name || item.id,
} = {}) {
  const rows = catalog?.declarations || [];
  const presets = catalog?.bundled || [];
  const list = el("div", { class: "candidate-list" });
  const action = (label, callback, extra = "") => el("button", {
    type: "button", class: `btn btn-sm ${extra}`.trim(), onclick: async (event) => {
      const target = event?.currentTarget;
      if (target) target.disabled = true;
      try { await callback(); }
      catch (error) { list.append(errorLine(error.message || String(error))); }
      finally { if (target) target.disabled = false; }
    },
  }, label);
  const appendRow = (item, preset = null) => {
    const active = preset ? rows.find((row) => row.id === preset.id) : item;
    const declaration = active || item;
    const installed = Boolean(active || preset?.installed);
    const invalid = declaration.status === "invalid";
    const summary = declarationSummary(declaration);
    const installerSource = item.platforms?.some((p) => p.has_official) ? item : declaration;
    const hasOfficial = Boolean(summary.officialInstallers.length || installerSource.platforms?.some((p) => p.has_official));
    const outdated = preset && !preset.up_to_date;
    const state = invalid ? "Invalid" : installed ? (outdated ? "Update available" : "Offered") : "Preset";
    const tone = invalid ? "negative" : installed ? (outdated ? "warning" : "positive") : "";
    const publisher = item.publisher || summary.publisher;
    const version = active?.version || item.version || item.platforms?.[0]?.version || active?.platforms?.[0]?.version || "";
    const installation = installationLabel(summary.officialInstallers.length ? declaration : installerSource, version);
    const source = hasOfficial || version === "official" ? installation : ["Custom", installation].filter(Boolean).join(" · ");
    const meta = [publisher, source].filter(Boolean).join(" · ");
    const main = el("div", { class: "decl-main candidate-info" },
      el("div", { class: "candidate-title" }, el("span", { class: "row-title" }, name(item) || summary.title),
        statusChip({ tone, label: state }),
        meta ? el("span", { class: "small muted" }, meta) : null),
      el("div", { class: "chips" }, (item.platforms || []).map((p) => el("span", { class: "chip" }, `${p.platform} · ${p.max_capability}`))));
    let details;
    if (invalid) main.append(el("p", { class: "error" }, `Invalid: ${declaration.reason}`));
    else if (active || hasOfficial) {
      details = el("details", { class: "decl-details" }, el("summary", {}, "Technical details"),
        el("p", { class: "mono small" }, summary.sha256));
      for (const [heading, entries] of [["Official installers", summary.officialInstallers],
        ["Commands", summary.commands], ["Artifacts", summary.artifacts]]) {
        if (entries.length) details.append(el("h4", {}, heading), el("ul", {}, entries.map((entry) => el("li", {}, entry))));
      }
      main.append(details);
    }
    const article = el("article", { class: "decl-item candidate-item" });
    const actions = el("div", { class: "candidate-actions" });
    if (preset && (!installed || outdated) && onOffer) actions.append(action(installed ? "Update preset" : "Offer to children", () => onOffer(item.id), "btn-primary"));
    if (active && !invalid) actions.append(el("a", {
      class: "btn btn-sm", href: declarationEditorHash(active.id),
    }, "Edit"));
    const hasPinnedArtifacts = Boolean(summary.artifacts.length || declaration.platforms?.some((p) =>
      p.has_pinned || (p.version && p.version !== "official")));
    if (!invalid && onBump && hasPinnedArtifacts && (!hasOfficial || active)) {
      const input = el("input", { name: "bump_version", class: "input input-mono", placeholder: "e.g. 1.0.95" });
      input.value = version;
      const status = el("p", { role: "status" });
      const submit = (label, apply) => el("button", {
        type: "button", class: `btn btn-sm${apply ? " btn-primary" : ""}`,
        onclick: async () => {
          preview.disabled = update.disabled = true;
          status.className = "";
          status.textContent = "Fetching artifacts & computing SHA-256…";
          try {
            await onBump(item.id, input.value.trim(), apply);
            status.textContent = apply ? "Provider version updated." : "Version fetched. Preview JSON in the editor.";
          } catch (error) {
            status.className = "error";
            status.textContent = error.message || String(error);
          } finally { preview.disabled = update.disabled = false; }
        },
      }, label);
      const preview = submit("Fetch & preview JSON", false);
      const update = submit("Fetch & update", true);
      const drawer = el("div", { class: "probe-box decl-bump", hidden: true },
        el("label", { class: "field" }, el("span", { class: "field-label" }, "New version"), input),
        el("p", { class: "hint" }, "Fetches each platform artifact from declared download hosts, computes SHA-256 automatically, and validates."),
        status, el("div", { class: "form-actions" }, preview, update));
      const toggleDrawer = () => { drawer.hidden = !drawer.hidden; };
      if (hasOfficial) details.append(action("Bump pinned version", toggleDrawer), drawer);
      else {
        main.append(drawer);
        actions.append(action("Bump version", toggleDrawer));
      }
    }
    if (installed && onRemove) actions.append(confirmButton({
      label: "Stop offering",
      className: "btn btn-sm btn-quiet-danger",
      onConfirm: () => onRemove(active?.filename || item.id),
      onStatus: (text) => { if (text) list.append(errorLine(text)); },
    }));
    article.append(main, actions);
    list.append(article);
  };
  for (const preset of presets) appendRow(preset, preset);
  for (const row of rows) if (!presets.some((preset) => preset.id === row.id)) appendRow(row);
  return list;
}

export function offeredDeclarations(catalog, { matches, name, onChange, onPreview }) {
  const section = el("section", { class: "provider-pane-section provider-offerings" });
  const message = el("p", { class: "success-note", role: "status" });
  const render = (next) => {
    const bundled = (next.bundled || []).filter(matches);
    const declarations = (next.declarations || []).filter(matches);
    section.hidden = !bundled.length && !declarations.length;
    section.replaceChildren();
    if (section.hidden) return;
    section.append(el("h3", { class: "sub-title" }, "Offered to children"),
      el("p", { class: "hint" }, "Each child owner approves and installs offered providers locally."),
      declarationRows({ bundled, declarations }, {
        name,
        onOffer: async (id) => apply(await api.installBundledProviderDeclaration(id), "Provider offered to children."),
        onRemove: async (id) => apply(await api.deleteProviderDeclaration(id), "Declaration removed."),
        onBump: async (id, version, applyVersion) => {
          const result = await api.bumpProviderDeclarationVersion(id, { version, apply: applyVersion });
          if (applyVersion) apply(result.catalog, "Provider version updated and offered to children.");
          else if (section.isConnected) onPreview(id, result.document);
        },
      }));
  };
  const apply = (next, text) => {
    if (!section.isConnected) return;
    onChange(next);
    render(next);
    message.textContent = text;
  };
  render(catalog);
  return [section, message];
}
