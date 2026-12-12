// Places: where a compose alias runs. A host place can isolate its work on this machine; a Child place runs on that
// Child. Workspaces determine which folders callers can browse and choose for a session.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { descriptionField, propertyRows } from "../../components/settings-parts.js";
import { entityForm, entityHash, entityPage, SAVED } from "../../components/entity-page.js";
import { selectInput, textInput } from "../../components/form.js";
import { usedBySection } from "../../components/used-by.js";
import { notice } from "../../components/states.js";
import { catalogNotice, loadCatalog } from "../library-components/sections.js";
import {
  ISOLATION_CHOICES, composeUsers, isChildMachine, machineChoices, placeBody,
} from "../library-components/component-model.js";
import { rootsEditor } from "../library-components/roots-editor.js";

export const placeHash = (name) => entityHash("places", name);

async function loadChildren() {
  try {
    return { children: (await api.children()).children || [], error: null };
  } catch (error) {
    return { children: [], error: error.message };
  }
}

function childrenNotice(error) {
  return error ? notice(`Could not load the enrolled Children: ${error}`) : null;
}

export async function renderPlaces(main, context) {
  const { config, refresh } = context;
  // A failed children request leaves Host as the only machine to choose; the notice says why.
  const [{ children, error: childrenError }, { catalog, error }] = await Promise.all([loadChildren(), loadCatalog()]);
  if (!main.isConnected) return;
  const catalogPlaces = new Map((catalog?.places || []).map((place) => [place.name, place]));
  return entityPage(main, context, {
    route: "places",
    title: "Places",
    subtitle: "Choose where a compose alias runs and which workspace folders are available on that machine.",
    newLabel: "New place",
    singular: "place",
    items: config.places || {},
    emptyText: "No places yet. Create one to say where work runs and which folders it may use.",
    notices: [catalogNotice(error), childrenNotice(childrenError)],
    row: (_name, place) => ({ sub: [place.on, place.cwd].filter(Boolean).join(" · ") || null }),
    editor: ({ name, isNew, value }) => {
      const machine = selectInput(value.on ?? "host", machineChoices(children), { "aria-label": "Machine" });
      const isolation = selectInput(value.isolation ?? "local", ISOLATION_CHOICES, { "aria-label": "Isolation" });
      const cwd = textInput(value.cwd ?? "", { "aria-label": "Starts in", placeholder: "/path/to/folder" });
      const catalogPlace = isNew ? null : catalogPlaces.get(name) || null;
      const roots = rootsEditor({ place: isNew ? null : name, browse: catalogPlace?.browse ?? null, on: value.on, value: value.roots || [] });
      const description = descriptionField(value.description);
      const rows = propertyRows([
        { label: "Machine", control: machine, hint: "Host runs on this machine; a Child runs on that enrolled machine." },
        { label: "Isolation", control: isolation, hint: "Host places only. Isolated work runs in a sandbox on this machine." },
        { label: "Starts in", control: cwd, hint: "The default folder for compose aliases that use this place." },
        { label: "Workspaces", control: el("div", { role: "group", "aria-label": "Workspaces" }, roots.node),
          hint: "The folders sessions here may use and browse. Empty leaves them unlimited." },
      ]);
      const syncIsolation = () => rows.setRowHidden(isolation, isChildMachine(machine.value));
      machine.addEventListener("change", syncIsolation);
      syncIsolation();
      const { form, isDirty } = entityForm({
        name: isNew ? null : name,
        header: { description },
        sections: [
          rows,
          isNew ? null : usedBySection(composeUsers(catalog, "place", name), { singular: "place", who: "compose alias" }),
        ],
        notice: context.notice,
        back: "#/places",
        refresh,
        remove: () => api.deletePlace(name),
        save: async (target) => {
          await api.putPlace(target, placeBody({
            on: machine.value,
            isolation: isolation.value,
            cwd: cwd.value,
            roots: roots.read(),
            description: description.value,
          }));
          return isNew ? { hash: placeHash(target) } : { refresh: SAVED };
        },
      });
      return { body: form, isDirty };
    },
  });
}
