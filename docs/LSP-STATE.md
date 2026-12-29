# Central LSP plugin state

A portable **Settings file** export/import uses one flat schema for the whole
chain:

```json
{
  "enabled": true,
  "... ApoStrip fields ...": 0,
  "lsp_version": "1.2.38",
  "lsp_plugins": [
    {
      "stage": "gate",
      "ports": {
        "enabled": 1.0,
        "gt": 0.005623413,
        "cdw": 100.0,
        "...": 0.0
      }
    }
  ]
}
```

`lsp_plugins` carries **every input control port** of all four pinned LSP
plugins, keyed by LV2 port symbol. It is not limited to the ApoStrip model:
sidechain routing, detector modes, graph controls, input/output gain and the
limiter `boost` are included. Unknown stages/symbols are ignored on load, so a
file remains usable after a plugin/layout change.

## Shared snapshot

Shared block **v2** (`shared_v2.bin`) carries a 4 x 80 control-port snapshot
(`lsp_ports`, `lsp_generation`, `lsp_seq`, `lsp_channels`). Slot
`stage * 80 + port_index` follows the LV2 port order for the mono or stereo
variant, so raw indices are only meaningful together with `lsp_channels`.
Writers use the same CAS/seqlock discipline as the settings block; a stale
writer marker recovers after two seconds.

* The **APO** compares `lsp_channels` with the locked stream's channel count.
  If no snapshot exists or the tag belongs to the other layout, the APO
  publishes its chain's full state tagged with the locked layout; it never
  applies a snapshot written for the other layout.
* On a generation change the APO applies the non-ApoStrip ports from a snapshot
  whose tag matches its channels. ApoStrip-owned ports remain driven by the
  `Settings` mapping, so a stage toggle or preset cannot be overwritten by a
  stale snapshot. This includes the HPF stage's fixed high-pass filter type and
  IIR mode, so a snapshot can never turn it into a low-pass filter.
* The **UI host** reads the same snapshot when it starts, applies all ports to
  its shadow chain, and publishes the full chain state after a UI write. A
  layout change tears the host down.
* The **controller** only reads or overlays snapshots tagged for the current
  stream layout; it keeps full plugin state symbol-keyed, not raw-indexed.
* `Settings file > Save to file...` only saves a matching snapshot, and
  `Load from file...` publishes a snapshot tagged for the current layout.

## Per-device live profiles

The live `%APPDATA%\ApoStrip\settings.json` is a profile store, not a flat
chain. Each record is identified by a stable `profile_id` and stores the
current endpoint GUID, the hardware device-instance path (the registry
`{B3F8FA53-...},2` value without its `{N}.` prefix), the weak fingerprint
(`name`, `adapter`, `enumerator`), the ApoStrip fields, `lsp_version`, and the
symbol-keyed `lsp_plugins` for that device:

```json
{
  "profiles": [
    {
      "profile_id": "{c8492238-b380-4d70-ba31-f819bfa6acb9}",
      "endpoint_id": "{c8492238-b380-4d70-ba31-f819bfa6acb9}",
      "device_instance": "USB\\VID_08BB&PID_2902&MI_00\\7&6940925&0&0000",
      "name": "Behringer X1222 Input",
      "adapter": "USB Audio CODEC",
      "enumerator": "USB",
      "enabled": true,
      "lsp_version": "1.2.38",
      "lsp_plugins": []
    }
  ]
}
```

When the controller starts or the installed endpoint changes, it resolves the
active profile in this order:

1. exact `endpoint_id`;
2. unique `device_instance` among profiles not claimed by another active
   endpoint — the profile keeps its `profile_id` and follows the new GUID;
3. unique weak fingerprint (`name` + `adapter` + `enumerator`) among unclaimed
   profiles — also relinked automatically;
4. otherwise the controller leaves the chain at defaults and asks which old
   profile to adopt, or offers **Start fresh**. Old profiles are always kept.

A legacy flat live `settings.json` is migrated on first load: its ApoStrip
fields become the profile for the currently installed endpoint. Its untagged
`lsp_plugins` is dropped because it came from a raw-index snapshot that cannot
be attributed to a mono or stereo layout. Portable **Save to file** /
**Load from file** remain a single flat `Persisted` chain, independent of the
profile store.

This is what makes the APO audio path 1:1 with the native plugin windows, not
just the controller graphs.

## Save/load paths

* `Settings file > Save to file...` reads the shared snapshot, overlays the
  current ApoStrip settings (the authoritative values for their ports), and writes
  the central JSON. If no live snapshot exists it writes the ApoStrip part only.
* `Settings file > Load from file...` loads the ApoStrip fields, validates the
  plugin maps against the current mono/stereo metadata, publishes the snapshot,
  writes the settings, saves the live file, and pushes to the APO. If the APO
  is not running yet, the plugin state is kept and applied on the next
  connection.
* The live profile for the active endpoint is saved with its `lsp_plugins`
  block, so switching devices or restarting the controller restores that
  device's exact plugin state.
* Headless equivalents:

  ```powershell
  apostrip.exe --save-state dist\chain.json
  apostrip.exe --load-state dist\chain.json
  ```

  Both require the APO/shared block. `--set-port stage:symbol=value` on the
  headless UI host is a diagnostic for writing an LSP-only port before saving.

## Evidence

* `state::merged_plugin_state_round_trips_through_maps` round-trips an LSP-only
  `gate.cdw` value and asserts the ApoStrip-owned `gate.gt` still comes from
  `Settings`.
* `apo::lsp::tests::snapshot_applies_lsp_only_ports_and_leaves_apostrip_ports`
  writes `gate.cdw=0.75` into a shared block, applies it to a real LSP chain,
  and verifies `cdw` changes while `gt` is not taken from the snapshot.
* `apo::lsp::tests::snapshot_for_other_channel_layout_is_ignored` and
  `shared/tests/lsp_layout.rs` verify that a stereo-tagged snapshot is never
  applied to a mono chain and vice versa.
* `settings` unit tests cover legacy migration, GUID relinking by device
  instance, unique weak-fingerprint relinking, ambiguous-candidate prompting,
  and not stealing an active endpoint's profile.
* The packaged controller was used to set `gate:cdw=42`, save the central file,
  edit it to 39, load it, and save again: the second file contains 39.
* The live file was checked across a controller restart: an edited `cdw=43`
  loaded into `settings.json` was applied and written back as 43 on close.

The package acceptance script (`scripts/check-lsp-install.ps1`) covers the
installed path; the shared block is v2 and the APO runs the LSP chain at 240
samples.

## Limits

* The snapshot covers LV2 **input control ports**. LSP-internal state that is
  not a port (for example, a future impulse-response file path) is not part of
  this format; the four current effects have no such state.
* Plugin maps are variant-aware by symbol. Extra ports in a file made for the
  other channel variant are ignored.
* The ApoStrip-owned ports are intentionally overlaid from `Settings`, including
  its sanitization/clamping. A file that manually disagrees with them will have
  the ApoStrip values win.
* Native LSP preset/import/export menus remain LSP's own files; the central
  file is the controller's portable chain state.
