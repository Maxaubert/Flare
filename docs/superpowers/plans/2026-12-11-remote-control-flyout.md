# Remote Control in the "Claude sessions" flyout: implementation plan

Spec: `docs/superpowers/specs/2026-12-11-remote-control-flyout-design.md`. One PR, tests first.
Branch: `feat/remote-control-flyout` off `origin/main`, in the worktree
`C:\Users\Admin\Documents\Claude\Github\Flare\.claude\worktrees\remote-control-flyout`.
Commit trailer on every commit: `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Questions for Max before work starts

Each has a recommendation. Max answers them together with the approval of this plan.

- **Q1. Step 0: may Claude start throwaway Claude sessions in a hidden pty to measure the screen text?** It uses
  Max's login, connects Remote Control in those sessions, and adds 2 to 4 sessions to his claude.ai session list.
  Nothing appears on screen. Each run uses Haiku and a few short prompts. The child starts with `FLARE_TAB_ID`,
  `FLARE_TAB_TOKEN`, `FLARE_CTL_PIPE`, `FLARE_MCP_EXE` and the inherited `CLAUDE*` session variables removed, so
  Flare's hooks in it cannot report to Flare as the real tab. Max's other hooks still run. Sonara is enabled and could
  speak the throwaway replies aloud, so the child turns it off with `--settings` (`enabledPlugins` `sonara@sonara`
  false); if that does not keep it silent, Claude stops and tells Max. Recommendation: yes. Without Step 0 the
  feature cannot be built safely.
- **Q2. A session whose state Flare cannot read: how does its row look?** (a) Greyed out, disabled, no tick, no word.
  (b) The same plus a dim word "Unknown". Recommendation: (a), it follows "words only for progress or trouble".
- **Q3. "Remote Control not started here" (the conversation is connected from another terminal), and "/rc failed"
  after "Another connection took over this session": may a tick take Remote Control to this tab?** (a) Yes, a tick
  moves it here. (b) No, those rows are disabled. Recommendation: (a). It only happens when Max ticks that row himself.
- **Q4. "All sessions" and greyed rows.** (a) M counts every listed session; the box and the click only use the rows
  that can act. (b) M skips greyed rows too. Recommendation: (a), the hint then matches the rows Max sees.
- **Q5. A tick on a busy session waits until idle. For how long?** (a) As long as the tab lives, cancelled by
  clicking the row again (like "Wait" for End all). (b) Given up after 10 minutes. Recommendation: (a).
- **Q6. If Step 0 shows Disconnect cannot be reached safely with fixed, screen-checked keys:** (a) ship tick only
  (ticked rows disabled, "All sessions" only ticks), (b) stop and decide again. Recommendation: (b), stop and ask,
  since unticking is half of what Max asked for.

## Step 0: measure the screen text (needs Q1 yes; no code before it)

Goal: exact screen text for every state the reader and the runner act on. Nothing on Max's screen.

Method (as the A2 measurement of 2026-12-11, `research\flare\2026-12-08-quickview-provider-tabs.md`, "A2 result"):
- Python 3.14 with `pywinpty` (installed: `winpty` imports) starts `claude` in a ConPTY with no window. A script in
  the session scratchpad, never in the repo. Sizes 140 x 40 and 70 x 40 (narrow).
- The script saves the raw pty bytes of every case. For a quick look while measuring it renders them with `pyte`
  (`uv run --with pyte --with pywinpty`). The fixture rows are made later (Task 1) by replaying the saved bytes through
  Flare's own emulator, so they match what `screen_rows()` and `typed_tail()` return.
- The child's environment drops `FLARE_TAB_ID`, `FLARE_TAB_TOKEN`, `FLARE_CTL_PIPE`, `FLARE_MCP_EXE` and the
  inherited `CLAUDE*` session variables, and turns Sonara off (Q1).
- Working folder: a new empty folder in the scratchpad. `--model haiku`. Max's real settings, so `tui: fullscreen` and
  `remoteControlAtStartup: true` apply. The "off" cases add `--settings '{"remoteControlAtStartup": false}'`. The
  normal-mode cases set `tui` to the non-fullscreen value named in the settings reference (look it up first; do not
  guess it).
- Max's settings files are only read, never written.

Key protocol:
- Only these keys are ever sent: the text `/remote-control`, Enter, and keys that the screen's own hint text names at
  that moment (for example "Esc to close", "Enter to disconnect"). Before each key the script stores the screen.
- If the screen shows anything the script did not expect, it sends nothing more and kills the pty.
- Disconnect is only pressed in a throwaway session started for the test.
- Every session is ended at the end (kill the pty) and the scratch folder is deleted.

What to record:
1. Fullscreen header row for: active, connecting, reconnecting (if it can be caught), failed (if it can be caused
   safely, for example by a bad `ANTHROPIC_BASE_URL` only in that process; else record "not caught"), off, not started
   here (resume the same session id in a second hidden pty).
2. Whether the header stays on screen after a reply longer than one screen (ask Haiku for 120 numbered lines).
   **If it scrolls away, stop and ask Max about the hook env fallback (spec 8.3; Max chose hook first, screen second, now spec 4.5).**
3. Normal-mode footer for the same states, at 140 and 70 columns.
4. After `/remote-control` + Enter in an OFF session: the screens until it connects. Whether a first-use dialog shows.
5. After `/remote-control` + Enter in a CONNECTED session: the panel's exact rows, which row is selected, every key
   hint, which key closes it without disconnecting, which key sequence disconnects, and the screen after each key.
   Record the exact bytes sent for each key. Prefer keys with one encoding (Enter, Esc, a letter or digit) over arrow
   keys, whose bytes change with the cursor-key mode.
6. That the slash menu's first match for `/remote-control` is the command itself (the box echo is exactly
   `/remote-control` before the Enter).
7. Optional, if cheap: whether `CLAUDE_CODE_BRIDGE_SESSION_ID` is in a hook's env after connecting (a `--settings`
   hook that writes `env` to a scratch file). For the record only.

Output:
- The results section "Step 0 result (measured 2026-12-xx)" appended to
  `C:\Users\Admin\Documents\Claude\research\flare\2026-12-11-remote-control-all-tabs.md` (with Claude Code version).
- A fixture file `crates/flare-agent/tests/fixtures/remote_control_screens.json` with a `_source` line (version,
  date, method), one array of rows per case. Written in the worktree in Task 1.
- If item 2 or item 5 fails (Q6), stop here and report to Max.

## Tasks

### Task 1. Worktree and fixtures
- `git fetch origin`, `git worktree add .claude\worktrees\remote-control-flyout -b feat/remote-control-flyout
  origin/main`. Check `CARGO_TARGET_DIR` is set (memory: it can be empty in PowerShell; set it to the main checkout's
  `target`). Touch changed files before each build (memory: shared target, stale crates).
- Add `crates/flare-agent/tests/fixtures/remote_control_screens.json` from Step 0: the saved raw bytes of each case
  replayed through `flare-term`'s emulator (a small test-only helper), the rows written as the other fixtures are.

### Task 2. The screen reader (`flare-agent`)
- New `crates/flare-agent/src/remote_control.rs`: `enum RcState { Active, Connecting, Reconnecting, Failed, NotHere,
  Off, Unknown }`, `pub fn rc_state(rows: &[String]) -> RcState`, and the panel matchers
  `pub fn panel_step(rows: &[String]) -> Option<PanelStep>` (which measured panel screen is up) and
  `pub fn first_use_dialog(rows) -> bool`. Strings exactly as measured.
- Tests (fixture driven): `each_measured_state_reads_as_itself`, `no_header_or_footer_reads_unknown`,
  `off_needs_the_row_that_would_carry_rc`, `a_narrow_tab_reads_unknown_not_off`, `the_panel_steps_match_only_the_measured_screens`,
  `a_reply_that_mentions_rc_active_is_not_the_state` (text inside the conversation never counts).

### Task 3. A screen reader on the handle (`flare-term`)
- `TermHandle::screen_rows()`: the live screen's rows only (top to bottom), for the fullscreen header. Unit test in
  `handle.rs` tests: rows after a clear, after scrolling, alternate screen.

### Task 4. The typed keys (`flare-term`)
- `SessionKey::RemoteControl` writes exactly `/remote-control`.
- `SessionKey::RcPanel(RcPanelKey)`: one variant per key Step 0 measured (for example `Close`, `Down`), each with
  its fixed bytes. Enter stays `SessionKey::Enter`.
- Extend `the_session_keys_write_only_their_fixed_words` with the new variants.

### Task 5. The pure runner (`flare`)
- New `crates/flare/src/remote_control.rs` (pure, the clock passed in, as `claude_sessions.rs`):
  - `RcFacts` (the `TabFacts` fields it needs plus `rc: RcState` and `panel: Option<PanelStep>`, `dialog: bool`).
  - `RcRunner` with one job per tab: `Want::On | Want::Off`, phases `Queued`, `Enter { at, until }`,
    `Panel { step, until }`, `Watch { until }`. `tick(ids, facts, now)`, `untick(ids, facts, now)`,
    `cancel(id)`, `step(now, facts) -> Vec<Act>`, `next_due`, `take_done`, `row_view(id, facts) -> RowView`
    (box, word, tone, enabled; spec 4.3).
  - Constants: `ENTER_AFTER_MS` (300), `ECHO_WAIT_MS` (2 000), `CONNECT_WAIT_MS` (30 000), `OFF_WAIT_MS` (10 000),
    the panel key list from Step 0.
- Tests: `a_tick_types_only_into_a_known_off_session`, `unknown_state_types_nothing`,
  `an_active_session_is_never_typed_into_by_a_tick`, `the_enter_waits_for_the_echo`,
  `a_question_after_the_command_holds_the_enter_back`, `a_busy_session_waits_until_idle_with_no_interrupt`,
  `a_second_click_cancels_a_queued_job_and_types_nothing`, `a_second_click_never_types_twice`,
  `a_draft_or_no_box_types_nothing_and_shows_failed`, `the_state_changed_while_queued_so_nothing_is_typed`,
  `the_connect_is_watched_until_active_or_failed_or_timeout`, `the_connected_panel_after_a_tick_is_closed_with_the_measured_key`,
  `the_first_use_dialog_gets_no_key`, `an_untick_presses_each_panel_key_only_after_its_screen`,
  `a_panel_that_does_not_match_gets_no_disconnect_key`, `the_untick_is_watched_until_off`,
  `a_closed_tab_drops_its_job`, `row_view_follows_the_table_in_the_spec`.

### Task 6. The rows (`flare::claude_sessions`)
- `menu_rows` adds the "Remote Control" flyout row (hint "N of M", last in the "Claude sessions" flyout) and its
  children: "All sessions" (check none/half/full, hint "N of M on"), a separator, one row per session (label = tab
  title, `check` and hint from `row_view`, `keep_open`, `disabled` when it cannot act).
- Paths: `"\u{0}claude:rc-all"` and `"\u{0}claude:rc:<tab id>"`. `Pick` becomes `Clone` with `RcAll` and
  `RcTab(String)`; `of_path` parses both.
- The "All sessions" choice is a pure fn `all_target(views) -> Option<Want>` (spec 3.3).
- Tests: `the_remote_control_row_counts_on_and_listed_sessions`, `only_local_claude_tabs_are_listed`,
  `all_sessions_ticks_the_off_ones_or_unticks_when_all_are_on`, `all_sessions_never_touches_greyed_rows`,
  `the_rc_paths_round_trip`, `no_claude_session_means_no_remote_control_row`.

### Task 7. Menu rows in Rust (`flare::menus_ui`, `appctl.rs`)
- `MenuRowData`: `keep_open: bool`, `check: Check` (`None, Empty, Ticked, Half, Working, Failed`),
  `hint_tone: HintTone` (`Plain, Progress, Error`). `menu_row()` maps them (no more hard-coded `keep_open: false`).
- Update the `MenuRow` literals in `ui_tests/menus.rs`, `ui_tests/icons_side.rs`, `ui_tests/overlay_order.rs`.
- The whole row set of a tab menu is fixed when it opens: this tab's row, "End all (N)", "Start Claude in all tabs
  (N)", the Remote Control rows, the plugin rows. `MenuState` keeps the Remote Control rows' tab ids and their row
  indices. `menu_picked`: a keep-open row does not take the menu; it dispatches and then calls
  `update_menu_rows_in_place()`. That writes only the label, hint, hint tone, tick box and disabled of the existing
  Remote Control rows, on the existing `VecModel` (`set_row_data`). It never adds, drops or moves a row, so
  `open-sub` and the second level keep pointing at the right rows. The End and Start counts are not refreshed while
  the menu is open (they are on the next open).

### Task 8. Two flyout levels, tick box, hint tone (`ui/types.slint`, `ui/menus.slint`)
- `MenuRow` gets `check: int` and `hint-tone: int`.
- `MenuItem`: the tick box in the icon slot (13 px; accent fill and on-accent tick; half bar; `LoadingRing` for
  working; error-edge border for failed; track border when empty), `accessible-role: checkbox` and
  `accessible-checked` when `check` is set. Hint colour by tone (dim2, accent-ink, error). Chevron for any flyout row,
  after the hint.
- `ContextMenu`: `open-sub2` and `sub2-anchor`, a second panel `fly2` placed from `fly` with the same rules (right,
  flip left, stacked under or over, capped and scrolling). `row-hovered` opens level 2 from a level-1 flyout row,
  starts the grace close from a plain level-1 row, cancels it inside `fly2`. Escape, a press outside, blur and
  `shown()` reset both levels. A level-2 row with `flyout` opens nothing.
- UI tests in `crates/flare/src/ui_tests/menus.rs`, at scale 1.0 and 2.25, all headless (software renderer, no
  window on screen): replace `there_is_one_flyout_level_only` with `there_are_two_flyout_levels_and_never_three`;
  add `the_second_flyout_sits_beside_the_first_overlapping_6_px`, `the_second_flyout_flips_left_at_the_right_edge`,
  `the_second_flyout_stacks_when_no_side_fits`, `the_second_flyout_caps_and_scrolls`,
  `leaving_a_level_one_row_closes_level_two_after_the_grace_period`,
  `a_keep_open_row_in_the_second_flyout_leaves_all_three_panels_up`, `escape_closes_both_levels`,
  `rows_set_in_place_keep_both_flyouts_open`, `a_nested_flyout_row_shows_its_hint_and_chevron`.
- Pixel tests in `ui_tests/icons_side.rs`: `menu_tick_box_draws_each_state_at_every_scale` (empty, ticked, half,
  failed, working) and `menu_hint_tones_use_their_ink`.

### Task 9. The window glue (`flare::appctl`)
- New `crates/flare/src/appctl/rc_glue.rs` (or inside `claude_glue.rs` if it stays small): `rc_facts(id)` (reads
  `screen_rows()` and the box only for listed Claude tabs, only while the menu is open or a job runs), the picks
  (`RcAll`, `RcTab`), the runner stepped beside `claude_step` on every drained batch and on the timer, `rc_next_due`,
  log crumbs `claude-remote-control`, and the acts typed through `session_key`.
- Live update: after each step, when a tab menu is open, `update_menu_rows_in_place()`.
- The two runners do not overlap: `claude_run_end` cancels a queued Remote Control job of that tab; a Remote Control
  job is not started where an `/exit` job runs.
- Window tests in `crates/flare/src/appctl/tests/remote_control_tests.rs` with the real controller and fake shells
  (the `claude_sessions_tests.rs` helpers: `idle_claude`, `boxed`, `written`), the screens taken from the fixture:
  `the_flyout_lists_each_claude_tab_with_its_box`, `a_tick_types_the_command_then_enter_after_the_echo`,
  `an_active_tab_gets_no_keys_from_a_tick`, `an_unknown_tab_is_greyed_and_gets_nothing`,
  `a_busy_tab_shows_waits_until_idle_and_acts_when_idle`, `the_menu_stays_open_and_the_row_turns_ticked`,
  `all_sessions_ticks_every_off_tab_once`, `an_untick_walks_the_measured_panel`, `a_hidden_or_remote_tab_is_not_listed`,
  `end_all_cancels_a_queued_remote_control_job`.

### Task 10. Docs
- `docs/regression-rules.md`: check the highest rule on main and on every open PR branch first
  (`git for-each-ref refs/remotes` and grep), then use the next free block (1520 to 1527 if still free):
  - 1520 The "Remote Control" row and its flyout: which tabs are listed, counts, the frozen list, no icon anywhere.
  - 1521 The state is read from the measured screen text; `Off` needs the row that would carry it; unknown types nothing.
  - 1522 A tick types `/remote-control` and a separate Enter only into an idle, known-off Claude with an empty box.
  - 1523 An untick walks the measured panel one screen-checked key at a time; a mismatch presses no disconnect key.
  - 1524 A busy session waits until idle with no interrupt; a click cancels a queued job; one job per tab.
  - 1525 "All sessions": box, hint, which rows it touches.
  - 1526 A context menu has at most two flyout levels; placing rules 1331 and 1333 and the grace period hold for both.
  - 1527 Keep-open rows act and leave every open panel up; rows update in place.
  Each rule names its tests. Rule 2 gets the exception ("the Remote Control rows type only `/remote-control`, a
  separate Enter, and the measured panel keys of `SessionKey::RcPanel`, through `session_key`, called only by the
  runner glue"). Rule 1380 is amended (the flyout also lists "Remote Control").
- `docs/parity.md:45`: "two flyout levels" and the new test names.
- `docs/features.md`: a section after "Claude sessions in all tabs".
- No em-dashes: `bash tools/release/check-no-emdash.sh`.

### Task 11. Gates, PR, install, merge question
1. `cargo fmt --all --check`; `cargo clippy -p flare -p flare-term -p flare-agent --all-targets -- -D warnings`;
   `cargo nextest run -p flare -p flare-term -p flare-agent`. All headless; no test starts a visible window.
2. Commit (trailer above), push, `gh pr create` with the spec link, the Step 0 result and the test list. Body ends
   with the Claude Code line.
3. Release build (`cargo build --release -p flare -p flare-mcp -p flare-dictation --bin flare --bin flare-mcp
   --bin flare-parakeet-host`), then ask Max with AskUserQuestion: "Stage the build for Stable? Sessions idle?". On a
   yes, `pwsh tools\stage-install.ps1 -Stable -Bin <target>\release -Repo <worktree>`; it installs on Max's click (or
   `install_staged_build`). Confirm the installed commit and version from `staged.json` / the About line.
4. Then ask Max with AskUserQuestion: "Merge #N in Flare: feat: Remote Control in the Claude sessions flyout?". Only on
   a yes, `gh pr merge`. Remove the worktree after the merge.

## Risks to watch
- Claude Code may change the strings. The fixture's `_source` names the version; a new version gets a new
  measurement before the strings change.
- Reading `screen_rows()` for many tabs on every drained batch: read only for listed Claude tabs and only while the
  menu is open or a job runs.
- Replacing the menu model would reset hover and flyouts: rows are set in place (Task 7, tested in Task 8).
