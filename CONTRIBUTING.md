# Contributing

## Setup

Windows 10/11 x64 with the MSVC toolchain and Windows SDK, plus Rust 1.95 or
newer:

```powershell
rustup target add x86_64-pc-windows-msvc
cargo build --workspace
```

Read `docs/DESIGN.md` and `KNOWN_LIMITATIONS.md` before changing the APO or the
DSP; both record contracts that are easy to break silently.

## Checks

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

`.\scripts\check.ps1` runs the same three checks.

CI runs them on `windows-latest`, then builds the pinned LSP runtime
and the single-file controller. Those are retained as the `lsp-bundle` and
`apostrip-single` workflow artifacts for 90 days, and the LSP runtime is cached
between runs until `scripts\build-lsp.ps1` changes.

Tests that need a real microphone, elevation or a disposable Windows VM are in
`docs/TESTING.md`; they are not expected to run in a pull request. Say which of
them you ran if your change touches installation, the audio engine or the
native LSP windows.

## Pull requests

* The APO's real-time path must stay allocation-free and panic-free; the
  counting-allocator tests in `apostrip-core` guard this.
* Keep the portable crates (`apostrip-core`, `apostrip-settings`, `lsp-meta`,
  `lsp-payload`) buildable without Windows where possible; CI runs on Windows.
* Update `KNOWN_LIMITATIONS.md` or the relevant `docs/` page when behaviour or
  a limitation changes.
* By contributing you agree that your code is licensed under
  AGPL-3.0-or-later. Ported Linux Studio Plugins code stays
  LGPL-3.0-or-later and keeps its headers; see `THIRD_PARTY_NOTICES.md`.
