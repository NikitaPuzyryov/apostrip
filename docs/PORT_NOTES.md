# Port notes: LSP dynamics chain

This is the port log for the Linux Studio Plugins DSP units in `apostrip-core` and
the dark `modern.xml` theme in `apostrip-ui`. Everything below was read from
source, not remembered.

## Reference pin

| Repository | Version | Commit | Used for |
|---|---|---|---|
| [`lsp-dsp-units`](https://github.com/sadko4u/lsp-dsp-units) | 1.0.39 | `b7a2475` | Gate, Compressor, Limiter, Filter DSP |
| [`lsp-dsp-lib`](https://github.com/sadko4u/lsp-dsp-lib) | 1.1.2 | `9ddc099` | SIMD helpers (math only, not ported) |
| [`lsp-plugins-gate`](https://github.com/sadko4u/lsp-plugins-gate) | 1.0.40 | `4b5c5b8` | gate parameters, UI layout |
| [`lsp-plugins-compressor`](https://github.com/sadko4u/lsp-plugins-compressor) | 1.0.41 | `1476cec` | compressor parameters, UI layout |
| [`lsp-plugins-limiter`](https://github.com/sadko4u/lsp-plugins-limiter) | 1.0.38 | `bf8f453` | limiter parameters, modes, UI layout |
| [`lsp-plugins-filter`](https://github.com/sadko4u/lsp-plugins-filter) | 1.0.25 | `0b19d31` | HPF parameters, UI layout |
| [`lsp-tk-lib`](https://github.com/sadko4u/lsp-tk-lib) | 1.0.37 | `a738d2b` | knob / graph / meter widget geometry |
| [`lsp-plugins-shared`](https://github.com/sadko4u/lsp-plugins-shared) | 1.0.40 | `970d2b2` | `modern.xml` palette, UI includes |

Re-clone:

```sh
mkdir -p /tmp/opencode/lsp && cd /tmp/opencode/lsp
for r in lsp-dsp-units lsp-dsp-lib lsp-plugins-gate lsp-plugins-compressor \
         lsp-plugins-limiter lsp-plugins-filter lsp-tk-lib lsp-plugins-shared; do
  git clone --depth 1 https://github.com/sadko4u/$r
done
```

Key source files:

- `lsp-dsp-units/src/main/dynamics/Gate.cpp`
- `lsp-dsp-units/src/main/dynamics/Compressor.cpp`
- `lsp-dsp-units/src/main/dynamics/Limiter.cpp`
- `lsp-dsp-units/src/main/filters/Filter.cpp`
- `lsp-dsp-units/src/test/utest/dynamics/limiter.cpp` (the ported oracle test)
- `lsp-plugins-{gate,compressor,limiter,filter}/res/main/ui/plugins/...`
- `lsp-plugins-shared/res/main/schema/modern.xml`

## Port log

### `apostrip-core/src/biquad.rs` / `hpf.rs`

Butterworth high-pass design from `Filter.cpp`: Q values, `calc_bwc_filter`
coefficients, `hermite_cubic`, `hermite_quadratic`, `quadratic_knee`. The
cascade is the LSP Butterworth cascade; Linkwitz-Riley duplicates the full-order
cascade, matching the LSP plugin's LRX mode. No RLC filter mode (not exposed by
the LSP filter plugin UI we mirror).

### `apostrip-core/src/gate.rs`

`Gate.cpp` with one LSP curve per threshold/zone pair (the hysteresis-off case).
The zone is both the close offset and the knee width. Attack/release use the LSP
ballistic coefficient `1 - exp(ln(1-√½) / samples)`; after the configured time
the envelope covers `1-1/√2` of the distance, which is why a long Release reads
as a long lead-in before the knee starts attenuating. Hold is a sample counter.
Reduction and makeup are linear gains applied to the curve. Lookahead is a
preallocated per-channel ring.

Deliberate simplifications:

- LSP can run separate open and close curves; this port runs one curve and a
  two-state machine. The audible behaviour is the same for a normal gate and
  the UI has one threshold/zone pair.
- The hold timer is reset only on a rising detector (`envelope > peak`), not on
  equality. A steady below-threshold level cannot keep the hold alive forever.
- Gate makeup is applied to the audio but the gain-reduction meter tracks the
  pre-makeup curve gain, like the compressor.

### `apostrip-core/src/compressor.rs`

`Compressor.cpp` downward mode only. `release_threshold` is zero, so every
downward envelope move uses `tau_release`. The knee is the LSP quadratic Hermite
in the log domain. Hold and lookahead mirror the gate. Makeup is applied to the
audio, but the gain-reduction meter and `gain()` use the pre-makeup compression
gain, matching the LSP plugin where makeup is a post-stage and does not hide
gain reduction. Ratio accuracy is asserted in the unit tests, including a
makeup regression test.

Not ported: upward compression, sidechain inputs, mid/side.

### `apostrip-core/src/limiter.rs`

Full port of `dspu::Limiter`: lookahead gain buffer, `Sat` / `Exp` / `Line`
patches, all 12 modes (`HERM`/`EXP`/`LINE` × `THIN`/`WIDE`/`TAIL`/`DUCK`), knee
lowering every 32 peaks, and ALR. The buffer is sized at construction for the
maximum lookahead, so changing lookahead at runtime never allocates.

Deviations:

- No 2x–8x oversampling chains. The chain runs a 4x true-peak interpolator on
  the sidechain instead, which keeps the ceiling honest without duplicating the
  whole limiter per oversampled phase.
- No dither.
- `ms_to_samples` uses floor, matching LSP's integer assignment.
- ALR is a downward regulator, exactly as in LSP; the test asserts that a signal
  below its target is pulled down, not boosted.

`apostrip-core/tests/limiter_lsp.rs` ports
`lsp-dsp-units/src/test/utest/dynamics/limiter.cpp`: triangle and trapezoid
peaks, threshold 0.5, 5 ms lookahead, 1.5 ms attack/release, `HERM_THIN`,
ceiling and latency checks. It also holds the ceiling for all 12 modes at
44.1/48/96 kHz.

### `apostrip-core/src/chain.rs`

The chain the plugins actually run:

```text
HPF → gate → compressor → true-peak limiter (per channel) → linked gain
```

One `Limiter` per channel produces a per-block gain array; the chain applies
LSP's link formula across arrays and then multiplies the lookahead-plus-true-peak
delayed input. Latency is `limiter lookahead + 8` samples (≈5.17 ms at 48 kHz).

### `apostrip-ui/`

The palette is `modern.xml` verbatim (the dark theme LSP ships by default and Easy Effects embeds). The graph grid, segmented meters and group frames follow `lsp-tk-lib` and the plugin UI XMLs. Per-plugin knobs, switches and panels are the unmodified native LSP LV2 UI rendered by `lsp-host`, not a Rust reimplementation. The bundled font is Noto Sans Display (SIL OFL) so the chain view reads as LSP rather than default egui.

Deviations: the chain/time graphs and meters are redrawn with egui primitives rather than the LSP widget toolkit, so glyph rasterization and sub-pixel spacing differ. Palette, graph shapes and meter geometry match.

## Tests

`cargo test --locked -p apostrip-core -p apostrip-settings -p apostrip-ui -p
lsp-meta -p lsp-payload -p lsp-ports` covers the DSP oracle tests, analytic
response checks, settings clamp/preset/LSP-port tests and the UI graph, meter
and headless-paint helpers. The `shared` seqlock test runs in
`cargo test --workspace --locked` on Windows CI. `no_alloc.rs` drives
`set_config`, `process` and `reset` for 100 blocks at 44.1/48/96 kHz and asserts
zero allocations.

## Known gaps

- No live Windows host/audio-engine smoke test in CI; `windows-latest` builds
  and runs the full workspace tests, while loading the APO in `audiodg.exe` and
  live-device checks remain manual (`docs/TESTING.md`).
- Limiter oversampling is intentionally absent; if a host needs it later, add it
  inside `Limiter` rather than in the chain.
