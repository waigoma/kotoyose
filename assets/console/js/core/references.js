// Cross-references inside the configuration payload.

/**
 * Map resource names (prompts, skills, MCPs, …) to the sorted aliases whose `refsField` lists them. A compose alias
 * has no flat fields of its own: its read-only `expanded` view (from GET /admin/config) is read instead.
 */
export function usageByRef(config, refsField) {
  const map = new Map();
  for (const [alias, saved] of Object.entries(config.aliases || {})) {
    const preset = saved?.expanded ?? saved;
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
