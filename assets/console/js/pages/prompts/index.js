// Prompts: instruction documents that aliases add to the system prompt. Managed by default; linked ones read a file.

import { api } from "../../core/api.js";
import { libraryHash, libraryPage } from "../library-shared/index.js";

export const promptHash = (name) => libraryHash("prompts", name);

export async function renderPrompts(main, context) {
  return libraryPage(main, context, {
    kind: "prompts",
    title: "Prompts",
    subtitle: "Instructions that aliases add to the system prompt.",
    newLabel: "New prompt",
    singular: "prompt",
    emptyText: "No prompts yet.",
    put: api.putPrompt,
    tagKind: "prompt",
    remove: api.deletePrompt,
    namePlaceholder: "e.g. reviewer",
    contentPlaceholder: "# Instructions\n\nWrite the prompt here.",
    managedHint: "Stored by Kotoyose.",
    linkLabel: "Link an existing file instead",
    linkPlaceholder: "/path/to/prompt.md",
    linkHint: "Kotoyose reads this file on every turn and leaves it where it is. Leave empty to store the prompt in Kotoyose.",
    linkedLabel: "Linked file",
    linkedNoun: "file",
    linkedHint: "Saving the content writes to this file.",
    importHint: "Copies the file into Kotoyose and removes the link. The file is kept.",
  });
}
