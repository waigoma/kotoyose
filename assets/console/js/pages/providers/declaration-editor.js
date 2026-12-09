import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { editorHeader, propertyRows } from "../../components/settings-parts.js";
import { createDirtyTracker, openPeek } from "../../components/peek.js";
import { installationLabel } from "./declaration-view.js";

/**
 * Mount the declaration editor in the right pane as a peek, so leaving it asks before the edits are discarded.
 * @param {HTMLElement} detailPane
 * @param {object} options same as declarationEditor
 */
export function openDeclarationPane(detailPane, options) {
  const { title, header, builder, isDirty } = declarationEditor(options);
  openPeek({ title, body: [header, builder], mount: detailPane, hideHead: true, isDirty });
}

export function declarationEditor({ row, templates = [], name, preview, back, onSave }) {
  const title = row ? row.display_name || row.id : "New custom provider";
  const message = el("p", { role: "status", "aria-live": "polite" });
  const editor = el("textarea", { class: "input input-mono textarea textarea-tall", rows: 24, "aria-label": "Declaration JSON" });
  const form = el("div", { class: "form" });
  const json = el("div", { class: "form" });
  const builder = el("div", { class: "decl-builder form" });
  let base = {};
  let fields = {};
  let platforms = [];
  let loadedFields;
  // The declaration text on the server; a loaded preview or an edit is unsaved until the next successful save.
  let savedText = row?.document ?? "{}";
  let previewPending = preview !== undefined;
  const state = () => JSON.stringify([
    Object.values(fields).map((input) => input.value),
    platforms.map(({ original, heading, ...controls }) => Object.values(controls).map((input) => input.value)),
  ]);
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
  const field = (rows, key, label, value = "", options = null, multiline = false, hint = null) => {
    const input = options ? el("select", { name: key, "aria-label": label, class: "input" }, options.map((v) => el("option", { value: v }, v)))
      : el(multiline ? "textarea" : "input", { name: key, "aria-label": label, class: multiline ? "input input-mono textarea" : /^(id|version|binary|sha256|.*_hosts|signed_out_pattern|member|official_url|official_binary_name)$/.test(key) ? "input input-mono" : "input", rows: multiline ? 3 : undefined });
    input.value = value;
    rows.push({ label, control: input, hint });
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
    loadedFields = state();
  };
  const platformList = el("div", { class: "form" });
  const defaultShell = (platform) => platform.startsWith("windows-") ? "powershell" : "bash";
  const addPlatform = (key = "linux-x64", data = {}) => {
    const row = el("div", { class: "probe-box form" });
    const platformRows = [];
    const pin = data.install || {};
    const controls = {};
    controls.platform = field(platformRows, "platform", "Platform", key,
      ["linux-x64", "linux-arm64", "windows-x64", "windows-arm64", "darwin-x64", "darwin-arm64"]);
    controls.capability = field(platformRows, "max_capability", "Max capability", data.max_capability || "read",
      ["read", "write", "mcp", "unrestricted"]);

    const official = data.official_installer || {};
    const officialFields = el("div", { class: "form" });
    const officialRows = [];
    const shellRows = [];
    const officialSection = el("div", { class: "form" },
      el("h4", { class: "sub-title" }, "Official installer (default)"));
    controls.official_shell = field(shellRows, "official_shell", "Installer shell",
      official.shell ?? (data.install ? "" : defaultShell(key)), ["", "bash", "powershell"]);
    controls.official_shell.children[0].textContent = "Disabled (pinned binary only)";
    controls.official_url = field(officialRows, "official_url", "Installer HTTPS URL", official.url);
    controls.official_binary_name = field(officialRows, "official_binary_name", "Binary name", official.binary_name);
    controls.official_binary_paths = field(officialRows, "official_binary_paths", "Candidate binary paths (one per line)",
      (official.binary_paths || []).join("\n"), null, true);
    controls.official_update = field(officialRows, "official_update", "Update strategy",
      official.update_argv?.length ? "update" : "reinstall", ["reinstall", "update"]);
    controls.official_update.children[0].textContent = "Re-run official installer";
    controls.official_update.children[1].textContent = "CLI subcommand: update";
    const command = el("p", { class: "hint mono", "aria-label": "Installer command preview" });
    officialFields.append(propertyRows(officialRows), command);
    officialSection.append(propertyRows(shellRows), officialFields);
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

    const pinnedRows = [];
    for (const [name, label] of [["version", "Version"], ["binary", "Binary name"], ["sha256", "SHA-256"]])
      controls[name] = field(pinnedRows, name, label, pin[name] || "");
    controls.format = field(pinnedRows, "format", "Format", pin.format || "raw", ["raw", "tar.gz", "zip"]);
    controls.urls = field(pinnedRows, "urls", "Download URLs (one per line)", (pin.urls || []).join("\n"), null, true);
    controls.member = field(pinnedRows, "member", "Archive member (tar.gz / zip)", pin.member || "");
    controls.original = data;
    controls.layout = field(pinnedRows, "archive_layout", "Archive layout", pin.directory ? "directory" : "member", ["member", "directory"]);
    controls.layout.children[0].textContent = "Single binary (member)";
    controls.layout.children[1].textContent = "Directory bundle (directory + entrypoint)";
    controls.directory = field(pinnedRows, "directory", "Archive directory", pin.directory || "");
    controls.entrypoint = field(pinnedRows, "entrypoint", "Archive entrypoint", pin.entrypoint || "");
    controls.entrypoint_args = field(pinnedRows, "entrypoint_args", "Entrypoint args (optional)", (pin.entrypoint_args || []).join(", "), null, true);
    const pinnedGrid = propertyRows(pinnedRows);
    const pinned = el("details", { class: "decl-pinned", open: Boolean(data.install) },
      el("summary", {}, "Pinned binary (optional, SHA-256)"), pinnedGrid);
    const updateMember = () => {
      const archive = ["tar.gz", "zip"].includes(controls.format.value);
      pinnedGrid.setRowHidden(controls.layout, !archive);
      pinnedGrid.setRowHidden(controls.member, !archive || controls.layout.value !== "member");
      for (const control of [controls.directory, controls.entrypoint, controls.entrypoint_args]) {
        pinnedGrid.setRowHidden(control, !archive || controls.layout.value !== "directory");
      }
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
    row.append(el("div", { class: "sub-head" }, controls.heading, removePlatform), propertyRows(platformRows), officialSection, pinned);
    platforms.push(controls);
    platformList.append(row);
  };
  const populate = () => {
    form.replaceChildren();
    fields = {};
    platforms = [];
    platformList.replaceChildren();
    const section = (title, grid) => el("div", { class: "sub-section" }, el("h4", { class: "sub-title" }, title), grid);
    const identityRows = [];
    const identity = base.identity || {};
    for (const [key, label] of [["id", "ID"], ["display_name", "Display name"], ["publisher", "Publisher"]])
      fields[key] = field(identityRows, key, label, identity[key] || "");
    fields.driver = field(identityRows, "driver", "Driver", base.driver?.id || "cli.acp", ["cli.acp", "cli.print", "claude.agent-sdk", "codex.app-server"]);
    form.append(section("Identity", propertyRows(identityRows)), el("h4", { class: "sub-title" }, "Platforms"), platformList, el("div", { class: "form-actions" }, button("Add platform", () => addPlatform())));
    const entries = Object.entries(base.platforms || {});
    if (entries.length) entries.forEach(([key, data]) => addPlatform(key, data));
    else addPlatform();
    const networkRows = [];
    for (const [key, label] of [["download_hosts", "Download hosts"], ["login_hosts", "Login hosts"], ["runtime_hosts", "Runtime hosts"]])
      fields[key] = field(networkRows, key, label, (base.network?.[key] || []).join(", "));
    form.append(section("Network", propertyRows(networkRows)));
    const operationsRows = [];
    fields.login = field(operationsRows, "login", "Login command preset", base.operations?.login?.argv?.join(" ") || "login",
      ["login", "login --device-auth", "auth login --claudeai", "-p /usage --output-format json"]);
    fields.flow = field(operationsRows, "flow", "Login flow", base.operations?.login?.flow || "browser_wait",
      ["device_code", "browser_wait", "paste_code"]);
    fields.status = field(operationsRows, "status", "Status command preset", base.operations?.status?.argv?.join(" ") || "status",
      ["status", "login status", "models", "status --format json", "auth status --json", "-p /usage --output-format json"]);
    fields.pattern = field(operationsRows, "signed_out_pattern", "Signed-out pattern (optional)", base.operations?.status?.signed_out_pattern || "");
    fields.argv = field(operationsRows, "print_argv", "Print driver argv", base.print?.argv?.join(" ") || "-- {prompt}",
      ["-- {prompt}", "--prompt={prompt}"]);
    const acpArgv = base.acp?.argv?.join(" ") || "acp --model {model}";
    fields.acp = field(operationsRows, "acp_argv", "ACP driver argv", acpArgv,
      [...new Set(["acp --model {model}", "acp", acpArgv])], false,
      "ACP driver argv: acp --model {model}. Template-specific ACP arguments are preserved. The server validates supported capability and command combinations.");
    const operationsGrid = propertyRows(operationsRows);
    const updateDriver = () => {
      operationsGrid.setRowHidden(fields.argv, fields.driver.value !== "cli.print");
      operationsGrid.setRowHidden(fields.acp, fields.driver.value !== "cli.acp");
    };
    fields.driver.addEventListener("change", updateDriver);
    updateDriver();
    form.append(section("Operations", operationsGrid), el("div", { class: "form-actions" },
      button("Preview JSON", () => { build(); show("json"); })));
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
  const buildIfNeeded = () => {
    if (!row || state() !== loadedFields) build();
  };
  const save = async () => {
    if (!form.hidden) buildIfNeeded();
    const text = editor.value;
    const doc = JSON.parse(text);
    if (doc?.schema !== "kotoyose.provider-data/1") throw new Error("Expected kotoyose.provider-data/1 schema.");
    const formAtSave = state();
    const next = await api.uploadProviderDeclaration(new TextEncoder().encode(text));
    // The uploaded bytes become the baseline; edits made while the upload was running stay unsaved.
    savedText = text;
    loadedFields = formAtSave;
    previewPending = false;
    if (builder.isConnected) onSave(next, doc.identity.id);
  };
  const formTab = button("Form builder", () => { load(editor.value || "{}"); show("form"); });
  const jsonTab = button("JSON editor", () => { if (!form.hidden && fields.id?.value.trim()) buildIfNeeded(); show("json"); });
  formTab.className = "seg-btn";
  jsonTab.className = "seg-btn";
  const file = el("input", { type: "file", class: "input", hidden: true, accept: "application/json,.json", "aria-label": "Load declaration file" });
  file.addEventListener("change", async () => {
    try { if (file.files?.[0]) { load(await file.files[0].text()); show("json"); } }
    catch (error) { message.className = "error"; message.textContent = error.message; }
  });
  json.append(editor, file, el("div", { class: "form-actions" },
    el("div", { class: "probe-actions" }, button("Import .json file", () => file.click()),
      button("Format JSON", () => { editor.value = JSON.stringify(JSON.parse(editor.value), null, 2); }))));
  let templateControls;
  if (templates.length) {
    const templateSelect = el("select", { class: "input decl-template-select", "aria-label": "Template preset" },
      templates.map((item) => {
        const label = installationLabel(item, item.version, true);
        return el("option", { value: item.id }, label ? `${name(item)} (${label})` : name(item));
      }));
    templateSelect.value = templates[0].id;
    templateControls = el("div", { class: "probe-actions" }, templateSelect, button("Load template", () => {
      const template = templates.find((item) => item.id === templateSelect.value);
      if (!template) throw new Error("Template is unavailable.");
      load(template.document); show("form");
    }));
  }
  const header = editorHeader({
    name: el("h2", { class: "editor-name" }, title),
    status: message,
    actions: [el("a", { class: "btn btn-sm", href: back }, "Cancel"), button(row ? "Save" : "Create", save, true)],
  });
  header.classList.add("provider-pane-header");
  builder.append(el("div", { class: "sub-head" },
    el("div", { class: "seg-group", "aria-label": "Declaration editor mode" }, formTab, jsonTab), templateControls),
  form, json);
  load(preview ?? row?.document ?? "{}");
  show(preview === undefined ? "form" : "json");
  if (preview !== undefined) {
    message.className = "success-note";
    message.textContent = "Version fetched. Preview JSON before saving.";
  }
  // Value-based: an untouched editor is clean, and switching tabs or typing the saved text back changes nothing.
  const tracker = createDirtyTracker(null, {
    isChanged: () => previewPending || editor.value !== savedText || (!form.hidden && state() !== loadedFields),
  });
  return { title, header, builder, isDirty: tracker.isDirty };
}
