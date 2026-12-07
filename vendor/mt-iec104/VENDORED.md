# mt-iec104 (vendored copy)

Source: `voltrus-explorers/crates/mt-iec104`, commit 13b6541 (branch `feat/iec104-explorer`, not merged yet).
The voltrus-explorers copy is the one to change; this copy follows it.

How the two repositories should share the crate (a git dependency, publishing it, or keeping this copy) is open:
`docs/specs/iec104-driver.md` section 8, question 1 (on branch `spec/grid-protocols`).

Licence: GPL-3.0-or-later, as in voltrus-explorers. `publish = false`, so `cargo deny` treats it as a private crate.
