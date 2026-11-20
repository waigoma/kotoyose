# Agent Harness Server

**Every AI you subscribe to, behind one API. Without extracting a single token.**

[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![Python 3.11+](https://img.shields.io/badge/python-3.11%2B-blue.svg)](pyproject.toml)

[日本語](README.md)

Agent Harness Server (AHS) is a self-hosted harness that turns Claude Code, OpenAI Codex, Cursor, Google Antigravity and xAI Grok Build into one OpenAI-compatible API on your own machine. It runs each vendor's **official CLI or SDK as-is** and translates its input and output into an API. Coding agents run inside a jail with outbound traffic limited to an allow-list.

## Why

Paying for several AI subscriptions still leaves each one locked inside its own app or CLI. The moment you want the same AI from your chat UI, n8n, a Discord bot or a task manager, you hit two walls:

- **The API is billed separately.** What your subscription pays for cannot be used through the API.
- **The workarounds are risky.** Many tools that expose subscriptions externally pull out the login token and call private endpoints. That tends to break the terms of service and can get the account suspended.

AHS gets past both by running the official CLI or SDK the way it is meant to be used. You sign in through each vendor's official flow, the CLI keeps its own credentials, and AHS never reads or forwards them.

## What you get

- **One endpoint for every AI.** `POST /v1/chat/completions` is OpenAI-compatible, so Open WebUI, n8n, the OpenAI SDK or curl work unchanged. Clients ask for an alias (for example `secretary-chat`), so the provider and model behind it can be swapped in configuration.
- **No token extraction.** Sign in from the console with the vendor's own flow (paste a code, browser, device code). Logins live in AHS-dedicated directories, separate from your personal setup.
- **Agents stay in a jail.** Coding agents run inside a jail (bubblewrap or a container) that can only reach allow-listed hosts. Output that would leak a credential is stopped before it leaves.
- **Training routes need explicit consent.** Every connection declares whether its input is used for training. On routes that are (or might be), MCP servers and tools are off by default and must be acknowledged per alias.
- **See what is left.** Remaining 5-hour and weekly allowances come from each vendor's official surface (such as the CLI's `/usage`) and show up on the dashboard.
- **Install CLIs from the console.** Versions are pinned and the download is integrity-checked before installation; package scripts never run.
- **Task execution API.** With `POST /v1/executions`, an external task manager can run a coding agent in the jail and get the diff back, with time limits, waiting for provider allowances, cancellation and resume.

## How it works

```mermaid
flowchart LR
    subgraph clients[Clients]
        A[Open WebUI / n8n / bots]
        B[Task manager]
    end
    subgraph ahs[Agent Harness Server]
        API["/v1/chat/completions<br/>/v1/executions"]
        ALIAS[alias] --> ROUTE[route] --> CONN[connection]
        CONSOLE[Admin console]
    end
    subgraph places[Places]
        HOST[host]
        JAIL["jail<br/>allow-listed egress"]
    end
    A --> API
    B --> API
    API --> ALIAS
    CONN --> HOST
    CONN --> JAIL
    HOST --> CLI["Official CLI / SDK<br/>claude · codex · cursor agent · agy · grok"]
    JAIL --> CLI
    CLI --> P[(Vendor services)]
```

- A **connection** is which account, how it authenticates, and its data policy.
- A **route** is which driver, which model, through which connection.
- An **alias** is the name clients ask for. It ties a route to the tools and places it may use.
- A **client** and its **API keys** decide who may use which aliases, and where.

## Supported AI

| AI | Sign-in | chat (host) | coding (jail) | allowance |
| --- | --- | :---: | :---: | :---: |
| Claude (Claude Code / Agent SDK) | CLI login, setup token, API key, Anthropic-compatible endpoint | ✓ | ✓ | ✓ |
| OpenAI Codex | ChatGPT login, API key, custom model provider | ✓ | ✓ | ✓ |
| Cursor | CLI login, SDK API key | ✓ | ✓ (CLI) | — |
| Google Antigravity | CLI login, SDK API key / Vertex | ✓ | ✓ (CLI) | ✓ |
| xAI Grok Build | CLI login | ✓ | ✓ | ✓ |

What actually works depends on your plan, your OS and the CLI version you install. See the [sample configuration](config.example.yml) for driver details.

## Important

Automating a subscription is subject to each vendor's terms of service. **You are responsible for complying with them.** AHS does not bundle any vendor CLI or binary; it uses the official ones installed on your machine. AHS is not affiliated with any of these vendors. All trademarks belong to their owners.

## Getting started

You need Linux, Python 3.11+ and [`uv`](https://docs.astral.sh/uv/). Persistent API keys and the task execution API need PostgreSQL; the jail needs `bwrap` and Linux namespaces (or Docker for container workers).

```sh
git clone '<PUBLIC_REPOSITORY_URL>' agent-harness-server
cd agent-harness-server
uv sync
cp .env.example .env
cp config.example.yml config.yml
mkdir -p ~/harness-workspace
```

Set the admin password `HARNESS_TOKEN` in `.env`. To keep API keys across restarts, also set the PostgreSQL settings (`POSTGRES_URL`, `POSTGRES_PORT`, `POSTGRES_USER`, `POSTGRES_PASSWORD`, `POSTGRES_DB`).

The quickest trial uses an Anthropic API key. Set `ANTHROPIC_API_KEY` in `.env`, change the `claude-token` connection in `config.yml` to `kind: api_key` with `secret: "env:ANTHROPIC_API_KEY"`, and remove its `quota_from`. Set its `data_policy` to match your account, point the `claude-sonnet` route at a model your key can use, and enable the `chat-app` client under `clients`.

```sh
uv run uvicorn harness.app:app --host localhost --port 8000
```

Open [the console](http://localhost:8000/admin/ui), sign in with `HARNESS_BASIC_USER` (default `harness-service`) and `HARNESS_TOKEN`, create an API key for `chat-app` under **Endpoint**, and call it:

```sh
AHS_API_KEY='<CLIENT_API_KEY>'
curl http://localhost:8000/v1/chat/completions \
  -H "Authorization: Bearer $AHS_API_KEY" \
  -H 'Content-Type: application/json' \
  -d '{"model":"harness-chat","messages":[{"role":"user","content":"Hello!"}]}'
```

To use a subscription instead, create a connection under **Providers** in the console and sign in with the vendor's official flow.

## API

| endpoint | purpose |
| --- | --- |
| `POST /v1/chat/completions` | OpenAI-compatible chat, with streaming and image input |
| `GET /v1/models` | Aliases available to the API key |
| `POST /v1/conversations/executions` | Conversations with caller-supplied history (when configured) |
| `POST /v1/executions` | Task execution API (when configured) |
| `GET /health`, `GET /ready` | Liveness and task-execution readiness |
| `GET /admin/ui` | Admin console |

Every API is documented as OpenAPI at [`/docs`](http://localhost:8000/docs) on the running server.

## Configuration

- [`config.example.yml`](config.example.yml): connections, routes, aliases and clients. `HARNESS_CONFIG` changes its location.
- [`execution.example.json`](execution.example.json): the machine execution config (jail, drivers, runtimes), read from `~/.config/agent-harness/execution.json` (or `$XDG_CONFIG_HOME/agent-harness/execution.json`); `HARNESS_EXECUTION_CONFIG` overrides the path.
- [`conversation.example.json`](conversation.example.json): settings for the caller-supplied-history conversation API.
- Design decisions: [the connection model](docs/adr/0004-connections.md), [allowances from official sources](docs/adr/0007-quota-from-official-sources.md).

## What's next

- Treat any OpenAI-compatible endpoint as a provider, so the Gemini free tier, OpenRouter and others work through the same API.
- Make providers easier to add (one declaration per provider), shaped by the next provider we actually add.

## Contributing

Issues and pull requests are welcome. Before sending one, run:

```sh
uv sync --extra dev
uv run ruff check src tests
uv run pytest -q
```

Please report vulnerabilities through GitHub's private vulnerability reporting, not as issues. See [SECURITY.md](SECURITY.md).

## License

[Apache License 2.0](LICENSE)
