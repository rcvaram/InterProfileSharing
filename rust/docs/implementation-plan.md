# Implementation plan

## M0 — Establish reproducible baseline

- Pin upstream commit SHA and tag used for audit.
- Build upstream APK unchanged.
- Record baseline behavior on GrapheneOS / Android 17.
- Create side-by-side experimental package ID.

Exit: baseline build and test matrix documented.

## M1 — Complete source and feature audit

Inventory every Kotlin class, XML resource, preference, intent filter,
notification action, background trigger, translation and edge case.

Exit: feature parity matrix and tests mapped to source files.

## M2 — Transport feasibility spike (highest risk)

Build a small diagnostic app with no file-sharing features. Compare loopback,
LAN and supported Android-mediated APIs on real profiles.

Exit: evidence-based architecture decision. If no automatic supported
transport exists, retain explicit ADB-granted loopback and user-mediated
fallback.

## M3 — Rust domain and protocol

Implement typed protocol, version negotiation, bounded framing, IDs,
timestamps, transfer metadata, cancellation and error taxonomy.

Exit: fuzz/property tests and host-side integration tests.

## M4 — Rust crypto

Define a versioned encrypted envelope. Select reviewed crates and algorithms.
Use a memory-hard password KDF with random salt and explicit parameters; use
an AEAD with unique nonces. Add test vectors and migration documentation.

Exit: crypto tests, tamper tests, wrong-password tests and format versioning.

## M5 — Transport implementations

Implement only transports proven by M2. Add authenticated sessions, strict
timeouts, rate/size limits and cancellation.

Exit: cross-profile integration tests on target devices.

## M6 — Android + Slint integration

Use Slint for UI. Keep a minimal Android host/bridge for intents, content URIs,
foreground service, notifications, clipboard and document picker. Rust owns
business logic.

Exit: share from Android apps, receive, save to Downloads, stop-sharing action.

## M7 — Hardening and release

Threat model, fuzz protocol parser, large-file/interrupted-transfer/low-storage
tests, battery/background lifecycle tests, reproducible build and signing
verification, GPL-3.0 compliance and attribution.
