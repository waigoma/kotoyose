# Security policy

The latest release receives security fixes.

## Report a vulnerability

On the GitHub repository, open **Security → Advisories → Report a vulnerability** to submit a private report. Include the affected release, configuration relevant to the issue, impact, and steps to reproduce. Redact credentials and user data. Please keep vulnerability details private while the maintainers investigate.

Reports in scope include authentication or authorization bypass, jail escape, credential exposure, egress allow-list bypass, and connection data-policy or alias acknowledgement bypass.

## Runtime protections

Host and Child use Pure Rust and `rustls`, without Python runtime or OpenSSL dependencies.
Linux isolated execution uses `bwrap` with `--unshare-all --share-net --cap-drop ALL` and strict read-only binary/tool binds excluding host secrets.
It isolates the filesystem, credentials, PID and IPC namespaces, but shares the Host network so that CLIs can reach provider APIs over HTTPS. Egress remains unrestricted in v2.1. See the [usage guide](docs/usage-guide.md#隔離実行のサブスク認証) for isolated CLI login.
On Host (`local` / `isolated`) turns, a connection whose `data_policy` is not `no_training` gets no workspace, MCP servers, skills or interactive approvals, and its surface is forced to `read`. A request that sets `cwd` is refused, and CLI drivers run isolated. This restriction does not apply to `child:<slug>` turns; configure the Child policy accordingly.
Full access requires explicit `Surface::Full` authorization; Child unrestricted execution also checks Child approval.
`/admin/browse` and `/admin/imports/run` enforce allowed roots. Responses of `GET /admin/config` and `PUT /admin/settings/provider-order` mask secrets; `output_guard` redacts output secrets.
Child operations and updates use enrolled mTLS WebSocket links. Enable the listener with `KOTOYOSE_CHILD_PORT=8443`.
Set `KOTOYOSE_TOKEN` before exposing administration outside local development. Client Bearer keys are separate credentials.
