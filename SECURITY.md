# Security

## Reporting a vulnerability

Use GitHub's private vulnerability reporting (the **Security** tab → **Report a
vulnerability**) instead of a public issue. Include the commit or version, the
Windows build, and the steps to reproduce. Do not attach real microphone
recordings or other personal audio.

## Scope

ApoStrip is an APO DLL that runs inside `audiodg.exe` as LOCAL SERVICE,
plus an elevated installer/controller that writes `HKLM` and the endpoint's
`FxProperties`. Security-relevant areas:

* memory safety and real-time safety in `apostrip-core`, `shared`, `lsp-host`
  and the `apo` COM wrapper;
* privilege boundaries in `installer` (registry writes, `Audiosrv` restart,
  elevation hand-off, backup/restore);
* parsing of the shared-memory block and the settings JSON.
