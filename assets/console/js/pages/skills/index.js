import { api } from "../../core/api.js";
import { resourcePage, textField } from "../../components/resource-page.js";
export const skillHash = (name) => `#/skills/${encodeURIComponent(name)}`;
export async function renderSkills(main, context) {
  resourcePage(main, context, {
    key: "skills", title: "Skills", newLabel: "New skill", listTitle: "All skills", emptyText: "No skills yet.",
    subtitle: "Skill files (SKILL.md) that aliases can offer to the agent.",
    put: api.putSkill, remove: api.deleteSkill, fields: (value) => [textField("path", value.path, { path: true, required: true }), textField("description", value.description, { nullable: true })] });
}
