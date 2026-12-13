# Quick view provider tabs: implementation plan (2026-12-10)

Spec: `docs/superpowers/specs/2026-12-10-quick-view-provider-tabs-design.md`. Issue: #354.
Mockup: `docs/superpowers/specs/2026-12-10-quick-view-provider-tabs.html` (variant 1).
Status: waiting for Max's approval, together with the spec.

One code PR, `feat/quickview-tabs`, based on #364 (`feat/quickview-v2`). If #364 merges first, rebase this PR on main.
The PR is built and installed on this PC before the merge question. Rules **1462 to 1469**: check
`docs/regression-rules.md` and the open branches again before the PR, and renumber if they are taken.

## Step 0: check the assumptions (no code yet)

1. A1: one `wham/usage` call with the Codex login, through a throwaway test with `#[ignore]`. Save the body as
   `crates/flare/tests/fixtures/codex_wham_usage.json`, with ids, account and email removed.
2. A2 and A6, on Windows and on the Mac (`ssh mac`), with a test status line script for agy that dumps the names (not
   the values) of the env vars and the JSON keys:
   - Does agy's status line process get the `FLARE_*` variables?
   - Does `call "missing.exe" --x 2>nul || <cmd>` run `<cmd>` with stdin intact?
   - Does the `call` form keep the quotes of an original with a quoted `-File` path and of a Flare path with a space,
     both bare and wrapped in quotes? If not, use the `.cmd` shim from the spec.
   - Back up Max's `settings.json` first and restore it after.
3. A4: set `stack_with_default: true` with an empty-output command in a temp agy profile. Is there a blank line? If
   yes, follow the spec's fallback (no hook for users with no original command).
4. A7: read Codex's config docs or source for the default of `cli_auth_credentials_store`, and record it in the spec.
   A8: after the Codex fixture, check whether a session with an extra model limit writes a jsonl record with another
   `limit_id`. Mark it unverified if no such session is at hand.
5. A5: only with Max's OK, run `agy -p "/credits" --output-format json` once and record its key names. Without the OK,
   agy Credits stays "n/a".
6. Stop and tell Max if A1 or A2 fails. The other assumptions have fallbacks in the spec.

## Step 1: per-AI data model (`crates/flare/src/usage_feed.rs`)

- `NamedLimit`, `Window {FiveHour, Weekly, Other}`, `GroupKey`, `Credits`, `AiUsage`, and
  `UsageState { by_ai: HashMap<AgentKind, AiUsage> }`.
- Claude's `Report {five_hour, weekly, fable}` maps into `AiUsage`, with Fable in the models group. The newest reading
  wins per AI. A passed reset reads as none (rule 1402).
- Tests: two AIs never mix (rule 1463); a missing reset never expires; agy fraction conversion.

## Step 2: Claude plan and credits (`crates/flare/src/usage_api.rs`)

- `token_from` also returns `subscriptionType` and `rateLimitTier` (not secret, and never put together with the token
  in a `Debug`). Add the plan text helper.
- `parse_usage` also reads `extra_usage` and `spend` into `Credits`. Use the tolerant parse (A3).
- Tests on both fixtures, plus an enabled shape made by hand, plus junk.

## Step 3: Codex source (new `crates/flare/src/codex_usage.rs`)

- Home (`CODEX_HOME`, else `~/.codex`), `auth.json` read, the `access_token`'s own `exp` decoded locally, and the token type with a
  hidden `Debug` (as `usage_api::Token`).
- `wham/usage` request with the same `http_get` guard, no redirects, 10 s, 256 KiB. Parse into `AiUsage`.
- jsonl fallback: newest files first, read up to 2 MiB from the end, newest `token_count`. Records with a different
  `limit_id` become model limits.
- The `ApiPoller` and `Pacer` become generic over a `Source` trait (`fetch`, `stamp`). There is one poller per AI;
  Claude's behaviour stays the same (its tests unchanged).
- Detection: `codex_found() -> Option<CodexLogin {ChatGpt, JsonlOnly}>`.
- Tests: rule 1464 (expired means no call; the token never appears in a Debug or an error; a loopback request has only
  the two headers), the fixture, the jsonl cases, `CODEX_HOME`, detection on `tokens.access_token` (with and without `auth_mode`), an API-key-only file hides the tab.

## Step 4: agy source and hook (new `crates/flare/src/agy_usage.rs`, `crates/flare-mcp/src/agy_status_line.rs`)

- `agy usage --json` runner: find the program, `CREATE_NO_WINDOW`, 20 s kill, 256 KiB cap, exit 2 means API-key mode.
  Parse the groups and buckets by id.
- The pace from the spec (tab shown, no push for 5 min, 2 min freshness, 5 min interval, 60 s floor).
- Hook install and restore (in `flare-agent`, beside `plugin.rs`, so it is pure and tested), gated as the spec says:
  - read, wrap, write atomically, with the state file `<Flare data>/agy-statusline.json`;
  - the path refresh, re-wrapping a changed line, and the `enabled: false` case.
- Restore is called from Settings (agy hidden, quick view off) and from `ship_ctl.rs` `before_uninstall`.
- `flare-mcp --agy-status-line`: read stdin, send `usage.report {provider: "agy"}` (quota and `plan_tier` only),
  chain the original with the same stdin and a 4.4 s budget (all within 4.7 s), copy stdout, exit 0.
- Tests: rules 1465 to 1468, every case in the spec's Testing list for the hook and the helper, with a real
  `cmd /c` and `sh -c` for the `||` fallback.

## Step 5: ctl (`crates/flare-ctl/src/method.rs:180,470`, `crates/flare/src/ctl_app.rs`)

- `usage.report` gets `provider` (missing means Claude), the agy `quota` and `plan_tier` checks, and limits on sizes.
- Grant tests are unchanged (rule 1401). Add a test that an agy report never lands on Claude.

## Step 6: items (`crates/flare/src/quick_items.rs`, `crates/flare-settings/src/quick_view.rs`)

- `ITEMS` usage ids become `ai.five_hour`, `ai.weekly`, `ai.models`, `ai.plan`, `ai.credits`, `ai.agents`.
  - `USAGE_ITEMS` and `USAGE_ON` change to match: order Weekly, Model limits, 5-hour, Plan, Credits, Agents; ticked
    Weekly and Model limits.
  - `claude.*` maps to `ai.*` on read. `claude.context` stays retired.
- `readable` and `section_of` stop treating "not `pc.`" as Claude. `section_title` reads "USAGE".
- `Facts` gets the selected AI's `AiUsage`. `item()` expands `ai.models`, and agy's 5-hour and Weekly, into group
  rows with headings. "n/a" is a new `Item` state (dim, no ticks, tone 0).
- `card_layout` gets the strip's 22 + 8 px at the top of the usage section, the group heading rows (14 px), and the
  rule before Plan on agy.
- `agents_count` filters by `AgentKind`.
- Prefs: `flare.quickview.provider` and `flare.quickview.hidden_ais`, with junk tests and migration tests.

## Step 7: Slint (`crates/flare/ui/quick_view.slint`, `sidebar.slint`)

- `QuickSegmented` pulled out of the Bars | Dials segment. It is used for the style switch (unchanged look) and for
  the AI strip (logos, tooltips, tab role, Left and Right keys).
- Logos are SVG assets in `crates/flare/ui/icons/`, the same paths as the mockup.
- Split the card's TouchArea so that the strip does not open the popover. Add the popover strip under the title.
- Add the "n/a" style and the group headings.
- New `TabSidebar` inputs (`sidebar.slint:292-312`): `quick-ais`, `quick-ai`, `quick-ai-picked`. Also add them to
  `TabSidebarPreview`.

## Step 8: glue (`crates/flare/src/appctl/quickview_glue.rs`)

- `quick_facts` and `push_quick_view` use the selected AI.
- Remove the hard-coded Claude limit ids (`:346`). The "wants limits" check is now "any `ai.*` limit item ticked".
- One poller per AI, running only while that AI's tab is selected and the card shows (Claude keeps its own rule for
  the account source).
- Detection runs once at start on a worker, and again when Settings changes or when a file it found changes. It
  decides which tabs show (rule 1469).
- The hook install runs at start on a worker.
- The popover foot names the selected AI's problem.

## Step 9: Settings (`crates/flare-settings/src/page/agents.rs`, `rows.rs`, `actions.rs`)

- A "Quick view" group. "Usage in the sidebar" moves into it, with the same key.
- A new row, "AIs in the quick view": checkboxes for the AIs found, each with its note. The last one is locked.
  Unticking agy restores the hook; ticking it installs the hook. Add the Find words.
- Tests: the row lists only found AIs; the last one is locked; restore is called on untick.

## Step 10: docs, rules, screenshots, install

- `docs/quick-view.md`:
  - rewrite the stale account-switch part;
  - add the three AIs and their sources;
  - say what the agy hook changes and how to undo it;
  - say what is sent where.
- `docs/features.md` entry. Rules 1462 to 1469 in `docs/regression-rules.md`.
- Screenshots `docs/screenshots/quickview/tabs-*` at 100 and 150 %, Bars and Dials, for each AI. Pixel check against
  the mockup.
- Headless e2e on the hidden desktop (spec, Testing).
- `cargo fmt`, `clippy`, the full test run. Build, then install on this PC (after asking, as the memory says), and
  confirm the version. Then ask Max about the merge.

## After the PR merges (outside the repo, with Max's yes)

- Max's own `statusline.ps1` is wrapped automatically. Before the first install, back up
  `~/.gemini/antigravity-cli/settings.json` beside it, like the earlier `.bak-` copies.
- Update `Documents\Claude\research\flare\2026-12-08-quickview-provider-tabs.md` with what shipped.

## Choices made here (not settled by Max)

- "Model limits" is a shared item, not a Claude extra, because Codex and agy have equivalents (spec, "Why").
- "n/a" shows on the card as a dim row, not hidden.
- Ticks are shared, and there is no per-AI list.
- The Windows hook line starts with `call`, so that `cmd /c` keeps every quote.
- Install is gated on the quick view switch and the agy tab. At start, a failed gate runs Restore.
- The helper always exits 0, so a failing user script no longer counts toward agy's 30-failure cutoff.
- With one AI found there is no strip.
- Codex API-key users and agy Gemini-API-key users get no tab.
- `claude.*` ids are migrated to `ai.*` on read.
