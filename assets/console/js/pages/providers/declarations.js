// Host catalog of data declarations. Names are text nodes, never HTML.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { statusChip } from "../../components/badge.js";
import { card } from "../../components/card.js";
import { confirmButton } from "../../components/confirm.js";
import { emptyState, errorLine, errorState } from "../../components/states.js";
import { declarationSummary } from "./declaration-view.js";

export { declarationSummary };

function installationLabel(row, version, lowercase = false) {
  const pinned = version && version !== "official" ? `v${version}` : "";
  if (!row.official_installers?.length && version !== "official") return pinned;
  const official = lowercase ? "official" : "Official";
  return pinned ? `${official} · ${lowercase ? "pinned" : "Pinned"} ${pinned}` : official;
}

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

export function renderDeclarationCatalog(catalog, {
  onRemove, onEdit, onOffer, onBump, name = (item) => item.display_name || item.id, showEmpty = true, showNotices = true,
} = {}) {
  const rows = catalog?.declarations || [];
  const presets = catalog?.bundled || [];
  const list = el("div", { class: "candidate-list" });
  if (showNotices) list.append(...declarationCatalogNotices(catalog));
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
    const hasOfficial = Boolean(summary.officialInstallers.length || (item.platforms || []).some((p) => p.has_official));
    const outdated = preset && !preset.up_to_date;
    const state = invalid ? "Invalid" : installed ? (outdated ? "Update available" : "Offered") : "Preset";
    const tone = invalid ? "negative" : installed ? (outdated ? "warning" : "positive") : "";
    const publisher = item.publisher || summary.publisher;
    const version = active?.version || item.version || item.platforms?.[0]?.version || active?.platforms?.[0]?.version || "";
    const meta = [publisher, installationLabel(declaration, version)].filter(Boolean).join(" · ");
    const main = el("div", { class: "decl-main candidate-info" },
      el("div", { class: "candidate-title" }, el("span", { class: "row-title" }, name(item) || summary.title),
        statusChip({ tone, label: state }),
        meta ? el("span", { class: "small muted" }, meta) : null),
      el("div", { class: "chips" }, (item.platforms || []).map((p) => el("span", { class: "chip" }, `${p.platform} · ${p.max_capability}`))));
    let details;
    if (invalid) main.append(el("p", { class: "error" }, `Invalid: ${active.reason}`));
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
    if (active && !invalid && onEdit) {
      const edit = action("Edit", () => onEdit(active, article, edit));
      edit.setAttribute("aria-controls", "declaration-builder");
      edit.setAttribute("aria-expanded", "false");
      actions.append(edit);
    };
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
      label: "Remove",
      className: "btn btn-sm btn-quiet-danger",
      onConfirm: () => onRemove(active?.filename || item.id),
      onStatus: (text) => { if (text) list.append(errorLine(text)); },
    }));
    article.append(main, actions);
    list.append(article);
  };
  for (const preset of presets) appendRow(preset, preset);
  for (const row of rows) if (!presets.some((preset) => preset.id === row.id)) appendRow(row);
  if (showEmpty && !presets.length && !rows.length) list.append(emptyState("No data declarations are loaded."));
  return list;
}

export function mountDeclarationCatalog(parent, catalog, {
  matches = () => true, name = (item) => item.display_name || item.id,
  title = "Optional CLI providers for children", create = false, onChange = null,
  showCreate = true, showEmpty = true, showNotices = true,
} = {}) {
  const message = el("p", { role: "status", "aria-live": "polite" });
  const offered = el("div");
  const editor = el("textarea", { class: "input input-mono textarea textarea-tall", rows: 24, "aria-label": "Declaration JSON" });
  const form = el("div", { class: "form" });
  const json = el("div", { class: "form" });
  const builder = el("div", { class: "decl-builder sub-section form", id: "declaration-builder", hidden: true });
  const createSlot = el("div", { class: "decl-create-slot" });
  const heading = el("h3", { class: "sub-title" });
  let selectedArticle = null;
  let selectedButton = null;
  const openBuilder = (open, row = null, article = null, trigger = null) => {
    if (selectedArticle) selectedArticle.className = "decl-item candidate-item";
    selectedButton?.setAttribute("aria-expanded", "false");
    selectedArticle = open ? article : null;
    selectedButton = open ? trigger : null;
    builder.hidden = !open;
    custom.setAttribute("aria-expanded", String(open && !row));
    if (!open) return;
    if (article) article.className += " decl-item-selected";
    trigger?.setAttribute("aria-expanded", "true");
    heading.textContent = row ? `Editing ${name(row)}` : "Create custom provider";
    templateControls.hidden = Boolean(row) || !catalog.bundled?.length;
    (article || createSlot).append(builder);
    builder.scrollIntoView?.({ block: "nearest" });
  };
  let base = {};
  let fields = {};
  let platforms = [];
  const split = (value) => value.split(/[,\n]+/).map((v) => v.trim()).filter(Boolean);
  const button = (label, action, primary = false) => el("button", {
    type: "button", class: primary ? "btn btn-primary" : "btn btn-sm",
    onclick: async (event) => {
      const target = event?.currentTarget;
      if (target) target.disabled = true;
      try { await action(); } catch (error) { message.textContent = error.message || String(error); message.className = "error"; }
      finally { if (target) target.disabled = false; }
    },
  }, label);
  const field = (container, key, label, value = "", options = null, multiline = false) => {
    const input = options ? el("select", { name: key, class: "input" }, options.map((v) => el("option", { value: v }, v)))
      : el(multiline ? "textarea" : "input", { name: key, class: multiline ? "input input-mono textarea" : /^(id|version|binary|sha256|.*_hosts|signed_out_pattern|member|official_url|official_binary_name)$/.test(key) ? "input input-mono" : "input", rows: multiline ? 3 : undefined });
    input.value = value;
    container.append(el("label", { class: multiline ? "field wide" : "field" }, el("span", { class: "field-label" }, label), input));
    return input;
  };
  const show = (tab) => {
    form.hidden = tab !== "form";
    json.hidden = tab !== "json";
    formTab.setAttribute("aria-pressed", String(tab === "form"));
    jsonTab.setAttribute("aria-pressed", String(tab === "json"));
  };
  const load = (document) => {
    const value = JSON.parse(document);
    if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("Declaration must be a JSON object.");
    base = value;
    editor.value = document;
    populate();
  };
  const platformList = el("div", { class: "form" });
  const defaultShell = (platform) => platform.startsWith("windows-") ? "powershell" : "bash";
  const addPlatform = (key = "linux-x64", data = {}) => {
    const row = el("div", { class: "probe-box form" });
    const grid = el("div", { class: "form-grid" });
    const pin = data.install || {};
    const controls = {};
    controls.platform = field(grid, "platform", "Platform", key,
      ["linux-x64", "linux-arm64", "windows-x64", "windows-arm64", "darwin-x64", "darwin-arm64"]);
    controls.capability = field(grid, "max_capability", "Max capability", data.max_capability || "read",
      ["read", "write", "mcp", "unrestricted"]);

    const official = data.official_installer || {};
    const officialFields = el("div", { class: "form" });
    const officialGrid = el("div", { class: "form-grid" });
    const officialSection = el("div", { class: "form" },
      el("h4", { class: "sub-title" }, "Official installer (default)"));
    controls.official_shell = field(officialSection, "official_shell", "Installer shell",
      official.shell ?? (data.install ? "" : defaultShell(key)), ["", "bash", "powershell"]);
    controls.official_shell.children[0].textContent = "Disabled (pinned binary only)";
    controls.official_url = field(officialGrid, "official_url", "Installer HTTPS URL", official.url);
    controls.official_binary_name = field(officialGrid, "official_binary_name", "Binary name", official.binary_name);
    controls.official_binary_paths = field(officialGrid, "official_binary_paths", "Candidate binary paths (one per line)",
      (official.binary_paths || []).join("\n"), null, true);
    controls.official_update = field(officialGrid, "official_update", "Update strategy",
      official.update_argv?.length ? "update" : "reinstall", ["reinstall", "update"]);
    controls.official_update.children[0].textContent = "Re-run official installer";
    controls.official_update.children[1].textContent = "CLI subcommand: update";
    const command = el("p", { class: "hint mono", "aria-label": "Installer command preview" });
    officialFields.append(officialGrid, command);
    officialSection.append(officialFields);
    const updateOfficial = () => {
      const shell = controls.official_shell.value;
      const url = controls.official_url.value.trim();
      officialFields.hidden = !shell;
      command.textContent = !shell || !url ? "" : shell === "powershell"
        ? `powershell -ExecutionPolicy ByPass -c "irm '${url}' | iex"`
        : `curl -fsSL '${url}' | bash`;
    };
    controls.official_shell.addEventListener("change", updateOfficial);
    controls.official_url.addEventListener("input", updateOfficial);
    controls.platform.addEventListener("change", () => {
      if (controls.official_shell.value) controls.official_shell.value = defaultShell(controls.platform.value);
      updateOfficial();
    });
    updateOfficial();

    const pinnedGrid = el("div", { class: "form-grid" });
    const pinned = el("details", { class: "decl-pinned", open: Boolean(data.install) },
      el("summary", {}, "Pinned binary (optional, SHA-256)"), pinnedGrid);
    for (const [name, label] of [["version", "Version"], ["binary", "Binary name"], ["sha256", "SHA-256"]])
      controls[name] = field(pinnedGrid, name, label, pin[name] || "");
    controls.format = field(pinnedGrid, "format", "Format", pin.format || "raw", ["raw", "tar.gz", "zip"]);
    controls.urls = field(pinnedGrid, "urls", "Download URLs (one per line)", (pin.urls || []).join("\n"), null, true);
    controls.member = field(pinnedGrid, "member", "Archive member (tar.gz / zip)", pin.member || "");
    controls.original = data;
    controls.layout = field(pinnedGrid, "archive_layout", "Archive layout", pin.directory ? "directory" : "member", ["member", "directory"]);
    controls.layout.children[0].textContent = "Single binary (member)";
    controls.layout.children[1].textContent = "Directory bundle (directory + entrypoint)";
    controls.directory = field(pinnedGrid, "directory", "Archive directory", pin.directory || "");
    controls.entrypoint = field(pinnedGrid, "entrypoint", "Archive entrypoint", pin.entrypoint || "");
    controls.entrypoint_args = field(pinnedGrid, "entrypoint_args", "Entrypoint args (optional)", (pin.entrypoint_args || []).join(", "), null, true);
    const updateMember = () => {
      const archive = ["tar.gz", "zip"].includes(controls.format.value);
      controls.layout.parentNode.hidden = !archive;
      controls.member.parentNode.hidden = !archive || controls.layout.value !== "member";
      controls.entrypoint_args.parentNode.hidden = controls.directory.parentNode.hidden = controls.entrypoint.parentNode.hidden = !archive || controls.layout.value !== "directory";
    };
    controls.layout.addEventListener("change", updateMember);
    controls.format.addEventListener("change", updateMember);
    updateMember();
    controls.heading = el("h4", { class: "sub-title" }, `Platform ${platforms.length + 1}`);
    const removePlatform = button("Remove", () => {
      platforms = platforms.filter((p) => p !== controls); row.remove();
      platforms.forEach((p, index) => { p.heading.textContent = `Platform ${index + 1}`; });
    });
    removePlatform.className = "btn btn-sm btn-quiet-danger";
    row.append(el("div", { class: "sub-head" }, controls.heading, removePlatform), grid, officialSection, pinned);
    platforms.push(controls);
    platformList.append(row);
  };
  const populate = () => {
    form.replaceChildren();
    fields = {};
    platforms = [];
    platformList.replaceChildren();
    const section = (title) => {
      const grid = el("div", { class: "form-grid" });
      form.append(el("div", { class: "sub-section" }, el("h4", { class: "sub-title" }, title), grid));
      return grid;
    };
    const identityGrid = section("Identity");
    const identity = base.identity || {};
    for (const [key, label] of [["id", "ID"], ["display_name", "Display name"], ["publisher", "Publisher"]])
      fields[key] = field(identityGrid, key, label, identity[key] || "");
    fields.driver = field(identityGrid, "driver", "Driver", base.driver?.id || "cli.acp", ["cli.acp", "cli.print", "claude.agent-sdk", "codex.app-server"]);
    form.append(el("h4", { class: "sub-title" }, "Platforms"), platformList, el("div", { class: "form-actions" }, button("Add platform", () => addPlatform())));
    const entries = Object.entries(base.platforms || {});
    if (entries.length) entries.forEach(([key, data]) => addPlatform(key, data));
    else addPlatform();
    const networkGrid = section("Network");
    for (const [key, label] of [["download_hosts", "Download hosts"], ["login_hosts", "Login hosts"], ["runtime_hosts", "Runtime hosts"]])
      fields[key] = field(networkGrid, key, label, (base.network?.[key] || []).join(", "));
    const operationsGrid = section("Operations");
    fields.login = field(operationsGrid, "login", "Login command preset", base.operations?.login?.argv?.join(" ") || "login",
      ["login", "login --device-auth", "auth login --claudeai", "-p /usage --output-format json"]);
    fields.flow = field(operationsGrid, "flow", "Login flow", base.operations?.login?.flow || "browser_wait",
      ["device_code", "browser_wait", "paste_code"]);
    fields.status = field(operationsGrid, "status", "Status command preset", base.operations?.status?.argv?.join(" ") || "status",
      ["status", "login status", "models", "status --format json", "auth status --json", "-p /usage --output-format json"]);
    fields.pattern = field(operationsGrid, "signed_out_pattern", "Signed-out pattern (optional)", base.operations?.status?.signed_out_pattern || "");
    fields.argv = field(operationsGrid, "print_argv", "Print driver argv", base.print?.argv?.join(" ") || "-- {prompt}",
      ["-- {prompt}", "--prompt={prompt}"]);
    const acpArgv = base.acp?.argv?.join(" ") || "acp --model {model}";
    fields.acp = field(operationsGrid, "acp_argv", "ACP driver argv", acpArgv,
      [...new Set(["acp --model {model}", "acp", acpArgv])]);
    const acpHint = el("p", { class: "hint" }, "ACP driver argv: acp --model {model}. Template-specific ACP arguments are preserved. The server validates supported capability and command combinations.");
    const updateDriver = () => {
      fields.argv.parentNode.hidden = fields.driver.value !== "cli.print";
      fields.acp.parentNode.hidden = fields.driver.value !== "cli.acp";
      acpHint.hidden = fields.driver.value !== "cli.acp";
    };
    fields.driver.addEventListener("change", updateDriver);
    updateDriver();
    form.append(acpHint, el("div", { class: "form-actions" },
      button("Preview JSON", () => { build(); show("json"); }),
      el("div", { class: "form-actions-end" }, button("Cancel", () => openBuilder(false)), button("Save & offer to children", async () => { build(); await save(); }, true))));
  };
  const build = () => {
    const id = fields.id.value.trim();
    if (!/^[a-z][a-z0-9-]*$/.test(id)) throw new Error("ID must be a lowercase slug.");
    if (!platforms.length) throw new Error("Add at least one platform.");
    const doc = structuredClone(base);
    doc.schema = "kotoyose.provider-data/1";
    const previousId = base.identity?.id;
    const profileId = !doc.identity?.profile_id || doc.identity.profile_id === previousId ? id : doc.identity.profile_id;
    doc.identity = { ...doc.identity, id, profile_id: profileId,
      display_name: fields.display_name.value.trim(), publisher: fields.publisher.value.trim() };
    doc.driver = { id: fields.driver.value, contract_version: 1 };
    doc.platforms = {};
    for (const p of platforms) {
      const key = p.platform.value;
      if (doc.platforms[key]) throw new Error("Each platform may appear only once.");
      const { install: _previousInstall, ...original } = p.original;
      const platform = { ...original, max_capability: p.capability.value };
      doc.platforms[key] = platform;
      const shell = p.official_shell.value;
      const url = p.official_url.value.trim();
      const binary_name = p.official_binary_name.value.trim();
      const binary_paths = p.official_binary_paths.value.split("\n").map((path) => path.trim()).filter(Boolean);
      if (shell && (url || binary_name || binary_paths.length)) {
        platform.official_installer = { shell, url, binary_name, binary_paths, version_argv: ["--version"],
          ...(p.official_update.value === "update" ? { update_argv: ["update"] } : {}) };
      } else delete platform.official_installer;
      const install = { version: p.version.value.trim(), binary: p.binary.value.trim(),
        sha256: p.sha256.value.trim(), format: p.format.value, urls: split(p.urls.value) };
      if (!(install.version || install.binary || install.sha256 || install.urls.length)) continue;
      if (["tar.gz", "zip"].includes(install.format)) {
        if (p.layout.value === "directory") {
          install.directory = p.directory.value.trim();
          install.entrypoint = p.entrypoint.value.trim();
          const args = p.entrypoint_args.value.split(/[,\s]+/).filter(Boolean);
          if (args.length) install.entrypoint_args = args;
        } else install.member = p.member.value.trim();
      }
      platform.install = install;
    }
    doc.network = { download_hosts: split(fields.download_hosts.value), login_hosts: split(fields.login_hosts.value),
      runtime_hosts: split(fields.runtime_hosts.value) };
    if (!doc.network.download_hosts.length) {
      const urls = Object.values(doc.platforms).flatMap((p) => [p.official_installer?.url, ...(p.install?.urls || [])]);
      doc.network.download_hosts = [...new Set(urls.filter(Boolean).map((url) => new URL(url).hostname))];
    }
    doc.connection_kinds = ["subscription"];
    doc.operations = {
      login: { ...doc.operations?.login, argv: fields.login.value.split(" "), flow: fields.flow.value,
        timeout_seconds: fields.flow.value === "device_code" ? 300 : 120 },
      status: { ...doc.operations?.status, argv: fields.status.value.split(" "), timeout_seconds: 8 },
    };
    delete doc.operations.status.signed_out_pattern;
    if (fields.pattern.value.trim()) doc.operations.status.signed_out_pattern = fields.pattern.value.trim();
    if (doc.driver.id === "cli.acp") {
      if (!doc.acp || fields.acp.value !== doc.acp.argv?.join(" ")) {
        doc.acp = { ...doc.acp, argv: fields.acp.value.split(" "), placeholders: fields.acp.value === "acp" ? [] : ["model"] };
      }
      if (doc.platforms["windows-x64"] && doc.acp.argv.length === 1 && doc.acp.argv[0] === "acp") {
        doc.acp.unrestricted_argv ??= ["acp"];
      }
    } else delete doc.acp;
    if (doc.driver.id === "cli.print") {
      doc.print = { ...doc.print, prompt: "argv", argv: fields.argv.value.split(" "), placeholders: ["prompt"] };
    } else delete doc.print;
    editor.value = JSON.stringify(doc, null, 2);
    base = doc;
    return doc;
  };
  const refresh = (next) => {
    const changed = catalog !== next;
    catalog = next;
    if (changed) onChange?.(next);
    const visible = { ...next, declarations: (next.declarations || []).filter(matches), bundled: (next.bundled || []).filter(matches) };
    offered.replaceChildren(renderDeclarationCatalog(visible, { name, showEmpty, showNotices, onRemove: remove, onEdit: (row, article, trigger) => {
      load(row.document); openBuilder(true, row, article, trigger); show("form");
    }, onOffer: async (id) => {
      refresh(await api.installBundledProviderDeclaration(id)); success("Provider offered to children.");
    }, onBump: async (id, version, apply) => {
      const result = await api.bumpProviderDeclarationVersion(id, { version, apply });
      if (apply) { refresh(result.catalog); success("Provider version updated and offered to children."); }
      else { load(result.document); openBuilder(true); show("json"); success("Version fetched. Preview JSON before saving."); }
    } }));
    const selected = templateSelect.value;
    templateSelect.replaceChildren(...(catalog.bundled || []).map((item) => {
      const label = installationLabel(item, item.version, true);
      return el("option", { value: item.id }, label ? `${name(item)} (${label})` : name(item));
    }));
    templateSelect.value = catalog.bundled?.some((item) => item.id === selected) ? selected : catalog.bundled?.[0]?.id || "";
    templateControls.hidden = !catalog.bundled?.length;
  };
  const success = (text) => { message.className = "success-note"; message.textContent = text; };
  const remove = async (id) => { refresh(await api.deleteProviderDeclaration(id)); success("Declaration removed."); };
  const save = async () => {
    const doc = JSON.parse(editor.value);
    if (doc?.schema !== "kotoyose.provider-data/1") throw new Error("Expected kotoyose.provider-data/1 schema.");
    const next = await api.uploadProviderDeclaration(new TextEncoder().encode(editor.value));
    refresh(next); success("Declaration saved and offered to children.");
  };
  const formTab = button("Form builder", () => { load(editor.value || "{}"); show("form"); });
  const jsonTab = button("JSON editor", () => { if (!form.hidden && fields.id?.value.trim()) build(); show("json"); });
  formTab.className = "seg-btn";
  jsonTab.className = "seg-btn";
  const file = el("input", { type: "file", class: "input", hidden: true, accept: "application/json,.json", "aria-label": "Load declaration file" });
  file.addEventListener("change", async () => {
    try { if (file.files?.[0]) { load(await file.files[0].text()); show("json"); } }
    catch (error) { message.className = "error"; message.textContent = error.message; }
  });
  json.append(editor, file, el("div", { class: "form-actions" },
    el("div", { class: "probe-actions" }, button("Import .json file", () => file.click()),
      button("Format JSON", () => { editor.value = JSON.stringify(JSON.parse(editor.value), null, 2); })),
    el("div", { class: "form-actions-end" }, button("Save declaration", save, true))));
  const templateSelect = el("select", { class: "input decl-template-select", "aria-label": "Template preset" });
  const templateButton = button("Load template", () => {
    const template = catalog.bundled?.find((item) => item.id === templateSelect.value);
    if (!template) throw new Error("Template is unavailable.");
    load(template.document); show("form");
  });
  const templateControls = el("div", { class: "probe-actions" }, templateSelect, templateButton);
  const openCustom = () => { load("{}"); show("form"); openBuilder(true); };
  const custom = button("+ Custom provider", openCustom);
  custom.setAttribute("aria-controls", "declaration-builder");
  custom.setAttribute("aria-expanded", "false");
  builder.append(el("div", { class: "sub-head" }, heading, button("Close", () => openBuilder(false))), el("div", { class: "sub-head" },
    el("div", { class: "seg-group", "aria-label": "Declaration editor mode" }, formTab, jsonTab),
    el("div", { class: "probe-actions" }, templateControls)), form, json);
  createSlot.append(builder);
  populate();
  show("form");
  refresh(catalog);
  if (create) openCustom();
  return card({
    id: "data-declarations",
    title,
    actions: showCreate ? custom : null,
    flush: true,
    body: el("div", { class: "card-body form" },
      el("p", { class: "hint" }, "Each child owner approves and installs offered providers locally."),
      createSlot, offered, message),
  });
}
