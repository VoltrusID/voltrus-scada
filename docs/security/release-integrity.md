# Release integrity: provenance, checksums and SBOMs

Every Voltrus SCADA Core release on GitHub carries three things that let an
operator, an integrator or an auditor check what they install.

| File | What it proves |
|---|---|
| Build provenance (stored on GitHub, not a file in the release) | The file was built by `.github/workflows/release.yml` in `VoltrusID/voltrus-scada`, from a named commit and tag, on GitHub's runners. Signed with Sigstore. |
| `SHA256SUMS` and `*.sha256` | The download is complete and unchanged. |
| `*-sbom.cdx.json` | What the program is built from: every Rust crate and npm package, with version, licence and package URL (CycloneDX 1.5). |

## Check a download

With the GitHub CLI (2.49 or later):

```sh
gh attestation verify voltrus-core-v0.54.0-linux-x86_64.tar.gz \
  --repo VoltrusID/voltrus-scada
```

It succeeds only if the file's SHA-256 matches an attestation signed for this
repository's release workflow. Without network access to GitHub, download the
attestation bundle first (`gh attestation download`) and verify offline with
`--bundle`.

For a plain checksum check:

```sh
sha256sum -c SHA256SUMS --ignore-missing
```

## SBOMs

| File | Covers |
|---|---|
| `voltrus-core-<tag>-sbom.cdx.json` | The server (`voltrus`) and `modbus-sim`, every target platform |
| `voltrus-native-<tag>-sbom.cdx.json` | The native operator console (macOS app, Windows installer) |
| `voltrus-web-client-<tag>-sbom.cdx.json` | The web client embedded in the server (production npm packages) |

Feed them to any CycloneDX tool (Dependency-Track, `grype sbom:<file>`,
`osv-scanner --sbom <file>`) to match them against vulnerability databases
after the release, when new advisories appear.

## Code signatures

* macOS (since v0.55.1): the Studio app is signed with the Developer ID
  Application certificate (hardened runtime, secure timestamp), notarised by
  Apple and stapled, so it opens without the Gatekeeper prompt. The `voltrus`
  and `modbus-sim` binaries in the macOS Core archives are signed and
  notarised the same way; a bare binary cannot carry a stapled ticket, so
  Gatekeeper checks it online. Check a download with
  `spctl -a -vv "Voltrus SCADA.app"` and `xcrun stapler validate "Voltrus SCADA.app"`.
* Not signed yet: the Windows installer has no Authenticode signature, so
  SmartScreen warns on first run. The provenance above still proves where it
  came from. It needs a paid certificate held as a CI secret; see
  [../research/iec62443-readiness.md](../research/iec62443-readiness.md).

## How it is produced

* `sbom` job: `cargo cyclonedx --target all` for the Rust workspace, `npm
  sbom --omit dev` for the client. The job fails if an SBOM lists no
  components.
* `release` job: writes `SHA256SUMS`, then
  `actions/attest-build-provenance` attests every archive, installer, SBOM
  and the checksum file. It runs only for a pushed `v*` tag; dry runs build
  the SBOMs but publish and attest nothing.
