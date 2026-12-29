# Manual VM test checklist

Run these in a disposable Windows 11 VM with a wired/USB microphone. Do not run
them on a production machine. Each item is a pass/fail gate; stop at the first
failure and attach
`C:\Windows\ServiceProfiles\LocalService\AppData\Local\Temp\ApoStrip\apo.log`
plus the output of `apostrip-installer.exe list`.

## 1. Build and registration

1. Run `.\scripts\setup.cmd` (or `.\scripts\setup.ps1`) from an ordinary
   shell. It builds, installs on the recorded/default endpoint and starts the
   controller.
2. Confirm `apostrip.dll` has no `VCRUNTIME140.dll` import
   (`dumpbin /dependents` or `llvm-objdump -p`). It must be statically linked.
3. Run `apostrip-installer.exe list` and note the target capture endpoint ID.
4. Run `apostrip-installer.exe install --endpoint <id> --dll <path to apostrip.dll> --slot efx`.
   EFX is the design default. Some Windows 11 24H2 endpoints ignore it; if the
   APO does not load, rerun with `--slot sfx` (or `mfx`) and reopen the stream.
5. Confirm these keys exist:
   * `HKLM\SOFTWARE\Classes\CLSID\{6D2A9E4B-1C3F-4B7A-9E5D-8A0C2F6B1D47}\InprocServer32`
   * `HKLM\SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{6D2A9E4B-1C3F-4B7A-9E5D-8A0C2F6B1D47}`
   * `...\MMDevices\Audio\Capture\<id>\FxProperties` with the bound slot's keys:
     `{D04E05A6-594B-4FB6-A80D-01AF5EED7D1D}` and
     `{D3993A3F-99C2-4402-B5EC-A92A0367664B}` at suffix `,7` for EFX (default),
     `,5` for SFX, or `,6` for MFX.
6. Confirm the backup JSON exists under `%ProgramData%\ApoStrip\backup\` and the
   shared file `%ProgramData%\ApoStrip\shared_v2.bin` exists.
7. Run `apostrip-installer.exe status`: exactly one of the SFX/MFX/EFX bindings
   must be `bound`. Reinstalling must not leave the APO in a second slot
   (otherwise it processes the stream twice).

Pass: all keys and the backup exist, and `Audiosrv` restarted without error.

## 2. APO loads in audiodg

1. Start `apostrip.exe` and leave it open.
2. Open a capture stream (Voice Recorder, Teams test call, or anything except
   `wavproc`, which bypasses the APO).
3. Confirm the controller stops showing **APO not running** and the heartbeat
   advances.
4. Confirm
   `C:\Windows\ServiceProfiles\LocalService\AppData\Local\Temp\ApoStrip\apo.log`
   contains `code=1` (initialize) and `code=3 arg=<rate>` (locked). The APO runs
   as LOCAL SERVICE, so the log is not in the interactive user's `%TEMP%`.

Pass: heartbeat advances and the log shows the format. If not, check that
`audiodg.exe` is running and that the endpoint is not in raw mode.

## 3. Bypass is bit-exact

1. In the controller, turn the enable toggle off.
2. Record 10 seconds of a known signal through the capture endpoint into a
   float32 WAV.
3. Record the same signal with the APO uninstalled (or disabled).
4. Compare the two float32 files sample-by-sample.

Pass: identical samples (ignoring the recorder's own start offset). The
controller must show the chain disabled and the meters must still update.

## 4. Voices no longer duck

1. Enable the chain with the **Voice** preset.
2. Speak quietly at a constant distance for 10 seconds, then loudly for 10
   seconds, then quietly again.
3. Watch input/output peak and the compressor/limiter gain-reduction meters.

Pass: loud speech is compressed and limited, not ducked below the quiet speech
by a slow AGC. Quiet speech is not boosted into the limiter. Recovery after a
shout is governed by the compressor release (≈120 ms), not a multi-second slew.
There must be no audible pumping on steady speech.

## 4.1 HPF and gate

1. Open the **HPF** plugin window with the **Open** button in its box in the
   controller's **Chain** view. Set the HPF to 80 Hz, 24 dB/oct, Butterworth. Confirm the response graph
   rolls off below 80 Hz and is flat above.
2. In the **Gate** plugin window set threshold −45 dBFS, zone −6 dB, reduction
   −60 dB, attack 2 ms, hold 0 ms, release 100 ms.
3. Stay silent: the gate meter must show ≈60 dB reduction and the gate LED
   must be closed. There must be no audible hiss.
4. Speak normally: the gate must open on the first syllable (0 dB reduction)
   and close smoothly after the hold.
5. Stop for less than the hold time, then continue: the gate must stay open.
6. Switch to **LRX**: the HPF slope doubles. Confirm with the graph, not by ear.

Pass: no idle noise, no clipped first syllable, smooth transitions.

## 5. Limiter prevents clipping

1. In the **Limiter** plugin window set threshold −1 dBFS, lookahead 5 ms,
   attack 5 ms, release 5 ms, mode `Herm Thin`, linking 100 %.
2. Feed a loud transient (clap, or a +6 dBFS sine from a signal generator) and
   record float32 output.
3. Inspect the peak. No sample may exceed −1 dBFS + 0.05 dB, and there must be
   no NaN/Inf.
4. Repeat with all 12 modes and with linking 0 / 50 / 100 %.
5. Feed a 12 kHz sine at 48 kHz with a 45-degree phase; true peak must stay at
   or below the threshold (the 4x detector is the ceiling check).
6. Enable ALR. Feed −6 dBFS steady tone. The gain must settle below unity and
   the output level must move toward the ALR target; it must not boost.

Pass: ceiling holds in every mode, no clicks when the lookahead changes, ALR
regulates downward only.

## 6. Controller chain view, plugin windows, meters, persistence, absence

1. Confirm the controller shows the graph-only **Chain** view with stage
   toggles, the time graph and In/Out meters; there are no custom
   HPF/Gate/Compressor/Limiter parameter tabs.
2. Open each plugin window with the **Open** button in its **Chain** box and
   confirm the button changes to **Close**, knobs drag vertically, Shift is
   fine, double-click resets to the documented default, and closing the
   title-bar X tears down that stage. Clicking a box's checkbox must toggle the
   stage without opening its window. The chain graph, controls and APO must
   follow edits made in the native windows.
3. Open **About…** and confirm the version, embedded LSP version and repository
   link are shown; clicking the link opens the repository. Select text in each
   licence tab, copy with Ctrl+C, and right-click for the Copy / Copy all menu.
4. Change every setting, close the controller, reopen it. Values must be
   restored from the active device profile in `%APPDATA%\ApoStrip\settings.json`
   and pushed to the APO, including the full `lsp_plugins` control-port snapshot.
   Install on a second microphone and confirm each device keeps its own
   settings when moved back and forth; a simulated endpoint GUID change (same
   hardware) must relink to the old profile, not create a duplicate.
5. Load a legacy `settings.json` (one with `gate_open_dbfs`,
   `gate_close_dbfs`, `gate_attenuation_db` and the old limiter keys). It must
   migrate without a crash: the gate fields become threshold, zone and
   reduction, and the limiter fields map across.
6. Toggle stages with the checkboxes in the **Chain** boxes; the APO and any
   open plugin windows must follow.
7. Stop the audio stream (or stop `Audiosrv`). Within ~2 seconds the controller
   must show **APO not running** and keep retrying.
8. Restart the stream. The banner must clear without restarting the controller.
9. Confirm only one controller instance is used (the settings protocol is
   single-writer).

Pass: persistence, migration, presets, stale-heartbeat detection and recovery.

## 6.1 Microphone calibration

1. Open **Calibrate...**. Confirm the first stage shows **In** and **Out**
   horizontal meters with the same colours, RMS marker and peak-hold cap as the
   **Signal** pane, a green target band on **In** from -24 to -6 dBFS, and a
   red low-headroom band from -6 to 0 dBFS. With the Windows Levels slider at
   0 dB (or the hardware dial set for normal speech), the status should react
   sensibly to quiet and loud speech. Confirm a non-zero Windows level shows an
   amber "not 0 dB (click to set to 0)" button; clicking it moves the Windows
   Levels slider for the installed endpoint to 0.0 dB and disables the button.
   On a device whose range excludes 0 dB (e.g. +20 to +50 dB), confirm it moves
   to the closest supported level and disables the button.
2. Speak quietly: the status should ask you to raise the mic/interface gain
   dial; speak loudly so peaks go above -6 dBFS: the red band should be visible
   and the status should turn red with a low-headroom warning.
3. Speak at normal call loudness with a louder word: peaks inside the green band
   should show a green "looks good" status. Press **Continue**.
4. Confirm the quiet/speak/confirm stages use the same horizontal meters and
   still set the gate, compressor and loudness as before.
5. With a very quiet microphone, confirm calibration can apply up to +60 dB
   Loudness, warns when room noise plus makeup exceeds -45 dBFS, and shows a red
   warning if +60 dB still lands more than 1 dB below the -18 dBFS target.

## 7. Latency

1. With default settings at 48 kHz, read `GetLatency` (or the controller's
   status row). Expect ≈248 samples = 5.17 ms: 5 ms limiter lookahead + 8
   true-peak samples.
2. Enable gate or compressor lookahead. The reported latency must grow by the
   same amount and audio must still line up.
3. Bypass must report zero latency and be bit-exact.

## 8. Uninstall restores the endpoint

1. Run `apostrip-installer.exe uninstall --endpoint <id>`.
2. Confirm `FxProperties` matches the backup exactly.
3. Confirm the COM and `AudioEngine\AudioProcessingObjects` keys are gone.
4. Restart `Audiosrv`, record audio again, and confirm the microphone still
   works and the APO is no longer loaded.

Pass: the endpoint is back to its original state and audio is unaffected.

## 9. Single-file controller install (fresh PC)

1. Run `.\scripts\package.ps1`. Confirm only
   `dist\apostrip-single\apostrip.exe` is produced and its size is about 50 MiB
   (controller + APO DLL + pinned LSP runtime).
2. Copy only that one exe to the VM. Do not copy the DLL or the LSP runtime.
3. Start it as a normal user. The setup window opens with **Not installed** and
   a device list.
4. Choose the physical microphone and press **Install**. Accept the UAC prompt.
5. Confirm the status row becomes **Installed · idle**, then open a capture
   stream and confirm **Active** and moving meters.
6. Press **Setup...**, choose a different microphone, press **Move here**, and
   accept UAC. Confirm the old endpoint's `FxProperties` is restored and the
   new endpoint is bound.
7. Press **Remove** and confirm the registration and files are gone.

Pass: one file installs, moves, and uninstalls without the CLI or scripts.

## Automated tests

Run the portable crate tests on the development host (Linux or Windows; UI is
tested headlessly with egui, no GPU needed):

```sh
cargo test --locked -p apostrip-core -p apostrip-settings -p apostrip-ui \
  -p lsp-meta -p lsp-payload -p lsp-ports
```

The full workspace suite, including `shared/tests/seqlock.rs` (which links
against Windows APIs), runs in CI on `windows-latest` with
`cargo test --workspace --locked`.

| Check | What it proves |
|---|---|
| `biquad.rs` / `hpf.rs` | response matches the Butterworth closed form; LRX doubles the slope |
| `gate.rs` | open/close hysteresis, hold timing, reduction/makeup, lookahead |
| `compressor.rs` | static curve for 0 and −24 dB knee, ratio accuracy, ballistics |
| `limiter_lsp.rs` | ported LSP triangle/trapezoid test; ceiling in 12 modes at 3 rates |
| `chain.rs` | stage order, per-stage bypass, combined latency, reset |
| `no_alloc.rs` | `set_config`, `process`, `reset` allocate zero times |
| `apostrip-settings` | clamp/NaN/enum handling, preset stability, LSP port mapping |
| `shared/tests` | seqlock never tears a settings group (Windows workspace tests) |
| `apostrip-ui` | graph axis mapping, history/meter ballistics, headless chain paint |

The human VM checklist above still governs APO loading, endpoint installation,
live-device CPU and listening tests.
