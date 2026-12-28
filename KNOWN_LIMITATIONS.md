# Known limitations

This project is deliberately small. The following are known and accepted.

1. **EFX-first, slot may need to change.** Capture defaults to the EFX slot
   (`PKEY_FX_EndpointEffectClsid`, `{D04E05A6-...},7`), but on the Windows 11
   24H2 test VM the engine ignored EFX and only instantiated the APO when it was
   bound as **SFX**. The installer takes `--slot efx|sfx|mfx`; use `--slot sfx`
   when EFX loads nothing. Raw mode bypasses the APO by design. See
   `docs/DESIGN.md` for the exact keys.
2. **No resampling and no format conversion.** The APO accepts float32 only and
   requires input and output formats to match. The audio engine is expected to
   supply float32 at the endpoint mix format. Non-float formats are rejected and
   the engine falls back to its default path.
3. **Latency follows the lookahead.** Disabled is a bit-exact copy with zero
   added latency; enabled adds the limiter lookahead plus an 8-sample true-peak
   group delay, and optionally gate/compressor lookahead. `GetLatency` is only
   queried when the stream is created, so the reported value can be stale after
   a live lookahead change. For a capture endpoint this does not cause A/V
   desync.
4. **The limiter has no oversampling chains.** The port runs LSP's limiter on
   the sample stream and uses a 4x, 16-tap true-peak interpolator on the
   sidechain. A 12 kHz sine at 48 kHz with a 45-degree phase stays below the
   threshold (measured 0.0 dB overshoot); out-of-band content, content above
   Nyquist, and content intentionally placed between interpolated points can
   still overshoot slightly. No dither is applied.
5. **The gate uses one curve.** LSP can run separate open and close curves; this
   port uses one threshold/zone pair with a two-state machine. The zone is both
   the close offset and the knee width. That is the audible behaviour of a
   normal gate, but the separate LSP open/close curve controls are not exposed.
6. **The compressor is downward only.** No upward compression, external
   sidechain, mid/side or `release_threshold` control. The internal release
   threshold is fixed at zero, which is the useful single-band case.
7. **ALR is off by default and has not been A/B tested.** The limiter's optional
   automatic level regulation is the LSP regulator and pulls loud material down,
   not quiet material up. The voice preset relies on the peak stage alone.
8. **Single controller instance.** The settings block is a single-writer seqlock.
   Two controllers writing at once can produce a torn settings update; the APO
   detects the seqlock and keeps its previous settings.
9. **Heartbeat is process-local.** A live mapping with a stale heartbeat means
    `audiodg.exe` is not currently processing this endpoint (device idle, stream
    stopped, or the APO was evicted). The controller shows **APO not running**.
10. **The shared block is file-backed.** It lives at
    `%ProgramData%\ApoStrip\shared_v2.bin`, not in the `Global\` namespace.
    `audiodg` runs with a restricted token that has no
    `SeCreateGlobalPrivilege`, so it cannot create a `Global\` section. The file
    keeps the same atomics/seqlock layout and is created by the installer with an
    ACL for `LOCAL SERVICE` and interactive users. The APO still works without
    the GUI (built-in defaults).
11. **Bluetooth / combined endpoints.** Windows 11 may combine Bluetooth
    endpoints; EFX is not guaranteed to apply to those. Use a wired or USB
    microphone for testing.
12. **x64 only.** `audiodg.exe` is 64-bit on 64-bit Windows. A 32-bit APO will
    not load. The workspace targets `x86_64-pc-windows-msvc`.
13. **Logging is numeric and best-effort.** The APO log ring holds fixed-size
    numeric records drained by a helper thread. Because the APO runs as
    `LOCAL SERVICE`, the log is at
    `C:\Windows\ServiceProfiles\LocalService\AppData\Local\Temp\ApoStrip\apo.log`,
    not in the interactive user's `%TEMP%`. If the ring is full, records are
    dropped.
14. **The controller needs OpenGL 2.0.** `eframe` uses `egui_glow`; a VM with
    only the basic display driver exits with
    `egui_glow requires opengl 2.0+`. The APO and the shared block do not depend
    on the GUI; settings can be written by any client of the mapping.
15. **Direct registry binding briefly takes ownership of the endpoint key.**
    Some drivers expose an endpoint key without an `FxProperties` child.
    Administrators only have `KEY_READ | KEY_SET_VALUE` there, so the installer
    enables `SeTakeOwnershipPrivilege` and `SeRestorePrivilege`, adds a
    non-inheritable `KEY_CREATE_SUB_KEY` ACE, creates `FxProperties` with the
    endpoint's original owner/group/DACL, and restores the endpoint before it
    continues. `uninstall` removes our values but may leave an empty
    `FxProperties` key when it did not exist before install. A process killed
    inside that brief window could leave the endpoint key owned by the
    administrator with the temporary ACE; distribution via an extension INF
    avoids that transient state.
16. **The UI is LSP-faithful, not pixel-identical.** The controller uses the
    `modern.xml` palette and follows LSP graph/meter geometry with egui
    primitives; per-plugin controls are the unmodified native LSP LV2 UI
    windows hosted by `lsp-host`. Glyph rasterization and sub-pixel spacing can
    differ from native LSP graphs.
17. **No live Windows host smoke test in CI.** CI builds and runs the full
    workspace tests on `windows-latest`; portable crates are also tested on
    Linux. Loading the APO in `audiodg.exe` and driving live audio still require
    the manual VM checklist in `docs/TESTING.md`.
18. **The shared block is ABI version 2.** The header (magic, version, size) is
    checked on open; a mismatched or old `shared_v1.bin` is ignored and the new
    `shared_v2.bin` is detected and reinitialised to defaults, so the APO and
    controller must be built and installed together.
19. **One endpoint at a time.** The installer and controller record a single
    `InstalledEndpoint` and one backup per endpoint. **Move here** restores the
    old endpoint before binding the new one. Installing on several microphones
    simultaneously is not supported.
20. **A Windows or driver update can change a device's endpoint id.** Windows
    deletes the old `MMDevices\Audio\Capture\{guid}` subtree and re-enumerates
    the same hardware under a new GUID. The recorded endpoint then no longer
    exists: the controller shows **Installed · device gone** and the old
    backup is dropped instead of restored, because the key cannot be
    recreated. Pick the device again and install; the APO is not left bound to
    a dead id. The device's settings profile is kept: when the device is
    installed again the controller relinks it by device-instance path or a
    unique name+adapter+enumerator match, and asks the user if the match is
    ambiguous. If an old flat `settings.json` predates profiles, its ApoStrip
    fields migrate to the currently installed endpoint and its untagged
    `lsp_plugins` is dropped.

21. **LSP is the default DSP.** `apostrip-apo` builds with
    `lsp-dsp` by default; the Rust processor remains the fallback. If the
    pinned DLL is missing or fails to instantiate, the APO logs
    `LOG_LSP_FALLBACK` and uses the Rust path.
22. **The packaged controller carries the LSP runtime.** The single-file
    installer unpacks it to `%ProgramData%\ApoStrip\lsp\<version>` and switches
    the `current` junction. Development installs can pass
    `--lsp-dir`, or use `scripts\install-lsp-runtime.ps1`. The APO still does
    not verify the runtime DLL hash against `dist\lsp\manifest.json` at load
    time.
23. **LSP latency is fixed at lock time.** The APO reports the LSP chain's
    summed `out_latency` when the stream starts. Changing lookahead live leaves
    the reported value stale until the stream restarts, as with the Rust chain.
    Disabled LSP stages still contribute their latency to that sum.
24. **LSP runs C++ in audiodg.** A bug in the LSP DSP can crash or hang the
    audio service. Pin and verify the LSP build; the Rust path is the safe
    fallback. LSP's own `update_settings()` runs on the APO real-time thread
    when knobs change; it preallocates lookahead buffers, but a long knob-sweep
    soak on the VM is still required.
25. **Stereo compressor behavior differs from the Rust port.** LSP's
    `_stereo` compressor uses its own link matrix (`in2lk`/`lk2in`/`lk2sc`);
    the mono path matches the Rust port almost exactly, while stereo can differ
    by about 1 dB RMS. The native LSP UI exposes the exact controls.

26. **Endpoint sample-rate changes are a manual test.** The MMDevices
    `Capture\<guid>\Properties` key that holds `PKEY_AudioEngine_DeviceFormat`
    is ACL-protected even for an administrator, so the soak script cannot
    switch it to 44.1 kHz automatically. The LSP chain itself is verified at
    44.1 kHz offline (reported and measured 220 samples); to test the APO at
    that rate, set the microphone format in Windows Sound settings, run
    `check-lsp-dsp.ps1`, then restore 48 kHz.
27. **The accepted offline LSP frontend is `scripts\lsp-ab.ps1`.** It wraps
    `lsp-ui-demo --ab`, using the same `to_lsp_ports` mapping and chain as the
    APO. `wavproc` remains `ProcessorConfig`-based; adding a second LSP engine
    there would duplicate the mapping without new coverage.
28. **The elevated probe scripts restart Audiosrv.** An interrupted probe can
    leave the audio service stopped. Run `scripts\restore-audio.ps1` to restore
    the APO backup and start `AudioEndpointBuilder`/`Audiosrv`; it prints the
    resulting service and `audiodg` state.

29. **The LSP UIs need a running APO.** The controller's shadow chain
    gets its audio and settings from shared block v2; if no endpoint has
    processed audio yet, the ring is empty and the graphs are idle. The UIs
    also rebuild only at the format they find on open, so a sample-rate or
    channel change requires closing and reopening them.
30. **The central file covers LSP control ports, not hidden LSP state.** Every
    input control port of all four plugins is saved and applied to the APO
    and the shadow chain, including LSP-only controls. LSP state that is not a
    port (for example, a future impulse-response file path) is not covered.
    ApoStrip-owned ports follow the `Settings` model and its sanitization.
31. **Use the spec `instance-access` URI.** The feature is
    `http://lv2plug.in/ns/ext/instance-access`; a `#instance` suffix is not
    recognized by LSP, which then renders static meters and graphs without an
    error. The host destroys UI instances before the DSP chain and COM
    shutdown, because LSP's UI cleanup dereferences the instance pointer.

32. **The default package carries a 41 MiB LSP runtime.** The single-file
    controller is about 50 MiB. It installs the runtime under
    `%ProgramData%\ApoStrip\lsp\<version>` and selects it with a `current`
    junction; uninstall removes it unless `--keep-files` is used. An install
    or uninstall interrupts playback/recording while the audio services
    restart.

33. **The controller uses native plugin windows for parameters.** The
    graph-only chain view keeps the time graph, meters, stage toggles and
    per-stage **Open** buttons; HPF/Gate/Compressor/Limiter
    parameters are edited only in the native LSP windows opened from those
    buttons. A single host thread owns the chain and all open windows; closing a
    title-bar X is implemented by subclassing the LSP window because LSP itself
    ignores the close messages.

