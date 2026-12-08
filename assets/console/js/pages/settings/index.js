import { renderEndpoint } from "../endpoint/index.js";
import { renderLimits } from "../limits/index.js";
import { renderMachine } from "../machine/index.js";
import { renderSecrets } from "../secrets/index.js";
import { renderUpdates } from "../updates/index.js";

export const SETTINGS_SECTIONS = [
  { key: "general", label: "General", render: renderMachine },
  { key: "updates", label: "Updates", render: renderUpdates },
  { key: "endpoint", label: "Endpoint", render: renderEndpoint },
  { key: "secrets", label: "Secrets", render: renderSecrets },
  { key: "limits", label: "Limits", render: renderLimits },
];

export function settingsSection(key) {
  return SETTINGS_SECTIONS.find((section) => section.key === key) ?? SETTINGS_SECTIONS[0];
}

export function renderSettings(main, { rest, ...context }) {
  const section = settingsSection(rest[0]);
  return section.render(main, { ...context, title: section.label, rest: rest.slice(1) });
}
