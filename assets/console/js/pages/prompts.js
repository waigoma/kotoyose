import { api } from "../api.js";
import { resourcePage, textField } from "../resource-editor.js";
export const promptHash = (name) => `#/prompts/${encodeURIComponent(name)}`;
export async function renderPrompts(main, context) {
  resourcePage(main, context, { key: "prompts", title: "prompts", put: api.putPrompt, remove: api.deletePrompt, fields: (value) => [textField("path", value.path, { path: true, required: true }), textField("description", value.description, { nullable: true })] });
}
