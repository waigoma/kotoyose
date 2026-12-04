import { api } from "../core/api.js";

/** The picker's listing of one folder of a place: FolderListResult mapped to `{ current, parent, entries }`. */
export function placeFolderLoader(place) {
  return async (path) => {
    const listing = await api.placeFolders(place, path || null);
    return {
      current: listing.path ?? null,
      parent: listing.parent ?? null,
      entries: (listing.directories || []).map((dir) => ({ name: dir.name, path: dir.path, is_dir: true })),
      truncated: Boolean(listing.truncated),
    };
  };
}
