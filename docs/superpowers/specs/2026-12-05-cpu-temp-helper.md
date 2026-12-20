# CPU temperature helper: Flare reads the Ryzen sensor itself (spec and plan)

Status: draft for one approval by Max (spec and plan together). Not built. Date: 2026-12-05.
Issue: #354. Builds on PR #364 (`feat/quickview-v2`). Max chose "Flare helper + PawnIO" on 2026-12-05.
Research: `Documents\Claude\research\flare-cpu-temp\2026-12-05-pawnio-cpu-temp.md` (all PawnIO facts below come from it).

## Goal

- The quick view item `pc.cpu_temp` reads the CPU's own sensor with no extra app running (no LHM, no HWiNFO).
- Flare itself stays a normal, unelevated, per-user app. One admin prompt, once, installs a small service.
- The service can do one thing only: give out temperature numbers.

Not in scope: Intel CPUs, AMD before Zen, fan speeds, voltages, macOS. Those keep today's sources (rule 1460).

## User flow

1. **Where the opt-in shows.** Only on Windows with an AMD CPU of family 17h to 1Ah, and only while the helper is not
   installed:
   - Quick view popover: a foot line "CPU temperature needs a helper." with the button **Install helper**, while no
     source reads. While LHM or HWiNFO reads, the popover shows no line; the Settings row is the way in.
   - Settings > Agents > Claude Code, under "Usage in the sidebar": a row "CPU temperature helper" with its state
     (Not installed, Installed 1.0, Needs an update, Restart Windows to finish) and **Install** or **Remove**.
   - The exact place and words are settled with mockups first (task 6). Labeled buttons get no tooltip.
2. **A sheet before the admin prompt.** It says in plain words: Flare installs the PawnIO driver (by namazso, signed
   by Microsoft) and a small Flare service; Windows asks for admin once; FACEIT anti-cheat blocks PawnIO; how to
   remove it. Buttons: Install, Cancel.
3. **One UAC prompt.** Flare is unsigned, so the prompt says "Unknown publisher". On yes, one elevated process does
   everything (see "Install"). Within a few seconds CPU temp joins the popover list. It stays unticked by default
   (rule 1460).
4. **Not installed, or the user said no:** nothing changes. Today's order (LHM, HWiNFO, ACPI zone) keeps working.
5. **Remove:** the Settings row's **Remove** (one UAC), or Windows Settings > Apps > "Flare CPU temperature helper".
   The second way matters when Flare was uninstalled first.

## Components

| Part | What it is |
|---|---|
| `crates/flare-temp-helper` (new) | One exe, three modes: `--service` (run by Windows), `--install` and `--uninstall` (run elevated, once), plus `--self-test`. Windows only; on other systems it builds to a stub. Uses `windows-sys` only, no new dependency. |
| `AMDFamily17.bin` | The PawnIO module, signed by namazso, taken from the namazso/PawnIO.Modules release 0.2.12 (confirm at task 2 that the release holds the signed file; LHM 0.9.6 ships 0.2.11). Built into the helper with `include_bytes!`; a test pins its SHA-256. LGPL-2.1: licence text and source link go in `THIRD-PARTY-NOTICES.md`. |
| PawnIO driver 2.2.0 | The official, Microsoft-signed build. Not Flare's code. Obtained as below. |
| `crates/flare/src/temp_helper.rs` (new) | Flare's side: the pipe client, the state for the UI, the install and remove calls behind a `HelperOs` trait (fake in tests, like `SharingOs` in `sharing.rs`). |
| `cpu_temp.rs`, `pc_read.rs` | A fourth source, asked first. It counts as a monitor in `Order`. |

**How PawnIO is obtained (recommended: download, with a pinned hash).**
- Flare downloads `PawnIO_setup.exe` from the versioned GitHub release address of namazso/PawnIO.Setup, only after the
  user pressed Install. The helper exe holds the expected SHA-256.
- The elevated process copies the file into its admin-only folder, checks the hash there, then runs
  `PawnIO_setup.exe -install -silent`. Checking after the copy means no user process can swap the file in between.
- If PawnIO is already installed (the `Uninstall\PawnIO` registry key, version 2.2.0 or newer), nothing is downloaded
  or installed, and Flare records that it did not install it. An older PawnIO is updated by the same installer,
  after the sheet says so; it still counts as not installed by Flare.
- Why not bundle: the official binary is "Proprietary (Freeware)" and nothing says others may redistribute it. A
  download also keeps Flare's package small. Cost: one network request to name in `PRIVACY.md`, and a new PawnIO
  version needs a Flare release to change the pin.
- Why not winget: it elevates on its own, which is a second prompt, and it is not on every PC.

**Licence fit.** Flare talks to the driver only through its IOCTLs, which the driver's GPL exception allows for any
licence. Shipping the LGPL module blob is fine with the notice. The author wants commercial users to buy a licence:
Flare is free today, so recheck this if Flare is ever sold.

## Install (the one elevated process)

Flare starts `flare-temp-helper.exe --install [--pawnio <downloaded file>]` with the `runas` verb (as `hyperv.rs`
does) and reads its exit code (as `sharing.rs` does). It then:

1. Copies itself to `%ProgramFiles%\Flare Helper\flare-temp-helper.exe`. **The service must never run from
   `%LOCALAPPDATA%\Flare`:** a user can write there, and a LocalSystem service with a user-writable exe gives any
   program SYSTEM. The new folder takes Program Files' admin-only write ACL; the installer checks that.
2. Installs PawnIO if absent (above). Exit code 3010 means "restart Windows to finish"; the state says so.
3. Creates the service `FlareTempHelper`: LocalSystem, automatic (delayed) start, quoted path, restart on failure,
   and only the privileges it needs.
4. Writes `HKLM\SOFTWARE\Flare\TempHelper`: helper version and `InstalledPawnIO` (1 only when step 2 installed it).
5. Adds the Apps entry "Flare CPU temperature helper", whose uninstall command is the Program Files copy with
   `--uninstall`.
6. Starts the service. Exit code: 0, or a base plus the number of the step that failed.

## Security model

- **Why LocalSystem:** PawnIO's device opens only for SYSTEM and Administrators, on purpose. The author recommends
  this exact design: a system service with a high-level API. Flare is never elevated and the device ACL is never
  widened.
- **What the service does with the driver:** it loads only `AMDFamily17.bin` and calls only `ioctl_read_smn`, with
  offsets from a constant list: `0x59800` (Tctl) and the CCD range for the CPU model (`0x59B08`, 8 slots, for models
  0x61 and 0x44). No offset, function name or module ever comes from outside. `ioctl_write_msr` is never called and
  no code path names it.
- **CPU check first:** AuthenticAMD, family 0x17 to 0x1A, else the service reads nothing. Unknown model: Tctl only.
- **The pipe takes no input.** `\\.\pipe\flare-temp-helper-v1`. A client connects, the service writes one fixed
  32-byte frame and closes. Nothing the client sends is read, so there is nothing to validate or to exploit.
  Frame: magic `FTH1`, protocol version, helper version, a status byte (ok, no driver, driver refused, unsupported
  CPU, busy), Tctl in 1/8 °C, CCD count, up to 8 CCD values, zero padding.
- **Pipe ACL:** SYSTEM full control; interactive users (`IU`) read only. Local clients only
  (`PIPE_REJECT_REMOTE_CLIENTS`), first-instance flag, reusing the pieces in `flare-ctl/src/pipe.rs`. Interactive
  rather than one user's SID, so that no SID argument crosses the elevation boundary and a second user of the PC
  also gets the number. A CPU temperature is not a secret. (Open decision 4.)
- **Flare checks the server:** before it trusts a frame, Flare requires that the pipe object's owner is SYSTEM (read
  from its own handle) and that the server process is in session 0. A user program that squats the pipe name cannot
  forge that owner, so it is ignored. (`flare-ctl`'s `open_verified` checks "same user", which does not fit here.)
- **Rate limit:** the service reads the sensor at most once a second and answers from that cache. It takes the
  `Global\Access_PCI` mutex (10 ms wait) around the reads, so it coexists with LHM and FanControl. If the mutex is
  busy, it serves a value up to 5 s old, else "busy". Accepted, as in LHM: any user process can hold that mutex (then
  every read is busy) or create it first with an ACL that shuts SYSTEM out (then the service reads without it, and a
  read can interleave with another monitor's index and data pair). Both cost readings only, never more access.
- **Pipe squat:** a user program that creates the pipe name before the delayed start makes the service stop with an
  error. Its failure actions count a stop with an error code (`fFailureActionsOnNonCrashFailures`), so Windows starts
  it again every 5 s until the name is free. Flare refuses the squatter's pipe (owner check above).
- **Accepted risk until the exe is signed:** Flare elevates the `flare-temp-helper.exe` beside `Flare.exe` in the
  user's own `%LOCALAPPDATA%\Flare` folder. A program of the same user can replace that file before the UAC prompt, and
  its file then becomes the LocalSystem service. That is the usual weakness of an unsigned per-user app that elevates;
  here it gives a lasting service, not one elevated run. The elevated process cannot tell the planted file from the
  real one without a signature, so closing the shorter window after the prompt would not change the result. Once the
  exe is signed, `--install` checks its own Authenticode signature before the copy. (Review, 2026-12-05.)
- **Idle:** with no client for 60 s the service closes the driver handle (the module unloads). It reads no file, no
  registry value from user-writable places, and it never uses the network.
- **Updates (honest version):** Flare is unsigned, so there is no signed update. The trust chain is: the PawnIO
  installer's pinned hash, the driver's Microsoft signature, and the module's namazso signature, which the driver
  checks at load. Velopack cannot write to Program Files, so the helper is not updated with Flare. The v1 frame stays
  stable. When Flare needs a newer helper than the frame reports, the state says "Needs an update" and **Update
  helper** runs `--install` again (one UAC). An older helper keeps working until then.
- **Install order:** a newer helper in the record is left alone (exit 94, no downgrade by an older Flare copy). PawnIO's
  need is settled before the service stops; a failed step after the stop starts the service again. The stop waits for
  the service's process to exit before the exe is copied over or deleted.
- **Uninstall:** `--uninstall` (elevated) stops and deletes the service, removes the registry key, the Program Files
  folder and, last, the Apps entry, so a run that stops half way can be run again from Windows' Apps list. PawnIO is
  removed only when `InstalledPawnIO` is 1, the user asked for it (open decision 2) and PawnIO is still installed; a
  PawnIO that another app installed is never touched.

## Failure modes

| Case | What the user sees |
|---|---|
| UAC declined | Nothing installed. The state stays "Not installed". No error box. |
| Download fails or the hash is wrong | "Could not get PawnIO." Nothing is run. The other sources keep working. |
| PawnIO needs a restart (3010) | "Restart Windows to finish." While a client asks, the service retries the driver every 30 s. |
| Driver blocked (Memory Integrity, a policy, FACEIT's block) | Status "driver refused". The Settings row says so and links to the doc. CPU temp falls back to the other sources. |
| Unsupported CPU (Intel, old AMD) | The Install button never shows. |
| Service stopped or removed outside Flare | The source reads none; the item leaves the card after the hold (rule 1461). Flare looks again every 30 s. |
| Helper older than Flare needs | "Needs an update" with **Update helper**; the old one still answers v1. |
| Sensor value not plausible (outside 5 to 125 °C) | Treated as no reading (`cpu_temp::plausible`). |
| Flare uninstalled, helper left behind | The Apps entry removes it. (Open decision 3.) |
| Another app removes PawnIO | Status "no driver"; the Settings row offers Install again. |

## Tests

- **Pure maths** (`flare-temp-helper`, every system): Tctl from raw values with and without the range bit and the
  TJ_SEL bits; the CCD formula with the valid bit; LHM's formula and k10temp's give the same number; an invalid CCD
  slot is skipped. Expected values are written by hand from the research, not from the code's constants.
- **Driver wire format:** the IOCTL codes as literals (`0xA1B22084` load, `0xA1B22104` execute); the execute buffer
  (32-byte name, then little-endian i64 values); a name of 32 or more characters is refused.
- **Frame:** encode and decode against literal bytes; a short frame, a wrong magic and an unknown version read none.
- **Pipe with a mock:** the service loop runs on a test pipe name with a fake `Smn` reader (a trait). Tests: a client
  gets the frame; bytes a client writes are ignored; ten quick clients cause one read (rate limit); the fake returns
  an error and the status says so; the offsets asked of the fake are exactly the allowed list.
- **Server check:** Flare's client refuses a pipe served by the test process itself (its owner is not SYSTEM).
- **Install logic:** exit-code packing and parsing, the PawnIO version check, the hash check on a temp file, the
  install steps against a fake `HelperOs`. No test starts a real elevation; under `--e2e` the fake is always used.
- **Order:** `cpu_temp::Order` tests gain the helper as first source; a helper that stops is not swapped for the
  ACPI zone.
- **Release files** (`release_files.rs`): `pack.ps1`, `verify-pack.ps1`, `stage-install.ps1` and the three workflows
  name `flare-temp-helper.exe`; the module's hash matches the pin; the notices name PawnIO.Modules and LGPL-2.1.
- **Privacy:** the `INVENTORY` row for the download and a `PRIVACY.md` section. **UI tests:** each state, with the fake.
- **`--self-test`** (CI runs it, like `flare-emu-host`): prints JSON; "skipped" when there is no driver or no admin.

## What cannot be tested headless

Each needs admin or real hardware, so they go in `docs/cpu-temp-helper-by-hand.md` and Max says yes before each run:

- The UAC prompt and the real service install, start, update and removal.
- The real PawnIO install, exit code 3010 and the restart. This PC already has PawnIO 2.2.0, so the fresh-install
  path needs a clean VM or a removed PawnIO.
- The real SMN read on the 9950X3D, compared with LHM 0.9.6 on the same PC (Tctl and both CCDs within 1 °C).
- LocalSystem opening the device and loading the module on driver 2.2.0; a normal user reading the pipe and passing
  the server check; a second Windows user.
- Memory Integrity (HVCI) switched on. FACEIT is not tested; the sheet only warns.

## Rollout

- Branch `feat/cpu-temp-helper` cut from `feat/quickview-v2`, in the worktree `.claude\worktrees\cpu-temp-helper`.
  **One stacked PR whose base is `feat/quickview-v2`** (the head of #364; #364 itself targets
  `feat/quickview-api`). If #364 merges first, the PR is retargeted to #364's base.
- Before the merge question: build, stage and install on this PC, run the by-hand list, confirm the version.

## Implementation plan

1. **Crate and maths.** Add `crates/flare-temp-helper` to the workspace. Sensor maths, CPU check, frame, with tests.
2. **Driver client.** Open `\\?\GLOBALROOT\Device\PawnIO`, load the module, `read_smn`, the mutex, behind the `Smn`
   trait. Add `AMDFamily17.bin`, its hash test and the notices.
3. **Service.** The service main, the pipe (ACL, no input, rate limit, idle close), `--self-test`. Pipe tests with
   the fake.
4. **Install and uninstall.** The elevated modes, exit codes, the Apps entry, the registry record, the folder ACL
   check.
5. **Flare side.** `temp_helper.rs`: client with the server check, state, download with the pin, `HelperOs`. The
   fourth source in `cpu_temp.rs` and `pc_read.rs`; an ignored on-PC test beside `each_cpu_temp_source_on_this_pc`.
6. **Mockups.** The popover foot line, the sheet and the Settings row as browser mockups (about 10 variants per
   surface), opened in Zen; Max picks. No UI code before that.
7. **UI.** The picked design in the popover and Settings, with UI tests.
8. **Shipping.** `Cargo.toml` members; `pack.ps1`, `verify-pack.ps1`, `stage-install.ps1`; the build lines in
   `release.yml`, `update-e2e.yml` and `ci.yml` (plus the self-test step); `release_files.rs`.
9. **Docs and rules.** `docs/quick-view.md` (the helper first, then the monitors), `docs/shipping.md` (the helper
   lives outside the install folder; what uninstall leaves), `docs/features.md`, `PRIVACY.md` and `privacy.rs`,
   `docs/cpu-temp-helper-by-hand.md`. Amend rules 1460 and 1461 ("a monitor the user runs" becomes "the helper or a
   monitor") and add new rules with the numbers free at that time: service never runs from a user-writable path;
   the pipe reads no input; only the fixed offsets; PawnIO removed only if Flare installed it.
10. **By-hand run and PR.** The checks above with Max's yes, then open the PR and ask the merge question.

## Open decisions for Max

1. **PawnIO: download or bundle?** Recommended: download with a pinned hash, on Install only. Bundling works
   offline but redistributes a "Proprietary (Freeware)" binary without a stated permission. A third way: Flare
   installs nothing and only tells you to install PawnIO yourself.
2. **Does Remove also remove PawnIO?** Recommended: only when Flare installed it, and as a tick box that is off by
   default, because another app (FanControl, LHM 0.9.6) may have started to use it since.
3. **What happens when Flare is uninstalled?** Velopack's uninstall hook is not elevated, so it cannot delete a
   service. Recommended: leave the helper, removable from Windows' Apps list, and say so in the docs. The other way:
   the uninstall shows one UAC prompt to remove it.
4. **Who may read the pipe?** Recommended: any interactive user of this PC, read only. The other way: only the
   Windows user who installed it.
5. **Service start: automatic or on demand?** Recommended: automatic, delayed. It reads nothing while no client
   asks. On demand (started by Flare, stops when idle) runs nothing while Flare is closed, but needs a wider
   service ACL and more code.
6. **Where the button lives:** popover foot plus Settings row (as written), or Settings only. Settled at task 6.

## Decisions 2026-12-05 (Max)

1. PawnIO is downloaded during the helper install from its official release 2.2.0
   (`https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe`, 3,410,960 bytes, sha256
   `1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032`, GitHub's digest and our own download agreed on
   2026-12-05; Authenticode valid, signer namazso.eu). A mismatch refuses and installs nothing (exit 93).
2. Remove takes PawnIO only when Flare installed it, behind "Also remove PawnIO", off by default.
3. Uninstalling Flare leaves the helper; it is removable from Windows' Apps list ("Flare CPU temperature helper").
4. Any interactive user may read the pipe (read only).
5. The service starts automatic (delayed).
6. Install helper sits in the popover foot, only while no CPU temp source reads; Settings > Agents has the row too.
7. No mockups: the UI matches the existing look; headless screenshots at 100 and 150 % instead.
8. FACEIT: the sheet says plainly that FACEIT's anti-cheat blocks the PawnIO driver and that Remove (with the PawnIO
   box) undoes it. What is true (checked 2026-12-05, research
   `research/flare-cpu-temp/2026-12-05-pawnio-cpu-temp.md`): PawnIO.sys is a root-enumerated device (`ROOT\PAWNIO\000N`)
   started at boot, so it stays loaded while PawnIO is installed whether or not the helper holds a handle. Closing the
   handle unloads only the Pawn module, not the driver. FACEIT blocks the PawnIO driver (PawnIO.Setup issue #1;
   FACEIT's "Forbidden driver" article lists PawnIO.sys; the installed PawnIO.sys is signed by Microsoft's hardware
   compatibility publisher, so the block is on the driver, not a whole signer). Whether Windows needs a restart before
   FACEIT starts after PawnIO's removal is not known yet, so the sheet says "a restart may be needed". The service still holds the handle only while reading
   (closed after 60 s idle), but that does not help FACEIT: only removing PawnIO does. When another app installed
   PawnIO (as on Max's PC: PawnIO 2.2.0.0, not Flare's), the sheet says to remove it in Windows Settings > Apps.
9. PawnIO 2.2.0 already on Max's PC is detected (HKLM Uninstall\PawnIO DisplayVersion), not reinstalled, and not
   marked as Flare's.