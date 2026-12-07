import { api } from "../core/api.js";

export function placeFolderLoader(place) {
  return folderLoader((path) => api.placeFolders(place, path));
}

export function childHomeFolderLoader(name) {
  return folderLoader((path) => api.childHomeFolders(name, path));
}

function folderLoader(listFolders) {
  return async (path) => {
    const listing = await listFolders(path || null);
    return {
      current: listing.path ?? null,
      parent: listing.parent ?? null,
      entries: (listing.directories || []).map((dir) => ({ name: dir.name, path: dir.path, is_dir: true })),
      truncated: Boolean(listing.truncated),
    };
  };
}
