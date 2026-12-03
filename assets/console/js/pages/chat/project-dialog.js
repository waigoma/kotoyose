import { selectInput } from "../../components/form.js";
import { modelChoices, modelEffortInput } from "../../components/model-label.js";
import { allowedPresets } from "./selection/selection-model.js";
import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { folderPicker } from "./folder-picker.js";

function dialog(title, trigger, content) {
  const node = el("dialog", { class: "chat-project-dialog", "aria-label": title },
    el("h2", { class: "card-title" }, title), content);
  function close() {
    node.remove();
    if (trigger?.isConnected) trigger.focus();
  }
  node.addEventListener("cancel", (event) => { event.preventDefault(); close(); });
  return {
    close,
    open(root) {
      root.append(node);
      if (node.showModal) node.showModal();
      else node.setAttribute("open", "");
    },
  };
}

function projectSelect(label, entries, value, emptyLabel = "Default") {
  const select = el("select", { class: "input", "aria-label": label },
    el("option", { value: "" }, emptyLabel),
    entries.map(({ name, label }) => el("option", { value: name }, label || name)));
  select.value = value ?? "";
  return select;
}

export function openProjectDialog(root, { catalog, project, trigger, onSave }) {
  const name = el("input", { class: "input", "aria-label": "Name", required: true, readOnly: !!project, value: project?.name });
  const label = el("input", { class: "input", "aria-label": "Label", value: project?.label });
  const place = projectSelect("Place", catalog.places ?? [], project?.place ?? catalog.places?.[0]?.name, "Choose a place");
  place.required = true;
  const folder = el("input", { class: "input", "aria-label": "Folder", required: true, value: project?.folder });
  const model = selectInput(project?.model ?? "", [{ value: "", label: "Default" }, ...modelChoices(catalog)],
    { "aria-label": "Default model" });
  const effort = modelEffortInput(catalog, model, project?.effort);
  const toolset = projectSelect("Default toolset", catalog.toolsets ?? [], project?.toolset);
  const approval = projectSelect("Default approval", allowedPresets(catalog)
    .map(({ id, label }) => ({ name: id, label })), project?.approval);
  const status = el("p", { class: "hint", role: "status" });
  const picker = el("div", { class: "stack", hidden: true });
  const browse = el("button", { class: "btn btn-sm", type: "button", "aria-expanded": "false" }, "Choose folder…");
  const save = el("button", { class: "btn btn-primary", type: "submit" }, "Save project");
  const cancel = el("button", { class: "btn", type: "button", onclick: () => panel.close() }, "Close");

  let revision = 0;
  async function checkFolder() {
    const current = ++revision;
    status.textContent = "";
    if (!place.value || !folder.value.trim()) return;
    try {
      await api.placeFolders(place.value, folder.value.trim());
    } catch (err) {
      if (current === revision && !save.disabled) {
        status.textContent = err.status === 404 ? "Folder will be created" : err.message;
      }
    }
  }

  function closePicker() {
    picker.hidden = true;
    picker.replaceChildren();
    browse.setAttribute("aria-expanded", "false");
  }
  browse.addEventListener("click", () => {
    if (!picker.hidden) return closePicker();
    const result = folderPicker({ selection: { place: place.value, folder: folder.value }, catalog }, (_, path) => {
      folder.value = path ?? "";
      closePicker();
      browse.focus();
      void checkFolder();
    });
    picker.replaceChildren(...result.content.filter(Boolean));
    picker.hidden = false;
    browse.setAttribute("aria-expanded", "true");
    result.initialFocus.focus();
  });
  place.addEventListener("change", () => {
    folder.value = "";
    closePicker();
    void checkFolder();
  });
  folder.addEventListener("change", checkFolder);

  async function submit(event) {
    event.preventDefault();
    if (save.disabled || !name.value.trim() || !place.value || !folder.value.trim()) return;
    ++revision;
    save.disabled = true;
    status.textContent = "";
    try {
      const result = await api.putProject(name.value.trim(), {
        label: label.value.trim() || name.value.trim(), place: place.value, folder: folder.value.trim(),
        model: model.value || null, effort: effort.value || null, toolset: toolset.value || null, approval: approval.value || null,
        pinned: project?.pinned ?? false, position: project?.position ?? 0,
      });
      onSave(result.project);
      status.textContent = result.created ? `Folder created: ${result.project.folder}` : "Project saved";
      for (const field of [name, label, place, folder, model, effort, toolset, approval, browse]) field.disabled = true;
      closePicker();
      cancel.focus();
    } catch (err) {
      status.textContent = err.message;
      save.disabled = false;
    }
  }

  const field = (title, control) => el("label", {}, title, control);
  const form = el("form", { class: "stack chat-project-form", onsubmit: submit },
    field("Name", name), field("Label", label), field("Place", place),
    field("Folder", folder), browse, picker,
    field("Default model", model), field("Effort", effort), field("Default toolset", toolset), field("Default approval", approval),
    status, el("div", { class: "inline-form" }, save, cancel));
  const panel = dialog(project ? "Edit project" : "New project", trigger, form);
  panel.open(root);
  return panel.close;
}

export function openMoveProjectDialog(root, { projects, project, onMove }) {
  const select = projectSelect("Project", projects, project, "No project");
  const move = el("button", { class: "btn btn-primary", type: "button", onclick: async () => {
    move.disabled = true;
    status.textContent = "";
    try {
      if (await onMove(select.value || null)) panel.close();
    } catch (err) {
      status.textContent = err.message;
    } finally {
      move.disabled = false;
    }
  } }, "Move");
  const status = el("p", { class: "hint", role: "status" });
  const cancel = el("button", { class: "btn", type: "button", onclick: () => panel.close() }, "Cancel");
  const panel = dialog("Move to project", document.activeElement,
    el("div", { class: "stack chat-project-move" }, el("label", {}, "Project", select), status,
      el("div", { class: "inline-form" }, move, cancel)));
  panel.open(root);
  return panel.close;
}
