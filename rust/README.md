# Inter Profile Sharing — Rust migration scaffold

This is an initial Rust workspace scaffold for a GPL-compatible fork/rewrite of
VentralDigital/InterProfileSharing. It is not yet an Android APK and does not
claim to solve Android 17 cross-profile networking.

## Current status

- Protocol model crate: initial request/response types and tests.
- Core crate: domain types and basic validation.
- Transport crate: transport abstraction only; no transport is selected.
- Crypto crate: API boundary only; no cryptography is implemented yet.
- Slint UI crate: minimal Slint application shell.
- Architecture and Android 17 investigation notes: `docs/`.

## Build host prerequisites

Install Rust with rustup, then:

```sh
rustup component add rustfmt clippy
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
```

The Slint crate requires Cargo dependencies to be downloaded on the first build.
Android packaging and NDK integration are deliberately deferred until the
transport feasibility spike is complete.

## Non-goals for the first milestone

- No network listener.
- No ADB automation.
- No attempt to bypass Android/GrapheneOS permission enforcement.
- No password-based key derivation or encryption until the protocol and
  threat model are reviewed.
