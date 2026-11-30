import { api } from "../../core/api.js";
import { resourcePage, textField } from "../../components/resource-page.js";
export const promptHash = (name) => `#/prompts/${encodeURIComponent(name)}`;
export async function renderPrompts(main, context) {
  resourcePage(main, context, {
    key: "prompts", title: "Prompts", newLabel: "New prompt", listTitle: "All prompts", emptyText: "No prompts yet.",
    subtitle: "Instruction files that aliases add to the system prompt.",
    put: api.putPrompt, remove: api.deletePrompt, fields: (value) => [textField("path", value.path, { path: true, required: true }), textField("description", value.description, { nullable: true })] });
}
