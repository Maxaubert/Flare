# Remote Control in the "Claude sessions" flyout: design

Date: 2026-12-11. Status: approved by Max (2026-12-11, with answers Q2 to Q6), built after plan step 0 (two rounds).
Pending: the reading order in 4.5 (screen text before the hook) is the builder's wording of Max's "hook first, screen
second" and waits for his confirmation.
Changed 2026-12-20: the placement in sections 1 and 3 is out of date. Max's newer decision (2026-12-17 and 2026-12-18, rules
1720 and 1721) removed the "Claude sessions" flyout, so the rows are in the Flare mark's menu, and each Claude tab's
"Manage session" flyout has one tick for that tab (rule 1520). How the job types is unchanged; rule 1799 adds the turns it
takes with Compact, account moves and dictation.
Changed 2026-12-22 (issue #439, rules 1521 to 1523 and 1812), which replaces 4.3's `Unknown` row, 5 and 6 where they differ: an
untick types `/remote-control off` and never opens the status panel; an `Unknown` row may be ticked, and the slash row says
which way it is; a command that is not needed is cleared with Ctrl+U; a tab under 140 columns says "Tab too narrow". What of
this is not measured is listed in rule 1812.
Plan: `docs/superpowers/plans/2026-12-11-remote-control-flyout.md`.
Mockup: `docs/superpowers/specs/2026-12-11-remote-control-flyout.html`, variant 3 ("Tick boxes plus an All sessions row").
Research: `C:\Users\Admin\Documents\Claude\research\flare\2026-12-11-remote-control-all-tabs.md`.

## 1. What Max asked for

Max, 2026-12-11: "dont have a icon in the tab and dont have a icon in the right click menu. id like the option to be
inside claude sessions and a sub folder there called remote control where you see all your sessions and can tick the
ones you'd like to be remote control". He picked variant 3 of the mockup.

In short:
- Tab right-click menu, "Claude sessions" flyout, a new last row "Remote Control" with the hint "N of M".
- It opens a second flyout. That flyout lists every Claude session with a tick box.
- Ticked means Remote Control is on. Tick turns it on. Untick turns it off.
- A top row "All sessions" ticks or unticks every session at once.
- No icon on the tabs. No icon in the menu rows. The tick boxes are the only status indicator.
- The menu stays open while Max ticks, so he can tick several rows.

Max rejected a tab dot or any per-tab indicator earlier. This design adds nothing to the tab strip.

## 2. Background facts (from the research note)

- `remoteControlAtStartup` is true in Max's settings, so new sessions usually start with Remote Control on.
- Flare learns a session's Remote Control state only from the screen text. In fullscreen mode (Max's `tui`) the
  header row ends in ` · /rc`. In normal mode the footer shows `/rc active`, `/rc connecting…`, `/rc reconnecting` or
  `/rc failed`. A resumed session in a second terminal shows `Remote Control not started here`.
- Typing `/remote-control` into a session that is already connected opens a status panel. That panel has a Disconnect
  choice one key away. So a blind send is unsafe.
- Flare already types fixed words into Claude tabs for the "End all Claude sessions" row (rules 1380 to 1382). The
  new rows reuse that pattern: fixed bytes only, an idle Claude only, an empty prompt box only, the Enter only after
  the echo.
- The hook env var `CLAUDE_CODE_BRIDGE_SESSION_ID` is set in a turn's hooks while Remote Control is connected. Flare's
  turn hooks report it (yes or no, never the value): see 4.5.

Plan step 0 measured the screens in two rounds (fixture `crates/flare-agent/tests/fixtures/remote_control_screens.json`,
research note section "Step 0 result" and "Step 0 round 2 result"). Reconnecting, failed, "not started here", the
first-use dialog and the normal-mode footer were NOT MEASURED; 4.1 says how each is handled.

## 3. The menu

### 3.1 Where the rows go

```
Tab menu
  ...
  Claude sessions               >
     End all Claude sessions (3)
     Start Claude in all tabs (1)
     Remote Control      2 of 3 >
        [-] All sessions     2 of 3 on
        [x] Flare
        [ ] Prism
        [~] sonara           Waits until idle
        [ ] docs             Failed
```

- "Remote Control" is the last child of the "Claude sessions" flyout. It is a flyout row: hovering it opens the second
  flyout. A click on it does nothing else.
- Its hint is "N of M": N sessions on, M sessions listed. It shows the chevron after the hint.
- The row is there whenever at least one Claude session is listed. "End all Claude sessions (N)" counts the same tabs,
  so the "Claude sessions" flyout already shows in that case. Rule 1380 is amended so the flyout also lists this row.
- The name is "Remote Control", Claude's own name for the feature. Inside "Claude sessions" it cannot be confused with
  Flare's own remote sessions (linked machines).

### 3.2 The session rows

- One row per Claude session, in tab strip order.
- Which tabs count: the same tabs `claude_facts` treats as local Claude tabs. A local shell tab of this window, not
  hidden, not a remote tab, with a live shell, where the agent hub says Claude Code runs. Codex, agy, other agents and
  plain shells are not listed. Hidden and remote tabs are not listed.
- Label: the tab's title as the strip shows it. No folder line (that was variant 4, not picked).
- Left of the label: the tick box. No other icon.
- Right of the label: a state word, only for progress or trouble (see 4.3). Otherwise nothing.

### 3.3 The "All sessions" row

- First row of the second flyout, then a separator, then the session rows.
- Box: ticked when every row that can act is on, half when some rows are on, empty when none is on.
- Hint: "N of M on". N and M are the same numbers as the "Remote Control" row's hint.
- Click: when any row that can act is off or failed, it ticks all of those. When every row that can act is on, it
  unticks all of them. Rows that cannot act (unknown state, a job under way) are never touched by it.
- No confirm dialog for "untick all". Max asked for a direct tick list.

### 3.4 Staying open and updating live

- Every row of the second flyout is a "keep open" row. A pick acts and leaves the menu, the first flyout and the
  second flyout up. A second click on the same row works at once.
- While the menu is open, the Remote Control rows update in place as states change ("Turning on" becomes a tick).
  The whole row set of the menu is fixed when it opens (this tab's row, the End and Start rows with their counts, the
  sessions, the plugin rows), so no row is added, dropped or moved under the pointer. Only the label, hint, tick box
  and disabled of existing rows change. The End and Start counts refresh on the next open. A tab that closes or stops
  running Claude while the menu is open keeps its row, greyed out and disabled.
- Escape, a press outside, or a window blur closes the whole menu, as today.
- Jobs keep running after the menu closes. Opening the menu again shows where each one is.

## 4. States

### 4.1 What Flare reads from the screen

A pure reader `flare_agent::remote_control::rc_state(rows)` maps a Claude tab's screen rows to one of:

| Reading | Screen text (normal mode, from Claude's binary) | Fullscreen header |
|---|---|---|
| `Active` | `/rc active` | header ends ` · /rc` (MEASURED) |
| `Connecting` | `/rc connecting…` | header ends ` · /rc connecting…` (MEASURED) |
| `Reconnecting` | `/rc reconnecting` | NOT MEASURED: read as ` · /rc reconnecting`, shown as "Turning on", never acted on |
| `Failed` | `/rc failed` | NOT MEASURED: read as ` · /rc failed`, shown as "Failed", never acted on |
| `NotHere` | `Remote Control not started here` | NOT MEASURED: not read in this change (the row goes by the hook or reads Unknown) |
| `Off` | no `/rc` text, with the header or footer on screen | header row on screen, ends with the folder path, no ` · /rc` (MEASURED) |
| `Unknown` | anything else: no header and no footer on screen, a picker, the transcript view, a narrow tab, Claude still starting | |

Rules for the reader:
- `Off` is only read when the row that would carry the `/rc` text is on the screen and positively has none. The
  absence of text alone is never "off". This is the gate that keeps Flare from typing into a connected session.
- The exact strings come from Step 0 fixtures, not from guesses. Each string has a fixture case and a test.
- Step 0 showed that the fullscreen header scrolls off the screen after a long reply. Max chose hook first, screen
  second (4.5), so the screen reader is not the only source.
- The normal-mode footer was not measured, so it is not read: in normal mode the row goes by the hook.
- A header is `Off` only when its row is whole: no ellipsis, and the tab is wide enough for the longest suffix beside
  it (70 columns were not measured).
- The header is read only while the tab is on the alternate screen (Claude's fullscreen view; step 0's captures enter
  it with `ESC [ ? 1049 h`). In the normal view the header is printed once into the transcript and keeps the state it
  had then, so it is no reading there.
- Nothing is typed into a tab narrower than the 140 columns step 0 measured at: the slash row (92 columns) and the
  panel's text row (about 118) may wrap there and match nothing. Such a row shows its state, greyed.

### 4.2 What Flare remembers

Per tab, the Remote Control runner keeps at most one job: a tick (turn on) or an untick (turn off), with its phase. It
also keeps a failed job's reading, so "Failed" shows after the job ends until the next click on the row, a new
reading, or another Claude session in the tab; and a job's measured result, for the Claude session it was read in
only. Both go when the tab's agent leaves. Nothing is saved to disk.

### 4.3 What a row shows

| Situation | Box | Word (hint) | Row can be clicked |
|---|---|---|---|
| `Active`, no job | ticked | none | yes (untick) |
| `Off`, no job | empty | none | yes (tick) |
| Flare's last job failed | empty, red border | "Failed" (red) | yes when the reading is `Active` or `Off` (retries) |
| `Failed` on screen (not measured) | empty, red border | "Failed" (red) | no |
| `Connecting` or `Reconnecting`, no job | spinner | "Turning on" | no |
| Tick job typing or waiting for the connect | spinner | "Turning on" | no |
| Untick job driving the panel or waiting for off | spinner | "Turning off" | no |
| Tick or untick queued, session busy | spinner | "Waits until idle" | yes (a click cancels the queued job) |
| `Unknown`, no job | empty | none | no (greyed, disabled) |
| Tab closed or Claude left while the menu is open | as last shown | none | no (greyed) |

- The words are exactly "Turning on", "Turning off", "Waits until idle", "Failed". "Failed" is red (Theme error
  ink); the other three use the accent ink, as in the mockup.
- The spinner is the existing `LoadingRing`, which already stands still when motion is reduced.
- "Unknown" shows no word: Max wants words only for progress or trouble, and a greyed row already says "not now". Max
  confirmed it (Q2).
- Max's Q3 answer allows a tick to move Remote Control to this tab ("not started here", "Another connection took
  over"). Those screens were not measured, so this change does not read them and does not act on them: an open issue
  for a later measurement.
- A "Failed" that came from Flare's own job clears on the next click on that row, or when the reading changes (for
  example to `Active` because Max fixed it by hand). A "Failed" read from the screen lasts as long as the screen says it.

### 4.4 Counts

- M: every listed session (unknown ones too, so M matches the session rows Max sees). In an open menu a closed tab's
  greyed row stays, so it still counts in M until the menu closes.
- N: sessions whose reading is `Active` and that have no untick job under way.
- The "All sessions" box compares N against the rows that can act. Max chose this (Q4): M counts
  every listed session; the box and its click use only the rows that can act.

### 4.5 Where the state comes from (hook first, screen second)

Max, 2026-12-11, after step 0 showed the fullscreen header scrolls away. Flare's turn hooks (UserPromptSubmit and Stop)
add `rc=1` or `rc=0` to their OSC 777 line: whether `CLAUDE_CODE_BRIDGE_SESSION_ID` is set (only `if defined` /
`[ -n ]` look at it; the value is never printed). Step 0 round 2 measured it: set while connected, unset after
Disconnect, set again after a reconnect, unset at SessionStart (still connecting, so SessionStart reports nothing).
Typing `/remote-control` fires no hook, so the hook is stale after any `/remote-control` until the next real prompt.

The reading, in order: the live header (on the alternate screen only); the selected slash row or the status panel (their words name the state); the
result row of a `/remote-control` that is the last thing in the transcript; the runner's own measured result while no
newer hook report came, in the same Claude session (reports are numbered per tab, no clock is compared); the last hook report of the tab's current
Claude session. With none of them, `Unknown`. The rule that screen text which is newer wins over an older hook report
is the builder's wording of Max's choice; Max should confirm it (PENDING).

## 5. What a tick does (turn on)

Only for a row that reads `Off` (a row whose last job failed retries from the same reading). `NotHere` and a
screen `Failed` were not measured and are never acted on. Steps, all through the pure runner:

1. **Wait for idle.** A busy Claude (working, or a question up) gets "Waits until idle". No interrupt, ever: Remote
   Control is never worth stopping work for. The wait has no time limit while the tab lives; a click on the row
   cancels it (Q5).
2. **Check again when idle.** Still Claude, still not busy, prompt box on screen and empty, reading still `Off`. A reading of `Active` or `Connecting` ends the job with nothing typed. A draft or no box ends
   it with nothing typed, and the row shows "Failed" (the tab is Max's to look at; a log crumb says why).
3. **Type** `/remote-control` (the full name, so the slash menu's first match is the command itself) through
   `SessionKey::RemoteControl`.
4. **Enter after the echo.** After `SEND_ENTER_MS` (300 ms), and only when the box shows exactly `/remote-control`
   and Claude is still idle with no question: `SessionKey::Enter`. Given up after 2 s more with no Enter, as `/exit`.
5. **Watch the result**, up to 30 s:
   - `Connecting` or `Reconnecting`: keep waiting ("Turning on").
   - `Active`: done. The box ticks.
   - `Failed`: done, "Failed".
   - The slash row reads "Disconnect Remote Control" (the session was on after all): the Enter opens the status panel,
     and only Enter on `❯ Continue` is pressed (MEASURED in round 1: it closes the panel and changes nothing). The box
     ticks.
   - The first-use confirmation dialog appears ("Enable Remote Control" / "Never mind"): press nothing. Done, "Failed".
     The dialog stays for Max to answer in that tab. (Max has accepted it on this PC; a new machine may show it.)
   - Anything else after 30 s: "Failed".

## 6. What an untick does (turn off)

Only for a row that reads `Active`. It drives Claude's status panel, one measured key at a time.

1. **Wait for idle**, as for a tick ("Waits until idle").
2. **Check again**: idle, empty box, reading still `Active`. Otherwise end with nothing typed.
3. **Type** `/remote-control`, then the Enter after the echo, as in 5.3 and 5.4.
4. **Panel steps.** Step 0 round 2 measured them (fixture `r2Keys`): the slash row must read `Disconnect Remote Control`
   before the Enter; then Up (`1b5b41`) with `  ❯ Continue` shown, Up with `  ❯ Show QR code` shown, Enter (`0d`) with
   `  ❯ Disconnect this session` shown. No confirm step; the result row is `Remote Control disconnected.` and the
   session survives. The runner holds that key sequence as a fixed list. Before each key it checks that the screen shows the exact measured panel text for that
   step (as the `/exit` echo check). If the screen does not match in time, it presses nothing more, and the row shows
   "Failed". (An exit Enter on `❯ Continue` is not pressed either: after an Up the screen may still show `❯ Continue`
   while the Up is on its way, and the Enter would then land on `Show QR code`. The panel may stay up for Max.) No `n`, Escape or
   Backspace is ever sent: none was measured. A slash row that reads "Control this session..." (off already) never
   gets its Enter (it would connect); the command then stays in the box for Max, and the row shows "Failed" (log
   crumb outcome `left-in-box`: Max's next Enter in that tab would run it).
5. **Watch for off**, up to 10 s: the reading turns `Off` (done, empty box) or stays something else ("Failed").

Step 0 round 2 showed Disconnect can be reached with fixed, screen-checked keys and no confirm step (Q6), so untick is
built.

## 7. Safety rules

- Flare types into a session only when its state is known. Tick needs a positive `Off` reading.
  Untick needs a positive `Active` reading. `Unknown` means nothing is typed.
- Only fixed bytes are typed, through `TermHandle::session_key` and new `SessionKey` variants. Rule 2 gets a new
  exception that names them. No caller text ever reaches the pty.
- Each Enter and each panel key is pressed only after the screen shows exactly what Step 0 measured for that moment.
- Never into a busy session. Never while a question is up (an Enter would answer it). Never into a draft. Never where
  no prompt box is on screen.
- One job per tab. A second click never types a second `/remote-control`. An "End all Claude sessions" job and a
  Remote Control job never run in the same tab at once: the end cancels a queued Remote Control job, leaves out a tab
  whose Remote Control job has typed already or is in the status panel (crumb `claude-session-end`, outcome
  `skipped-remote-control`), and a Remote Control job is not started in a tab whose `/exit` is under way.
- Never into a tab narrower than the measured 140 columns, and never once the shell reported its prompt (the Claude
  mark is stale; the End runner reads it the same way).
- A remote tab is refused by `session_key` already; it is also not listed.
- Every finished job writes one log crumb (`claude-remote-control`: tab, on or off, outcome). The bridge session id is
  never logged.

## 8. What is not in this change

1. No icon, dot or badge on tabs, and no icon in menu rows (Max).
2. No change to how Flare starts Claude (`--remote-control` in the start line). `remoteControlAtStartup` covers new
   sessions on this PC.
3. No session link ("open on claude.ai") row. Could come later.
4. No control of remote tabs through their host Flare.

## 9. Menu component changes this needs

The tab menu today supports one flyout level only (`there_is_one_flyout_level_only`, `docs/parity.md:45`). The Slint
`MenuRow` has `keep-open`, but the Rust side never sets it, and `menu_picked` closes the menu on every pick.

- **Two flyout levels.** `ContextMenu` gets a second flyout panel beside the first, with the same placing rules: it
  overlaps by 6 px, flips left at the right edge, hangs under or over its row when neither side fits (rule 1331), and
  scrolls when taller than the window (rule 1333). The 300 ms grace period covers both levels. A row at level 2 that
  claims a flyout opens nothing: there are never three levels.
- **Chevron and hint on a nested flyout row.** Today the chevron is drawn only for rows of the panel itself.
- **Tick box in the icon slot.** A new `MenuRow` field `check`: none, empty, ticked, half, working (spinner), failed
  (red border). Drawn in the 13 px icon slot, so labels line up with plain rows. Accent fill and on-accent tick mark,
  track-colour border when empty, error-edge border when failed. Accessible role checkbox with its checked state.
- **Hint tone.** A new `MenuRow` field `hint-tone`: plain (dim), progress (accent ink), error (error ink).
- **Keep open in Rust.** `MenuRowData` gets `keep_open`, `check` and `hint_tone`. `menu_picked` leaves the menu up for
  a keep-open row and updates rows in place (the model's rows are set one by one, so both flyouts stay open).

## 10. Rules and docs

New rules go in a new section "Remote Control in the Claude sessions flyout (2026-12-11)" of
`docs/regression-rules.md`. The highest rule on main is 1392, but open PR branches already use numbers up to 1511
(`feat/bridge-forms`). The plan uses 1520 to 1527 and checks again before writing them. Rule 2 gets an exception,
rule 1380 an amendment, `docs/parity.md:45` the two-level line, and `docs/features.md` a section.
