# ProfileBridge UI redesign — audit, UX spec and design system

Scope: presentation layer only (`rust/app/slint-ui/ui/**`, plus banner-level plumbing in
`ui_binding.rs`). Engine, Android bridge, protocol, permissions and security behaviour are unchanged.

## Stage 1 — Audit of the previous UI (`ui/main.slint`, 596 lines, single file)

### Element → property → callback → behaviour

| UI element | Property | Callback | Actual behaviour |
|---|---|---|---|
| Header sub-line | `encryption-enabled` | – | Said "Encrypted • Argon2id + ChaCha20-Poly1305" – describes config, not a verified peer link |
| Settings/Back button | `active-tab` | (Slint-local) | Toggles tab |
| Readiness card | `readiness-level/title/detail` | `refresh-status-clicked` | Engine-derived (`evaluate_grapheneos_readiness`); **transport readiness only, not peer availability** |
| ADB block | `adb-grant-command` | `copy-adb-command-clicked` | Shown only when engine reports missing `INTERACT_ACROSS_USERS` |
| Active outgoing card | `server-running`, `server-summary` | `stop-local-server-clicked` | Real |
| Banner | `status-banner` | – | Free-text; **no severity**, never dismissible, shown on both tabs |
| Share Files | `transport-enabled`, `busy` | `share-files-clicked` | Calls `request_pick_files` → pure-Rust `ACTION_OPEN_DOCUMENT` picker; result arrives asynchronously via `notify_ui_banner` |
| Share Clipboard | same | `share-clipboard-clicked` | Real; honours engine behaviour |
| Text field + button | `draft-text` | `share-text-submitted(string)` | Real; engine rejects only empty text |
| Check for Shared Items | `busy` | `check-remote-clicked` | `poll_remote_shares(true)`; results are **notifications**, not a list |
| Stop Remote | `remote-server-active` | `stop-remote-server-clicked` | Real; flag reflects the last poll only |
| Encryption checkbox | `encryption-enabled`, `password-configured` | `toggle-encryption(bool)` | Real |
| Password field/button | `password-input`, `busy` | `save-password-clicked(string)` | Real (Argon2id, async) |
| Hide clipboard | `hide-clipboard` | `toggle-hide-clipboard(bool)` | Real |
| Port field/button | `port-input` | `save-port-clicked(string)` | Real; engine validates 1024–65535 |
| Environment diagnostics | `profile-info-text` | – | Engine-built string |

### Findings
- Unused properties/callbacks: none unused. Duplicated: the whole share-card block exists twice (portrait/landscape), banner twice, hard-coded `padding-top: 40px` instead of insets.
- Misleading labels: "Encrypted" header; "Check for Shared Items" implies a list (results are notifications); `Stop Remote` visibility depends on last poll.
- Missing states: no severity colours for feedback, no dismiss, no inline loading indicator (only disabled buttons), no empty state, no inline field error, no "why is this disabled" text.
- Touch targets: std-widgets buttons/checkbox are < 48 dp at default style; mixed visual styles.
- Whole UI is one 596-line file with hard-coded colours.

### Unsupported by the current engine (documented, not invented)
- **Per-operation progress / completion for sharing**: engine exposes none, so no progress bars or percentages. Only an indeterminate indicator while `busy`.
- **Peer availability**: only `remote-server-active` from the most recent poll; shown as "last check".
- **Distinct "authentication unavailable" / "transport unavailable" readiness states**: engine reports `ready | warning | blocked` plus title/detail text; the UI renders those verbatim.
- **Received-items list**: intentionally not introduced (no persistence). Empty state explains that items arrive as notifications.
- **Banner severity**: engine emits plain strings; `ui_binding.rs` classifies at the call site (explicit success/error for known branches, keyword classification only for asynchronous picker messages).
- **System font scale**: Slint does not read Android's font-scale setting; layouts use flexible heights/wrapping so larger text is not clipped, but the OS font scale is not applied.
- **Icons**: no icon assets are shipped; status uses colour + text (never colour alone) and simple shapes.

## Stage 2 — UX specification

Navigation: two destinations, **Share** (default) and **Settings** (app-bar action; Back returns).

### Share (portrait)
```
ProfileBridge                [Settings]
Authenticated encryption on / off
───────────────────────────────────────────────
[● Status banner: engine title + detail  (Fix in Settings)]
[──── indeterminate bar + "Working…" while busy ────]
[feedback banner (info/success/error) ........ Dismiss]
[Currently sharing: <summary>          Stop sharing]   (only while server-running)
SEND
  Files        Select one or more files …   [Select files]
  Clipboard    Shares the current clipboard … [Share clipboard]
  Text or URL  [ text field ]                [Share text]
RECEIVE
  Items arrive as notifications …     [Check for shared items]
  "Another profile is sharing (last check)"  [Stop remote sharing]   (only if remote-server-active)
  Empty state when nothing reported.
```
Landscape: Send and Receive become two columns.

### Settings
Sections: **Security** (password status/field/save, authenticated-encryption switch) · **Privacy** (hide clipboard in notifications) · **Transport** (port) · **Diagnostics** (readiness, environment, ADB command only when required, Refresh).

### State matrix
| Operation | Initial | Loading | Success | Failure | Disabled/permission |
|---|---|---|---|---|---|
| Files | button | picker opens; copy runs async | banner "Active: …" | red banner | disabled + readiness banner explains |
| Clipboard | button | busy bar | green banner | red banner (e.g. empty clipboard) | same |
| Text | field | busy bar | field cleared by engine + green | red | button disabled while empty |
| Check | button | busy bar | blue/green message | red | disabled if transport blocked |
| Password | field | "Deriving key…" bar | green | red | button disabled while empty |
| Port | field | – | green | red with engine message | – |

### Accessibility
48 dp minimum targets (`Theme.touch-target`), accessible roles/labels/enabled on all custom controls, state never conveyed by colour alone, contrast ≥ 4.5:1 for body text on surfaces, banners and inline errors are text.

## Stage 3 — Design system (`ui/theme.slint`)
- **Colour** (dark-first): background `#0F1115`, surface `#171A21`, surface-high `#1F242D`, outline `#2B313C`, on-surface `#E6E9EF`, on-surface-variant `#A3ACBA`, primary `#7CACF8`, success `#5FD39A`, warning `#F2B84B`, error `#FF8A8A` (+ matching dark containers).
- **Spacing**: 4/8/16/24 dp (8 dp scale). **Radii**: 8/12/16. **Touch target**: 48. **Icon**: 24. **Elevation**: tonal (surface vs surface-high) — no shadows.
- **Type**: title 22/700, section label 13/700 (caps-free), body 15, secondary 13, caption 12.

Components (`ui/components/`): `app-button`, `app-bar`, `status-banner`, `feedback-banner`, `loading-indicator`, `empty-state`, `settings-section`, `switch-row`, `text-field`, `share-action-card`. Screens (`ui/screens/`): `share-screen`, `settings-screen`.
