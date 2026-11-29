import { api } from "../api.js";
import { el } from "../dom.js";
import { pathField } from "../path-picker.js";
import { field, textInput } from "../library.js";
import { selectInput } from "../resource-editor.js";
export async function renderImports(main) {
  const source = selectInput("claude", ["claude", "codex"]);
  const path = textInput("", { required: true, "aria-label": "Path" });
  const result = el("p", { role: "status" });
  const submit = el("button", { class: "btn btn-primary", type: "submit" }, "Run Import");
  main.append(el("h1", { class: "page-title" }, "Imports"), el("form", { class: "card card-body form", onsubmit: async (event) => {
    event.preventDefault();
    if (submit.disabled) return;
    submit.disabled = true;
    try { const data = await api.runImport({ path: path.value.trim(), source_kind: source.value }); result.textContent = `Imported: ${data.imported}`; }
    catch (error) { result.textContent = error.message; }
    finally { submit.disabled = false; }
  } }, field("Source", source), pathField("Path", path), submit, result));
  try {
    const { children = [] } = await api.children();
    if (!main.isConnected) return;
    main.append(el("h2", {}, "Connected children"), ...children.filter((child) => child.connected).map((child) => {
      const status = el("p", { role: "status" });
      const button = el("button", { class: "btn btn-sm", type: "button", onclick: async () => {
        button.disabled = true;
        try { const data = await api.collectChildSessions(child.name, {}); status.textContent = JSON.stringify(data); }
        catch (error) { status.textContent = error.message; }
        finally { button.disabled = false; }
      } }, "Collect");
      return el("div", { class: "card card-body" }, child.name, button, status);
    }));
  } catch (error) { if (main.isConnected) main.append(el("p", { class: "error" }, error.message)); }
}
