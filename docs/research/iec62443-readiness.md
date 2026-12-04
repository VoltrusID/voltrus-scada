# IEC 62443 readiness

Where Voltrus SCADA (Core and the Enterprise add-on) stands against what a
buyer asks for in an RFQ for critical infrastructure at security level 2
(SL2), and what to do about it, in order. Assessed 2026-12-03 against Core
v0.53.0 and the Enterprise add-on checkout, from the code, not the docs.

## Why this matters

Buyers of water, power and other critical-infrastructure SCADA now write
IEC 62443 into the RFQ. A LinkedIn thread in December 2026 (an OT security
lead questioning Ignition and VTScada against Siemens, Rockwell, Schneider,
Emerson, ABB and Yokogawa) puts the questions plainly:

1. **Process:** is the vendor's development process audited against
   IEC 62443-4-1? VTScada answers with an exida assessment (2022) and
   Maturity Level 3.
2. **Product:** is the product certified against IEC 62443-4-2 (ISASecure CSA
   or a test lab) for a security level, or only self-attested?
3. **Vulnerabilities:** is there a real PSIRT (the vendor's security response
   team) with published advisories, or only release notes and CISA bulletins?
4. **Hardening:** does it ship hardened, or does reaching SL2 cost the
   integrator extra engineering hours?
5. **Lifetime cost:** over 20 years, do licence savings survive hardening,
   audit and patching costs?

VTScada's counter-argument, which applies to Voltrus even more: one product
holding the historian, alarms, redundancy, security and version control means
fewer components to patch, test and audit. Voltrus is one Rust binary with no
external database, no Java and no plugin marketplace. That is a real
argument, but only once questions 1–4 have answers on paper.

The standards involved:

| Part | Covers | Who it applies to |
|---|---|---|
| 62443-4-1 | Secure development lifecycle (8 practices: management, requirements, design, implementation, verification, defect management, update management, guidelines) | The vendor's process |
| 62443-4-2 | Technical security requirements per component (CR 1.1 … CR 7.8), graded SL1–SL4 | The product |
| 62443-3-3 | System requirements for a whole installation | The integrator and the site |
| EU Cyber Resilience Act | SBOM, vulnerability handling, reporting exploited vulnerabilities (24 h / 72 h / 14 days), secure by default | Products sold in the EU |

## Done in this branch

| Item | 62443 | Where |
|---|---|---|
| 12 open RustSec advisories in shipped dependencies fixed (SMTP injection in lettre, SQLite CVE, cookie nonce reuse, url, calamine, tokio, webpki-roots) and 1 critical npm advisory | 4-1 SUM, 4-2 CR 3.4 | `Cargo.toml`, `Cargo.lock`, `client/package-lock.json` |
| CI checked dependency **licences** only; now a `Security` workflow checks RustSec and npm advisories on every change and daily | 4-1 SVV, DM | `.github/workflows/security.yml` |
| `deny.toml` ignore list reviewed (was overdue since May 2026); each entry has a reason and what ends it | 4-1 DM | `deny.toml` |
| CycloneDX SBOMs for server, native console and web client in every release | 4-2 CR 7.8, CRA | `release.yml` `sbom` job |
| Signed build provenance (Sigstore) and `SHA256SUMS` for every release file | 4-2 CR 3.4, 4-1 SUM | `release.yml` `release` job, [release-integrity.md](../security/release-integrity.md) |
| Written vulnerability handling: targets, GitHub Security Advisories with CVE IDs, CRA reporting | 4-1 DM, SUM | [vulnerability-handling.md](../security/vulnerability-handling.md), `SECURITY.md` |
| Bug: embedded MQTT broker ignored the configured users (anyone could connect and publish). Now enforced | 4-2 CR 1.2 | `src/mqtt_broker/config.rs` |
| Bug: `db_encryption_key` never encrypted and logged that it had. Now logs an error saying the DB is not encrypted | 4-2 CR 4.1 | `src/storage/mod.rs` |

## 4-2 component requirements: current state

Verdicts for SL2. **Met**, **Partial**, **Not met**, or **Site** (left to the
network or the operator, and to be stated in the hardening guide). "Ent" is
the Enterprise add-on.

### FR1 Identification and authentication

| CR | State | Verdict |
|---|---|---|
| 1.1 Human user auth | Local accounts with Argon2id; users re-read on every request. Ent: OIDC, SAML, LDAP. **No MFA** (RE2): only if the external IdP enforces it. Shared demo and station accounts by design. | Partial |
| 1.2 Software/device auth | API keys (SHA-256 stored, scopes, expiry), device tokens, OPC UA client certs. MQTT broker auth now enforced. Modbus, S7, EtherNet/IP, BACnet, DNP3 have no authentication in the protocol (no DNP3 SAv5). | Partial |
| 1.3 Account management | Admin-only, audited, last admin protected. No account expiry or inactivity disable. | Met (basic) |
| 1.4 Identifier management | Unique names, API key identities | Met |
| 1.5 Authenticator management | Random first admin password, forced change. **Admin-created or admin-reset passwords: no minimum length, no forced change.** Ent: history and rotation. | Partial |
| 1.7 Password strength | Core: 8 bytes on self-service change only. Ent: full policy, **but only when the Part 11 feature is licensed and saved**; an IEC 62443 licence alone does not turn it on. | Core Not met, Ent Partial |
| 1.8 PKI certificates | OPC UA trust store in `pki/`. No CRL handling confirmed. HTTP server has no TLS of its own. | Partial |
| 1.9 Public-key auth strength | OPC UA validates in Sign/SignAndEncrypt; Basic256Sha256 only. Ent SAML still accepts **SHA-1** signatures. | Partial |
| 1.10 Authenticator feedback | Same message for unknown user and wrong password, 300 ms floor. Lockout 403 reveals that an account exists. | Met (minor gap) |
| 1.11 Unsuccessful login attempts | Per account+address, per address and per account limits, persisted | Met |
| 1.12 System use notification | `login_hint`, one line, no acknowledgement | Partial |
| 1.14 Symmetric key strength | HMAC-SHA256 with `auth_secret` (16 chars minimum, no entropy check); random per start if unset, which breaks sessions and encrypted secrets on restart | Partial |

### FR2 Use control

| CR | State | Verdict |
|---|---|---|
| 2.1 Authorization | Fixed role tiers per route, per-tag write policy (limits, reason, rate). **Custom roles are labels, not enforced.** `demo` role and `integration` API keys reach configuration routes: SMTP, egress, audit export, MQTT broker control. | Partial |
| 2.5 Session lock | None. Ent: idle logout only with Part 11 policy. | Not met |
| 2.6 Remote session termination | Disable, role change and password reset revoke sessions. No per-session list or kill. Access token survives logout up to 15 min. | Partial |
| 2.7 Concurrent session control | None | Not met |
| 2.8 Auditable events | Config, users, keys, tag writes with old/new value, login failures. **Not recorded:** successful login, logout, self password change, authorization failures (403). | Partial |
| 2.9 Audit storage capacity | Retention per log, disk usage shown; no low-disk alarm | Partial |
| 2.10 Response to audit failure | Queue drops when full and counts it; no alarm | Partial |
| 2.11 Timestamps | OS clock, UTC | Site (NTP) |
| 2.12 Non-repudiation | Ent e-signatures with re-authentication, recorded with an unkeyed hash | Partial (Ent) |

### FR3 System integrity

| CR | State | Verdict |
|---|---|---|
| 3.1 Communication integrity | **No built-in TLS for HTTP/WebSocket**: reverse proxy required. MQTT broker has no TLS. OPC UA sign/encrypt. Ent HA link TLS 1.3 + PSK. | Partial / Site |
| 3.2 Malicious code protection | Widget zips (JavaScript) not signature-checked; EDR exclusion helper | Site |
| 3.3 Security function verification | Audit chain verify endpoint, tests, Security workflow | Partial |
| 3.4 Software integrity | Core releases: provenance, checksums, SBOM. **Ent releases: checksums only.** Installers not code-signed. Licence files ed25519-signed. | Partial |
| 3.5 Input validation | Typed bodies, size limits, project validator, write policy | Partial (zip-bomb limits on imports not checked) |
| 3.6 Deterministic output | Quality flags on comms loss. **Queued writes can be delivered up to 30 min late** after comms return. | Partial |
| 3.7 Error handling | **500 responses send the full internal error chain to the client** | Partial |
| 3.8 Session integrity | HttpOnly, SameSite=Strict, rotating refresh tokens; no WebSocket Origin check | Partial (largely met) |
| 3.9 Audit protection | Unkeyed SHA-256 chain on `audit_log` only; security, alarm and command logs not chained | Partial |
| 3.10 Update support | Migrations and upgrade notes; no update notification | Partial |
| 3.12/3.13 Roots of trust | None to provision | Not met (SL2: lower priority) |

### FR4 Data confidentiality

| CR | State | Verdict |
|---|---|---|
| 4.1 Confidentiality | Passwords Argon2id, tokens hashed, AI key and git credentials AES-256-GCM. **Plaintext:** SMTP password (in `config.yaml`), MQTT users, OPC UA passwords, Ent hub keys and chat tokens. Backups unencrypted. No DB encryption (see the fix above). | Partial |
| 4.2 Information persistence | `factory-reset` removes the DB only; config, `pki/`, archives and backups stay | Partial |
| 4.3 Cryptography | Standard crates (argon2, ring, rustls, sha2); Ent SAML SHA-1 | Partial |

### FR5–FR7

| CR | State | Verdict |
|---|---|---|
| 5.1 Network segmentation | Server binds **0.0.0.0** by default; MQTT broker always 0.0.0.0. Outbound calls are opt-in except the device template catalog (GitHub) and the API docs page (jsDelivr). | Partial / Site |
| 6.1 Audit log access | API and CSV; **no syslog/SIEM forwarding** | Partial |
| 6.2 Continuous monitoring | Prometheus metrics; intrusion detector only logs. **Ent "IEC 62443 thresholds" for failed logins and rate limits are stored but never used.** | Partial |
| 7.1 DoS protection | Per-IP request limit, body limits; no request timeout, connection cap or WebSocket cap | Partial |
| 7.2 Resource management | Bounded queues, retention, broker limits | Partial |
| 7.3 Backup | CLI backup, unencrypted and unsigned; config snapshots via API | Partial |
| 7.4 Recovery | Restore with integrity check and pre-restore backup; Ent HA failover | Partial / Met (Ent) |
| 7.6 Security configuration | Hardening notes in `SECURITY.md`; no hardening guide | Partial |
| 7.7 Least functionality | All protocols compiled in; broker and HA off by default; MCP and OpenAPI on (authenticated) | Partial |
| 7.8 Component inventory | SBOMs in Core releases (this branch); not in Ent releases | Partial |

**Summary:** no CR is unaddressed by design except MFA, session lock and
concurrent sessions, but very few are fully met at SL2. That is typical of a
product that grew features first; the gaps are concrete and mostly small.

## Plan, in order

### 1. Fix what an assessor or pen tester finds in a day (weeks)

1. Stop sending internal error text in 500 responses; log it with an ID and
   return the ID.
2. Minimum length and forced change for admin-set passwords. Turn the
   Enterprise password and session policy on for an IEC 62443 licence, not
   only Part 11.
3. Take configuration routes that hold secrets (SMTP, egress, audit export,
   MQTT broker) away from the `demo` role and `integration` keys. Close the
   SMTP host-change path that lets a non-admin send the stored password to
   their own server.
4. Audit successful login, logout, password change and 403s. Wire the stored
   failed-login and rate-limit thresholds to something that acts (alarm,
   notification), or remove them from the UI.
5. Enterprise: refuse SHA-1 in SAML; add SBOM and provenance to the official
   release workflow like Core's; update the Enterprise `core` submodule (it is
   pinned at v0.51.0, before this branch's fixes).
6. Remove `/api/v1/health` device details for signed-out callers; same 401
   for locked and unknown accounts.

### 2. Secure by default (1–2 months)

1. Built-in TLS for HTTP and WebSocket (rustls, certificate files or a
   generated self-signed one), so an SL2 site does not depend on a proxy
   being set up right. TLS for the MQTT broker.
2. Default bind `127.0.0.1` for new installs (the installer and `station init`
   already do); listening on all interfaces becomes an explicit choice. A
   bind option for the MQTT broker.
3. Refuse to start with an `auth_secret` shorter than 32 characters or
   missing (generate and save one on first start instead of a per-start
   random one).
4. Encrypt stored device and SMTP credentials with the existing AES-GCM
   secrets store; take the SMTP password out of `config.yaml`.
5. Encrypted, signed backups.
6. TOTP second factor for local accounts (CR 1.1 RE2), session idle lock and
   a concurrent session limit in Core.
7. Syslog (RFC 5424) forwarding of audit and security events for a SIEM.
8. A hardening guide: one page per deployment (Linux service, Docker,
   Windows station) with the 62443-3-3 zone and conduit picture, which ports
   to open, what is Site responsibility per CR above.

### 3. Paper the process (in parallel, cheap)

The 4-1 practices mostly exist in how the project already works (PR review,
CI, tests, upgrade notes). An assessor needs them written down and
evidenced:

* Threat model for the server and the Enterprise add-on (data flows, trust
  boundaries, STRIDE per boundary), reviewed each release.
* Security requirements and secure coding rules (unsafe Rust policy, input
  limits, error handling) referenced from `CONTRIBUTING.md`.
* Security review checklist on PRs that touch auth, crypto, parsers or
  network listeners.
* Fuzzing for the protocol parsers and project import (cargo-fuzz), run in
  CI on a schedule.
* An external pen test once a year, findings tracked as advisories.
* The vulnerability handling process (done in this branch) with its records.

### 4. Certify (when a tender needs it; costs money)

1. **62443-4-1 process assessment** by a certification body (exida, TÜV,
   UL, or an ISASecure SDLA lab). This is what VTScada and Ignition have, and
   it is the cheaper first step: it audits the process from stage 3, and
   evidence from a few releases is needed. Target Maturity Level 2 first,
   then 3.
2. **62443-4-2 component certification** (ISASecure CSA or a lab
   certificate) at SL2 once stage 2 is done. This is what the major vendors
   have and Ignition and VTScada do not; having it would be a real
   differentiator for a newer vendor.
3. **Code signing**: Authenticode for the Windows installer, Apple Developer
   ID and notarisation for the macOS app. Needs paid certificates as CI
   secrets.

Which tenders actually demand certification (rather than a 62443 mapping
and a pen test report) should drive when stage 4 is paid for. Indonesian
utilities and BSSN requirements are worth checking before EU-focused work;
the CRA only applies if Voltrus is sold in the EU.

## Answer for an RFQ today

What can honestly be said now, and should be said that way:

* Single Rust binary with built-in historian, alarming, redundancy (Ent),
  version control and audit trail: few components to patch.
* Public vulnerability handling process with CVE advisories, daily
  dependency advisory checks, SBOMs and signed provenance for every release.
* A 4-2 self-assessment (this document, turned into a customer-facing
  matrix once stage 1 is done), with the Site responsibilities stated.
* No third-party 62443 certification yet; a roadmap with dates.

Do not claim SL2 compliance until stages 1 and 2 are done and an external
pen test agrees.
