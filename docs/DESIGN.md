# Design and verified facts

Verified on 2026-11-22 against the Windows SDK headers installed at
`C:\Program Files (x86)\Windows Kits\10\Include\10.0.22621.0`, the current
Microsoft Learn audio documentation, the Microsoft `Windows-driver-samples`
SwapAPO sample, and the production EqualizerAPO registration code. Facts that
could not be confirmed from an authoritative source are called out explicitly.

## 1. Why EFX

Windows exposes three APO slots: SFX (stream), MFX (mode), and EFX (endpoint).
We bind the capture endpoint's **EFX** slot with
`PKEY_FX_EndpointEffectClsid`.

Reasons:

* EFX is endpoint-wide: the effect is associated with the endpoint rather than
  with a particular application's stream or a particular processing mode.
* The alternative, SFX/MFX, requires deciding which processing mode each
  capture stream uses. EFX avoids that per-application mode dependence.
* EFX is the slot the SwapAPO sample documents for endpoint effects, and the
  property keys are stable.

Trade-off, recorded as a limitation: EFX streaming advertises only
`AUDIO_SIGNALPROCESSINGMODE_DEFAULT`. Raw mode bypasses APOs, so a client that
opens the microphone in raw mode will not get the dynamics chain. See
`docs/../KNOWN_LIMITATIONS.md`.

**Runtime finding (Windows 11 IoT 24H2, VB-Audio CABLE capture endpoint).**
Writing the EFX values (`{D04E05A6-...},7` and `{D3993A3F-...},7`) did not make
`audiodg` load the APO at all; there was no module, no log, and no event. The
same CLSID bound as **SFX** (`{D04E05A6-...},5` plus
`{D3993A3F-...},5`) loaded and processed correctly. The installer therefore
accepts `--slot efx|sfx|mfx` (default `efx`); use `--slot sfx` when EFX is
ignored. The slot choice does not change the DSP or the format contract.

## 2. Verified COM contract

From `um/audioenginebaseapo.h` (SDK 10.0.22621.0):

| Interface | IID | Methods |
| --- | --- | --- |
| `IAudioProcessingObject` | `{FD7F2B29-24D0-4B5C-B177-592C39F9CA10}` | `Reset`, `GetLatency`, `GetRegistrationProperties`, `Initialize`, `IsInputFormatSupported`, `IsOutputFormatSupported`, `GetInputChannelCount` |
| `IAudioProcessingObjectConfiguration` | `{0E5ED805-ABA6-49C3-8F9A-2B8C889C4FA8}` | `LockForProcess`, `UnlockForProcess` |
| `IAudioProcessingObjectRT` | `{9E1D6A6D-DDBC-4E95-A4C7-AD64BA37846C}` | `APOProcess`, `CalcInputFrames`, `CalcOutputFrames` |
| `IAudioSystemEffects` | `{5FA00F27-ADD6-499A-8A9D-6B98521FA75B}` | marker, no methods |
| `IAudioMediaType` | `{4E997F73-B71F-4798-873B-ED7DFCF15B4D}` | `IsCompressedFormat`, `IsEqual`, `GetAudioFormat`, `GetUncompressedAudioFormat` |

`IAudioProcessingObjectVBR` is **not** exposed. The host must never see it for
this APO; exposing it changes the host's buffer-size contract.

`IAudioProcessingObject::GetRegistrationProperties` returns a pointer through an
out-parameter. The SDK reference page states "The caller must free the memory
returned by `GetRegistrationProperties`", so the block is allocated with
`CoTaskMemAlloc` on each call and filled from a plain value. Returning a
process-lifetime static (the SwapAPO sample's shape) would hand the audio engine
a pointer it then frees, so it is not used here.

The DLL exports exactly `DllGetClassObject` and `DllCanUnloadNow`, matching
`SwapAPODll.def`. There is no `GetAPOProperties` export requirement for a
normally registered APO; registration metadata lives in the registry.

### 2.1 COM aggregation

`audiodg` activates APOs as **COM aggregates**: it calls
`IClassFactory::CreateInstance` with a non-null outer unknown and asks for
`IID_IUnknown`, then queries the APO interfaces through that inner unknown.
Rejecting the outer with `CLASS_E_NOAGGREGATION` made the host fail the stream;
returning a non-aggregatable object made `audiodg.exe` crash. The
`#[implement]` object is therefore wrapped in custom vtables that mirror
EqualizerAPO's `INonDelegatingUnknown` pattern:

* the factory returns a **non-delegating** `IUnknown` for the outer;
* the interface views handed out delegate `QueryInterface` and
  `AddRef`/`Release` to the outer;
* the DSP object itself is held as a normal (non-aggregatable) inner object.

This is verified in the VM: the DLL loads, `Initialize` runs, and
`LockForProcess` succeeds. The wrapper lives in `apo/src/lib.rs` under
"Aggregation-aware COM wrapper".

## 3. Verified structures and constants

From the same headers:

* `APO_REG_PROPERTIES` fields: `clsid`, `Flags`, `szFriendlyName[256]`,
  `szCopyrightInfo[256]`, `u32MajorVersion`, `u32MinorVersion`,
  `u32MinInputConnections`, `u32MaxInputConnections`,
  `u32MinOutputConnections`, `u32MaxOutputConnections`, `u32MaxInstances`,
  `u32NumAPOInterfaces`, `iidAPOInterfaceList[1]`.
* `APO_FLAG_DEFAULT = SAMPLESPERFRAME_MUST_MATCH | FRAMESPERSECOND_MUST_MATCH |
  BITSPERSAMPLE_MUST_MATCH = 0x0000000E`.
* `APO_FLAG_INPLACE = 0x00000001`.
* `APO_CONNECTION_PROPERTY`: `pBuffer: UINT_PTR`, `u32ValidFrameCount`,
  `u32BufferFlags`, `u32Signature`.
* `APO_CONNECTION_DESCRIPTOR`: `Type`, `pBuffer`, `u32MaxFrameCount`,
  `pFormat`, `u32Signature`.
* `APO_BUFFER_VALID = 1`, `APO_BUFFER_SILENT = 2`, `APO_BUFFER_INVALID = 0`.
* `IAudioProcessingObject::Initialize` takes `(UINT32 cbDataSize, BYTE* pbyData)` in
  that order; `pbyData` points at an `APOInitBaseStruct` (or a larger
  `APOInitSystemEffects2`).
* `UNCOMPRESSEDAUDIOFORMAT`: `guidFormatType`, `dwSamplesPerFrame`,
  `dwBytesPerSampleContainer`, `dwValidBitsPerSample`, `fFramesPerSecond`,
  `dwChannelMask`.
* Float32 subtype: `KSDATAFORMAT_SUBTYPE_IEEE_FLOAT =
  {00000003-0000-0010-8000-00AA00389B71}`.

The `windows` crate 0.62.2 (`Win32::Media::Audio::Apo`) exposes all of these
with matching layouts and the `_Impl` traits used below, so the COM vtables are
generated rather than hand-written.

## 4. Registration

For development and the test VM, registration is direct registry writes. The
distribution route is different and is documented in section 9.

### 4.1 COM server

```
HKLM\SOFTWARE\Classes\CLSID\{6D2A9E4B-1C3F-4B7A-9E5D-8A0C2F6B1D47}
    (Default) = "ApoStrip"
    \InprocServer32
        (Default) = <absolute path to apostrip.dll>
        ThreadingModel = "Both"
```

### 4.2 APO metadata

The APO metadata key is `HKCR\AudioEngine\AudioProcessingObjects\{CLSID}`
(`HKCR` is the merged `HKLM\SOFTWARE\Classes` view). This path is used by the
SwapAPO sample and by EqualizerAPO's production installer; it is not restated
on a single current Microsoft Learn page, so it is marked **verified by sample
and production implementation** rather than by prose documentation.

Values written:

| Value | Type | Value |
| --- | --- | --- |
| `FriendlyName` | `REG_SZ` | `ApoStrip` |
| `Copyright` | `REG_SZ` | `AGPL-3.0-or-later` |
| `MajorVersion` | `REG_DWORD` | `1` |
| `MinorVersion` | `REG_DWORD` | `0` |
| `Flags` | `REG_DWORD` | `0x0000000F` (`APO_FLAG_DEFAULT \| APO_FLAG_INPLACE`) |
| `MinInputConnections` | `REG_DWORD` | `1` |
| `MaxInputConnections` | `REG_DWORD` | `1` |
| `MinOutputConnections` | `REG_DWORD` | `1` |
| `MaxOutputConnections` | `REG_DWORD` | `1` |
| `MaxInstances` | `REG_DWORD` | `0xFFFFFFFF` |
| `NumAPOInterfaces` | `REG_DWORD` | `1` |
| `APOInterface0` | `REG_SZ` | `{FD7F2B29-24D0-4B5C-B177-592C39F9CA10}` |

### 4.3 Endpoint binding

The endpoint key is
`HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture\{endpoint}\FxProperties`.

| Value | Meaning |
| --- | --- |
| `{D04E05A6-594B-4FB6-A80D-01AF5EED7D1D},7` | `PKEY_FX_EndpointEffectClsid` — our CLSID |
| `{D3993A3F-99C2-4402-B5EC-A92A0367664B},7` | `PKEY_EFX_ProcessingModes_Supported_For_Streaming` — `REG_MULTI_SZ` containing only `{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}` (DEFAULT) |
| `{1DA5D803-D492-4EDD-8C23-E0C0FFEE7F0E},5` | "disable enhancements" — removed so the endpoint does not bypass effects |

The installer reads the current values first, writes a JSON backup to
`%ProgramData%\ApoStrip\backup\<endpoint>.json`, mirrors it under
`HKLM\SOFTWARE\ApoStrip\Backup\<endpoint>`, and only then writes. `uninstall`
and `restore-backup` restore the exact previous value or delete the value if it
did not exist.

Windows protects the endpoint key: administrators have read and set-value
rights but not create-subkey or delete rights. If `FxProperties` is absent
(some drivers never create it), the installer temporarily enables
`SeTakeOwnershipPrivilege` and `SeRestorePrivilege`, takes ownership of the
endpoint key, adds a non-inheritable `KEY_CREATE_SUB_KEY` ACE for the current
user, creates `FxProperties` using the endpoint's original owner/group/DACL,
and restores the endpoint's original security descriptor. When the backup says
the key did not exist, `restore-backup` and `uninstall` remove our values and
leave an empty `FxProperties` key.

A backup belongs to an endpoint GUID, and Windows deletes that subtree when a
device is removed. A driver or Windows update can then re-enumerate the same
hardware under a new GUID, so a recorded endpoint can outlive its key. Before
restoring, the installer checks that the endpoint still exists; if it does not,
the stale backup is dropped and the move proceeds instead of trying to recreate
a key under a deleted parent (which fails with access denied). `status` reports
such an endpoint as gone, and the controller shows **Installed · device gone**
and asks for the device to be picked again.

Endpoint enumeration reads the subkeys of
`HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture`, the
`DeviceState` DWORD, and the friendly name from
`...\Properties\{A45C254E-DF1C-4EFD-8020-67D146A850E0},14` (falling back to
`,2` when `,14` is absent). It also reads the device enumerator
(`...\{A45C254E-...},24`: `USB`, `HDAUDIO`, `ROOT`, `SWD`, …) and the adapter
name (`...\{B3F8FA53-0004-438E-9003-51A46E139BFC},6`: `USB Audio CODEC`,
`Steam Streaming Microphone`, …). Devices enumerated as `ROOT`/`SWD`, or whose
adapter looks virtual, are tagged `[virtual]`. When two endpoints share a
friendly name the adapter name is appended to the label, so the real
"Микрофон" and Steam's "Микрофон" are distinguishable; if the name and adapter
still collide, a short endpoint id is appended. This mirrors what EqualizerAPO
does and is what the controller/installer display.

The same operations are exposed by the controller. `installer` is a library
(`apostrip_installer`) with a thin CLI on top, so the GUI and the CLI cannot drift.
The packaged controller embeds the APO DLL and the LSP runtime, shows a device
picker, and self-elevates by relaunching itself with
`--elevated-op`. The elevated child uses its own embedded payload rather than a
path supplied by the unelevated parent, which closes a substitution window. A
move restores the old endpoint's backup before binding the new one; only one
endpoint is supported at a time.

### 4.4 Service restart

`audiodg.exe` caches APO registrations. After install/uninstall the installer
restarts `Audiosrv` and `AudioEndpointBuilder` (and therefore `audiodg`). This
is disruptive by nature; the CLI says so before doing it, and the controller
warns in the setup window.

## 5. Shared-memory protocol

The block is a **file-backed** mapping at
`%ProgramData%\ApoStrip\shared_v2.bin`, not a named `Global\` mapping.

The APO opens (and, if needed, creates) the file in `Initialize` (off the
real-time thread), maps it read/write, and initializes the header. The
controller opens and maps the same file. If the file is absent, the controller
shows **APO not running**; if it exists but the heartbeat has not advanced for
more than two seconds, it shows the same message.

**Why not `Global\`?** On Windows 11 24H2 the `audiodg.exe` token is restricted
to three privileges (`SeChangeNotifyPrivilege`, `SeImpersonatePrivilege`,
`SeIncreaseWorkingSetPrivilege`) and does **not** include
`SeCreateGlobalPrivilege`. Creating a `Global\` section fails with
`ERROR_ACCESS_DENIED` (observed as log code 2, argument 5). A file-backed
mapping needs no global-namespace privilege, is accessible from session 0 and
the interactive session, and still gives both processes the same shared pages.
The `#[repr(C)]` layout, atomics, seqlock, and heartbeat are unchanged.

### 5.1 Security

The file is created with this SDDL and inherits it for its lifetime:

```
D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;LS)(A;;GRGW;;;IU)
```

* `SY` — LocalSystem, full.
* `BA` — Builtin Administrators, full.
* `LS` — `LOCAL SERVICE`, read/write (`audiodg`).
* `IU` — interactive users, read/write (the controller).

The installer creates the file while elevated, so the ACL is in place before
the first stream. If the APO creates it first, the same SDDL is applied.

### 5.2 Layout

```
SharedBlock
  magic: u32            0x534F5041 ("APOS" little-endian)
  version: u32          2 (a mismatched header is rejected and reinitialized)
  size: u32             sizeof(SharedBlock)
  heartbeat: AtomicU64  incremented once per APOProcess call
  sample_rate: AtomicU32
  channels: AtomicU32
  flags: AtomicU32
  settings_seq: AtomicU32     seqlock
  settings: SettingsBlock     35 fields, all AtomicU32 (f32 stored as bits)
  meters_seq: AtomicU32       seqlock for the meter snapshot
  in_peak_l/r_bits, out_peak_l/r_bits: AtomicU32
  in_rms_l/r_bits, out_rms_l/r_bits: AtomicU32
  gate_gr_bits, comp_gr_bits, lim_gr_bits: AtomicU32
  gate_open_bits, comp_active_bits, lim_active_bits: AtomicU32
  dropped_blocks: AtomicU64
  last_error: AtomicU32
  settings_generation: AtomicU64  bumped on every settings write
  lsp_seq: AtomicU32              seqlock for the LSP snapshot
  lsp_generation: AtomicU64       bumped on every LSP snapshot write
  lsp_channels: AtomicU32         channel layout (1/2) the snapshot indices use
  lsp_ports: [AtomicU32; 320]     4 LSP stages x 80 port slots, f32 as bits
  input_write: AtomicU64          pre-DSP input ring write index
  input_read: AtomicU64           pre-DSP input ring read index
  input_samples: [AtomicU32; 131072]  interleaved pre-DSP samples, f32 as bits
```

`SettingsBlock` carries the ApoStrip-owned HPF, gate, compressor and limiter
parameters from `apostrip-settings::Settings`. LSP-only input control ports
travel in `lsp_ports` tagged by `lsp_channels` (see `docs/LSP-STATE.md`).
Because the raw port indices differ between the mono and stereo variants, the
APO republishes its own tagged defaults on a layout mismatch and ignores
snapshots tagged for the other layout. There is no reserved area, so a v1
mapping is rejected by `is_valid()` and reinitialized by the creator
(`Mapping::create_or_open`).

Every scalar is an atomic, including floats stored as `f32::to_bits`, so the
seqlock never creates a Rust data race. The writer increments `settings_seq` to
an odd value, stores the settings, then increments it to an even value. The
reader loads the sequence with `Acquire`, reads the fields, fences, and
re-loads; it retries a bounded four times and otherwise keeps its previous
settings. The APO is the only reader; the controller is the only writer
(single-instance limitation).

The APO reads settings once per `APOProcess` call, not per sample. Meters are
written once per `APOProcess` call.

## 6. Real-time rules and the processing pipeline

`APOProcess` does no allocation, no locks, no syscalls, no file or registry
access, and no logging beyond writing fixed-size records into a preallocated
lock-free ring.

The APO defaults to the pinned LSP 1.2.38 LV2 chain (`lsp-dsp` feature,
configured with `to_lsp_ports`) and falls back to the built-in Rust
`Processor` (configured with `to_processor_config`) when the runtime is absent
or fails to instantiate. Both implement this pipeline:

Pipeline per block:

1. **High-pass.** Butterworth 12/24/36/48 dB/oct (1–4 biquad sections) at the
   selected corner, or Linkwitz-Riley 24/48/72/96 dB/oct by cascading the
   Butterworth design twice. The YAML's low-cut default is off; the voice preset
   enables 24 dB/oct at 80 Hz.
2. **Gate.** LSP single-curve gate. The threshold opens the gate; the negative
   zone sets the close point and the knee width. Attack/release use the LSP
   ballistic time constant, and hold keeps the gate open after the envelope
   falls. Optional lookahead delays the audio by up to 20 ms. Reduction and
   makeup are linear gains. The gate is linked across channels.
3. **Compressor.** LSP downward compressor. The envelope is the channel-linked
   peak; the knee is the quadratic Hermite in the log domain. Attack, hold and
   release are independent; optional lookahead delays the audio.
4. **Limiter.** LSP lookahead limiter with a shaped gain patch per peak. All 12
   modes are available (`HERM`/`EXP`/`LINE` × `THIN`/`WIDE`/`TAIL`/`DUCK`);
   threshold knee level, knee lowering, stereo linking and ALR are the LSP
   parameters. The sidechain uses a 4x true-peak interpolator instead of the
   LSP 2x–8x oversampling chains. One limiter instance runs per channel.
5. **Sanitize.** Non-finite samples are replaced by `0.0` at the APO boundary.
   The chain itself does not clamp; the limiter is the ceiling.

The chain works on arbitrary block sizes, so there is no 10 ms re-framer and no
block delay. The only latency is the enabled lookahead: gate and compressor
lookahead (usually 0) plus limiter lookahead plus the 8-sample true-peak group
delay. At the default 5 ms limiter lookahead and 48 kHz that is ≈248 samples
(5.17 ms), reported through `GetLatency` and to the controller.

### 6.1 Bypass

`enabled = false` is bit-exact: `Processor::process` copies the input and
returns zero added latency. The APO still publishes input/output meters while
bypassed.

### 6.2 Fallback

If the shared mapping cannot be opened, the APO processes with
`Settings::default()` and logs `LOG_MAPPING_FAIL`. It never blocks on the
controller. If the pinned LSP runtime is missing or a plugin fails to
instantiate, the APO logs `LOG_LSP_FALLBACK` and uses the Rust processor.

### 6.3 Format negotiation

Only uncompressed 32-bit float is accepted. The APO rejects formats whose input
and output rate/channel count differ (`APOERR_INVALID_CONNECTION_FORMAT`).

### 6.4 Multichannel

`DynamicsChain` supports 1 or 2 channels. The APO mirrors the LSP plugin's
stereo behaviour: gate and compressor use one linked detector, and the limiter
links the per-channel gain arrays by `linking` percent. More than two channels
is rejected at lock time.

### 6.5 Settings mapping

One control path with two mappings: `apostrip-settings::to_lsp_ports(&Settings)`
produces the LV2 control-port values for the APO's LSP chain and the
controller's shadow chain, while
`apostrip-settings::to_processor_config(sample_rate, channels, &Settings)` is
the settings-to-DSP mapping used by the Rust fallback and `wavproc`. LSP-only
control ports that are not part of `Settings` are carried in the shared
snapshot (`docs/LSP-STATE.md`). `sanitized()` keeps non-finite values at the
default for that field and clamps out-of-range values, so a corrupt mapping
cannot latch a NaN into either DSP.

## 7. Logging

A fixed-size SPSC ring of numeric records (`(code << 32) | argument`) lives in
the APO. The RT thread only stores a record and publishes an index. A helper
thread started from `Initialize` drains the ring every 200 ms and appends
human-readable lines to `%TEMP%\ApoStrip\apo.log`. Because the APO runs as
`LOCAL SERVICE`, that resolves to
`C:\Windows\ServiceProfiles\LocalService\AppData\Local\Temp\ApoStrip\apo.log`
(verified), not the interactive user's temp directory. If the ring is full,
records are dropped and a counter is incremented. The helper thread is a plain
`std::thread`; it never touches the audio path.

`DllCanUnloadNow` returns `S_FALSE` while the helper thread is alive, so the
DLL is not unloaded underneath it. `audiodg` keeps APOs loaded for the life of
the process anyway.

## 8. GUI

egui/eframe 0.37, single window, LSP `modern.xml` dark theme from `apostrip-ui`.
The controller's custom view is the graph-only **Chain** overview; per-plugin
controls live in the native LSP LV2 windows hosted by `lsp-host`:

* chain row with processing enable and HPF/Gate/Compressor/Limiter boxes; the
  checkbox inside a box enables or bypasses the stage, and the **Open**/**Close**
  button opens or closes that stage's native LSP UI;
* time graph for input/output and limiter gain reduction, 5 s history windows;
* segmented In/Out meters with 23.53 dB/s peak decay, 20 s peak hold, a 300 ms
  true-power RMS integration, and 6 dB scale ticks;
* native LSP UIs for `HPF`, `Gate`, `Comp`, `Limiter` (one or several at once)
  opened from the **Open** buttons in the chain boxes; closing a window tears
  down that stage.
  Knob/port changes are mapped back to `Settings` with
  `apostrip_settings::apply_lsp_port` where ApoStrip owns the port and are
  published through the shared LSP snapshot;
* **Settings file** menu to save/load the ApoStrip settings plus the full
  per-plugin control-port snapshot as JSON;
* **About** dialog with the ApoStrip and embedded LSP versions, the repository
  link, and the embedded AGPL/LGPL/third-party/OFL texts (selectable, with a
  right-click Copy menu);
* **Calibrate...** guided wizard: first checks raw-input peak gain staging
  (horizontal copies of the Signal-pane In/Out meters with a −24…−6 dBFS green
  target band and a −6…0 dBFS red low-headroom band), including a Core Audio
  action to set the installed capture endpoint's Windows level to 0 dB (or the
  closest supported level); then
  measures room noise and speech, sets the gate, compressor threshold and
  makeup (up to +60 dB), and verifies the output, warning about amplified room
  noise or an unreachable target;
* **APO not running** banner when the mapping is absent or the heartbeat is
  stale;
* an installation row (**Not installed** / **Installed · idle** / **Active**)
  and a **Setup...** window with the device picker, effect slot, and
  install/move/uninstall actions plus LSP runtime status.

Settings are saved per user in `%APPDATA%\ApoStrip\settings.json` as one
profile per recording device (see `docs/LSP-STATE.md`) and pushed to the
mapping on every change and on startup. The installed endpoint selects the
active profile; if Windows changes the endpoint GUID, the profile follows the
same hardware by device-instance path and then by a unique
name+adapter+enumerator fingerprint, or asks the user when the match is
ambiguous. The GUI never sits in the audio path.

`eframe` uses `egui_glow` by default, so the controller needs **OpenGL 2.0**.
The QEMU test VM used here has only the basic display driver and the controller
exits with `egui_glow requires opengl 2.0+`; run the GUI on a machine with a
real GPU or a software OpenGL implementation. The audio path does not depend on
the GUI: the APO falls back to built-in defaults when the shared block is
absent, and every GUI-driven test can be reproduced with the mapping helper
described in `docs/TESTING.md`.

## 9. Packaging and distribution (out of scope)

The supported distribution route is not direct registry writes. It is:

* an APO INF that installs the DLL and writes the `AudioEngine\AudioProcessingObjects`
  metadata through `HKR` entries,
* a componentized/extension INF that binds the EFX CLSID to the target endpoint.

This project only implements the test-VM direct-registry route; extension-INF
generation is out of scope.

For local packaging, `scripts/package.ps1` builds the APO, embeds `apostrip.dll`
and the pinned LSP runtime into `apostrip.exe`, and copies it to
`dist\apostrip-single\`. CI runs the checks, builds/rebuilds the cached LSP
bundle, and packages the same single-file controller as workflow artifacts. The
controller's `build.rs` reads `APOSTRIP_APO_DLL` / `APOSTRIP_LSP_DIR` and
generates an `embedded.rs` that `include_bytes!`s them. A plain `cargo build`
leaves both payloads `None` and falls back to a sibling `apostrip.dll`. The
packaged executable elevates itself with `--elevated-op`; the elevated child
re-reads its own embedded payload instead of accepting bytes or a path from the
unelevated parent.

## 10. Explicitly unverified

* EFX behavior on Windows 11 combined Bluetooth endpoints.
* The `HKCR\AudioEngine\AudioProcessingObjects` metadata path is taken from the
  SwapAPO sample and EqualizerAPO rather than from a single prose page.
* `GetInputChannelCount` returns the channel count of the last format accepted
  by `IsInputFormatSupported`; the exact negotiation order is not documented.
* Why EFX was ignored on the one VM tested; SFX/MFX worked. Treat the slot as
  endpoint/build-dependent and use `--slot` accordingly.

### 10.1 Resolved by the VM run

* `audiodg.exe` runs as `LOCAL SERVICE`, in **session 0**, with a restricted
  token: `SeChangeNotifyPrivilege`, `SeImpersonatePrivilege`, and
  `SeIncreaseWorkingSetPrivilege` only. `SeCreateGlobalPrivilege` is absent, so
  a `Global\` mapping cannot be created from the APO. The implementation now
  uses a file-backed mapping.
* `audiodg` aggregates APOs (`CLASS_E_NOAGGREGATION` and a host crash were
  observed before the wrapper was added).
* The log path is the `LOCAL SERVICE` temp directory, not the interactive
  user's `%TEMP%`.
