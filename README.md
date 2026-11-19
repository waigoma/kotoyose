# Agent Harness Server

[日本語](README.ja.md)

Agent Harness Server (AHS) is a self-hosted server that brings Claude Code and the Claude Agent SDK, OpenAI Codex, Cursor, Google Antigravity, and xAI Grok Build to a single service. It exposes an OpenAI-compatible chat API for existing clients, a native execution API for managed agent and command runs, and a browser-based admin console.

## Key properties

- Subscription login uses official CLIs or SDKs. Managed CLI logins use dedicated homes so the official runtime can authenticate without AHS extracting and replaying login tokens. Connections can also reference explicitly supplied credentials.
- Supported isolated executions use a jail. Provider egress can be restricted by allow-lists, and credential output guards cover chat responses and execution artifacts when enabled.
- Each named connection declares a data policy. Routes marked `trains` or `unknown` restrict sensitive capabilities by default and require explicit acknowledgement per alias to enable supported restricted capabilities.
- Client API keys bind to policies that control allowed aliases, execution places, and capabilities. The console shows usage and provider quota where available and can install pinned, integrity-checked official CLI builds for supported platforms.

## Providers and authentication

This table describes implemented paths. Live availability depends on the configured account, runtime, and platform. Quota refers to provider-reported quota.

| Provider | Drivers | Authentication | Host chat | Jail coding | Quota |
| --- | --- | --- | --- | --- | --- |
| Claude | `claude.agent-sdk` | CLI login, official setup token, API key, custom Anthropic-compatible endpoint | Yes | Yes, with native worker configuration | CLI usage probe |
| OpenAI Codex | `codex.app-server` | ChatGPT login, API key, custom model provider | Yes | Yes, with ChatGPT login | App-server rate limits |
| Cursor | `cursor.sdk`, `cli.print` (`cursor`) | SDK API key, CLI login | Yes | CLI only | No quota probe |
| Google Antigravity | `antigravity.agy`, `antigravity.sdk`, `cli.print` (`agy`) | Google CLI login, SDK API key or Vertex credentials | Yes | Print CLI only | CLI usage probe |
| xAI Grok Build | `cli.print` (`grok`) | CLI login | Yes | Yes | ACP billing probe |

## Important notice

Subscription use through automation is subject to each provider's terms of service. You are responsible for compliance. AHS does not bundle provider binaries. It uses official binaries installed on your machine, including builds delivered through official SDK dependencies or installed from the console where supported. AHS is unaffiliated with these providers. Trademarks belong to their respective owners.

## Requirements

- Linux, Python 3.11 or later, and `uv`.
- PostgreSQL for persistent client API keys and native execution.
- Official provider runtimes and credentials for the routes you use. Install the `antigravity` extra for the Antigravity SDK.
- For isolated execution, configure Docker for container-backed workers. Native bubblewrap workers require `bwrap`, Linux namespace support, and, for the systemd worker, a systemd user manager. Isolated Codex also uses a configured root filesystem.

## Quick start

In a fresh checkout, replace `<PUBLIC_REPOSITORY_URL>` with the clone URL.

```sh
git clone '<PUBLIC_REPOSITORY_URL>' agent-harness-server
cd agent-harness-server
uv sync
cp .env.example .env
cp config.example.yml config.yml
mkdir -p ~/harness-workspace
```

Set `HARNESS_TOKEN` in `.env`. To persist client API keys across restarts, also set the PostgreSQL settings (`POSTGRES_URL`, `POSTGRES_PORT`, `POSTGRES_USER`, `POSTGRES_PASSWORD`, `POSTGRES_DB`) in `.env` for a database you have provisioned. For the sample `harness-chat` alias, set `ANTHROPIC_API_KEY` in `.env`, change the `claude-token` connection to `kind: api_key` with `secret: "env:ANTHROPIC_API_KEY"`, and remove its `quota_from`. Set its `data_policy` to match your account and set the `claude-sonnet` route's model to one your key can access. Enable the sample `chat-app` client policy under `clients`.

```sh
uv run uvicorn harness.app:app --host localhost --port 8000
```

Open [the console](http://localhost:8000/admin/ui) and sign in with `HARNESS_BASIC_USER` (defaults to `harness-service`) and `HARNESS_TOKEN`. In **Endpoint**, create a key for `chat-app`, then use it below.

```sh
AHS_API_KEY='<CLIENT_API_KEY>'
curl http://localhost:8000/v1/chat/completions \
  -H "Authorization: Bearer $AHS_API_KEY" \
  -H 'Content-Type: application/json' \
  -d '{"model":"harness-chat","messages":[{"role":"user","content":"Say hello."}]}'
```

## Concepts

- A **connection** defines an account or endpoint, its authentication, and its data policy.
- A **route** selects a driver, model, and connection.
- An **alias** exposes a route under a model name clients can request.
- A **client policy** grants access to aliases, places, and execution capabilities.
- A **client API key** authenticates requests under one client policy.
- Execution places are `host` for host-side runs and `isolated` for supported jail-backed runs.

## API overview

| Endpoint | Purpose |
| --- | --- |
| `POST /v1/chat/completions` | OpenAI-compatible chat, including streaming |
| `GET /v1/models` | Model aliases available to the client |
| `GET /v1/conversations/models`, `POST /v1/conversations/executions` | Opt-in Claude Messages API conversations with caller-supplied history |
| `POST /v1/executions` | Native managed execution when configured |
| `GET /health`, `GET /ready` | Process liveness and native execution readiness |
| `GET /admin/ui` | Admin console |

Open [`/docs`](http://localhost:8000/docs) on the running server for interactive OpenAPI documentation.

## Configuration and documentation

- [Sample configuration](config.example.yml) covers connections, routes, aliases, and client policies. `HARNESS_CONFIG` overrides the default `config.yml` path.
- [Execution configuration](execution.example.json) is the starting point for the machine execution config, read from `~/.config/agent-harness/execution.json` (or `$XDG_CONFIG_HOME/agent-harness/execution.json`); `HARNESS_EXECUTION_CONFIG` overrides the path.
- [Conversation configuration](conversation.example.json) is the starting point for the optional JSON file selected by `HARNESS_CONVERSATION_CONFIG`.
- Architecture decisions cover the [connection model](docs/adr/0004-connections.md) and [provider quota sources](docs/adr/0007-quota-from-official-sources.md).

## Contributing

Issues and pull requests are welcome. Run the checks in a development checkout before submitting a change.

```sh
uv sync --extra dev
uv run ruff check src tests
uv run pytest -q
```

## Security

Use GitHub private vulnerability reporting. See the [security policy](SECURITY.md).

## License

[Apache License 2.0](LICENSE).
