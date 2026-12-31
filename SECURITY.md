# Security policy

## Supported versions

Security fixes go into the latest release of Voltrus SCADA Core. Please update
before reporting, and say which version you tested.

## Reporting a vulnerability

Do not open a public issue for a security problem.

* Preferred: use GitHub's private reporting on this repository
  (Security tab, "Report a vulnerability").
* Or email **support@voltrus.id** with the subject `SECURITY`.

Please include the version, how to reproduce, and the impact you see. If the
report involves a live system, do not access data that is not yours.

We aim to acknowledge reports within five business days, keep you updated on
the fix, and credit you in the release notes if you want. We ask for time to
ship a fix before details are made public. Fixed vulnerabilities are published
as GitHub Security Advisories with a CVE ID; the steps and target times are in
[docs/security/vulnerability-handling.md](docs/security/vulnerability-handling.md).

## Checking a release

Every release file has signed build provenance and the release includes
SBOMs (CycloneDX). Check a download with
`gh attestation verify <file> --repo VoltrusID/voltrus-scada`; details in
[docs/security/release-integrity.md](docs/security/release-integrity.md).

## Scope

In scope: the Core server, the web client, the SDKs and the default
configuration in this repository. The Enterprise add-on
([VoltrusID/voltrus-scada-enterprise](https://github.com/VoltrusID/voltrus-scada-enterprise),
source available) is in scope too; report problems in it through the same
channels.

Out of scope: findings that need an already compromised host, social
engineering, denial of service by sending very large traffic volumes, and
issues in third-party dependencies that are already tracked upstream (tell us
anyway if we ship a vulnerable version).

## Hardening notes for operators

* Set `auth_secret` to a long random value in the config file.
* Turn on HTTPS (`tls:` in the config, [docs/https.md](docs/https.md)), or run
  behind a TLS-terminating reverse proxy and set `cookie_secure` and
  `cors_origin` accordingly.
* Turn on two-step sign-in for admins ([docs/two-step.md](docs/two-step.md)).
* Change the generated admin password on first sign-in, and restrict who can
  reach the server port. Industrial networks should not be exposed to the
  internet.
* Wrong passwords lock an account only for the address they come from (10
  within 15 minutes); an address that fails across many accounts is locked
  out of sign-in, and an account attacked from many addresses makes new
  addresses wait while the user's usual ones keep working. Failures from
  the server's own machine (loopback) don't count against the address. Set
  `trusted_proxy` to match your reverse proxy so these limits see the real
  client address (docs/upgrade-notes.md has the numbers).
* To run a public demo, give the shared login the `viewer` role, list it in
  `shared_accounts` (its password and preferences can't be changed and wrong
  passwords never lock it; the per-address login limit still applies) and put
  the credentials in `login_hint`, which the sign-in page shows. Never list an
  admin: the server refuses to start.
