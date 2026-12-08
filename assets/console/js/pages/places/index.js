// Places: where a compose alias runs. A host place can isolate its work on this machine; a Child place runs on that
// Child. Roots limit the folders a session may use; they are browsed through the folder API where the place allows it.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { descriptionField } from "../../components/settings-parts.js";
import { entityForm, entityHash, entityPage, SAVED } from "../../components/entity-page.js";
import { field, selectInput, textInput, fieldGroup } from "../../components/form.js";
import { usedBySection } from "../../components/used-by.js";
import { notice } from "../../components/states.js";
import { catalogNotice, loadCatalog } from "../library-components/sections.js";
import {
  ISOLATION_CHOICES, composeUsers, isChildMachine, machineChoices, placeBody,
} from "../library-components/component-model.js";
import { rootsEditor } from "../library-components/roots-editor.js";

export const placeHash = (name) => entityHash("places", name);

function hint(text) {
  return el("span", { class: "hint" }, text);
}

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
  await entityPage(main, context, {
    route: "places",
    title: "Places",
    subtitle: "Where a compose alias runs: this machine, optionally isolated, or an enrolled Child, with the folders it may use.",
    newLabel: "New place",
    singular: "place",
    items: config.places || {},
    listTitle: "All places",
    emptyText: "No places yet. Create one to say where work runs and which folders it may use.",
    notices: [catalogNotice(error), childrenNotice(childrenError)],
    row: (_name, place) => ({ sub: [place.on, place.cwd].filter(Boolean).join(" · ") || null }),
    editor: ({ name, isNew, value }) => {
      const machine = selectInput(value.on ?? "host", machineChoices(children), { "aria-label": "Machine" });
      const isolation = selectInput(value.isolation ?? "local", ISOLATION_CHOICES, { "aria-label": "Isolation" });
      const isolationField = field("Isolation", isolation, { hint: hint("Host places only. Isolated work runs in a sandbox on this machine.") });
      // A Child place has no isolation choice, so the field is hidden while the machine is a Child.
      const syncIsolation = () => { isolationField.hidden = isChildMachine(machine.value); };
      machine.addEventListener("change", syncIsolation);
      syncIsolation();
      const cwd = textInput(value.cwd ?? "", { "aria-label": "Working directory", placeholder: "/path/to/folder" });
      const catalogPlace = isNew ? null : catalogPlaces.get(name) || null;
      const roots = rootsEditor({ place: isNew ? null : name, browse: catalogPlace?.browse ?? null, on: value.on, value: value.roots || [] });
      const description = descriptionField(value.description);
      const { form, isDirty, hideHead } = entityForm({
        name: isNew ? null : name,
        header: { description },
        requireChanges: false,
        sections: [
          field("Machine", machine, { hint: hint("Host runs on this machine; a Child runs on that enrolled machine.") }),
          isolationField,
          field("Working directory", cwd),
          fieldGroup("Roots", roots.node, { hint: hint("The folders sessions here may use. Empty leaves the folder unlimited by the place.") }),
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
      return { body: form, isDirty, hideHead };
    },
  });
}
