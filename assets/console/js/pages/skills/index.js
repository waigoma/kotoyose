// Skills: SKILL.md plus optional files (references/, scripts/, …) that aliases offer to the agent.
// Managed skills keep their file tree in Kotoyose; linked ones point at a directory (or a single SKILL.md).

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { bytesLabel } from "../../core/format.js";
import { confirmButton } from "../../components/confirm.js";
import { formSection, textInput } from "../../components/form.js";
import { libraryHash, libraryPage } from "../library-shared/index.js";
import { listRow } from "../../components/list.js";
import { errorLine, notice } from "../../components/states.js";

export const skillHash = (name) => libraryHash("skills", name);

const SKILL_MAIN = "SKILL.md";
const MAX_PATH_BYTES = 512;
const MAX_DEPTH = 8;

/**
 * Check a new file's relative path the way the server does: "/"-separated, no leading "/", no "." or ".." segments,
 * no "\\" or ":", no control characters or surrounding spaces, at most 8 levels and 512 bytes.
 * @returns {{ path: string } | { error: string }}
 */
export function validateSkillPath(raw, existing = []) {
  const path = String(raw ?? "");
  if (!path.trim()) return { error: "Enter a relative path, e.g. references/notes.md." };
  if (path !== path.trim()) return { error: "The path cannot start or end with spaces." };
  if (path.startsWith("/")) return { error: "Use a path relative to the skill, without a leading \"/\"." };
  if (/[\\:]/.test(path)) return { error: "The path cannot contain \"\\\" or \":\"." };
  // eslint-disable-next-line no-control-regex
  if (/[\u0000-\u001f\u007f]/.test(path)) return { error: "The path cannot contain control characters." };
  const segments = path.split("/");
  if (segments.some((segment) => segment === "" || segment === "." || segment === "..")) {
    return { error: "Each part of the path must be a name (no empty parts, \".\" or \"..\")." };
  }
  if (segments.length > MAX_DEPTH) return { error: `The path can be at most ${MAX_DEPTH} levels deep.` };
  if (new TextEncoder().encode(path).length > MAX_PATH_BYTES) return { error: `The path can be at most ${MAX_PATH_BYTES} bytes.` };
  if (path === SKILL_MAIN || existing.includes(path)) return { error: `${path} already exists.` };
  return { path };
}

/** SKILL.md first, then the other files by path. */
export function sortSkillFiles(files) {
  return [...files].sort((a, b) => (a.path === SKILL_MAIN ? -1 : b.path === SKILL_MAIN ? 1 : a.path.localeCompare(b.path)));
}

function filesSection({ entry, name, pane, reload, select, guard }) {
  const editable = entry.mode === "managed" || entry.target === "directory";
  const listed = entry.files?.length ? entry.files : [{ path: SKILL_MAIN, size: entry.content?.length ?? null }];
  const files = sortSkillFiles(listed);
  const status = errorLine();
  const rows = el("div", { class: "rows file-list" });
  const current = el("span", { class: "mono small" });

  const remove = confirmButton({
    label: "Delete file",
    confirmLabel: "Confirm delete",
    status,
    onConfirm: async () => {
      const blocked = guard();
      if (blocked) throw new Error(blocked);
      await api.deleteSkillFile(name, pane.path);
      await reload(SKILL_MAIN);
    },
  });

  const draw = () => {
    rows.replaceChildren(...files.map((file) => listRow({
      title: file.path,
      titleMono: true,
      meta: el("span", { class: "mono small muted" },
        file.binary ? "binary · " : "", file.size === null || file.size === undefined ? "" : bytesLabel(file.size)),
      selected: file.path === pane.path,
      onSelect: async () => {
        if (file.path === pane.path) return;
        status.textContent = "";
        try {
          await select(file.path);
          draw();
        } catch (error) {
          status.textContent = error.message;
        }
      },
    })));
    current.textContent = pane.path;
    remove.disabled = !editable || pane.path === SKILL_MAIN;
    remove.title = pane.path === SKILL_MAIN ? "SKILL.md cannot be deleted." : "";
  };
  draw();

  const newPath = textInput("", { "aria-label": "New file path", placeholder: "references/example.md", maxlength: MAX_PATH_BYTES });
  const add = el("button", { class: "btn btn-sm", type: "button" }, "Add file");
  const addFile = async () => {
    status.textContent = "";
    const checked = validateSkillPath(newPath.value, files.map((file) => file.path));
    if (checked.error) { status.textContent = checked.error; return; }
    const blocked = guard();
    if (blocked) { status.textContent = blocked; return; }
    add.disabled = true;
    try {
      await api.putSkillFile(name, checked.path, "");
      await reload(checked.path);
    } catch (error) {
      status.textContent = error.message;
      add.disabled = false;
    }
  };
  add.addEventListener("click", addFile);
  newPath.addEventListener("keydown", (event) => {
    // Enter would submit the surrounding detail form.
    if (event.key !== "Enter") return;
    event.preventDefault();
    addFile();
  });

  return formSection({
    title: "Files",
    actions: el("span", { class: "mono small muted" }, String(files.length)),
    fields: [
      entry.files_truncated ? notice("Only the first 256 files are listed; the directory has more.", { tone: "info" }) : null,
      el("div", { class: "file-box" }, rows,
        el("div", { class: "file-toolbar" },
          el("span", { class: "small muted" }, "Editing ", current),
          editable ? remove : null)),
      editable
        ? el("div", { class: "inline-form file-add" }, newPath, add)
        : el("p", { class: "hint" }, entry.target === "missing"
          ? "The linked path does not exist."
          : "This skill links a single SKILL.md. Link its directory, or import it, to add files."),
      status,
    ],
  });
}

export async function renderSkills(main, context) {
  return libraryPage(main, context, {
    kind: "skills",
    title: "Skills",
    subtitle: "SKILL.md and its files, offered to the agent by the aliases that use them.",
    newLabel: "New skill",
    singular: "skill",
    emptyText: "No skills yet.",
    put: api.putSkill,
    tagKind: "skill",
    remove: api.deleteSkill,
    mainPath: SKILL_MAIN,
    namePlaceholder: "e.g. git-conventions",
    contentPlaceholder: "---\nname: my-skill\ndescription: When to use this skill\n---\n\n# My skill\n",
    managedHint: "This becomes SKILL.md. Add references and other files after creating the skill.",
    linkLabel: "Link an existing skill instead",
    linkPlaceholder: "/path/to/skill-directory",
    linkHint: "A skill directory (with SKILL.md) or a SKILL.md file. Kotoyose reads it on every turn and leaves it where it is.",
    linkDirectories: true,
    linkedLabel: "Linked path",
    linkedNoun: "path",
    linkedHint: "Saving writes to the files at this path.",
    importHint: "Copies SKILL.md and its files into Kotoyose and removes the link. The originals are kept.",
    usageHint: "Aliases offer skills by index by default: the agent sees each skill's name, description and SKILL.md path, and reads the files when it needs them. An alias with skills_mode: inline adds SKILL.md to the prompt instead.",
    filesSection,
  });
}
