import { api } from './session.js';

/**
 * パスが空ならホームを一覧し、HTTP エラーは status 付きで呼び出し元へ返す。
 * @returns {(path: string) => Promise<{ current: string, parent: string|null, entries: { name: string, path: string, is_dir: boolean }[], truncated: boolean }>}
 */
export function childFolderLoader() {
  return async (path) => {
    const query = path ? '?path=' + encodeURIComponent(path) : '';
    const listing = await api('folders' + query);
    return {
      current: listing.path,
      parent: listing.parent,
      entries: listing.directories.map((entry) => ({ ...entry, is_dir: true })),
      truncated: listing.truncated,
    };
  };
}
