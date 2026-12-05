# Sidebar quick view: usage and other numbers at the foot of the sidebar

Status: approved by Max (2026-11-30): Dials as a second look (yes), dashes with no feed, PR 2 and 3 ship together. Plan: `docs/superpowers/plans/2026-11-30-sidebar-quick-view.md`.
Issue: #354. Research: `Documents\Claude\research\flare\2026-11-30-sidebar-stats-card.md`.

**Context removed 2026-11-30: per session, not app-wide.** Max: "actaully dont have context as an optoin, it doesnt
make sene just realized that, removee it, since thats per sesion". The `claude.context` item, the per-tab context
store, `usage.report`'s `context` and the status line feed's `context_window` are gone (rule 1418: the quick view
shows no per-session numbers). Usage defaults are now Weekly limit, 5-hour limit, Agents working, with only Weekly
ticked; a stored pref that names `claude.context` drops it silently. Where this document still speaks of Context, it
is history.
Mockups: `2026-11-30-quick-view-cards.html` (Max picked Blocks 04 "Fine ticks" and named Dials 01 "Classic"; Dials as a
second look you switch to, confirmed by Max) and `2026-11-30-quick-view-popover.html` (Max picked popover
01 "Checklist"; Settings switch at the bottom).

Differences from the picked mockups: v1 has no "From plugins" group (see Non-goals). Added here, not in the mockups:
reset times in the popover rows, the source line and setup link, the locked last item, the "Dials show 3 items" note.

## Intent

Max's words (2026-11-28, #354): "A small card in the sidebar that shows useful live numbers, so the Claude Code status
line does not have to carry them." (2026-11-30): "it should also be customizable from the pop up, you can add stuff to
the quick view." "no edit button, no quick view text, it's just clickable, then it opens the pop up." "a toggle in
settings under agents probably, and should be greyed if tabs are horizontal."

Words used here:
- **Quick view**: the card at the foot of the vertical sidebar.
- **Item**: one row of the quick view (for example "5-hour limit").
- **Feed**: the numbers Claude Code gives a status line command, passed on to Flare by `flare-mcp --status-line`.

## Goals

- A card at the foot of the vertical sidebar, above New tab, that shows the items you chose. Each item is one row:
  label, 20 ticks (5 % each), value.
- The card has no header, no title and no button. The whole card is one click target. A click opens the popover.
- The popover ("Checklist") lists every item, grouped, with a checkbox, a drag grip and its live value. Ticks or
  Dials at the top. Changes apply at once.
- Items in v1: Claude (5-hour limit, Weekly limit, Context of the front tab, Agents working) and This PC (RAM, CPU).
  Default: 5-hour limit, Weekly limit, Context.
- A switch in Settings > Agents > Claude Code: "Usage in the sidebar". Greyed, with the reason, while tabs are
  horizontal.
- The limits and context come from a general, opt-in feed that any status line script can use with one line. Nothing
  in Flare depends on Max's own `statusline.ps1`.

## Non-goals

- Items from plugins. The popover's "From plugins" group and a plugin API for it are a later, separate spec (the
  issue's "Later"). The item list is built so that it can take them (see "Items").
- A quick view in the horizontal tab layout, or in the collapsed sidebar (Max chose: hide it).
- Dimming old numbers (Max chose: never). The popover says how old they are.
- Reading Claude's account usage API with the stored Claude login. It is undocumented and fragile. (Changed
  2026-11-30: added as an opt-in second source after the status line feed went stale with use on the phone; see
  "Account source (added 2026-11-30)".)
- Reading transcripts for the context number. Context comes from the feed only in v1.
- Changing the user's Claude Code settings or status line script for them.

## Anti-goals (a failure even if it works)

- The status line gets slower or prints anything extra because of the feed.
- The quick view takes height from the tab list so that a tab row cannot be reached, or pushes plugin sections past
  their 45 % share.
- A wrong number: a limit from another account, a context from another tab, or a percentage over 100.
- The card shows a stale reset time as if it were current (a "resets in" in the past).
- The feed lets a process outside a Flare tab, or a plugin, write numbers into the card.

## What happens today (read on main e80a2e77, 2026-11-30)

- The sidebar is Slint: `TabSidebar` (`crates/flare/ui/sidebar.slint:273`). Its `panel` (`:337`) holds a
  `VerticalLayout`: find box, the tab list `flick` (`:427`, the only stretch item), plugin sections `sec-box`
  (`:457`, at most 45 % of the height, `:458`), then the foot with New tab (`:489` to `:541`).
- Popovers: `PluginsDropdown` (`plugin_sections.slint:228`, mounted at `app.slint:1838`) and `ContextMenu`
  (`menus.slint:169`). Any open overlay is listed in `overlay-open` (`app.slint:691`).
- Agent state per tab lives in `AgentHub` (`crates/flare/src/agent_hub.rs`): `working_count` (`:1106`), `tab_state`
  (`:1248`), `claude_session` (`:990`). Changes set a dirty flag. `AppCtl::refresh` (`appctl.rs:1865`) rebuilds the
  view.
- `flare-mcp` reaches the running Flare with `FLARE_TAB_TOKEN` and `FLARE_CTL_PID` (`flare-mcp/src/lib.rs:35`, `:38`,
  `open()` at `:1351`). The server maps the token to its tab (`ctl_app.rs:3103`). `--hook-context` is the pattern for
  a short, silent run: stdin at most 1 MiB, 1000 ms channel timeout, no output, exit 0 on any failure
  (`flare-mcp/src/hook.rs:22`, `:448`).
- Every Flare tab has `FLARE_MCP_EXE`, `FLARE_TAB_TOKEN` and `FLARE_CTL_PID` in its environment, so Claude Code and
  its status line command inherit them.
- Claude Code gives the status line command a JSON on stdin with `rate_limits.five_hour` and `.seven_day`
  (`used_percentage`, `resets_at` in Unix seconds), `context_window.used_percentage` and `session_id`. Hooks do not
  get `rate_limits`.
- Settings: Agents page (`flare-settings/src/page/agents.rs`), section "Claude Code" (`claude_section`, `:101`) with
  one switch, "Exact status from Claude Code" (`agent-hooks`). Bool prefs: `kv.rs:303` and `:312`.
- RAM is read with `GlobalMemoryStatusEx` in `diag_ctl.rs:71` already.
- Theme has no warning or danger colour token for text and fills (`theme.slint`).

## Design

### The card

- Place: a new fixed-height child of `panel`'s `VerticalLayout`, between `sec-box` and the foot. The tab list stays
  the only stretch item. The card's height is its rows: 10 px padding, 20 px per row, 8 px between rows.
- Shown only when all of these hold: the switch is on, tabs are vertical, the sidebar is open (not collapsed), and at
  least one item is ticked.
- Look "Ticks" (default): each row is label (46 px, secondary ink), 20 ticks (2 px apart, 12 px high), value (right,
  tabular figures, semibold).
- Look "Dials": up to 3 half dials side by side (54 by 30 px, 4 px stroke), the value inside, the label under it.
  With more than 3 items ticked, Dials shows the first 3 and the popover says "Dials show 3 items".
- Colour: ticks and value use the neutral fill. At 80 % and over they use a new `Theme.warn`; at 95 % and over a new
  `Theme.danger`. Both tokens come from the theme's own marks (the agent colours file has amber and red), so they
  follow light and dark themes.
- States: hover lightens the card one step and draws a 1 px hairline; while the popover is open the card keeps that
  look. Keyboard: the card is in the sidebar's Tab order; Enter or Space opens the popover. Screen reader name:
  "Quick view: 5-hour 62 %, weekly 84 %, context 41 %. Opens the choices."
- No data for an item: the value is "–" and the ticks are empty (Max chose dashes over a setup row, 2026-11-30). The
  setup link is in the popover only. This happens for limits and context until the feed
  has sent one reading, and for a limit whose `resets_at` has passed with no new reading since.

### The popover (Checklist)

- Opens to the right of the sidebar, bottom-aligned with the card, over the terminal. Width 330 px. Closes on a click
  outside, Esc, or a second click on the card. Joins `overlay-open`.
- Top line: title "Show in the sidebar", then a two-way switch "Ticks | Dials".
- Then the items, grouped under small headings ("Claude", "This PC"). Each row: drag grip, checkbox, name, live value
  (for example "62 %", "21 / 64 GB", "2 of 5"). A drag reorders within and across groups; the card shows ticked
  items in that order. Keyboard: Up and Down move, Space ticks, Alt+Up and Alt+Down move the item.
- The last ticked item cannot be unticked (its box is drawn faint), so the card can always be clicked again.
- Under the limits, one quiet line says where the numbers come from and when: "From the status line, 3 m ago". With
  no feed yet it says "Limits need the status line feed." and a link "How to set it up" that opens
  `docs/quick-view.md` in the browser panel.
- Reset times (issue #354 asks for them): the card shows percentages only, as in the picked mockup. In the popover, a
  limit row's value reads "62 % · 14:40" or "84 % · Thu 09:00".

### Items

Each item is data: `{id, group, name, value_text, fraction (0 to 1 or none), fill_tone}`. The card and the popover
draw any item the same way, so later items (plugins) need no new drawing.

| id | Group | Name | Value | Fraction | Source |
|---|---|---|---|---|---|
| `claude.five_hour` | Claude | 5-hour limit | `62%` | used % | feed, account-wide |
| `claude.weekly` | Claude | Weekly limit | `84%` | used % | feed, account-wide |
| `claude.context` | Claude | Context | `41%` | used % | feed, of the front tab |
| `claude.agents` | Claude | Agents working | `2/5` | working / agent tabs | AgentHub |
| `pc.ram` | This PC | RAM | `33%` (popover: `21 / 64 GB`) | used / total | OS |
| `pc.cpu` | This PC | CPU | `12%` | busy, 2 s average | OS |

- Context is the front tab's last reading. A front tab with no Claude, or no reading, shows "–".
- Hidden sessions (a tab this PC runs for another machine, rule 1302) are left out: they are not counted in Agents
  working and their context is never shown. Their status line still reports the account's limits; newest wins, as
  for any tab. A remote tab on the opener has no feed of its own (its status line runs on the host), so its context
  is "–".
- RAM and CPU are read every 2 s, and only while the card or popover shows one of them. Windows: `GlobalMemoryStatusEx`
  and `GetSystemTimes`. macOS: `host_statistics64` and `sysctl hw.memsize`.

### The feed

- New flag: `flare-mcp --status-line`. It reads stdin (at most 64 KiB), takes only these fields, and sends one ctl
  call, waiting at most 250 ms for its answer. It prints nothing and always exits 0. Under 60 ms in the normal case
  (17 ms measured in the binary test, 2026-11-30); 300 ms at most when Flare does not answer, then it gives up
  silently.
  - `rate_limits.five_hour.used_percentage`, `.resets_at`
  - `rate_limits.seven_day.used_percentage`, `.resets_at`
  - `context_window.used_percentage`
- Percentages are clamped to 0 to 100; a non-number is dropped. A null or missing field sends nothing for that item,
  so the card keeps its last reading (until that reading's reset time passes, then "–"). Reset times must be within 8 days of now, or they
  are dropped. Raw JSON is never forwarded.
- New ctl method `usage.report {five_hour?, weekly?, context?}` in a namespace of its own, `usage`, that no permission
  opens (built 2026-11-30: Decor was the first plan, but a plugin with `decorate` reaches Decor). The `call_inner` arm
  also answers `forbidden` to every grant but `Grant::Agent`. The tab is the caller's token tab, never a value in the
  call. The session id is not sent: the tab token already names the tab.
- Throttle in `flare-mcp`: a small state file per tab (`state_dir`, `state_key`) skips a call when the values are the
  same as the last call less than 2 s ago. The status line runs often; this keeps calls far under the session bucket.
- Flare keeps: the newest limits reading (with the time it came), for the whole app, and the last context reading per
  tab (dropped when the tab closes). In memory only; after a Flare restart the card shows "–" until the next status
  line run, which comes within seconds of any Claude activity.
- Setup line for a status line script (in `docs/quick-view.md`):
  - PowerShell: `$raw | & $env:FLARE_MCP_EXE --status-line` (where `$raw` is the stdin text the script already read)
  - sh: `printf '%s' "$input" | "$FLARE_MCP_EXE" --status-line`
  - Outside Flare the variable is empty, so a script can guard the line with `if ($env:FLARE_MCP_EXE)` or
    `[ -n "$FLARE_MCP_EXE" ]`.

### Settings

- Agents > Claude Code, below "Exact status from Claude Code": switch **Usage in the sidebar**, default on.
  - Vertical tabs: sub line "Limits, CPU, RAM and more at the foot of the sidebar. Click it to choose what it shows."
    (Until 2026-11-30 "Limits, context and more"; Context was removed.)
  - Horizontal tabs: the row is greyed and cannot be changed; sub line "Only with vertical tabs. Set Tab position to
    Vertical under Appearance."
  - Find (Settings search) finds it by "usage", "quick view", "limits".
- Prefs: `flare.quickview.on` (bool, default true), `flare.quickview.items` (ordered list of ids, default the three
  above; unknown ids are kept and skipped, so a newer or older Flare does not lose a choice), `flare.quickview.look`
  (`ticks` or `dials`, default `ticks`).

## Assumptions to check first (PR 1, step 0)

Not yet seen in a real run; one real status line run with Flare's env must confirm them before code:
- The status line command inherits `FLARE_TAB_TOKEN`, `FLARE_CTL_PID` and `FLARE_MCP_EXE` from Claude Code (seen in a
  Claude tab's shell on Windows, 2026-11-30; not yet in the status line process itself, and not on macOS).
- Confirmed on Windows 2026-11-30 by one real run: the status line process has the three `FLARE_*` variables, and the
  JSON has `rate_limits.seven_day.{used_percentage, resets_at}`, `context_window.used_percentage` and `session_id`;
  `rate_limits.five_hour` was absent in that run. macOS not yet checked.
- The status line JSON has `session_id`, and `rate_limits` with the field names above (seen in Max's `statusline.ps1`,
  which reads them; Claude Code docs to be quoted in `docs/quick-view.md`).
- Hooks do not get `rate_limits` (from the Claude Code docs; to quote).

## Rules (proposed, numbers checked again before each PR)

| Rule | Says |
|---|---|
| 1400 | `flare-mcp --status-line` prints nothing, exits 0 on every path, takes at most 300 ms, reads at most 64 KiB, and forwards only the named fields, clamped. |
| 1401 | `usage.report` is answered only for `Grant::Agent` (a tab token); the tab is the token's tab; every other grant, a plugin with `decorate` included, gets `forbidden`. |
| 1402 | Limits are app-wide (newest reading wins); context is per tab and leaves with the tab. A limit whose reset time has passed shows "–" until a new reading. |
| 1403 | The quick view is a fixed-height item between plugin sections and the foot. The tab list keeps the stretch and the plugin sections keep their 45 % share. |
| 1404 | The quick view shows only with the switch on, vertical tabs, an open sidebar and at least one ticked item; the last ticked item cannot be unticked. |
| 1405 | The card has no header or buttons; the whole card opens the popover (click, Enter, Space) and joins `overlay-open`. |
| 1406 | Ticks and value turn warn at 80 % and danger at 95 %, from theme tokens. |
| 1407 | RAM and CPU are sampled only while an item that shows them is visible. |

## Testing

- `flare-mcp`: parse tests for a full JSON, missing fields, wrong types, values over 100, a reset time far away,
  a bad session id, 65 KiB of input, no token (silent exit), a Flare that does not answer (silent exit under 300 ms).
- `flare-ctl` and `ctl_app`: `usage.report` in `Method::ALL`, `name`, `namespace`, capabilities; agent yes; a plugin
  with `decorate` gets `forbidden`.
- `flare-mcp --status-line` timing: under 60 ms with a Flare that answers, under 300 ms with one that does not.
- `AppCtl`: limits app-wide, context per tab, context gone on tab close, past reset shows "–".
- UI tests (`ui_tests`): card hidden when collapsed, horizontal or switched off; tab list still scrolls with many tabs
  and the card shown; plugin sections still at most 45 %; last item cannot be unticked; Enter opens the popover; Esc
  closes it; reorder by Alt+Down.
- Settings: the row exists, is greyed in horizontal, and Find finds it.
- Headless e2e on the hidden desktop: a fake status line run sends a reading and the card shows 62 %.
- Pixel check of the card and popover at 100, 150 and 225 % against the mockups.

## Account source (added 2026-11-30)

Max (2026-11-30): "i wanted this to replace the staus bar and be better. teh status bar only updates when you use
claude. so it can go stale say if i use my phone with aclude". The status line feed moves only while a Claude Code
session in a Flare tab runs, so a second source reads the limits from the account itself.

- **Switch:** `flare.quickview.api`, default off. Settings > Agents > Claude Code, right under "Usage in the sidebar":
  "Read limits from your Claude account", greyed with that row (off or horizontal tabs). Find: usage, account,
  limits. The popover offers "Read from your account" while it is off (a press switches it on).
- **Request:** `GET https://api.anthropic.com/api/oauth/usage`, `Authorization: Bearer <Claude Code's accessToken>`,
  `anthropic-beta: oauth-2025-04-20`; no redirects, 10 s timeout. Read: `five_hour` and `seven_day`, each null or
  `{utilization, resets_at}` (ISO-8601). Verified with a real call on 2026-11-30. Undocumented: it can change.
- **Token:** `<CLAUDE_CONFIG_DIR or ~/.claude>/.credentials.json`, `claudeAiOauth.accessToken` and `.expiresAt` (ms);
  macOS: keychain item "Claude Code-credentials" first. Read-only: never refreshed, written, logged or stored. Expired:
  not sent.
- **Pace:** a worker thread, only while the switch is on and the card shows: every 120 s; at once on switch-on or when
  the card appears; on popover open when the newest reading is over 30 s old. 429 or 5xx (or an answer that is not the
  usage): 10 min. 401, 403, no login, expired: the credentials file changing, or 5 min. Network error: next tick.
  Floor: 60 s between tries, kept across a stop and a start.
- **Merge:** a reading goes into the same limits as a `usage.report`; the newest wins whatever its source; a null
  keeps the last reading until its reset passes. The context stays the status line's, per tab.
- **Popover foot:** "From your Claude account, 1 m ago" or "From the status line, 3 m ago"; with the source on and its
  last try failed, a second line says why ("Anthropic is busy, trying again at 14:20."). Links on a third line: "Read
  from your account" while off; "How to set it up" only while there is no reading at all.
- **Not done:** making the account source the default (it sends a login to Anthropic, so it stays opt-in), and
  replacing the status line feed (it still gives the per-tab context, which the account does not have).
- Rules 1408 to 1411.

## Quick view v2 (added 2026-11-30)

Approved mockup: `2026-11-30-quick-view-v2.html` (live; Max approved it). Branch `feat/quickview-v2`, rules 1412 to 1417.

Max's asks (condensed): the popover's drag was broken; other rows must move aside while you drag, it must never flicker
between two places, and the motion must be natural with no snapping. Mix styles: each section (Claude usage,
Performance) has its own Bars | Dials, and the single Ticks | Dials switch goes. Sections move as a whole (Performance
above or below usage); items move only inside their own section. No accent border on a click, only for Tab. More
Performance items. Context first, the 5-hour limit unticked by default. No foot line in the normal state.

### What changed

- **Sections.** The card draws its sections in the person's order, each in its own style, a 1 px rule between two (9 px
  either side). Bars: a 20 px row per item, 8 apart. Dials: three to a row (a third of the width each), 46 px rows 8
  apart; a strip of cores (34 px) or a text item (20 px) takes a full row of its own. A section with nothing ticked
  takes no room. A tall card takes at most half of what the find box, the plugin sections and the foot leave, and
  scrolls inside with the wheel, so the tab list keeps the other half.
- **The popover.** "Show in the sidebar", 360 px wide (the mockup's). Each section: a 32 px heading (grip, name in
  capitals, Bars | Dials on the right), then its items (30 px each: grip, box, name, live value); 6 px between two
  sections. The foot shows only when something is wrong or missing (see below). Taller than the window, the list
  scrolls inside.
- **The drag (rule 1412).** One engine (`quick_drag.rs`) for an item inside its section and for a whole section. At the
  start every slot's top and height is frozen; only that layout is used for the whole drag. The lifted row follows the
  pointer 1:1, held inside its list (an item cannot leave its section, rule 1413). Its centre against the other rows'
  frozen midpoints picks the slot, with a 6 px dead zone at each boundary that favours the slot it has; held at either
  end, it is in the end slot (the dead zone would otherwise make the end slots unreachable). The others ease aside by
  the lifted row's height plus the gap over 160 ms (Slint `animate`, ease-out). On release the lifted row glides to its
  slot (160 ms), then the order is committed in one frame with the offsets gone and no easing, so nothing moves.
  Readings mid-drag change values in place; a change in what the machine can read waits for the commit. Keys: Alt+Up
  and Alt+Down move the item, Alt+Shift+Up and Alt+Shift+Down its section, with the same glide; Space and Enter tick,
  Escape closes. A key, tick, close or new drag during a glide commits the glide first.
- **Focus ring (rule 1415).** The card's accent ring shows only for focus from the keyboard: Slint 1.18's FocusScope
  `focus-gained(reason)` tells Tab (and a programmatic focus) from a pointer click; a press on the card clears it.
- **Foot (rule 1416).** Nothing while the limits read fine. With a limit ticked and no reading at all: what waits for
  one ("Limits need the status line feed.", "Asking your Claude account.", "No limits yet.") and the links ("Read from
  your account" while the account source is off, "How to set it up"). With the account source failing: its reason. No
  "N m ago" line and no source line any more.
- **Defaults.** Usage (Bars): Weekly limit, 5-hour limit, Agents working; Weekly ticked (Context, first here at
  first, was removed on 2026-11-30, see the note at the top).
  Performance (Dials): CPU, CPU cores, RAM, GPU, VRAM, GPU temp, Disk, Disk activity, Network, Battery, Uptime; CPU,
  RAM and GPU ticked. Usage above Performance.
- **Prefs (rule 1414).** `flare.quickview.sections`, JSON: `[{"id":"usage","style":"bars","items":[...],"on":[...]},
  ...]`. Items keep their order ticked or not; unknown ids and unknown sections are kept where they are; junk reads as
  the defaults. Until it is written, v1's `flare.quickview.items` and `.look` are read into sections: the ticked items
  keep their order at the head of their own section, the old look goes to both sections, and the section of the first
  ticked item comes first; with only a look stored, v2's defaults in that look. v1's keys are never rewritten (an older
  Flare still reads them). The last item the card draws cannot be unticked (rule 1404, across both sections); with
  nothing drawable ticked (all unknown or unreadable here) the usage defaults join, so the card can always be clicked.

### Performance items (rule 1417)

Read on the sampler's worker, every 2 s, only those the card shows (or all the popover lists while it is open); the
window changes the wanted set without restarting the worker. What a machine can read is probed once on its own thread
when the card first shows; an item it cannot read is left out of the popover and the card.

| Item | Windows | macOS | Draws |
|---|---|---|---|
| CPU, RAM | as v1 | as v1 | percent |
| CPU cores | `NtQuerySystemInformation` (SystemProcessorPerformanceInformation; the processor group Flare runs in) | `host_processor_info` | strip of bars, warn from 80 % |
| GPU | NVML `nvmlDeviceGetUtilizationRates`, else PDH `GPU Engine(*)` summed per engine type, busiest type | not read | percent |
| VRAM | NVML `nvmlDeviceGetMemoryInfo`, else PDH `GPU Adapter Memory(*)\Dedicated Usage` with DXGI's largest `DedicatedVideoMemory` | not read | percent, "9.3 / 16 GB" |
| GPU temp | NVML `nvmlDeviceGetTemperature` | not read | 0 to 100 °C, warn 80, danger 95 |
| Disk | `GetDiskFreeSpaceExW` on `%SystemDrive%` | `statvfs` on the data volume | percent, "812 / 1000 GB" |
| Disk activity | PDH `PhysicalDisk(_Total)` read and write bytes/s | not read | text "R 1.2 · W 0.3 MB/s" |
| Network | `GetIfTable2`: hardware adapters that are up, no filter rows, no loopback | `getifaddrs`, the `en` adapters | text "↓ 4.2 · ↑ 0.3 MB/s" |
| Battery | `GetSystemPowerStatus`, only with a battery | IOKit power sources, only with a battery | percent; warn at 20 % and danger at 10 % while draining |
| Uptime | `GetTickCount64` | `sysctl kern.boottime` | text "3 d 4 h" |

NVML (`nvml.dll`) is loaded at run time from System32 only, so a PC without NVIDIA's driver has no NVML and falls back
to PDH; the first GPU is read. Signatures checked against `nvml.h` (rust-nvml/nvml-wrapper, 2026-11-30); the windows-sys
and libc declarations against the crate sources in the registry. CPU temperature is not offered: Windows needs a driver
for it, and macOS has only private interfaces. Flare's own memory and the CPU clock were left out (see the plan).

Costs measured on the development PC (RTX 5090, 32 logical CPUs, 2026-11-30, `the_readers_cost_on_this_machine`): every
reader under 0.2 ms a tick except the network (`GetIfTable2`, 1.4 ms); everything together 1.6 ms; the probe 340 to
780 ms (loading NVML, on its own thread); the PDH GPU fallback 3.8 ms to open and 2.8 ms a tick over 1181 engine
instances. On the Mac mini (Apple Silicon): every reader under 0.25 ms, the probe 0.4 ms.
