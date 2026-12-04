// Exercise the catalog path with saved aliases and their driver metadata.
export function withChatCatalog(test, api, config) {
  return (name, run) => test(name, async (context) => {
    const { componentsCatalog, tags } = api;
    api.componentsCatalog = async () => ({
      aliases: Object.entries(config.aliases).map(([name, alias]) => ({
        name, driver: config.connections[alias.connection]?.driver,
      })),
      combos: [],
      models: [], toolsets: [], places: [], presets: [],
    });
    api.tags = async () => ({ tags: {} });
    try {
      await run(context);
    } finally {
      Object.assign(api, { componentsCatalog, tags });
    }
  });
}
