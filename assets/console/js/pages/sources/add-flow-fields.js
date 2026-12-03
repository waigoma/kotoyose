// 追加ウィザードの種別別入力フォームと Marketplace カタログ一覧の描画専用モジュール (API 呼び出しなし)。

import { el } from "../../core/dom.js";
import { statusChip } from "../../components/badge.js";
import { field, selectInput, textInput } from "../../components/form.js";
import { pathField } from "../../components/path-picker.js";
import { emptyState, errorLine, loadingState } from "../../components/states.js";
import { pluginSourceLabel } from "./add-flow-state.js";

const TOKEN_HINT = "Needed for private repositories.";

/** Secrets 名一覧から Token secret セレクトの選択肢を組み立てる。 */
export const secretChoices = (names) => [
  { value: "", label: "None (public repository)" },
  ...names.map((name) => ({ value: name, label: name })),
];

/** GitHub リポジトリ入力グリッドを描画する (GitHub ソース / Marketplace カタログ兼用)。 */
export function githubFieldsGrid(values, secretNames, onEdit, registerSelect) {
  const repoInput = textInput(values.repo, {
    "aria-label": "Repository",
    placeholder: "owner/repo or https://github.com/owner/repo",
  });
  repoInput.addEventListener("input", () => onEdit("repo", repoInput.value));

  const folderInput = textInput(values.path, { "aria-label": "Folder", placeholder: "skills/pdf (optional)" });
  folderInput.addEventListener("input", () => onEdit("path", folderInput.value));

  const refInput = textInput(values.reference, {
    "aria-label": "Tag/branch/commit",
    placeholder: "main, v1.2, or commit SHA (optional)",
  });
  refInput.addEventListener("input", () => onEdit("reference", refInput.value));

  const tokenSelect = selectInput(values.token_secret, secretChoices(secretNames), { "aria-label": "Token secret" });
  tokenSelect.addEventListener("change", () => onEdit("token_secret", tokenSelect.value));
  registerSelect(tokenSelect);

  return el("div", { class: "form-grid" },
    field("Repository", repoInput, { wide: true, hint: el("p", { class: "hint" }, "Paste a GitHub URL or owner/repo.") }),
    field("Folder", folderInput),
    field("Tag/branch/commit", refInput),
    field("Token secret", tokenSelect, { hint: el("p", { class: "hint" }, TOKEN_HINT) }));
}

/** npm パッケージ入力グリッドを描画する。 */
export function npmFieldsGrid(values, onEdit) {
  const pkgInput = textInput(values.package, { "aria-label": "Package", placeholder: "@scope/name@version" });
  pkgInput.addEventListener("input", () => onEdit("package", pkgInput.value));
  const folderInput = textInput(values.path, {
    "aria-label": "Folder inside the package",
    placeholder: "skills (optional)",
  });
  folderInput.addEventListener("input", () => onEdit("path", folderInput.value));
  return el("div", { class: "form-grid" },
    field("Package", pkgInput, { hint: el("p", { class: "hint" }, "npm package name with optional @version or tag.") }),
    field("Folder inside the package", folderInput));
}

/** ローカルディレクトリ選択欄を描画する。 */
export function localFolderField(value, placeholder, onEdit) {
  const pathInput = textInput(value, { placeholder });
  pathInput.addEventListener("input", () => onEdit(pathInput.value));
  return pathField("Local folder", pathInput, { directories: true });
}

/** Marketplace カタログの読み込み結果・エラー・プラグイン選択一覧を描画する。 */
export function renderCatalogPlugins(marketplace, onSelectPlugin) {
  if (marketplace.loading) return loadingState("Loading plugins…");
  if (marketplace.error) return errorLine(marketplace.error);
  if (!marketplace.catalog) return null;

  const { name, version, plugins = [] } = marketplace.catalog;
  const header = el("div", { class: "source-catalog-head" },
    el("strong", {}, name || "Marketplace catalog"),
    version ? el("span", { class: "chip" }, version) : null);

  if (plugins.length === 0) {
    return el("div", { class: "source-catalog-box" }, header, emptyState("No plugins found in this catalog."));
  }

  const rows = plugins.map((plugin) => {
    const supported = Boolean(plugin.supported);
    const radio = el("input", {
      type: "radio",
      name: "marketplace-plugin",
      value: plugin.name,
      checked: marketplace.selectedPlugin === plugin.name,
      disabled: !supported,
      "aria-label": plugin.name,
    });
    radio.addEventListener("change", () => { if (radio.checked) onSelectPlugin(plugin.name); });
    const sourceBadge = supported
      ? el("span", { class: "chip" }, pluginSourceLabel(plugin))
      : statusChip({ tone: "", label: pluginSourceLabel(plugin) });
    return el("label", { class: `source-plugin-row${supported ? "" : " is-disabled"}` },
      radio,
      el("span", { class: "source-plugin-main" },
        el("span", { class: "source-plugin-title" },
          el("span", { class: "item-name mono" }, plugin.name),
          plugin.version ? el("span", { class: "chip" }, plugin.version) : null,
          sourceBadge),
        plugin.description ? el("span", { class: "small muted" }, plugin.description) : null));
  });
  return el("div", { class: "source-catalog-box" }, header, el("div", { class: "source-plugin-list" }, rows));
}
