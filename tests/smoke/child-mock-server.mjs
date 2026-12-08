import { once } from "node:events";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { pathToFileURL } from "node:url";

const root = new URL("../../", import.meta.url);
const read = (path) => readFileSync(new URL(path, root), "utf8");
const web = "child-app/src/web/";
const consoleRoot = "assets/console/";
const css = [...read(consoleRoot + "console.css").matchAll(/@import url\("([^"]+)"\);/g)]
  .map(([, path]) => read(consoleRoot + path)).join("");

const csp = read("child-app/src/web.rs").match(/const CSP: &str = "([^"]+)";/)[1];

const responses = new Map([
  ["POST /api/session", { token: "smoke-token" }],
  ["GET /api/status", {
    enrolled: true, name: "smoke-child", version: "smoke", link: { connection: "connected", host: "smoke-host", host_version: "2.4.0", runner: false },
  }],
  ["GET /api/policy", {
    revision: "smoke",
    policy: {
      workspace_roots: ["/smoke"], adapters: [], logins: [], mcp: {}, local_llm: {},
      codex_sandbox_max: "workspace-write", session_import_sources: [], session_import_origin_hint: null,
    },
    available_adapters: [], warnings: [],
  }],
  ["GET /api/components", {
    providers: [{
      id: "claude", name: "Claude", initial: "A", tone: "claude", driver: "claude.agent-sdk",
      packages: ["claude-agent-sdk"], aliases: [], quota: false, local_login: false, login: { cli_name: "Claude Code", command: ["claude", "auth", "login"], status_check: true },
    }],
    installed: [{ id: "claude", system_cli: true, turns_supported: true }],
  }],
  ["GET /api/provider-declarations", { offers: [] }],
  ["GET /api/host-mcp", { enabled: false }],
  ["GET /api/settings", { revision: "smoke", runner_idle_seconds: 321, autostart: null }],
]);

export async function startChildMockServer() {
  let checkedProviders = false;
  const server = createServer((request, response) => {
    response.setHeader("Content-Security-Policy", csp);
    request.resume();
    const path = new URL(request.url, "http://localhost").pathname;
    const route = `${request.method} ${path}`;
    if (route === "GET /api/components/check") checkedProviders = true;
    const result = route === "POST /api/login/status/claude"
      ? { state: checkedProviders ? "logged_in" : "login_required" }
      : responses.get(route === "GET /api/components/check" ? "GET /api/components" : route);
    if (result) {
      response.writeHead(200, { "Content-Type": "application/json" });
      response.end(JSON.stringify(result));
      return;
    }

    if (request.method === "GET") {
      if (path === "/favicon.ico") {
        response.writeHead(204).end();
        return;
      }
      let body;
      let type;
      try {
        if (path === "/") {
          body = read(web + "index.html");
          type = "text/html";
        } else if (path === "/favicon.svg") {
          body = read(consoleRoot + "brand/kotoyose.svg");
          type = "image/svg+xml";
        } else if (path === "/console.css" || path === "/style.css") {
          body = path === "/console.css" ? css : read(web + "style.css");
          type = "text/css";
        } else if (/^\/js\/(?:[a-z-]+\/)*[a-z-]+\.js$/.test(path)) {
          body = read(path.startsWith("/js/console/")
            ? consoleRoot + "js/" + path.slice("/js/console/".length)
            : web + path.slice(1));
          type = "text/javascript";
        }
      } catch (error) {
        if (error.code !== "ENOENT") throw error;
      }
      if (body !== undefined) {
        response.writeHead(200, { "Content-Type": `${type}; charset=utf-8` });
        response.end(body);
        return;
      }
    }
    response.writeHead(404, { "Content-Type": "application/json" });
    response.end(JSON.stringify({ error: `Unexpected request: ${request.method} ${path}` }));
  });

  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  return { server, url: `http://127.0.0.1:${server.address().port}` };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { url } = await startChildMockServer();
  console.log(`${url}/#smoke`);
}
