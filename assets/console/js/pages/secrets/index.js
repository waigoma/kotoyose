// Secrets: encrypted secret management, usage tracking, and migration hints.

import { api } from "../../core/api.js";
import { el } from "../../core/dom.js";
import { pageHeader } from "../../components/page.js";
import { collectFallbackUnmanaged } from "./model.js";
import { serverSettingsCard } from "./settings.js";
import { managedSecretsCard, unmanagedCard } from "./view.js";

async function loadStore() {
  try {
    return { data: await api.secrets(), error: null };
  } catch (error) {
    return { data: null, error };
  }
}

export async function renderSecrets(main, { config, refresh, notice }) {
  main.append(pageHeader({
    title: "Secrets",
    subtitle: "Write-only encrypted credentials referenced by connections, MCP servers, and settings.",
  }));

  const settings = serverSettingsCard({ notice, refresh });
  const stack = el("div", { class: "page-stack" }, settings.node);
  main.append(stack);

  const { data, error } = await loadStore();
  if (!main.isConnected) return;

  const keyId = data?.key_id || null;
  stack.append(
    managedSecretsCard({ secrets: data?.secrets || [], storeError: error, keyId, refresh }),
    unmanagedCard({
      items: data?.unmanaged || collectFallbackUnmanaged(config),
      disabled: error !== null,
      keyId,
      refresh,
    }));
  await settings.loaded;
}
