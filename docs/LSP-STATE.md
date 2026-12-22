# Central LSP plugin state

The controller's **Settings file** menu and the live
`%APPDATA%\ApoStrip\settings.json` use one schema for the whole chain:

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

Shared block **v1** carries a 4 x 80 control-port snapshot (`lsp_ports`,
`lsp_generation`, `lsp_seq`). Slot `stage * 80 + port_index` follows the LV2
port order. Writers use the same CAS/seqlock discipline as the settings block;
a stale writer marker recovers after two seconds.

* The **APO** publishes the initial snapshot at stream lock if none exists,
  otherwise applies the existing snapshot before processing.
* On a generation change the APO applies the non-ApoStrip ports from the snapshot.
  ApoStrip-owned ports remain driven by the `Settings` mapping, so a stage toggle
  or preset cannot be overwritten by a stale snapshot.
* The **UI host** reads the same snapshot when it starts, applies all ports to
  its shadow chain, and publishes the full chain state after a UI write.
* The **controller** overlays the ApoStrip-owned ports from `Settings` whenever it
  writes the snapshot, preserving all other LSP values.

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
* The live `settings.json` is saved with the same `lsp_plugins` block, so a
  controller restart restores the exact plugin state.
* Headless equivalents:

  ```powershell
  apostrip-controller.exe --save-state dist\chain.json
  apostrip-controller.exe --load-state dist\chain.json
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
* The packaged controller was used to set `gate:cdw=42`, save the central file,
  edit it to 39, load it, and save again: the second file contains 39.
* The live file was checked across a controller restart: an edited `cdw=43`
  loaded into `settings.json` was applied and written back as 43 on close.

The package acceptance script (`scripts/check-lsp-install.ps1`) covers the
installed path; the shared block is v1 and the APO runs the LSP chain at 240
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
