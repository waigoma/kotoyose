// Model choices and connection controls shared by the alias form.

import { el } from "../../core/dom.js";
import { effortStepsFor } from "../../core/model-catalog.js";
import { textInput } from "../../components/form.js";
import { modelLabel, providerLabel } from "../../components/model-label.js";
import { pickerButton } from "../../components/settings-parts.js";

const OTHER_MODEL = { value: "__other__", label: "Other…" };

function catalogChoices(catalog) {
  return (catalog?.models ?? []).map((entry) => {
    const connections = [...new Set(entry.connection_options ?? entry.connections?.map(({ name }) => name))];
    return {
      value: entry.model_ref,
      label: modelLabel(entry),
      group: providerLabel(entry.provider ?? entry.model_ref.split("/")[0]),
      model: entry.model ?? entry.model_ref.slice(entry.model_ref.indexOf("/") + 1),
      connections,
      preferred: entry.connections?.[0]?.name ?? connections[0],
    };
  });
}

function modelPicker(value, options, onChange) {
  return pickerButton({
    label: "Model", value, options, onChange,
    render: ({ label, group, detail = group }) => [
      label, detail ? el("small", { class: "picker-button-detail" }, detail) : null,
    ],
  });
}

/** Pick a composable model reference or combo, leaving connection resolution to Models. */
export function composeModelField(initial, catalog, onChange) {
  const options = [
    ...catalogChoices(catalog),
    ...(catalog?.combos ?? []).map(({ name }) => ({ value: name, label: name, group: "Combos", detail: "Combo" })),
  ];
  const node = modelPicker(initial ?? options[0]?.value ?? "", options, onChange);
  return { node, read: () => node.value };
}

/** Edit an explicit connection and raw model id, including pairs absent from the catalog. */
export function flatModelField(value, config, catalog, isNew, onChange) {
  const allConnections = Object.keys(config.connections ?? {});
  const savedConnection = value.connection ?? allConnections[0] ?? "";
  if (savedConnection && !allConnections.includes(savedConnection)) allConnections.push(savedConnection);

  const models = [...new Map(catalogChoices(catalog).map((option) => [option.value, option])).values()]
    .filter(({ connections }) => connections.length > 0);
  const useDefault = isNew && !value.model;
  const initial = useDefault ? models[0]
    : models.find(({ model, connections }) => model === value.model && connections.includes(savedConnection));
  const savedCustom = initial ? "" : value.model ?? "";
  const custom = textInput(savedCustom, { "aria-label": "Model" });
  const initialInput = custom.value;
  const options = [...models, OTHER_MODEL];
  const selected = () => models.find(({ value }) => value === pick.value);
  const choicesFor = (model) => (model?.connections ?? allConnections).map((value) => ({ value, label: value }));
  const pick = modelPicker(initial?.value ?? OTHER_MODEL.value, options, () => {
    const model = selected();
    connectionOptions.splice(0, connectionOptions.length, ...choicesFor(model));
    connection.setValue(model?.preferred ?? connection.value);
    connection.classList.toggle("btn-sm", Boolean(model));
    onChange();
  });
  const connectionOptions = choicesFor(initial);
  const connection = pickerButton({
    label: "Connection", value: (useDefault ? initial?.preferred : null) ?? savedConnection,
    options: connectionOptions, onChange,
    render: ({ label }) => selected() ? `via ${label}` : label,
  });
  connection.classList.toggle("btn-sm", Boolean(initial));
  const node = el("div", { class: "inline-row alias-model-row" }, pick, custom, connection);

  return {
    node,
    read: () => selected()?.model ?? (custom.value === initialInput ? savedCustom : custom.value.trim()),
    connection: () => connection.value,
    steps: () => {
      const model = selected();
      if (model) return effortStepsFor(catalog, model.value);
      return catalog?.effort_steps?.[config.connections?.[connection.value]?.driver] ?? [];
    },
    show: (active) => {
      const model = selected();
      const customVisible = active && !model;
      custom.hidden = !customVisible;
      if (customVisible) custom.setAttribute("required", "");
      else custom.removeAttribute("required");
      connection.hidden = !active || model?.connections.length === 1;
    },
  };
}
