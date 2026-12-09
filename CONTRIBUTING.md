# Contributing to Kotoyose

## Checks

All of the following must pass (the same as CI):

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
RUST_TEST_THREADS=1 cargo test --workspace
node --test tests/*.mjs 'assets/console/js/**/*.test.mjs'
scripts/public-tree.sh /tmp/kotoyose-public && python3 scripts/check-public.py /tmp/kotoyose-public
```

Install the pre-push hook once per clone so the leak check also runs before every push:

```sh
git config core.hooksPath scripts/hooks
```

## Hygiene

- Never commit real configuration, secrets, certificates or databases.
  `config.yml`, `.env` and `secrets.json` are ignored; commit only the `*.example` files.
- Use documentation addresses (`192.0.2.x`) and neutral paths (`/srv/...`) in examples,
  tests and documentation. A test value that must look like a private address goes in
  `release/public-fake-ips.txt`.
- Build secret-looking test values from pieces (`concat!`, string joins) so the leak check
  does not mistake them for real ones.

## Private notes

Maintainers keep design notes and operational material in a separate private repository,
cloned as `internal/` inside the working tree. `/internal/` is ignored here, so nothing in it
can be committed to this repository by accident.
