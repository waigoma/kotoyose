import { api } from "../api.js";
import { resourcePage, choiceField, textField, jsonField } from "../resource-editor.js";
export const mcpHash = (name) => `#/mcps/${encodeURIComponent(name)}`;
export async function renderMcps(main, context) {
  resourcePage(main, context, { key: "mcps", title: "MCPs", put: api.putMcp, remove: api.deleteMcp, defaults: { type: "stdio" }, fields: (value) => {
    const type = choiceField("type", value.type || "stdio", ["stdio", "http", "sse"]);
    const stdio = [textField("command", value.command), jsonField("args", value.args || []), jsonField("env", value.env || {})];
    const remote = [textField("url", value.url), jsonField("headers", value.headers || {})];
    for (const control of stdio) control.omit = () => type.read() !== "stdio";
    for (const control of remote) control.omit = () => type.read() === "stdio";
    const sync = () => [...stdio, ...remote].forEach((control) => { control.node.hidden = control.omit(); });
    type.node.addEventListener("change", sync);
    sync();
    return [type, ...stdio, ...remote];
  } });
}
