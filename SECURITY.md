# Security policy

The latest release receives security fixes.

## Report a vulnerability

On the GitHub repository, open **Security → Advisories → Report a vulnerability** to submit a private report. Include the affected release, configuration relevant to the issue, impact, and steps to reproduce. Redact credentials and user data. Please keep vulnerability details private while the maintainers investigate.

Reports in scope include authentication or authorization bypass, jail escape, credential exposure, egress allow-list bypass, and connection data-policy or alias acknowledgement bypass.

## v2.0.0 runtime protections

Host and Child use Pure Rust and `rustls`, without Python runtime or OpenSSL dependencies.
Linux isolated execution uses `bwrap` with `--unshare-all --cap-drop ALL` and strict read-only binary/tool binds excluding host secrets.
Full access requires explicit `Surface::Full` authorization; Child unrestricted execution also checks Child approval.
`/admin/browse` and `/admin/imports/run` enforce allowed roots. `/admin/settings` and `/admin/config` mask secrets; `output_guard` redacts output secrets.
Child operations and updates use enrolled mTLS WebSocket links. Enable the listener with `KOTOYOSE_CHILD_PORT=8443`.
Set `KOTOYOSE_TOKEN` before exposing administration outside local development. Client Bearer keys are separate credentials.
