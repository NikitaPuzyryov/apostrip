# ApoStrip

[![CI](https://github.com/NikitaPuzyryov/apostrip/actions/workflows/ci.yml/badge.svg)](https://github.com/NikitaPuzyryov/apostrip/actions/workflows/ci.yml)

A small Windows capture-endpoint Audio Processing Object (APO) that applies a
predictable dynamics chain ported from Linux Studio Plugins:

```
input ─ high-pass ─ gate ─ compressor ─ lookahead limiter ─ output
```

A single settings model drives the APO and the LSP-lookalike egui controller.
The chain is deliberately not an automatic gain controller: shouting
does not duck the signal, and recovery is the compressor's release, not a slew
limiter.

```
microphone -> audio engine -> apostrip.dll (in audiodg.exe) -> applications
                                   ^
                                   | shared memory (settings + meters)
                                   |
                            apostrip.exe (egui)
```

The APO runs inside `audiodg.exe`. It never talks to the GUI directly, never
needs the GUI to run, and allocates nothing on the real-time audio thread.

## Status

This is a hobby project that was largely slopped together with an AI coding
agent. Nobody else has audited it. It loads a DLL into `audiodg.exe` and asks
for elevation to write machine-wide registry keys, so read the code, run the
tests, and try it on a disposable machine before trusting it with a microphone
you care about.

## Layout

| Path | Contents |
| --- | --- |
| `apostrip-core/` | Pure DSP: biquad/HPF, gate, compressor, limiter, chain and the thin Rust processor wrapper. No Windows dependencies. |
| `apostrip-settings/` | Portable settings/meters, presets, `to_processor_config` (Rust DSP) and `to_lsp_ports` (LV2 chain). |
| `apostrip-ui/` | LSP-lookalike egui theme, graphs, meters and the graph-only `ChainEditor`. |
| `shared/` | `#[repr(C)]` shared-memory block, atomics, seqlocks, LSP snapshot, audio ring and security descriptor. |
| `lsp-host/` | In-process LV2 DSP and native UI host for the pinned LSP runtime. |
| `lsp-meta/` | Portable generated port metadata for the four LSP plugins. |
| `lsp-payload/` | Pack/unpack the pinned LSP LV2 runtime for the single-file installer. |
| `apo/` | The `cdylib` loaded by `audiodg.exe`: COM server, format negotiation, RT processing, LSP chain plus Rust fallback. |
| `controller/` | egui/eframe GUI: graph-only chain view and time/GR graphs, native LSP plugin windows, live meters, presets, microphone calibration, JSON persistence. |
| `installer/` | Shared install engine (`apostrip_installer` library) plus the CLI frontend: list capture endpoints, register COM, bind the EFX slot, backup/restore. |
| `tools/wavproc/` | Offline WAV processor used to verify the Rust DSP without a VM. |
| `tools/lsp-ui-demo/` | Offline Windows host for LSP DSP/native-UI A/B checks. |
| `tools/lsp-ports/` | Regenerates `lsp-meta` port metadata from an LSP LV2 bundle. |
| `tools/apo-stress/` | Shared-block settings sweep and meter soak helper. |
| `scripts/` | Build/install/uninstall/check helpers. |
| `docs/` | Design notes, verified facts, LSP state schema, and the manual VM test checklist. |

## Build

Windows 10/11 x64 with the MSVC toolchain and Windows SDK, and Rust 1.95 or
newer (eframe raises the MSRV above the workspace default).

```powershell
rustup target add x86_64-pc-windows-msvc
.\scripts\build.ps1          # cargo build --workspace --release
```

Artifacts:

* `target\release\apostrip.dll`
* `target\release\apostrip.exe`
* `target\release\apostrip-installer.exe`
* `target\release\wavproc.exe`
* `dist\apostrip-single\apostrip.exe` (single-file build from `package.ps1`)

The workspace sets `-C target-feature=+crt-static` for the MSVC target so the
APO has no VC++ runtime dependency.

The installed APO runs the pinned LSP dynamics chain. `.\scripts\build-lsp.ps1`
fetches and builds LSP 1.2.38 into `dist\lsp`; `package.ps1` embeds that runtime.
If it is missing or fails to instantiate, the APO logs `LOG_LSP_FALLBACK` and
processes with the built-in Rust DSP instead.

## Install (elevated)

### Single-file build (recommended for distribution)

`.\scripts\package.ps1` builds the APO and embeds it together with the pinned
LSP 1.2.38 LV2 runtime into `dist\apostrip-single\apostrip.exe`
(about 50 MiB). Then run the resulting exe as a normal user:

* it shows **Not installed** and opens the setup window on first run;
* choose the recording device and the effect slot;
* **Install** elevates itself, installs the LSP runtime under
  `%ProgramData%\ApoStrip\lsp\<version>`, copies and registers the DLL, and
  binds the endpoint;
* **Move here** restores the previous endpoint and installs on the new one;
* **Remove** uninstalls and removes the runtime unless **Keep the installed APO
  files** is ticked.

No separate runtime install step is needed; the setup window shows whether the
runtime is ready. Headless install/uninstall (elevated):

```powershell
.\dist\apostrip-single\apostrip.exe --install --endpoint "{...}" --slot efx
.\dist\apostrip-single\apostrip.exe --uninstall --endpoint "{...}"
```

### Development install

The simplest development path builds, installs and starts the controller
in one command:

```powershell
.\scripts\setup.cmd
# or from PowerShell:
.\scripts\setup.ps1
```

`setup.cmd` is double-clickable. It requests elevation, keeps the elevated
window open with its output, and reuses the previously installed endpoint. To
choose an endpoint explicitly:

```powershell
.\scripts\setup.ps1 -Endpoint "{0.0.1.00000000}.{...}" -Slot sfx
```

Manual steps, if you prefer:

```powershell
cargo build --workspace --release
.\target\release\apostrip-installer.exe install
```

`apostrip-installer.exe install` resolves `apostrip.dll` and the endpoint before
requesting elevation, passes absolute paths to the elevated child, waits for it,
and reports its exit code. Reinstalling removes any older ApoStrip binding from
the other EFX/MFX/SFX slots first, so the chain is not applied twice. The
installer backs up the endpoint's `FxProperties` on disk and under
`HKLM\SOFTWARE\ApoStrip\Backup`; `uninstall` restores the values. To bind a
different endpoint or slot:

```powershell
.\target\release\apostrip-installer.exe install --endpoint "{0.0.1.00000000}.{...}" --slot sfx
```

EFX is the default. On some Windows 11 24H2 endpoints EFX is ignored and only
SFX or MFX is instantiated; in that case rerun with `--slot sfx` (or `mfx`) and
reopen the stream. `scripts\install.ps1` and `scripts\uninstall.ps1` wrap the
same commands with the build paths filled in.

## Controller

Run `apostrip.exe` as the interactive user. It opens the shared block
at `%ProgramData%\ApoStrip\shared_v2.bin` (created by the installer or by the
APO). If the APO has not loaded yet, or its heartbeat is stale, the window shows
**APO not running** and keeps retrying. The controller needs OpenGL 2.0; without
it, `egui_glow` refuses to start (the APO itself is unaffected).

The top row shows the installation state (**Not installed**, **Installed ·
idle**, **Active**) and the **Setup...** device picker. Software devices (CABLE,
Voicemeeter, Steam Streaming) are tagged **[virtual]** and dimmed. When several
devices share a friendly name, the picker appends the adapter name so the rows
are distinguishable.

Settings are persisted per user in `%APPDATA%\ApoStrip\settings.json`, one
profile per recording device, and pushed to the APO through a seqlock. Each
profile stores the ApoStrip fields plus the full input control-port state of all
four LSP plugins (`lsp_plugins`), so switching devices or restarting restores
that device's native plugin controls. If Windows re-enumerates the installed
device under a new endpoint GUID, the controller follows the hardware to its
old profile and otherwise asks before creating a fresh one. Only one controller
instance is supported; last writer wins.
**Settings file > Save to file…** writes the current chain and every plugin
control to a portable single-chain preset JSON file, and **Load from file…**
makes that preset live for the active device immediately. See
`docs/LSP-STATE.md` for both schemas.

Each `HPF`, `Gate`, `Compressor` and `Limiter` box in the **Chain** view has an
**Open** button that opens the real LSP UI for that stage; the button changes to
**Close** while the window is open (closing the window with its title-bar X also
tears that stage down). The checkbox inside a box enables or bypasses the stage.
The **Chain** view also keeps the time graph (with limiter gain reduction
overlaid), meters and stage toggles. Changes made in a native plugin window are
mapped back to `Settings` with
`apostrip_settings::apply_lsp_port` where the port is ApoStrip-owned and
published through the shared LSP snapshot; changes from the APO or controller
are pushed into open widgets. **About…** shows the ApoStrip and embedded LSP
versions, a link to the repository, and the embedded license and third-party
notice texts.

**Calibrate:** measures the microphone instead of asking you to set controls by
hand. It first shows an input-level check with horizontal copies of the
**Signal** pane's **In** and **Out** meters: read in your normal call voice,
including a louder word or two, and adjust the microphone level in Windows
Sound settings or the gain dial on a USB mic / audio interface until loud peaks
sit in the green band (−24 to −6 dBFS, 6–24 dB headroom) and stay out of the
red band (above −6 dBFS, less than 6 dB headroom), then press **Continue** (or
**Skip level check**). Normal speech RMS can stay much lower; gain staging is
peak-based. Start an app that uses the microphone, stay quiet for two seconds
while it measures the room, then read the sentence on screen until the bar
finishes (about seven seconds). It sets the gate above the room and the
compressor below the loudest speech block, then corrects the makeup (up to
+60 dB) so active speech lands at about −18 dBFS RMS. The **Loudness** slider
is the compressor's makeup gain. If the makeup also lifts the measured room
noise above −45 dBFS, or the +60 dB ceiling still cannot reach the target, the
Done step warns and shows the estimated level.

### Gain staging

Aim for call/loud-speech peaks in the green band (−24 to −6 dBFS), below the
red band starting at −6 dBFS (less than 6 dB headroom); normal speech RMS can
be much lower.

- On a USB microphone or audio interface, use the hardware gain dial for the
  coarse level first.
- The Windows capture slider is often shown as a percentage. Open `mmsys.cpl`
  → **Recording** → your microphone → **Properties** → **Levels**, then
  right-click the slider and switch it to **dB**. 100% is often **+30 dB**; set
  it near **0.0 dB** (negative values attenuate) and use it only as a trim after
  the hardware dial.
- If the driver only exposes a percentage, use the calibration gain-stage meter
  to find a setting that keeps peaks in the band.
- The calibration gain stage's Windows level button shows the current endpoint
  level: it is amber with a "not 0 dB" warning and click-to-set hint when the
  slider is non-zero, and disabled once it is at 0 dB. Clicking it sets the
  installed capture endpoint's Windows Levels slider to 0 dB through Core
  Audio, or to the closest supported level when the driver does not offer
  0 dB (the minimum for positive-only ranges such as webcam +20…+50 dB).
  Hardware gain dials are left untouched.

## Offline verification

```powershell
# Voice preset (the shipped default).
.\target\release\wavproc.exe --in mic.wav --out mic-voice.wav --trace trace.csv

# LSP metadata defaults, with the limiter ALR on.
.\target\release\wavproc.exe --in mic.wav --out mic-lsp.wav --limiter-threshold-db 0 --alr

# Everything except the limiter, for A/B checks.
.\target\release\wavproc.exe --in mic.wav --out mic-no-lim.wav --no-limiter

# Bit-exact passthrough.
.\target\release\wavproc.exe --in mic.wav --out mic-bypass.wav --bypass
```

`--bypass` is bit-exact for finite float samples. The unit tests include a
counting allocator that proves `Processor::process`, `set_config` and `reset`
never allocate. `--trace` writes one CSV row per block: time, input RMS, gate,
compressor and limiter gain reduction, and the three active flags.
`scripts/plot_trace.py` renders a simple SVG from that CSV.

## Documentation

* [`docs/DESIGN.md`](docs/DESIGN.md) — verified Windows facts, decisions, and deviations.
* [`docs/TESTING.md`](docs/TESTING.md) — the manual VM test checklist.
* [`KNOWN_LIMITATIONS.md`](KNOWN_LIMITATIONS.md) — what this deliberately does not do.
* [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) — LSP (LGPL v3) port notices and
  reference revisions.
* [`docs/PORT_NOTES.md`](docs/PORT_NOTES.md) — reference pins, measured goldens and
  deviations.
* [`docs/LSP-STATE.md`](docs/LSP-STATE.md) - the central settings file schema and shared snapshot.

## Contributing

See [`CONTRIBUTING.md`](CONTRIBUTING.md) for build checks and pull-request
expectations. Report security issues privately via [`SECURITY.md`](SECURITY.md),
not a public issue.

## License

AGPL-3.0-or-later; see `LICENSE`. The gate, compressor, limiter and high-pass
filter in `apostrip-core` are ports of Linux Studio Plugins DSP units and remain
LGPL-3.0-or-later; see `LICENSE.LESSER` and `THIRD_PARTY_NOTICES.md`.
