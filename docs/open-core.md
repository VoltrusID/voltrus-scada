# Open core: what is free and what is paid

Voltrus SCADA is open core. This repository is the **Core**, licensed under
[AGPL-3.0-or-later](../LICENSE). A separate **Enterprise add-on** adds features
that integrators and regulated sites pay for. Its source is published in
[VoltrusID/voltrus-scada-enterprise](https://github.com/VoltrusID/voltrus-scada-enterprise)
under the Voltrus Enterprise License: you can read, build and evaluate it, but
production use needs a licence key. Official Voltrus
binaries are Core plus the add-on.

Pricing and plans: <https://voltrus.id/voltrus-scada>.

## What you get in Core

Everything one site needs to run, with no device, tag or retention limits, no
licence key and no calls to Voltrus servers:

| Area | In Core |
|---|---|
| Runtime | Single binary server, SQLite historian, compression and retention tiers, backup and restore |
| Protocols | Modbus TCP, MQTT (embedded broker), OPC UA, Siemens S7, EtherNet/IP, DNP3, IEC 60870-5-104, BACnet/IP |
| HMI | Grid, canvas, 3D digital twin and 2D SCADA editor dashboards, widgets, screens and layouts |
| Alarms | Priorities, shelving, deadband, on/off delay, acknowledgement, analytics |
| Data | Historian and trends, SPC (control, histogram, run charts), annotations, CSV and Excel import and export |
| Automation | Flow engine, scripts, recipes, command queue with retries and expiry, simulation mode |
| Integration | REST API (OpenAPI), Python and TypeScript SDKs, Prometheus, Grafana and BI endpoints, outbound webhooks, scheduled data egress |
| Operations | OEE and downtime, shift handover, asset inventory with NIS2 export, EDR and hardware compatibility tools, AI copilot (bring your own key: OpenAI, Anthropic, or any OpenAI-compatible server such as Ollama for offline use) |
| Security | Local accounts (Argon2), admin, demo, operator and viewer roles, API keys, rate limiting, audit log with old and new value of every setpoint change, SameSite=Strict session cookies and security headers |

## What the Enterprise add-on adds

Unlocked by a licence key bound to one site. Two plans:

| Feature | Integrator | Enterprise |
|---|:-:|:-:|
| White-label branding and theme editor | yes | yes |
| Scheduled PDF reports and Telegram alarm notifications (WhatsApp is no longer supported) | yes | yes |
| Alarm push to the Voltrus SCADA phone app, with acknowledge and live view from outside the site network ([docs/mobile.md](mobile.md)) | yes | yes |
| Multi-site hub | yes | yes |
| Energy: PLN bill shadow, and energy per work order (kWh, cost, kWh per unit, CO2 per order from MES, PLC, API or CSV; [ems.md](ems.md)) | yes | yes |
| Single sign-on (Active Directory, Azure AD, Okta, SAML 2.0, OIDC, LDAP) | | yes |
| 21 CFR Part 11 mode (electronic signatures, record checksums, policy) | | yes |
| IEC 62443 security audit mode (event log, thresholds, export) | | yes |
| Hot standby with automatic failover and config sync | | yes |
| RTSP video cameras | | yes |
| Support | standard | priority SLA |

Licence keys carry a tier and, for monthly plans, an expiry. A lapsed monthly key
keeps its features for a 7 day grace period and then the install falls back to
Core. **An invalid, expired or missing licence never limits Core.**
A per-site key may also carry the site it is issued for and an annual support
contract (`site`, `support_until`, derived `support`: `active`, `lapsed`, `none`
on `/api/license/status`); a lapsed contract is informational only.

## How the split is built

The core is both a library and the `voltrus` binary (one Cargo package).
`src/edition.rs` defines the extension seam:

```rust
voltrus::run(std::sync::Arc::new(MyExtension)).await
```

An [`Extension`](../src/edition.rs) can contribute HTTP routes (public, any user,
operator tier, configuration tier, admin), start background tasks, handle CLI subcommands, validate bearer
tokens from an identity provider, add sign-in providers, supply Telegram and WhatsApp delivery (`ChatSender`) and
resolve a licence into a `LicenseTier`. A sign-in provider (SAML, OIDC, LDAP) opens
the user's session with `api::auth::issue_session` (or `issue_session_with_policy`), the function local login uses,
so every session has the same cookies and lifetime. An external account found
with `Storage::get_or_create_user_by_external_id` comes back with its `disabled`
flag: deleting a single sign-on user does not keep them out (their next sign-in
creates the account again), so admins disable the account instead, and the
provider must refuse a disabled account (Enterprise does). A bearer token from `Extension::authenticate_bearer` is refused when a local account with the identity's user name exists and is disabled. The `voltrus` binary in this repository
runs with `edition::Community`: no add-on, no licence, nothing gated.

White-label branding is stored and served by the add-on (`/api/v1/settings/branding`),
but its hooks live in the core. The server-side helpers in `security::sanitization`
strip HTML from a title or subtitle and keep at most 200 characters (cut on a character
boundary, so any script and emoji are safe), refuse a logo whose image file is over
100 KB with a 400 (`sanitize_logo_input`, nothing is cut), and accept an accent colour
only as `#rgb` or `#rrggbb` (`sanitize_brand_color`). The web client applies a brand
to the header, the login page (logo, title, subtitle, and the accent on the Sign In
button), the browser tab title and the favicon (the logo, when it is an image data: URL
or an http(s) or same-origin link). Without branding, including when the endpoint
answers 403 or 404 in the Community edition, everything stays the Voltrus default.

The compliance features of the add-on (21 CFR Part 11 mode) plug into Core
through further hooks: password policy and expiry, idle and absolute session
timeouts, electronic signatures on tag writes, alarm acknowledgement and
shelving, recipe loads and mode switches, and add-on widgets on dashboards and
SCADA screens. Core asks the hooks and enforces their answers; their defaults
change nothing. The contract is in [edition-hooks.md](edition-hooks.md).

The Enterprise add-on is a separate crate that depends on this one and calls
`voltrus::run` with its own extension. It lives in
[VoltrusID/voltrus-scada-enterprise](https://github.com/VoltrusID/voltrus-scada-enterprise),
which pulls this repository in as a git submodule.

An extension can also run the process as one node of a redundant pair. It decides
the starting role in `Extension::resolve_node_role` and flips `node_role::set`
afterwards. While a node is not active (`node_role::is_active()` is false), the
core does not poll devices (unless the extension asks for passive polling), does
not write to devices by any path, skips history persistence, alarm evaluation,
retention, egress, OEE, the command queue and flows, and answers every HTTP write
except the paths the extension exempts with `503`. A single node is always
active, so the open core behaves exactly as before. `Storage::with_conn` and
`Storage::open_reader` give an extension the database access replication needs.

Things worth knowing:

* The **storage layer and data models are public**, including tables and
  columns used by add-on features (hub sites, cameras, report definitions,
  electronic signatures, security events). The behaviour built on them
  (handlers, rendering, signing, failover) lives in the add-on.
* `GET /api/license/status` is served by Core and always reports a tier and
  12 boolean flags (`white_label`, `theme_full`, `pdf_reporting`,
  `chat_notifications`, `mobile_push`, `multi_site`, `sso`, `sso_saml`, `cfr_part_11`,
  `iec_62443`, `ha`, `rtsp_video`). In Core all are `false`.
* The web client has the same seam: `client/src/edition/` loads an optional
  enterprise module (Vite alias `@voltrus/enterprise-client`) and falls back to a
  Community stub. Core UI works when the add-on endpoints return 404.
* Endpoints that exist only in the add-on are not in the OpenAPI document
  generated from this repository, so the SDKs generated from it cover Core only.
* The experimental Voltrus Gateway client integration (gRPC to a separate
  gateway process) is not part of Core.

## Licence and contributing

* Code in this repository: AGPL-3.0-or-later, see [LICENSE](../LICENSE) and
  [NOTICE](../NOTICE). The client SDKs under `sdks/` are MIT.
* If you run a modified version as a network service you must offer its source
  to its users (AGPL section 13). Plain use, including commercial use inside your
  company, needs nothing from us.
* Contributions need a DCO sign-off and a licence grant that keeps dual licensing
  possible, see [CONTRIBUTING.md](../CONTRIBUTING.md).
* "Voltrus" and the logo are trademarks of JoyoDigitama. The AGPL does not grant
  trademark rights. Forks must use a different name.
