import { api } from "../api.js";
import { resourcePage, textField } from "../resource-editor.js";
export const skillHash = (name) => `#/skills/${encodeURIComponent(name)}`;
export async function renderSkills(main, context) {
  resourcePage(main, context, { key: "skills", title: "skills", put: api.putSkill, remove: api.deleteSkill, fields: (value) => [textField("path", value.path, { path: true, required: true }), textField("description", value.description, { nullable: true })] });
}
