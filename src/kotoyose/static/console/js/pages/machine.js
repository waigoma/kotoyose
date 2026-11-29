import { api } from "../api.js";
import { el, dot } from "../dom.js";
export async function renderMachine(main) {
  const status = el("p", { role: "status" });
  const reload = el("button", { class: "btn", type: "button", onclick: async () => {
    if (reload.disabled) return;
    reload.disabled = true;
    try { await api.reloadConfig(); status.textContent = "Configuration reloaded."; }
    catch (error) { status.textContent = error.message; }
    finally { reload.disabled = false; }
  } }, "Reload Config");
  main.append(el("h1", { class: "page-title" }, "Machine"), reload, status);
  try {
    const data = await api.machine();
    if (!main.isConnected) return;
    main.append(el("p", {}, `${data.platform} · ${data.arch}`), el("h2", {}, "Isolation"),
      ...["bwrap", "landlock", "enabled"].map((key) => el("p", {}, dot(data.isolation?.[key] ? "positive" : "warning"), `${key}: ${Boolean(data.isolation?.[key])}`)),
      el("table", {}, el("thead", {}, el("tr", {}, ["Driver", "Installed", "Available", "CLI version"].map((label) => el("th", {}, label)))),
        el("tbody", {}, Object.entries(data.drivers || {}).map(([name, driver]) => el("tr", {}, [name, String(driver.installed), String(driver.available), driver.cli_version || "—"].map((value) => el("td", {}, value)))))));
  } catch (error) { if (main.isConnected) status.textContent = error.message; }
}
