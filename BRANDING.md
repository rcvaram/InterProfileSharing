# ProfileBridge branding and naming convention

## Public product identity

- Product name: **ProfileBridge**
- Android launcher label: **ProfileBridge**
- Slint window title: **ProfileBridge**
- Notification channel display name: **ProfileBridge**
- Repository target name: **ProfileBridge**
- Short description: Secure local sharing between isolated Android profiles.
- Tagline: **Your profiles. Connected. Your privacy. Preserved.**

## Visual identity

The launcher icon uses a minimal bridge motif: two profile nodes connected by an arch.

- Deep navy adaptive-icon background.
- Cool blue bridge.
- White profile nodes.
- Android monochrome layer for themed icons.
- Adaptive icon resources live under `android-rust/res/`.

## Naming rules for new code

- Rust package and crate names: `profilebridge-<domain>` (kebab-case).
- Rust library identifiers: `profilebridge_<domain>` (snake_case).
- Rust modules and files: snake_case.
- Android resource names: lowercase snake_case.
- Android action suffixes: stable, namespaced constants.
- Slint components and files: kebab-case; exported component names: PascalCase.
- User-facing text and documentation: **ProfileBridge**.

## Legacy identifiers intentionally retained for compatibility

This branding change does not change the Android application ID:

`digital.ventral.ips.rust`

Changing the application ID would make Android treat the renamed package as a different app. It can break in-place upgrades, app-private data continuity, existing GrapheneOS per-profile permission grants, shortcuts and integrations. A package-ID migration requires a separately planned migration and explicit device testing.

The current native library name (`ips_slint_ui`), Cargo crate/package names (`ips-*`), protocol terminology (`IPSF`) and existing intent/action identifiers are also retained in this branding-only pass. They are implementation identifiers, not user-facing product branding. Renaming them requires a coordinated source, manifest, build, CI and documentation change, followed by full regression testing.

The original upstream project name and URL remain in attribution statements where required by the project's history and license.

## Repository rename

The intended canonical repository path is:

`rcvaram/ProfileBridge`

GitHub repository Settings must be used to change the repository name. After the rename, verify GitHub's redirect, update local Git remotes, and check badges, release links, workflow references and external integrations.
