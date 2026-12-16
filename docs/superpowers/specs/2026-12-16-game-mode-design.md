# Game mode: a plugin, a tinted top bar and labelled top-bar buttons

Status: approved by Max (2026-12-16): "Yes, build it". Mockup: `../../mockups/2026-12-16-game-mode/index.html`.
Plan: at the end of this file.

## Max's words and picks

- "the plugin adds a toggle somewhere in the main ui, for example next to the window buttons. i toggle it, the top
  toolbar goes orange or the accent colour, then i'm in game mode"
- "i should be clearly able to see in the terminal that i'm in game mode since it's bad if it's left on"
- "no, i made a flare plugin": it is a Flare plugin (protocol 2, `docs/surfaces/plugins.md`), not a Claude Code one.
- Picks in the mockup: bar tint 1, **"Full accent fill"**, and toggle **B, "icon + 'Game'"** (a new general option for
  top-bar buttons with words).

## What game mode does

While it is on, every program in Flare's tabs (the shells, Claude Code, cargo, tests, everything they started):

- runs at the lowest CPU priority (the idle class),
- is held to a hard CPU cap together: 25 percent of the machine by default; 10, 25 or 50 in the plugin's store
  (`cpu`),
- gets low memory priority and very low disk (I/O) priority.

Turning it off puts back every process's own priority, memory priority and I/O priority, as each had it, and lifts
the cap. A program started while game mode is on is held back too; while it is off nothing is.

Flare's own window process, its web views (WebView2) and other plugins' helpers are never held back: they are not in
Flare's shell job.

Game mode is **off when Flare starts**, whatever it was when Flare closed: a game mode left on by mistake is the worse
outcome (Max: "it's bad if it's left on").

## Three general plugin features (none of them is about game mode)

Memory rule: a Flare change for one plugin is a general, data-driven feature.

### 1. `chrome.tint` (permission `chrome`)

- `chrome.tint {color}` paints Flare's whole top bar in one colour from Flare's own list: `accent` (the theme's accent),
  `warn` (Flare's warning amber) or `danger` (Flare's danger red). A name, never a hex: the plugin cannot pick a
  colour Flare has not measured.
- `chrome.tint {off: true}` takes the plugin's tint away.
- Both layouts: the title bar with the tabs in it, and the bar beside the sidebar.
- Flare picks the ink for the words and icons on the fill: the theme's text if it reads at 4.5:1, else its on-accent
  ink, else black or white, whichever reads better (the mockup's `inkOn`). Inactive tab titles are that ink pulled
  toward the fill but never under 4.5:1 (`softOn`). The active tab keeps a wash of the ink and an ink line at its top.
  Window buttons, the + button, the plugin chips and Flare's own chips stay readable.
- One tint at a time: the newest wins. A plugin that clears its tint, is turned off or removed, or whose background
  page ends, takes it with it; another plugin's older tint then shows again.
- Permission words: "Colour Flare's top bar". Tile: "Top bar". No warning.

### 2. A labelled top-bar button (`"label": true` on an action)

- An action in `contributes.actions` may say `"label": true`. In the top bar it then shows its icon and its title
  beside it (mockup toggle B). It needs `top-bar` in its `where`.
- A labelled button has no tooltip: it has words (rule "tooltips on icons only").
- Checked on a plain bar: the accent outline and accent words, as an icon chip. Checked on a tinted bar: filled with
  the bar's ink, the icon and words in the fill colour (mockup B, ON).

### 3. `limits.set` and `limits.clear` (permission `limits`)

- `limits.set {cpu}` holds back every program in Flare's tabs: `cpu` is the cap for all of them together, 5 to 100
  percent of the machine; they run at the idle priority class with low memory and very low I/O priority. Answers
  `{cpu, processes}`.
- `limits.clear {}` takes the plugin's limit away. Answers `{cleared, cpu}` (`cpu` the limit still on, from another
  plugin, or null).
- One limit at a time, the newest wins, and a plugin turned off or removed takes it with it, as for the tint.
- Windows only. Elsewhere `limits.set` answers `unavailable` ("Limits on the tabs' programs are on Windows only.").
- Permission words: "Slow down the programs in your tabs". Tile: "Tab programs". No warning.

## Deviation from the plan: no helper program

The plan was a helper `.exe` (permission `process`) that put the tabs' processes in a job object of its own with a
CPU rate cap. Tested on 2026-12-16 (a dummy process in a named job with a CPU cap, then the last job handle closed):

- the process stays in the job, so the cap stays;
- the job's name is gone (`OpenJobObjectW` fails with error 2), so no later program can reach it to lift the cap.

So "close the job handle and the limits lift" does not hold. A helper is ended with `TerminateJobObject` when the
plugin is turned off, updated or removed, with no time to lift anything: the cap would stay on with the tint gone,
which is the worst case Max named. A helper that crashed could not reach its job again either.

Flare itself holds the limit instead (feature 3): every tab's shell is already in Flare's own kill-on-close job, so
Flare sets the cap on that job and lifts it when the plugin asks, is turned off or removed. If Flare itself ends, the
tabs end with it, so no limit can outlive the window that shows it. The plugin needs no `process` (full control), and
no tab's process id leaves Flare.

## The plugin: `sample-plugins/game-mode/`

- Flare bundles no plugin, so it ships as a sample plugin with an install note (copy the folder, or zip it, and turn
  it on in Settings > Plugins).
- Permissions: `actions`, `chrome`, `limits`, `tools`. A background page holds the state.
- Actions: `game` in the top bar, title "Game", the controller icon, `label: true`, checked while on; `menu` in a
  tab's menu, titled "Turn on game mode" or "Turn off game mode" by state.
- Turning on: `limits.set {cpu}`, then `chrome.tint {color: "accent"}`, the button checked, and the notice "Game mode
  on. Flare's tabs are capped at 25% CPU." (the number from the store). Off: `limits.clear`, `chrome.tint {off}`,
  "Game mode off."
- Claude's tool `game_mode {on, cpu?}` does the same, so asking Claude (or typing "/game on" to it) works.
- On a Mac `limits.set` answers `unavailable`: the plugin shows "Game mode is for Windows only." and does not tint.

## Plan

1. This spec and the mockup copy.
2. `flare-ctl`: permissions `chrome` and `limits`, methods `chrome.tint`, `limits.set`, `limits.clear`, their
   namespaces, grant tests.
3. `flare-mods`: the manifest's `label`, the permission words, tiles and the catalog; manifest tests.
4. `flare-term`: the shell job's limit (`limits`), tested on dummy processes in a job of the test's own.
5. `flare`: the dispatcher's checks, newest-wins stacks for the tint and the limit, the tint's inks (`bar_tint`), the
   Slint top bar in both layouts, the labelled button; UI tests across the stock, Paper and Tokyo Night themes.
6. The sample plugin, the docs (`plugins.md`, `protocol.md`, `features.md`, regression rules from 1680).
