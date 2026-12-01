// Cross-references inside the configuration payload.

/** Map resource names (prompts, skills, MCPs, …) to the sorted aliases whose `refsField` lists them. */
export function usageByRef(config, refsField) {
  const map = new Map();
  for (const [alias, preset] of Object.entries(config.aliases || {})) {
    const refs = (preset && preset[refsField]) || [];
    for (const ref of Array.isArray(refs) ? refs : [refs]) {
      if (!ref) continue;
      const name = ref;
      if (!map.has(name)) map.set(name, { models: [] });
      map.get(name).models.push(alias);
    }
  }
  for (const entry of map.values()) entry.models.sort();
  return map;
}
