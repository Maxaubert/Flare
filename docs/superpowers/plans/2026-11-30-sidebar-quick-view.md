# Sidebar quick view: implementation plan (2026-11-30)

Spec: `docs/superpowers/specs/2026-11-30-sidebar-quick-view-design.md`. Issue: #354.
Status: approved by Max 2026-11-30. PR 2 and PR 3 merge and install together.

**Context removed 2026-11-30: per session, not app-wide.** Max: "actaully dont have context as an optoin, it doesnt
make sene just realized that, removee it, since thats per sesion". The `claude.context` item, the per-tab context
store, `usage.report`'s `context` and the status line feed's `context_window` are gone (rule 1418: the quick view
shows no per-session numbers). Usage defaults are now Weekly limit, 5-hour limit, Agents working, with only Weekly
ticked; a stored pref that names `claude.context` drops it silently. Where this document still speaks of Context, it
is history.

Three code PRs, in order. Each builds, passes its own tests, is installed on this PC before the merge question, and
can ship alone (PR 1 adds a feed nothing shows yet; PR 2 shows a fixed card; PR 3 makes it customizable).

## Rule numbers

The highest rule on main is 1392 (e80a2e77, 2026-11-30). This plan takes **1400 to 1407** (see the spec). Check
`docs/regression-rules.md` again before each PR and renumber if another PR took them first.

## PR 1: the feed (`feat/quickview-feed`)

0. One real status line run from a Claude tab with a test script that dumps its env names (not values) and the JSON
   keys, on Windows and on the Mac (`ssh mac`). Confirms the spec's "Assumptions"; stop and tell Max if one fails.
1. `flare-ctl/src/method.rs`: add `Method::UsageReport` (`usage.report`) to the enum, `ALL`, `name`, `parse`,
   `namespace` (Decor) and `timeout`. Grant tests in `grant.rs` (agent token yes, plugin no).
2. `flare/src/ctl_app.rs`: a `call_inner` arm that answers `forbidden` to every grant but `Grant::Agent`, checks and
   clamps the params, takes the tab from the token
   (`tab_of_call`), and posts a new `CtlOp::UsageReport`. Add it to `capabilities()`.
3. `flare/src/appctl.rs` (or a new `appctl/usage_glue.rs`): keep `UsageState {limits: Option<(Limits, Instant)>,
   context: HashMap<TabId, (f32, Instant)>}`. Drop a tab's entry on close. Set the view dirty on change.
4. `flare-mcp/src/main.rs` and `hook.rs`: `--status-line` beside `--hook-context`. `status_line_main()` reads at most
   64 KiB, parses with `serde_json` into a struct of only the named fields, clamps, throttles with the state file,
   sends without waiting for the reply, and exits 0. Normal case under 60 ms; budget 300 ms with the same thread plus `recv_timeout` pattern as `hook_main`.
5. `docs/quick-view.md`: what the feed is, the setup lines for PowerShell and sh, what is sent, and that nothing
   leaves the PC.
6. Tests: the parse and silent-exit tests (spec, "Testing"), the ctl tests, and the `AppCtl` state tests. Rules
   1400 to 1402 in `docs/regression-rules.md`.

## PR 2: the card and the switch (`feat/quickview-card`)

1. `theme.slint` and `flare-theme`: `warn` and `danger` tokens from the theme's agent colours, checked for contrast
   on the sidebar ground in light and dark presets (test over every preset, like `sidebar_grounds`).
2. `crates/flare/ui/quick_view.slint`: `QuickViewCard` (Ticks look only in this PR), rows from a model
   `[QuickRow {label, value, fraction, tone}]`. Hover, open and focus states.
3. `sidebar.slint`: mount it between `sec-box` and the foot. Properties `quick-rows`, `quick-shown`, callback
   `quick-clicked`. Keep `flick` the only stretch item. Also in `TabSidebarPreview` (Settings preview).
4. `appctl.rs`: build the rows in `refresh` from `UsageState` and `AgentHub` for the fixed default items (5-hour,
   weekly, context of the front tab), leaving hidden sessions out. "–" for no data and for a passed reset time. A 30 s timer only to turn a passed
   reset into "–".
5. Settings: row `quickview-on` in `rows.rs` (`APP_OPTIONS`, `ROW_ORDER`), `claude_section` in `page/agents.rs`,
   greyed with the horizontal sub line when tabs are horizontal (`tab_layout.rs`), Find words. Pref
   `flare.quickview.on`, default true.
6. A click on the card opens nothing yet in this PR; it is wired in PR 3. (Or PR 2 and 3 ship together if Max
   prefers one install; see "Open question".)
7. Tests: UI tests for shown and hidden (switch, horizontal, collapsed), tab list still scrolls with 30 tabs, plugin
   sections still at most 45 %; settings row tests. Pixel shots at 100, 150, 225 %. Rules 1403, 1404 (first half),
   1406. `docs/features.md` entry.

## PR 3: the popover, Dials, RAM and CPU (`feat/quickview-popover`)

1. `quick_view.slint`: `QuickViewPopover` (Checklist): title, Ticks | Dials switch, grouped rows with grip, checkbox,
   name and value; drag to reorder; keyboard (Up, Down, Space, Alt+Up, Alt+Down, Esc). Mount in `app.slint` next to
   `pdrop`, add its flag to `overlay-open`.
2. Dials look in `QuickViewCard` (first 3 items), and the "Dials show 3 items" note.
3. Items as data (`flare/src/quick_items.rs`): the item table from the spec, `flare.quickview.items` and
   `flare.quickview.look` prefs, unknown ids kept and skipped, the last ticked item locked.
4. `claude.agents` from `AgentHub` (working / tabs with an agent). `pc.ram` and `pc.cpu`: a sampler on a worker
   thread (rule 34) every 2 s, started only while a PC item is visible. Windows: `GlobalMemoryStatusEx`,
   `GetSystemTimes`. macOS: `host_statistics64`, `sysctl hw.memsize`.
5. The "From the status line, 3 m ago" line and the "How to set it up" link (opens `docs/quick-view.md` in the browser
   panel).
6. Tests: popover open and close, the last item locked, reorder, look switch, prefs round trip with an unknown id,
   sampler off when no PC item shows. Headless e2e on the hidden desktop: a fake `--status-line` run with a sample
   JSON makes the card show 62 %. Rules 1404 (second half), 1405, 1407. `docs/features.md`, README feature line.

## After PR 1 merges (outside the repo, with Max's yes)

- Add the feed line to `C:\Users\Admin\.claude\statusline.ps1`, after it reads stdin. Back it up first, like the
  earlier `.bak-` copies.
- Update `Documents\Claude\research\flare\2026-11-30-sidebar-stats-card.md` with what shipped.

## Decided

- PR 2 and PR 3 are merged and installed together (Max, 2026-11-30), so the card is never shown without its popover.

## PR 4: the account source (`feat/quickview-api`, added 2026-11-30)

Spec: "Account source (added 2026-11-30)". Built on `feat/quickview-card`. Rules **1408 to 1411** (highest before:
1407).

1. `flare-settings`: `flare.quickview.api` (default off) in `quick_view.rs`; row `quickview-api` in `rows.rs`
   (`APP_OPTIONS`, `ROW_ORDER`, Find words), `page/agents.rs` under `quickview-on`, greyed with it; `actions.rs`
   refuses the change while greyed.
2. `flare/src/usage_api.rs`: credentials read (file, macOS keychain first), ISO-8601 parse, answer parse, `Pacer`
   (pace, backoff, 60 s floor) and `ApiPoller` (worker thread, none under `cfg(test)`). `main.rs` wraps the
   logger in `NoRawHttpLog` so no `ureq_proto` trace prints the header.
3. `usage_feed.rs`: `LimitsFrom` and `UsageState::account`. `quick_items.rs`: `source_line` names the source,
   `account_problem` says why.
4. `quickview_glue.rs`: the poller runs while the switch is on and the card shows; answers become readings; the
   popover's open pokes it; "Read from your account" switches it on. `quick_view.slint`: the problem line and the links
   row.
5. Tests: parse (fixture, nulls, garbage), token (expired makes no call, never in a Debug), statuses, a loopback
   request, the backoff, no worker while off, the glue, the popover foot, the Settings row; screenshots
   `docs/screenshots/quickview/popover-account*` and `settings-account*`. One manual `#[ignore]` call to the real
   endpoint.


## PR 5: quick view v2 (`feat/quickview-v2`, added 2026-11-30)

Spec: "Quick view v2" in the spec; mockup `2026-11-30-quick-view-v2.html`. Rules 1412 to 1417 (checked free on every
remote branch on 2026-11-30).

1. Prefs: `flare.quickview.sections` with the v1 migration and junk tests (`flare-settings`).
2. `quick_drag.rs`: the frozen-layout drag with the 6 px dead zone; pixel sweep and ±3 px jitter tests.
3. `quick_items.rs`: the item table with sections, kinds and readability; the card's and the popover's geometry; the
   foot only on problems.
4. Slint: the card's sections (Bars, Dials, cores strip, text rows, the rule), the keyboard-only ring, the popover's
   headings with Bars | Dials, the eased offsets and the glide, the opaque lifted block.
5. Glue: the drag and key glide through the real window, the wanted set for the sampler, the probe, the caps held
   during a drag.
6. Readers (`pc_read.rs`) for Windows and macOS, and the `#[ignore]` timing test.
7. Docs, rules, screenshots at 100 and 150 percent.

Choices made here (not settled by the brief): text items (rates, uptime) take a full row in Dials, label left and
words right; the battery warns when low, not when full; Flare's own memory and the CPU clock are left out (summing
Flare's own processes without the shells in its tabs needs a reliable split, and the clock is approximate on Windows
and not public on Apple Silicon); only the first NVIDIA GPU is read; the foot shows only while a limit is ticked; a
user with only v1's look stored gets v2's defaults in that look; unknown ids stay in the section their prefix names
(`pc.` Performance, anything else usage); a tall card takes at most half of the free height and scrolls inside.
