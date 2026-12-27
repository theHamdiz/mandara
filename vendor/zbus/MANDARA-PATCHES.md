# Mandara patches to zbus 5.19.0

Vendored from crates.io, `zbus` 5.19.0
([z-galaxy/zbus](https://github.com/z-galaxy/zbus), MIT, see `LICENSE`), and
wired in through the workspace's `[patch.crates-io]`, so GPUI's libraries
(accesskit, ashpd, oo7, notify-rust) use it too.

## 1. Unknown header fields and flags are ignored (`src/message/`)

RUSTSEC-2026-0724: one message whose header had a field with an unknown code,
or an unknown flag, ended the reading of the connection. The program kept its
name on the bus and answered nothing any more. The D-Bus specification asks
for both to be ignored.

Upstream fixed it in 6.9.0 (z-galaxy/zbus#2251) and has no release for 5.
This is that change, fitted to 5.19:

- `field_code.rs`: `FieldCode` has `Unknown` for every other code, and
  `Invalid` for 0, which stays an error.
- `fields.rs`: a field with an unknown code is skipped.
- `header.rs`: `known_flags` drops the flags zbus doesn't know.

`crates/mandara-services/tests/dbus_unknown_header.rs` covers all three.

## Packaging changes

Vendored: `src/`, `README.md` (the crate's documentation), `Cargo.toml` and
`LICENSE`. The manifest keeps upstream's package fields, features and
dependency versions; it drops the examples, tests, benches and
dev-dependencies, sets `publish = false` and declares its own empty
`[workspace]`.

Drop this copy once GPUI's libraries are on zbus 6.9 or newer.
