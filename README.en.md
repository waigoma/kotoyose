# Kotoyose v2.0.0 (Pure Rust)

**Bring your AI tools together with a single alias.**

[日本語](README.md) · [Apache-2.0](LICENSE)

Kotoyose is a self-hosted server that combines official AI CLIs and OpenAI-compatible endpoints behind named aliases.
An alias selects a connection, model, prompts, skills, MCP servers, execution location and permission surface.
Clients use the OpenAI-compatible chat API while operators manage connections and sessions in the Console UI.

## Architecture

v2.0.0 is a single Cargo workspace. The runtime is 100% Pure Rust: running `kotoyose-server` or `kotoyose-child-app` requires no Python at all.
The optional build and release packaging scripts (`scripts/*.py`, `child-app/installer/`) use only the Python 3.11+ standard library.
There are zero OpenSSL dependencies; TLS uses `rustls`.
Provider CLIs may have their own installation requirements.

| Crate | Responsibility |
| --- | --- |
| `kotoyose-server` | axum HTTP API, administration, embedded Console UI, Child mTLS |
| `kotoyose-cli` | Config v2 validation and v1 migration |
| `kotoyose-child-app` | Native Windows and Linux Child agent (`child-app/`) |
| `kotoyose-runtime` | Claude, Codex, ACP and OpenAI-compatible drivers, quota, isolation |
| `kotoyose-storage` | PostgreSQL persistence, session imports, encrypted secrets and API keys |
| `kotoyose-protocol` | API, SSE, provider declarations and Host/Child wire types |
| `kotoyose-domain` | Config v2, validation, placement and permission policies |

## Quickstart

Use the Rust toolchain required by [Cargo.toml](Cargo.toml) and a C/C++ build toolchain for native dependencies.
Run these commands from the repository root:

```sh
cargo build --release -p kotoyose-server -p kotoyose-cli
cp config.v2.example.yml config.v2.yml
cp .env.example .env
target/release/kotoyose-cli validate --config config.v2.yml
# Export the variables configured in .env before starting the binary.
target/release/kotoyose-server
```

The sample contains illustrative connections, models and workspace roots. Adjust them to the installed provider CLIs and permitted workspaces before sending a turn.
The server reads process environment variables; it does not automatically load `.env`.
Set `KOTOYOSE_TOKEN` before exposing administration outside local development. Open `/admin/ui` on the configured HTTP endpoint (default port `8000`).
The v2-native Console UI is embedded from `assets/console/`; no separate frontend build or Python service is needed.
Use Console to configure connections, aliases, clients and Client API keys. `/v1/*` uses Client Bearer keys, separate from admin authentication.

For a v1 configuration, migrate **instead of copying the v2 sample** (the output must not already exist):

```sh
target/release/kotoyose-cli migrate-config config.yml --out config.v2.yml
target/release/kotoyose-cli validate --config config.v2.yml
```

Review migration warnings and the generated policy before starting the server.
The implemented migration syntax uses a positional input and `--out`.
Alternatively, `./dev.sh` starts the server through Cargo. For systemd, adapt [the service template](infra/systemd/harness.service.in), which loads `.env` and runs the release binary.

## Providers and quota

Rust drivers support Claude, Codex, ACP CLIs and OpenAI-compatible services.
Pure Rust quota probes cover Claude, Codex, Grok Build and Antigravity on both Host and Child; Child requests travel over mTLS.
Cursor supports status probing; do not treat status as a measured quota balance.
Provider availability and supported operations depend on the installed CLI, declaration and Child policy.

## Library

Prompts and skills can be managed (the body is stored by Kotoyose; the default) or linked to an external file that stays the source of truth.
The Console edits bodies and skill files such as `references/`.
By default a skill is delivered as an index of its name, description and `SKILL.md` location, and the agent reads it on demand (`skills_mode: index`); `inline` injects the body instead.
MCP headers and env values can reference Secrets with `secret:NAME`, and the Console can check a server and move plain values to Secrets.

## Windows and Linux Child

`kotoyose-child-app` v2.0.0 is Pure Rust, with a 14 MB Windows installer and zero bundled Python.
Enable the Host mTLS WebSocket listener with `KOTOYOSE_CHILD_PORT=8443`, enroll the Child and approve its providers and workspaces locally.
The link supports `Operation::Turn`, `Operation::Status`, `Operation::Quota` and `Operation::SessionCollect`, plus auto-update via `app-update/1`.
Session collection requires explicit Child policy permission; sensitive content is sanitized before transmission.

## Security

**`place: local` is not a filesystem or network trust boundary.**
The CLI runs with the privileges of the server user, and `surface` and approval settings do not replace OS-level isolation.
For untrusted input or code, or any work that needs a sandbox, use `place: isolated`, which runs under `bwrap` on Linux.
`isolated` mainly restricts the filesystem. It shares the Host network, so restrict network access separately.
Isolated CLIs never see the user's own CLI home; give isolated connections a Kotoyose-only `config_dir` and sign in with the official CLI.

Linux isolated execution uses `bwrap` with `--unshare-all --share-net --cap-drop ALL` and strict read-only binary/tool binds that exclude host secrets.
Full access requires explicit `Surface::Full` authorization; Child unrestricted execution also requires Child approval.
`/admin/browse` and `/admin/imports/run` enforce allowed roots. `/admin/settings` and `/admin/config` mask secret values, and `output_guard` redacts output secrets.
Configure permissions and authentication before use; see [the guide](docs/usage-guide.md) and [security policy](SECURITY.md).

## Validation

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
node --test tests/*.mjs 'assets/console/js/**/*.test.mjs'
```

The end-to-end smoke test against a running Host is `tests/smoke/e2e-v2.mjs`; see [the guide](docs/usage-guide.md).

## Documentation

- [Documentation index](docs/README.md)
- [Usage guide](docs/usage-guide.md)
- [Adding a provider](docs/adding-a-provider.md)
- [Roadmap](docs/ROADMAP.md)
- [Changelog](CHANGELOG.md)
