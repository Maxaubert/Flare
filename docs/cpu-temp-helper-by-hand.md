# CPU temperature helper: checks by hand

The helper's install, its service and the PawnIO driver need admin rights, a real service and a real driver, so no
headless test or CI runner can check them (rules 1480 to 1485, spec `docs/superpowers/specs/2026-12-05-cpu-temp-helper.md`).
Run these on a real PC before a release that changes `crates/flare-temp-helper` or `crates/flare/src/temp_helper.rs`.
Never run them on a PC where FACEIT matters unless you plan to remove PawnIO afterwards.

1. **Install with PawnIO present** (Max's PC: PawnIO 2.2.0 from another app). Settings > Agents > CPU temperature
   helper > Install. One UAC prompt. Then: `sc qc FlareTempHelper` shows `LocalSystem`, `AUTO_START (DELAYED)` and
   `C:\Program Files\Flare Helper\flare-temp-helper.exe --service`; `reg query HKLM\SOFTWARE\Flare\TempHelper` shows
   `InstalledPawnIO 0`; PawnIO was not reinstalled (its install date in Apps is unchanged).
2. **Install on a clean VM** (no PawnIO). The installer is downloaded, its hash checked, PawnIO installed silently;
   `InstalledPawnIO 1`. If PawnIO's installer asks for a restart (exit 3010), the row says "Restart Windows to finish",
   and after the restart the first reading clears `RestartPending`.
3. **The service reads.** Tick CPU temp in the quick view's popover (it is not ticked by default). Within 30 s of the service start (Flare asks the pipe again every 30 s while it was absent) the value shows. Compare with
   LibreHardwareMonitor 0.9.6 (PawnIO build) "Core (Tctl/Tdie)" and the CCD values: within 1 °C.
4. **The driver as LocalSystem.** The service opens `\\?\GLOBALROOT\Device\PawnIO` and loads AMDFamily17.bin with only
   `SeChangeNotifyPrivilege` and `SeCreateGlobalPrivilege` (the required-privileges list). If the device refuses,
   the row says "The PawnIO driver refused the helper"; widen the list only after finding which privilege it needs.
5. **The pipe.** In PowerShell as a normal user: `[System.IO.Directory]::GetFiles('\\.\pipe\') | sls flare-temp`
   lists it; Flare's client accepts it (owner SYSTEM, server in session 0). As a second Windows user on the same PC,
   Flare reads it too. `Get-Acl \\.\pipe\flare-temp-helper-v1` shows owner `NT AUTHORITY\SYSTEM`.
6. **HVCI.** With Memory Integrity on, check whether PawnIO loads; if not, the row says "the PawnIO driver is not
   running" (no device) or "refused" (device, no module) and CPU temp falls back.
7. **Update helper.** Install a Flare build with a newer `HELPER_VERSION`: the row says "Needs an update"; Update helper
   replaces the exe (the service stops, the file is copied, the service starts).
8. **Remove.** Settings > Agents > Remove: one UAC prompt; the service, `C:\Program Files\Flare Helper`, the record and
   the Apps entry are gone. With Flare's own PawnIO and the box ticked, PawnIO is gone too (check whether Windows wants
   a restart). Remove from Windows Settings > Apps > "Flare CPU temperature helper" works the same way (no PawnIO box:
   PawnIO stays).
9. **Pipe squat.** As a normal user, before the service's delayed start (or with the service stopped), create
   `\\.\pipe\flare-temp-helper-v1` from PowerShell and hold it. The service stops with an error; `sc qfailureflag
   FlareTempHelper` shows `TRUE`, and Windows starts it again every 5 s. Close the squatter: within 5 s the service
   serves again. Flare never shows the squatter's frame.
10. **Half-done Remove.** Remove PawnIO by hand from Apps while the record says Flare installed it, then Remove with the
   box ticked: it completes. The Apps entry goes last.
11. **FACEIT.** With PawnIO installed, FACEIT's client refuses to start (forbidden driver). After removing PawnIO (and a
   restart if Windows asks), it starts.
