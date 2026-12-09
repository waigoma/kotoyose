import assert from "node:assert/strict";
import { pathToFileURL } from "node:url";
import { join } from "node:path";
import { test } from "node:test";
import { installFakeDom } from "./support/fake-dom.mjs";

installFakeDom();
globalThis.location = { hash: "#/providers" };
const load = (module) => import(pathToFileURL(join(process.argv[2] || "assets/console", "js", module)));
const { api } = await load("core/api.js");
const { el } = await load("core/dom.js");
const main = el("main");
document.body.append(main);
const button = (label, root = main) => {
  const result = root.all("button").find((item) => item.textContent === label);
  assert.ok(result, `Missing button: ${label}`);
  return result;
};
const hasClass = (node, name) => (node.className || "").split(/\s+/).includes(name);
const byClass = (root, name) => root.children.flatMap((child) => [
  ...(hasClass(child, name) ? [child] : []), ...byClass(child, name),
]);


const { readFileSync } = await import("node:fs");
const { declarationCatalogNotices, declarationRows, offeredDeclarations } = await load("pages/providers/declarations.js");
const { openDeclarationPane } = await load("pages/providers/declaration-editor.js");
const { confirmDiscardChanges, destroyPeek, isPeekDirty } = await load("components/peek.js");
const { isConfirmDialogOpen } = await load("components/confirm.js");
const openEditor = ({ row, templates, preview, onSave = () => {} } = {}) => openDeclarationPane(main, {
  row, templates, preview, name: (item) => item.display_name, back: "#/providers", onSave,
});
const showOffers = (catalog, onPreview = () => {}) => main.replaceChildren(...offeredDeclarations(catalog, {
  matches: () => true, onChange() {}, onPreview,
}));
const documentText = readFileSync("assets/provider-declarations/grok-build.json", "utf8");
const preset = { id: "grok-build", display_name: "<img src=x onerror=alert(1)>", publisher: "<script>bad</script>",
  version: "1.0.89", platforms: [{ platform: "linux-x64", max_capability: "mcp", version: "1.0.89" }], document: documentText };
let catalog = { bundled: [preset], declarations: [] };
const installed = [];
api.installBundledProviderDeclaration = async (id) => {
  installed.push(id);
  catalog = { bundled: [{ ...preset, installed: true, up_to_date: true }],
    declarations: [{ ...preset, document: documentText }] };
  return catalog;
};
showOffers(catalog);
assert.ok(main.textContent.includes(preset.display_name));
assert.ok(main.textContent.includes("linux-x64 · mcp"));
assert.equal(main.all("img").length, 0);
await button("Offer to children").fire("click");
assert.deepEqual(installed, ["grok-build"]);
assert.ok(main.textContent.includes("Offered"));
assert.equal(byClass(main, "row-title").filter((n) => n.textContent === preset.display_name).length, 1);
assert.equal(byClass(main, "decl-item").length, 1);
assert.equal(byClass(main, "card").length, 0);
const state = byClass(main, "state-chip")[0];
assert.equal(state.textContent, "Offered");
assert.equal(byClass(state, "positive").length, 1);
assert.equal(main.all("script").length, 0);
const edit = main.all("a").find((link) => link.textContent === "Edit");
assert.equal(edit.getAttribute("href"), "#/providers/custom/grok-build");
openEditor({ row: catalog.declarations[0] });
const editor = main.all("textarea").find((n) => n.getAttribute("aria-label") === "Declaration JSON");
assert.equal(editor.value, documentText);
assert.equal(byClass(main, "decl-builder")[0].hidden, false);
assert.equal(button("Form builder").getAttribute("aria-pressed"), "true");
assert.equal(byClass(main, "peek-panel").length, 1);
assert.ok(byClass(byClass(main, "peek-panel")[0], "decl-builder").length);
await button("Form builder").fire("click");
await button("Preview JSON").fire("click");
assert.deepEqual(JSON.parse(editor.value).acp, JSON.parse(documentText).acp);
main.replaceChildren();
openEditor({ templates: [preset] });
assert.equal(main.all("h2")[0].textContent, "New custom provider");
assert.equal(main.all("a").find((link) => link.textContent === "Cancel").getAttribute("href"), "#/providers");
await button("JSON editor").fire("click");
assert.equal(button("JSON editor").getAttribute("aria-pressed"), "true");
assert.equal(button("Form builder").getAttribute("aria-pressed"), "false");
const emptyJsonEditor = main.all("textarea").find((n) => n.getAttribute("aria-label") === "Declaration JSON");
assert.equal(emptyJsonEditor.parent.hidden, false);
await button("Form builder").fire("click");
const input = (name, root = main) => [...root.all("input"), ...root.all("select"), ...root.all("textarea")]
  .find((n) => n.getAttribute("name") === name);
assert.equal(input("print_argv").parentNode.hidden, true);
input("driver").value = "cli.print";
await input("driver").fire("change");
assert.equal(input("print_argv").parentNode.hidden, false);
input("driver").value = "cli.acp";
await input("driver").fire("change");
assert.equal(input("print_argv").parentNode.hidden, true);
assert.equal(input("member").parentNode.hidden, true);
input("format").value = "tar.gz";
await input("format").fire("change");
assert.equal(input("member").parentNode.hidden, false);
input("format").value = "raw";
await input("format").fire("change");
assert.equal(input("member").parentNode.hidden, true);
for (const node of [...main.all("input"), ...main.all("select"), ...main.all("textarea")]) {
  assert.ok(hasClass(node, "input"));
  if (node.getAttribute("type") === "file") { assert.equal(node.hidden, true); continue; }
  if (node.tag === "textarea") assert.ok(hasClass(node, "input-mono") && hasClass(node, "textarea"));
}
await test("declaration editor lays its fields out as property rows", async () => {
  const builder = byClass(main, "decl-builder")[0];
  assert.ok(byClass(builder, "prop-rows").length);
  assert.equal(byClass(builder, "form-grid").length, 0);
  const labels = byClass(builder, "prop-label");
  for (const label of ["Driver", "Platform"]) assert.ok(labels.some((node) => node.textContent === label));
  const member = labels.find((node) => node.textContent === "Archive member (tar.gz / zip)");
  assert.equal(member.hidden, true);
  input("format").value = "tar.gz";
  await input("format").fire("change");
  assert.equal(member.hidden, false);
  input("format").value = "raw";
  await input("format").fire("change");
});
assert.equal(main.all("fieldset").length, 0);
input("id").value = "example-cli";
input("display_name").value = "<b>Example</b>";
input("publisher").value = "Example";
input("version").value = "1.0.0";
input("binary").value = "example-cli";
input("urls").value = "https://example.com/cli";
input("sha256").value = "ab".repeat(32);
await button("Preview JSON").fire("click");
const jsonEditor = main.all("textarea").find((n) => n.getAttribute("aria-label") === "Declaration JSON");
const generated = JSON.parse(jsonEditor.value);
assert.deepEqual(generated.network.download_hosts, ["example.com"]);
assert.equal(generated.schema, "kotoyose.provider-data/1");
assert.equal(generated.identity.id, "example-cli");
assert.equal(generated.platforms[Object.keys(generated.platforms)[0]].install.binary, "example-cli");
const uploads = [];
api.uploadProviderDeclaration = async (bytes) => { uploads.push(bytes); return { bundled: [preset], declarations: [] }; };
const valid = jsonEditor.value;
jsonEditor.value = "{";
await button("Create").fire("click");
assert.equal(uploads.length, 0);
assert.equal(jsonEditor.value, "{");
assert.ok(byClass(main, "error").length);
jsonEditor.value = valid;
api.uploadProviderDeclaration = async () => { throw new Error("unsupported declaration login flow"); };
await button("Create").fire("click");
assert.ok(main.textContent.includes("unsupported declaration login flow"));
assert.equal(jsonEditor.value, valid);
api.uploadProviderDeclaration = async (bytes) => { uploads.push(bytes); return { bundled: [preset], declarations: [] }; };
await button("Format JSON").fire("click");
await button("Create").fire("click");
assert.equal(uploads.length, 1);
assert.deepEqual(JSON.parse(new TextDecoder().decode(uploads[0])), generated);
const grok = { ...preset, display_name: "Grok Build", installed: true, up_to_date: true };
const offeredGrok = declarationRows({ bundled: [grok], declarations: [grok] });
assert.equal(byClass(offeredGrok, "row-title").filter((n) => n.textContent === "Grok Build").length, 1);
assert.equal(byClass(offeredGrok, "state-chip")[0].textContent, "Offered");
assert.equal(byClass(offeredGrok, "positive").length, 1);
const removed = [];
const standalone = declarationRows({ bundled: [{ ...preset, installed: true, up_to_date: false }],
  declarations: [{ ...preset }, { id: "custom", display_name: "Custom", document: documentText },
    { id: "broken", status: "invalid", reason: "<script>invalid</script>", filename: "broken.json" }] },
  { onRemove: (id) => removed.push(id), onOffer() {} });
assert.ok(hasClass(standalone, "candidate-list"));
assert.equal(byClass(standalone, "decl-item").length, 3);
assert.equal(byClass(standalone, "card").length, 0);
assert.equal(byClass(standalone, "warning").length, 1);
assert.ok(standalone.textContent.includes("Update available"));
assert.ok(standalone.textContent.includes("Invalid: <script>invalid</script>"));
const invalidRow = byClass(standalone, "decl-item")[2];
const removeButton = button("Stop offering", invalidRow);
await removeButton.fire("click");
assert.deepEqual(removed, [], "first click only arms the confirmation");
await button("Confirm stop offering", invalidRow).fire("click");
assert.deepEqual(removed, ["broken.json"]);
assert.equal(standalone.all("script").length, 0);

assert.equal(main.all("b").length, 0);
// Preset selection must retain archive layouts and operation/ACP arguments.
const archivePreset = (id, directory) => {
  const doc = JSON.parse(documentText);
  doc.identity.id = doc.identity.profile_id = id;
  doc.acp = { argv: ["acp"], placeholders: [] };
  doc.operations.login.argv = ["-p", "/usage", "--output-format", "json"];
  doc.operations.status.argv = ["status", "--format", "json"];
  doc.platforms = { "linux-x64": structuredClone(Object.values(doc.platforms)[0]) };
  const pin = doc.platforms["linux-x64"].install;
  pin.format = "tar.gz";
  delete pin.member;
  if (directory) { pin.directory = "cursor"; pin.entrypoint = "bin/cursor"; }
  else pin.member = "agy";
  return { ...preset, id, display_name: id, document: JSON.stringify(doc) };
};
const agy = archivePreset("agy-cli", false);
const cursor = archivePreset("cursor-cli", true);
const multiple = { bundled: [preset, agy, cursor], declarations: [preset, cursor,
  { ...agy, id: "custom-cli", display_name: "Custom CLI" }, { id: "invalid", status: "invalid" }] };
showOffers(multiple);
openEditor({ templates: multiple.bundled });
assert.equal(byClass(main, "decl-item").length, 5);
assert.equal(main.all("button").filter((n) => n.textContent === "Bump version").length, 4);
const pinnedRow = byClass(main, "decl-item")[2];
assert.ok(button("Bump version", byClass(pinnedRow, "candidate-actions")[0]));
assert.equal(byClass(pinnedRow, "decl-bump")[0].parentNode, byClass(pinnedRow, "decl-main")[0]);
for (const name of [preset.display_name, agy.display_name, cursor.display_name])
  assert.equal(byClass(main, "row-title").filter((n) => n.textContent === name).length, 1);
const selector = byClass(main, "decl-template-select")[0];
assert.deepEqual(selector.children.map((n) => n.value), ["grok-build", "agy-cli", "cursor-cli"]);
for (const template of [cursor, agy]) {
  selector.value = template.id;
  await button("Load template").fire("click");
  const directory = template.id === "cursor-cli";
  assert.equal(input("archive_layout").value, directory ? "directory" : "member");
  assert.equal(input("directory").parentNode.hidden, !directory);
  assert.equal(input("member").parentNode.hidden, directory);
  await button("Preview JSON").fire("click");
  const result = JSON.parse(main.all("textarea").find((n) => n.getAttribute("aria-label") === "Declaration JSON").value);
  const original = JSON.parse(template.document);
  assert.deepEqual(result.platforms, original.platforms);
  assert.deepEqual(result.acp, original.acp);
  assert.deepEqual(result.operations.login.argv, original.operations.login.argv);
  assert.deepEqual(result.operations.status.argv, original.operations.status.argv);
}
await button("Form builder").fire("click");
input("archive_layout").value = "directory";
await input("archive_layout").fire("change");
assert.equal(input("member").parentNode.hidden, true);
input("format").value = "raw";
await input("format").fire("change");
assert.equal(input("directory").parentNode.hidden, true);
assert.equal(input("archive_layout").parentNode.hidden, true);
input("acp_argv").value = "acp --model {model}";
await button("Preview JSON").fire("click");
const currentEditor = () => main.all("textarea").find((n) => n.getAttribute("aria-label") === "Declaration JSON");
assert.deepEqual(JSON.parse(currentEditor().value).acp, { argv: ["acp", "--model", "{model}"], placeholders: ["model"] });
assert.equal("member" in JSON.parse(currentEditor().value).platforms["linux-x64"].install, false);

// ZIP directory bundles preserve entrypoint arguments and Windows approval argv.
selector.value = cursor.id;
await button("Load template").fire("click");
assert.deepEqual(input("format").children.map((n) => n.value), ["raw", "tar.gz", "zip"]);
input("platform").value = "windows-x64";
input("format").value = "zip";
await input("format").fire("change");
assert.equal(input("entrypoint_args").parentNode.hidden, false);
input("entrypoint").value = "node.exe";
input("entrypoint_args").value = "index.js, --flag value\nlast";
await button("Preview JSON").fire("click");
const zip = JSON.parse(currentEditor().value);
assert.deepEqual(zip.platforms["windows-x64"].install, {
  ...JSON.parse(cursor.document).platforms["linux-x64"].install,
  format: "zip", entrypoint: "node.exe", entrypoint_args: ["index.js", "--flag", "value", "last"],
});
assert.deepEqual(zip.acp.unrestricted_argv, ["acp"]);
await button("Form builder").fire("click");
assert.equal(input("entrypoint_args").value, "index.js, --flag, value, last");
await button("Preview JSON").fire("click");
assert.deepEqual(JSON.parse(currentEditor().value), zip);
zip.acp.unrestricted_argv = ["acp", "--custom"];
currentEditor().value = JSON.stringify(zip);
await button("Form builder").fire("click");
input("entrypoint_args").value = "  ";
input("acp_argv").value = "acp --model {model}";
await button("Preview JSON").fire("click");
assert.equal("entrypoint_args" in JSON.parse(currentEditor().value).platforms["windows-x64"].install, false);
assert.deepEqual(JSON.parse(currentEditor().value).acp.unrestricted_argv, ["acp", "--custom"]);
await button("Form builder").fire("click");
input("entrypoint_args").value = "index.js";
input("archive_layout").value = "member";
await input("archive_layout").fire("change");
assert.equal(input("entrypoint_args").parentNode.hidden, true);
await button("Preview JSON").fire("click");
assert.equal("entrypoint_args" in JSON.parse(currentEditor().value).platforms["windows-x64"].install, false);

// Bump preview/update, pending state, and recoverable inline failure.
const bumped = JSON.parse(cursor.document);
bumped.platforms["linux-x64"].install.version = "2.0.0";
const bumpedText = JSON.stringify(bumped);
const bumps = [];
let resolveBump;
api.bumpProviderDeclarationVersion = (id, payload) => {
  bumps.push({ id, payload });
  return new Promise((resolve) => { resolveBump = resolve; });
};
showOffers(multiple, (id, preview) => {
  assert.equal(id, cursor.id);
  openEditor({ row: cursor, preview });
});
const cursorRow = byClass(main, "decl-item")[2];
await button("Bump version", cursorRow).fire("click");
const drawer = byClass(cursorRow, "decl-bump")[0];
assert.equal(drawer.hidden, false);
const versionInput = drawer.all("input")[0];
assert.equal(versionInput.value, cursor.version);
versionInput.value = "2.0.0";
const pending = button("Fetch & preview JSON", drawer).fire("click");
assert.equal(button("Fetch & update", drawer).disabled, true);
assert.ok(drawer.textContent.includes("Fetching artifacts & computing SHA-256…"));
resolveBump({ document: bumpedText });
await pending;
assert.deepEqual(bumps[0], { id: "cursor-cli", payload: { version: "2.0.0", apply: false } });
assert.equal(currentEditor().value, bumpedText);
assert.equal(button("JSON editor").getAttribute("aria-pressed"), "true");
assert.ok(main.textContent.includes("Version fetched."));
api.bumpProviderDeclarationVersion = async () => { throw new Error("artifact unavailable"); };
await button("Fetch & update", drawer).fire("click");
assert.equal(drawer.hidden, false);
assert.ok(byClass(drawer, "error")[0].textContent.includes("artifact unavailable"));
assert.equal(button("Fetch & update", drawer).disabled, false);
api.bumpProviderDeclarationVersion = async (id, payload) => {
  bumps.push({ id, payload });
  return { catalog: { bundled: [], declarations: [{ ...cursor, version: "2.0.0" }] } };
};
await button("Fetch & update", drawer).fire("click");
assert.deepEqual(bumps[1], { id: "cursor-cli", payload: { version: "2.0.0", apply: true } });
assert.equal(byClass(main, "decl-item").length, 1);
assert.ok(main.textContent.includes("v2.0.0"));
assert.ok(main.textContent.includes("Provider version updated and offered to children."));
const offeredRow = byClass(main, "decl-item")[0];
assert.equal(byClass(offeredRow, "state-chip")[0].textContent, "Offered");
assert.ok(offeredRow.textContent.includes("v2.0.0"), "the offering row shows the updated version");

for (const id of ["claude-cli", "codex-cli"]) {
  const doc = JSON.parse(readFileSync(`assets/provider-declarations/${id}.json`, "utf8"));
  const row = { id, display_name: doc.identity.display_name, document: JSON.stringify(doc) };
  main.replaceChildren();
  openEditor({ row });
  await button("Form builder").fire("click");
  assert.ok(input("login").all("option").some((option) => option.value === "auth login --claudeai"));
  assert.ok(input("status").all("option").some((option) => option.value === "auth status --json"));
  assert.equal(main.all("button").some((node) => node.textContent === "Bump version"), false);
  for (const [driver, block, unused] of [["cli.acp", "acp", "print"], ["cli.print", "print", "acp"]]) {
    input("driver").value = driver;
    await button("Preview JSON").fire("click");
    const intermediate = JSON.parse(currentEditor().value);
    assert.ok(intermediate[block]);
    assert.equal(unused in intermediate, false);
    await button("Form builder").fire("click");
  }
  input("driver").value = doc.driver.id;
  await button("Preview JSON").fire("click");
  const result = JSON.parse(currentEditor().value);
  assert.equal(result.driver.id, doc.driver.id);
  assert.equal("acp" in result, false);
  assert.equal("print" in result, false);
  assert.deepEqual(result.platforms, doc.platforms);
  assert.deepEqual(result.operations.login.argv, doc.operations.login.argv);
  assert.deepEqual(result.operations.status.argv, doc.operations.status.argv);
}
const bundled = ["claude-cli", "codex-cli", "agy-cli", "cursor-cli", "grok-build"].map((id) => {
  const document = readFileSync(`assets/provider-declarations/${id}.json`, "utf8");
  const doc = JSON.parse(document);
  const official_installers = Object.entries(doc.platforms).map(([platform, { official_installer: installer }]) => ({
    platform, binary_paths: installer.binary_paths,
    command: installer.shell === "bash" ? `curl -fsSL '${installer.url}' | bash`
      : `powershell -ExecutionPolicy ByPass -c "irm '${installer.url}' | iex"`,
  }));
  return { id, display_name: doc.identity.display_name, document, official_installers,
    version: Object.values(doc.platforms)[0].install?.version || "official" };
});
const grokTemplate = bundled.find((row) => row.id === "grok-build");
const hybrid = { ...grokTemplate, artifacts: [{ url: "https://example.com/grok", sha256: "cd".repeat(32) }] };
const pinnedOnly = { ...preset, id: "pinned-only", display_name: "Pinned only" };
showOffers({ bundled: [...bundled, pinnedOnly], declarations: [hybrid] });
openEditor({ templates: [...bundled, pinnedOnly] });
assert.equal(byClass(main, "decl-details").length, 5);
for (const row of byClass(main, "decl-item").slice(0, bundled.length)) {
  const actions = byClass(row, "candidate-actions")[0];
  assert.equal(actions.all("button").some((node) => node.textContent.startsWith("Bump ")), false);
}
const hybridRow = byClass(main, "decl-item")[bundled.indexOf(grokTemplate)];
const hybridDetails = byClass(hybridRow, "decl-details")[0];
assert.equal(hybridDetails.getAttribute("open"), null);
const hybridDrawer = byClass(hybridDetails, "decl-bump")[0];
assert.equal(hybridDrawer.hidden, true);
await button("Bump pinned version", hybridDetails).fire("click");
assert.equal(hybridDrawer.hidden, false);
assert.equal(main.all("button").filter((node) => node.textContent === "Bump pinned version").length, 1);
const officialPlatformPreset = { ...preset, platforms: [{ ...preset.platforms[0], has_official: true }] };
const officialPlatformRow = declarationRows({ bundled: [officialPlatformPreset], declarations: [preset] }, { onBump() {} });
assert.equal(officialPlatformRow.all("button").some((node) => node.textContent === "Bump version"), false);
assert.ok(button("Bump pinned version", byClass(officialPlatformRow, "decl-details")[0]));
const templateOptions = byClass(main, "decl-template-select")[0];
const preview = (root) => byClass(root, "mono").find((node) => node.getAttribute("aria-label") === "Installer command preview");
const platformForm = (key) => byClass(main, "probe-box").find((row) => input("platform", row)?.value === key);
for (const [index, template] of bundled.entries()) {
  const detail = byClass(main, "decl-details")[index];
  const label = template.version === "official" ? "Official" : `Official · Pinned v${template.version}`;
  assert.ok(byClass(main, "decl-item")[index].textContent.includes(label));
  assert.equal(templateOptions.children[index].textContent, `${template.display_name} (${label.toLowerCase()})`);
  assert.ok(detail.textContent.includes("Official installers"));
  assert.equal(detail.all("h4").some((heading) => heading.textContent === "Artifacts"), template.id === "grok-build");

  const original = JSON.parse(template.document);
  templateOptions.value = template.id;
  await button("Load template").fire("click");
  await button("JSON editor").fire("click");
  await button("Form builder").fire("click");
  for (const { platform, command, binary_paths } of template.official_installers) {
    assert.ok(detail.textContent.includes(command));
    assert.ok(detail.textContent.includes(binary_paths.join(", ")));
    const row = platformForm(platform);
    const { official_installer: installer, install } = original.platforms[platform];
    assert.equal(input("official_shell", row).value, installer.shell);
    assert.equal(input("official_url", row).value, installer.url);
    assert.equal(input("official_binary_name", row).value, installer.binary_name);
    assert.equal(input("official_binary_paths", row).value, installer.binary_paths.join("\n"));
    assert.equal(input("official_update", row).value, installer.update_argv ? "update" : "reinstall");
    assert.equal(preview(row).textContent, command);
    assert.equal(byClass(row, "decl-pinned")[0].getAttribute("open") !== null, Boolean(install));
  }
  await button("Preview JSON").fire("click");
  assert.deepEqual(JSON.parse(currentEditor().value).platforms, original.platforms, template.id);
}
assert.ok(byClass(main, "decl-item").at(-1).textContent.includes("v1.0.89"));
assert.equal(templateOptions.children.at(-1).textContent, "Pinned only (v1.0.89)");

for (const id of ["codex-cli", "grok-build"]) {
  const template = bundled.find((row) => row.id === id);
  templateOptions.value = id;
  await button("Load template").fire("click");
  const row = platformForm("windows-x64");
  const { update_argv, ...installer } = JSON.parse(template.document).platforms["windows-x64"].official_installer;
  const url = `${installer.url}?channel=stable`;
  input("official_url", row).value = url;
  await input("official_url", row).fire("input");
  assert.equal(preview(row).textContent, `powershell -ExecutionPolicy ByPass -c "irm '${url}' | iex"`);
  const path = "%LOCALAPPDATA%/Example/bin/example.exe";
  input("official_binary_paths", row).value = `  ${path}\n\n${installer.binary_paths.join("\n")}`;
  input("official_update", row).value = update_argv ? "reinstall" : "update";
  await button("Preview JSON").fire("click");
  assert.deepEqual(JSON.parse(currentEditor().value).platforms["windows-x64"].official_installer, {
    ...installer, url, binary_paths: [path, ...installer.binary_paths],
    ...(update_argv ? {} : { update_argv: ["update"] }),
  });
}

main.replaceChildren();
openEditor();
assert.equal(input("official_shell").value, "bash");
assert.equal(byClass(main, "decl-pinned")[0].getAttribute("open"), null);
input("platform").value = "windows-x64";
await input("platform").fire("change");
assert.equal(input("official_shell").value, "powershell");
input("official_shell").value = "";
await input("official_shell").fire("change");
assert.equal(preview(main).parentNode.hidden, true);
input("platform").value = "darwin-arm64";
await input("platform").fire("change");
assert.equal(input("official_shell").value, "");
input("official_shell").value = "bash";
input("official_url").value = "https://installer.example.com/install.sh";
await input("official_shell").fire("change");
assert.equal(preview(main).parentNode.hidden, false);
assert.equal(preview(main).textContent, "curl -fsSL 'https://installer.example.com/install.sh' | bash");
input("id").value = "official-only";
input("display_name").value = "Official only";
input("publisher").value = "Example";
input("official_binary_name").value = "example";
input("official_binary_paths").value = "$HOME/.local/bin/example";
await button("Preview JSON").fire("click");
const officialOnly = JSON.parse(currentEditor().value);
assert.deepEqual(officialOnly.platforms["darwin-arm64"], {
  max_capability: "read",
  official_installer: {
    shell: "bash", url: "https://installer.example.com/install.sh", binary_name: "example",
    binary_paths: ["$HOME/.local/bin/example"], version_argv: ["--version"],
  },
});
assert.deepEqual(officialOnly.network.download_hosts, ["installer.example.com"]);
await button("Create").fire("click");
assert.equal(uploads.length, 2);
assert.deepEqual(JSON.parse(new TextDecoder().decode(uploads.at(-1))), officialOnly);
await button("Form builder").fire("click");
input("version").value = "1.0.0";
input("binary").value = "example";
input("sha256").value = "ab".repeat(32);
input("urls").value = "https://downloads.example.com/example";
input("download_hosts").value = "";
await button("Preview JSON").fire("click");
assert.deepEqual(JSON.parse(currentEditor().value).network.download_hosts, ["installer.example.com", "downloads.example.com"]);
await button("Form builder").fire("click");
input("official_shell").value = "";
await input("official_shell").fire("change");
input("download_hosts").value = "";
await button("Preview JSON").fire("click");
const pinnedResult = JSON.parse(currentEditor().value);
assert.equal("official_installer" in pinnedResult.platforms["darwin-arm64"], false);
assert.deepEqual(pinnedResult.network.download_hosts, ["downloads.example.com"]);
await button("Form builder").fire("click");
assert.equal(input("official_shell").value, "");
assert.equal(byClass(main, "decl-pinned")[0].getAttribute("open"), "");
const [warnings] = declarationCatalogNotices({ startup_warnings: ["Entry skipped", "Auth directory advisory"] });
assert.equal(warnings.all("h3")[0].textContent, "Configuration warnings");
assert.deepEqual(warnings.all("li").map((node) => node.textContent), ["Entry skipped", "Auth directory advisory"]);
assert.match(warnings.textContent, /Review skipped entries and configuration advisories/);

// The routed editor is a peek: an untouched editor leaves quietly, edits and an unsaved bump preview ask first.
{
  const doc = JSON.parse(readFileSync("assets/provider-declarations/claude-cli.json", "utf8"));
  const row = { id: "claude-cli", display_name: doc.identity.display_name, document: JSON.stringify(doc) };
  const uploaded = [];
  api.uploadProviderDeclaration = async (bytes) => { uploaded.push(bytes); return { bundled: [], declarations: [] }; };
  const nameInput = () => main.all("input").find((node) => node.getAttribute("name") === "display_name");
  main.replaceChildren();
  openEditor({ row });
  assert.equal(isPeekDirty(), false);
  await button("JSON editor").fire("click");
  await button("Form builder").fire("click");
  assert.equal(isPeekDirty(), false, "switching tabs without edits is not a change");

  nameInput().value = "Edited name";
  assert.equal(isPeekDirty(), true);
  const pending = confirmDiscardChanges();
  assert.equal(isConfirmDialogOpen(), true, "leaving with edits asks before discarding");
  await button("Keep editing", document.body).fire("click");
  assert.equal(await pending, false);
  assert.equal(isPeekDirty(), true);

  nameInput().value = doc.identity.display_name;
  assert.equal(isPeekDirty(), false, "typing the saved value back is clean again");

  nameInput().value = "Edited name";
  await button("Save", main).fire("click");
  assert.equal(uploaded.length, 1);
  assert.equal(isPeekDirty(), false, "a successful save is not asked about");
  assert.equal(await confirmDiscardChanges(), true);
  assert.equal(isConfirmDialogOpen(), false);

  main.replaceChildren();
  openEditor({ row, preview: JSON.stringify({ ...doc, identity: { ...doc.identity, display_name: "Preview" } }) });
  assert.equal(isPeekDirty(), true, "a fetched bump preview counts as unsaved");
  destroyPeek();
  main.replaceChildren();
  openEditor({ row });
  assert.equal(isPeekDirty(), false);
  destroyPeek();
}

console.log("Console provider declarations tests passed");
