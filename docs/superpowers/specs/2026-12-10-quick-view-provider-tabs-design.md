# Quick view: one card, three AIs (provider tabs)

Status: approved by Max 2026-12-10 (spec and plan together); step 0 results below ("Results of step 0"). Plan:
`docs/superpowers/plans/2026-12-10-quick-view-provider-tabs.md`. Issue: #354. Branch `feat/quickview-tabs`, a new PR on
top of #364 (`feat/quickview-v2`).
Research: `Documents\Claude\research\flare\2026-12-08-quickview-provider-tabs.md` (data sources, code map, file:line refs).
Mockup: `2026-12-10-quick-view-provider-tabs.html` (Max picked variant 1, "Icon strip"; updated 2026-12-10 with the
shared item set below).

## Max's decisions (2026-12-10)

Quoted as given:

- **Variant 1, icon strip:** three logos in a segmented strip at the top of the card, tooltips with the names.
- **Shared options:** "make sure all ais share the same optos i see that you show plans for cahgpt if thats an optoin
  that needs to be an optoin for all, agy is the only one wiht teh differnt weekly usages, if that only applies to that
  its fine, otherwise i genelaly wnt them to share optoins".
- **Codex data:** read `~/.codex/auth.json` and call `wham/usage`, with the session jsonl as fallback, "as long as
  that will work for all users and they dont need to setup things manually".
- **agy data:** the status line helper plus `agy usage --json`: "yes as long as all users get it".
- **Which tabs:** only AIs the user is signed in to or has installed; Settings can hide one.
- **Branch:** a new PR on top of #364.
- **Small choices:** take the recommended default and list it here (see "Defaults").

## Words used here

- **AI** or **provider**: Claude (Claude Code), Codex (ChatGPT login), Antigravity (`agy`). In code: `AgentKind
  {Claude, Codex, Agy}` (`crates/flare-agent/src/kinds.rs:5`).
- **Tab**: one logo in the card's strip. Not a terminal tab.
- **Item**: one row of the card, as in the quick view spec (`2026-11-30-sidebar-quick-view-design.md`).
- **"–"**: there is no reading yet, or the last one has expired. This is the existing rule 1402.
- **"n/a"**: this AI never reports the item. This is new here.

## Goals

- The card's usage section shows one AI at a time. A strip of logos at its top switches between them. The
  Performance section stays the same on every tab.
- Every AI has the same items, in the same order, with one set of ticks (Max: "share options").
- Codex and agy data work for every user with no setup. Flare never asks for a login, a key or a path.
- Flare never refreshes, writes or logs another app's login. Flare never forwards an email address.
- A user's own agy status line keeps working, exactly as before, with Flare installed, updated, moved or uninstalled.

## Non-goals

- An "All" tab, renaming tabs, and following the focused terminal tab (see "Defaults").
- Gemini app (gemini.google.com) limits. That route needs browser cookies.
- Gemini CLI. Google stopped serving it for individuals on 2026-06-18 (research note, section 2).
- Reading agy's language server ports, or using agy's OAuth client directly. The research note explains why both are
  unsafe.
- Codex logins kept in the OS keyring (see "Codex"). Those users get the jsonl fallback only.

## Anti-goals (a failure even if it works)

- A user's agy status line disappears, changes, slows down or gets disabled by agy (the 30-failure cutoff) because
  of Flare.
- A number from one AI shows on another AI's tab.
- A token or an email lands in a log, an error, a `Debug` output, a ctl message or a Flare file.
- `agy usage` or the Codex call runs while no tab of that AI can be seen, or flashes a console window.
- A tick made on one tab silently differs from the same item's tick on another tab.

## The shared item set

Max asked for one set of options for all AIs. Here it is. One tick list in `flare.quickview.sections` (the existing
`usage` section) applies to every tab. The popover shows the same list on every tab.

| Item (id) | Label | Claude | Codex | Antigravity |
|---|---|---|---|---|
| `ai.five_hour` | 5-hour | `five_hour` (API, status line) | `rate_limit.primary_window` (300 min) | group `gemini`, bucket `gemini-5h` |
| `ai.weekly` | Weekly | `seven_day` (API, status line) | `rate_limit.secondary_window` (10080 min) | group `gemini`, bucket `gemini-weekly` |
| `ai.models` | Model limits | `limits[]` with `kind` `weekly_scoped`, by `scope.model.display_name` (Fable today) | `additional_rate_limits[]`, by `limit_name` | every non-Gemini group ("Other models in agy"), with its 5-hour and Weekly |
| `ai.plan` | Plan | `.credentials.json` `claudeAiOauth.subscriptionType` and `rateLimitTier` ("Max 20x") | `plan_type` ("Plus") | status line `plan_tier` ("Pro") |
| `ai.credits` | Credits | `extra_usage` and `spend` ("Off", or used of the limit) | `credits` (`balance`, `unlimited`, `has_credits`) | `agy -p "/credits"` `remaining_credits` ("N left"; A5 holds) |
| `ai.agents` | Agents | Claude agents working (AgentHub) | Codex agents working | agy agents working |

### Why "Model limits" is shared and not a Claude extra

The brief allowed Claude's Fable/Opus weekly limit as a Claude-only item "if no equivalent exists elsewhere". An
equivalent does exist:
- Codex's usage answer has `additional_rate_limits[]`, each `{limit_name, metered_feature, rate_limit}`
  (`codex-backend-openapi-models/src/models/additional_rate_limit_details.rs`, read 2026-12-10).
- Its session jsonl records carry `limit_id` and `limit_name`. All 343 records on this PC have `limit_id` =
  `codex` (checked 2026-12-10). So whether other limits arrive in jsonl as records with another `limit_id` is
  unverified (A8). If they do not, the jsonl fallback has no model limits, and Codex Model limits come from
  `wham/usage` only.
- agy's limits are per model group (Gemini models; Claude and GPT models).

So all three AIs have per-model limits. One shared item, "Model limits", covers them. With this, **no item is
provider-only**. Max's exception for agy's different weekly usages is met by the agy group rows, which are the agy
form of shared items:
- On agy, 5-hour and Weekly are the Gemini group, under the heading "Gemini models in agy".
- On agy, Model limits are the other groups, under the heading "Other models in agy". Each group shows its own
  5-hour and Weekly rows, each following its shared tick. Unticking 5-hour hides both groups' 5-hour rows.
- A bucket outside the two known windows (for example, a new per-model weekly bucket) is drawn under its group with
  the bucket's own name. No code change is needed.
- On Codex (implemented 2026-12-10), each extra model limit draws under a heading with its `limit_name`, as its own
  "5-hour" and "Weekly" rows, the same form as agy's groups.

### "n/a" against "–" against hidden

- **"n/a" (dim, no ticks, no warn colour):** the AI never reports this item. None today: agy Credits now come from
  `/credits` (A5, see "Results of step 0"); the state stays in the code for a future item.
  - Reason: Max wants the options shared. A dim "n/a" row on the card shows that the tick is shared and that this AI
    lacks the item. If the row were hidden, the tabs would differ in height, and the missing row would look like a
    bug.
  - The popover lists the item on that tab too, with "n/a" and the line "Antigravity does not report this."
- **"–":** the AI reports the item but there is no reading yet. This is rule 1402, unchanged.
- **Nothing drawn:** Model limits with an empty list (for example, a Codex plan with no extra model limits today). The
  item is a list, and a list with no entries draws no rows. It is not "n/a", because the AI can report it.
- If a tab would draw no usage rows at all, the card still draws a row: an "n/a" row is drawn, and Model limits alone
  with an empty list draws one dim "Models –" row (see "Card with nothing to draw"). The locked-last-item rule (1404) is unchanged, and the card can always be clicked.

### Values and colours

- Limits: percent used, 20 ticks, warn at 80 and danger at 95, as today. agy reports `remaining_fraction`, so the card
  shows `round((1 - remaining_fraction) * 100)`. The popover row and the tooltip say "70 % left".
- A limit with no `reset_time` (agy's unused `3p` buckets) shows its percent with no reset text. It never expires to
  "–" by time. A new reading replaces it.
- A bucket with `remaining_amount` and no fraction draws as text ("12 left").
- Plan and Credits are text items (`Kind::Text`). In Dials they take a full row, as text items do today.
- Plan text: Claude `max` with `default_claude_max_20x` reads "Max 20x"; `pro` reads "Pro"; an unknown value is shown
  with its first letter in capitals. Codex `plan_type` is shown the same way ("plus" reads "Plus", "prolite" reads
  "Prolite"). agy `plan_tier` is shown as given.
- Credits text:
  - Claude: `extra_usage.is_enabled` false reads "Off". When it is true, show used of the limit in the reported
    currency, using `decimal_places`. Only the disabled shape has been seen (assumption A3). Any field that does not
    parse reads "On".
  - Codex: `unlimited` reads "Unlimited". `has_credits` false reads "None". Otherwise `balance` reads "120 left" (the
    balance is a string; show it as given, trimmed to whole units).

## Data sources per AI

All fetching runs on worker threads (rule 34). Every source posts into one store,
`UsageState { by_ai: HashMap<AgentKind, AiUsage> }`, where:
- `AiUsage { limits: Vec<NamedLimit>, plan: Option<String>, credits: Option<Credits>, at: i64, from: Source,
  problem: Option<Problem> }`.
- `NamedLimit { group: GroupKey, window: Window, name: String, used: f32, resets_at: Option<i64> }`.

The newest reading per AI wins, whatever its source (rule 1408 behaviour, now per AI).

### Claude (unchanged sources)

- Status line feed (`usage.report`) and the account API (`usage_api.rs`), as today. `fable` becomes a `NamedLimit` in
  the `models` group.
- New, read from the same `.credentials.json` the poller already reads (macOS: the keychain item first, which holds
  the same JSON): `subscriptionType` and `rateLimitTier`, for Plan. Key names checked on this PC 2026-12-10. No new
  file and no new call. The OAuth usage API answer has no plan field (both fixtures checked).
- New, from the same API answer: `extra_usage {is_enabled, monthly_limit, used_credits, utilization, currency,
  decimal_places}` and `spend {used{amount_minor, currency, exponent}, limit, enabled}`, for Credits
  (`tests/fixtures/usage_api_fable.json`).
- Tab shown when: a credentials file or keychain item exists, or a status line report has arrived.

### Codex

- **Home:** `$CODEX_HOME`, else `~/.codex` (Windows `%USERPROFILE%\.codex`). Nothing else is searched.
- **Login:** `auth.json`, read-only. Keys used: `auth_mode`, `tokens.access_token`, `tokens.account_id`. The expiry
  is the `exp` claim of the `access_token` itself, decoded locally with no signature check. If it cannot be decoded,
  the token is sent, and a 401 counts as expired.
  - `refresh_token` and `OPENAI_API_KEY` are never read into memory beyond the parse.
  - Key names checked on this PC 2026-12-10: `auth_mode`, `OPENAI_API_KEY`, `tokens{id_token, access_token,
    refresh_token, account_id}`, `last_refresh`.
- **Source A, `GET https://chatgpt.com/backend-api/wham/usage`:**
  - Headers: `Authorization: Bearer <access_token>`, `ChatGPT-Account-Id: <account_id>`, and a plain
    `User-Agent: flare`.
  - No redirects, 10 s timeout, body at most 256 KiB, the same `NoRawHttpLog` guard as the Claude poller.
  - Fields read: `plan_type`; `rate_limit.primary_window` and `secondary_window` (`used_percent`, `reset_at`,
    `limit_window_seconds`); `credits`; `additional_rate_limits[]`.
  - The shape comes from Codex's own OpenAPI models (read 2026-12-10). The endpoint is undocumented.
- **Source B, session jsonl (no network):** the newest `event_msg` with `payload.type` `token_count` in
  `<home>/sessions/**/*.jsonl`, newest file first. At most 2 MiB is read from the end of a file.
  - Its `rate_limits` has `limit_id`, `limit_name`, `primary` and `secondary` (`used_percent`, `window_minutes`,
    `resets_at`), `credits` (`has_credits`, `unlimited`, `balance`) and `plan_type`. These key names were checked on
    this PC 2026-12-10.
  - So the fallback fills every shared item, but it can be stale. A window whose `resets_at` has passed reads "–"
    (rule 1402).
- **Order:** A while the token is valid. B when the token has expired, has no `access_token`, or A answers 401 or
  403. In those cases the popover foot says "Open Codex to refresh its login." Flare never refreshes the token.
- **Pace:** the existing `Pacer` per AI: every 120 s while the Codex tab shows, 60 s floor, 10 min after 429 or 5xx,
  and on a 401 or 403 the next change of `auth.json` or 5 min.
- **Tab shown when:** `auth.json` has a non-empty `tokens.access_token` (a ChatGPT login), whatever `auth_mode` says.
  An older file may have no `auth_mode`. The tab also shows when there is no token but a jsonl record with
  `rate_limits` exists, which covers users whose login lives in the OS keyring. A file with only `OPENAI_API_KEY`
  (API-key login) and no jsonl limits hides the tab: API keys have no plan windows.
- **Works for all users:** any ChatGPT-login Codex user, on Windows and macOS, with the default or a custom
  `CODEX_HOME`, needs no setup. That depends on A7: Codex keeps its login in `auth.json` by default. A keyring user
  still gets the jsonl fallback.

### Antigravity (`agy`)

- **Settings file:** `~/.gemini/antigravity-cli/settings.json` on every platform (Windows `%USERPROFILE%`). Source: the
  agy docs, `settings.md` "Configuration file location" and `cli__reference.md`.
- **Source A, Flare's status line helper:** `flare-mcp --agy-status-line` (see "The agy status line hook").
  - It forwards only `quota` and `plan_tier` as `usage.report {provider: "agy", ...}`. It never forwards `email`,
    `cwd`, the transcript path or anything else.
  - `quota` maps bucket ids (`gemini-5h`, `gemini-weekly`, `3p-5h`, `3p-weekly`) to `remaining_fraction` or
    `remaining_amount`, `reset_time` and `disabled`.
  - It is live only while an agy session runs in a Flare tab.
- **Source B, `agy usage --json`:** run by Flare on a worker. The schema was captured once on 2026-12-10 (agy
  1.5.28; see "agy usage --json"). It takes about 4.8 s.
  - Runs only while the agy tab shows and source A has sent nothing for 5 min: at once when the tab is selected (if
    the newest reading is over 2 min old), then every 5 min. Never twice within 60 s.
  - Windows: `CREATE_NO_WINDOW`. Timeout 20 s, then the process is killed. stdout at most 256 KiB, stderr dropped.
  - "isn't available when you sign in with a Gemini API key" in its output: API-key mode. The tab hides. Exit code 2
    alone does not count (review, 2026-12-11): it is also a CLI parser's "bad arguments", so an agy that does not know
    `usage --json` shows a failure instead of hiding the tab.
  - After the program ends, its output is waited for 2 s at most (a server it started may hold the pipe). On a
    timeout, Windows ends the whole process tree through a job object.
  - The program is `agy` from PATH, else `%LOCALAPPDATA%\agy\bin\agy.exe` (Windows) or `~/.local/bin/agy` (macOS).
- **Group keys:** taken from the bucket id, never from names. The id prefix before the last `-` is the group
  (`gemini`, `3p`, and any new one). The suffix, or `window` in `agy usage`, is the window (`5h`, `weekly`). Group
  `gemini` is the main group, and every other group is a Model limits group.
  - Headings: "Gemini models in agy" and "Other models in agy" (Max's wording).
  - The tooltip on an "Other" row names the group as agy gives it ("Claude and GPT models").
- **Plan:** `plan_tier`, from the status line only. It is optional, and `agy usage` lacks it. It is kept in
  `flare.quickview.plans` (the name only), so it shows across restarts (rule 1529, 2026-12-12; it was kept in memory
  until Flare quit). It reads "–" until an agy session has run once in a Flare tab.
- **Credits:** from `agy -p "/credits" --output-format json`, `command.data.remaining_credits` (A5 holds, see
  "Results of step 0"): "N left". It runs right after `agy usage --json`, only while Credits is ticked, and at most
  once in 30 minutes (it is a full headless agy start, review 2026-12-11). While the status line feeds the tab,
  `agy usage` is quiet, so the credits are not refreshed then and keep their last value. Before its first answer it
  reads "–". So no item is "n/a" today; the "n/a" state stays in the code for a future item.
- **Tab shown when:** `~/.gemini/antigravity-cli/` exists or `agy` is found, and `settings.json` does not set
  `modelProvider` to `"gemini"`.

## agy usage --json (captured once, 2026-12-10, agy 1.5.28, Max approved)

Exit 0 in 4.8 s, 1.7 KB. There was no email in this output. The output is one JSON object:

```text
{ conversation_id: "", status: "SUCCESS",
  response: "<tab-separated text, one line per bucket: group, name, '41%', reset ISO or empty>",
  duration_seconds, num_turns, usage: {input_tokens, output_tokens, thinking_tokens, cache_read_tokens, total_tokens},
  command: { name: "usage",
    data: { description: "<text>",
      groups: [ { name: "Gemini Models", description: "Models within this group: ...",
                  buckets: [ { id: "gemini-weekly", name: "Weekly Limit Remaining", description?: "<text>",
                               window: "weekly", remaining_fraction: 0.409, reset_time: "2026-12-13T14:16:21Z" },
                             { id: "gemini-5h", name: "Five Hour Limit Remaining", window: "5h",
                               remaining_fraction: 1, reset_time: "..." } ] },
                { name: "Claude and GPT models", description: "...",
                  buckets: [ { id: "3p-weekly", window: "weekly", remaining_fraction: 1 },      // no reset_time
                             { id: "3p-5h", window: "5h", remaining_fraction: 1 } ] } ] } } }
```

- Flare reads only `command.data.groups[].name` and `buckets[].{id, window, remaining_fraction, remaining_amount,
  reset_time}`. `response` (the text form) is ignored.
- `reset_time` is missing on unused buckets.
- There is no `plan_tier`, credits or email.
- The fixture goes into `crates/flare/tests/fixtures/agy_usage.json`, with descriptions shortened.

## The agy status line hook (automatic, for every user)

Max: "yes as long as all users get it". Flare puts its helper into agy's `statusLine` with no setup. Any status line
command the user already has keeps working unchanged.

agy facts used (agy docs `cli__statusline.md`, `settings.md`):
- agy runs `statusLine.command` with `cmd /c` (Windows) or `sh -c`, with the session JSON on stdin, and shows the
  command's stdout. On Windows this was checked against agy 1.5.29 on 2026-12-11 (A2, see "Results of step 0"): the
  parent of the line is `cmd.exe`, stdin carries the JSON and then closes, and the `FLARE_*` variables reach the
  helper. agy also turns every `"` in the line into `\"` before `cmd` sees it, so **the Windows line has no double
  quote at all** (see step 4).
- agy runs it at most every 300 ms, kills a run after 5 s, and turns the status line off after 30 failures in a row.
- Keys: `command`, `type`, `padding`, `enabled`, `stack_with_default` (shows the custom line below the built-in one).
- agy rewrites `settings.json` in one step, keeps only non-default keys, and sets mode 0600.

### Install (at Flare start, on a worker, and when the agy tab is turned back on in Settings)

Install runs only when all of these hold: agy is found (see "Tab shown when"), the quick view switch is on, and agy is
not hidden in Settings. If any of them fails at start, Flare runs Restore instead (it does nothing when the hook is not
there). So switching the quick view off, or hiding agy, stays in force after a restart.

1. Read `settings.json`. If it is missing, make `{}`, but only if the `~/.gemini/antigravity-cli/` folder already
   exists. Flare never creates agy's folder. If the file does not parse, do nothing and log one line (never touch a
   file agy itself would call corrupt).
2. If `statusLine.command` is already Flare's (it starts with the Flare marker, see below), only refresh the exe path
   if it moved. Done.
3. Otherwise, store the whole current `statusLine` object (or "none") in Flare's own state:
   `<Flare data>/agy-statusline.json`, as `{original, installed_command}`. It is never stored in agy's file.
4. Write the new `statusLine`. Every other key, and the key order, stays the same (`serde_json` `preserve_order`).
   Write through a temp file and rename. Keep the 0600 mode on Unix.
   - With an original command, the new command on Windows is
     `call <flare-mcp> --agy-status-line <state> 2>nul || (<original command>)`, with no quotes (A2). On macOS it is
     `'<flare-mcp>' --agy-status-line '<state>' 2>/dev/null || { <original command>` + newline + `}`.
   - The original is grouped (review, 2026-12-11). In `cmd` and `sh`, `&&` and `||` have the same precedence and `;`
     or `&` binds more loosely, so an ungrouped `cd x && ./sl.sh` would run `./sl.sh` a second time after the helper.
     Under `cmd` the group has no spaces inside (`echo` would print them); under `sh` the newline ends a trailing `#`
     comment before the `}`.
   - An original the group cannot hold is never wrapped: under `cmd` one with a `"` (agy escapes it, so that line was
     already broken under agy before Flare), a `(` or `)` not escaped with `^`, or a line break; under `sh` one that
     ends with `\`. Flare installs nothing for it (and takes out a hook of its own that is there).
   - The no-quotes rule (A2, 2026-12-11): on Windows the two paths go in as they are when they hold no whitespace and
     none of `" & | < > ^ ( ) % ! , ; =`. Otherwise Flare uses the 8.3 short form of the nearest existing folder, with
     the rest of the path (the file name kept long, so the marker holds) after it, and checks that the result is
     clean. With no clean form (8.3 names off on that volume, say), Flare installs nothing, as for an original it
     cannot wrap; agy data then comes from `agy usage` only.
   - Before Flare's first write, agy's file as the user had it is copied once to `settings.json.flare-bak` beside it.
     A later install never replaces that copy.
   - Install and restore write only if the file did not change since Flare read it; otherwise Flare reads it again
     and tries once more.
   - `call` stays at the start of the Windows line: it is the shape A2 ran under real agy. It was first chosen to
     keep quotes whole under `cmd /c`; with no quotes left it does no harm.
   - The `padding`, `enabled` and `stack_with_default` values are the original's.
   - With no original, **no hook is installed** (A4 is unverified, so the spec's fallback is taken, 2026-12-10). agy
     data then comes from `agy usage` only. If A4 is confirmed later, the plain form with `stack_with_default: true`
     can be added.
   - The marker is the `--agy-status-line` flag after one path (bare, or quoted as Flare wrote it before A2) whose
     file name starts with `flare-mcp`, with or without `call`. A quoted line from before A2 is Flare's, so install
     rewrites it with no quotes and restore takes it out.
5. A user with `enabled: false` keeps it. Flare's helper then never runs, and agy data comes from `agy usage` only.

### The helper (`flare-mcp --agy-status-line`)

- Reads stdin (at most 64 KiB).
- If `FLARE_TAB_TOKEN` and `FLARE_CTL_PID` are set, it sends `usage.report {provider: "agy", quota, plan_tier}` with
  the same 250 ms budget and 2 s throttle as `--status-line` (rule 1400). Outside Flare it skips this.
- If the stored original command exists, it runs it through `cmd /c` or `sh -c`, with the same stdin bytes and the
  same environment. It copies its stdout to stdout unchanged.
- Time budget: the send takes at most 250 ms, and the original is given at most 4.4 s. The helper's start and exit fit
  in the rest, so the whole run ends within 4.7 s, under agy's 5 s kill. An original that runs longer is stopped, and
  whatever it printed so far is shown. The original starts at once, and the send to Flare runs beside it, so the
  user's line is not delayed by the send.
- With the original in hand it always exits 0 and never prints anything of its own. With no original in the state
  file (the profile was reset, or another profile rewrote the line), it exits 1 before it reads stdin, so the line's
  own `|| (<original>)` runs the user's command with stdin intact (review, 2026-12-11).
  - Because of this, a user's own script that fails is no longer counted toward agy's 30-failure cutoff. Its stdout
    is still shown. This is the one behaviour change, and it is listed here on purpose.
- If the `flare-mcp` program is gone (Flare moved, deleted or not installed), the shell fails to start it, stdin is
  untouched, and `||` runs the user's original command as before. This is why a user's line survives a Flare that is
  removed without its uninstaller (macOS drag-to-Trash included).

### Keeping it right

- **The user changes the status line after the install** (`/statusline delete`, or a new script): the command is no
  longer Flare's. At the next start, Flare treats the new value as the original and wraps it again (step 3).
  - After `/statusline delete`, there is no original: Flare installs nothing (A4 fallback) and drops its state file.
  - The user can stop that for good by hiding the agy tab in Settings.
- **The exe path moves on update** (`current` and `staged` layout): the start check rewrites the path only.
- **Restore** puts back the stored original command, keeps every other `statusLine` key as it is now (the user may
  have changed `padding`, `enabled` or `stack_with_default` through agy since the install), or removes `statusLine` if
  there was none, then deletes the state file. It runs when:
  - the agy tab is hidden in Settings,
  - the quick view is switched off in Settings,
  - Velopack's `before_uninstall` hook runs (`crates/flare/src/ship_ctl.rs:74`, beside `uninstall_hook`).
  - Restore only touches `statusLine`, and only if it is still Flare's command.
- This is the first time Flare edits another app's user settings. The Claude plugin is handed to each shell instead
  (`crates/flare-agent/src/plugin.rs:483`). So the edit gets its own rules (1466 to 1468) and its own tests.

## The card and the popover

- **Strip:** a shared `QuickSegmented` component, pulled out of the inline Bars | Dials segment
  (`crates/flare/ui/quick_view.slint:588-617`) and used for both.
  - One button per shown AI: a 12 px logo, coloured when selected and mono otherwise.
  - Tooltips give the name ("Claude", "Codex", "Antigravity"). Tooltips are for icons only, per Max's rule.
  - 22 px high, with 8 px below it. It sits at the top of the usage section, above the first row.
  - With only one AI shown, there is no strip and the card looks as it does today.
- **Clicks:** a press on a logo selects that AI and does not open the popover. The card's single TouchArea
  (`quick_view.slint:270`) is split, so the strip has its own. The rest of the card still opens the popover.
- **Keys:** the strip is one Tab stop. Left and Right move and select. The accessible role is tab, with the name and
  "selected".
- **Popover:** the same strip under the title "Show in the sidebar". It switches the card's AI too.
  - The usage list is the shared items, with that AI's live values. "n/a" rows are dim, with the line "<AI> does not
    report this."
  - Ticks and order are shared. A tick made on any tab is the tick on every tab.
  - The foot (rule 1416) speaks for the selected AI: "Open Codex to refresh its login.", "Start agy in a Flare tab once
    to read its plan.", or the account problem for Claude.
- **Agents:** `agents_count` (`quick_items.rs:270`) counts only terminal tabs whose agent is the selected AI.
- **Screen reader name:** "Quick view, Codex: 5-hour 18 %, weekly 33 %, plan Plus. Opens the choices."

## Defaults (Max: recommended defaults, listed here)

| Choice | Default |
|---|---|
| Tab the card opens on | The last one used (`flare.quickview.provider`); the first shown AI if that one is hidden |
| Follow the focused terminal tab | Off, and not built in this PR |
| "All" tab | None |
| Tab names | Fixed: Claude, Codex, Antigravity (tooltips); no rename setting |
| Order of tabs | Claude, Codex, Antigravity |
| Shared item order | Weekly, Model limits, 5-hour, Plan, Credits, Agents in the tick list (today's order, with Fable as Model limits; Plan and Credits join before Agents). The card draws one fixed order for every AI (Max, 2026-12-11, review finding 11, "one order everywhere"): main limits 5-hour then Weekly, then the model groups under their headings (each 5-hour, Weekly, then any other window by name), then Plan, Credits and Agents in the tick order, after a hairline when a heading came before them. Dragging moves only those last three on the card. |
| Ticked by default | Weekly, Model limits (as today: Weekly and Fable) |
| A single AI found | No strip |
| Codex API-key users | No Codex tab |
| agy with a Gemini API key | No agy tab |

## Settings

- A new group "Quick view" on the Agents page. "Usage in the sidebar" moves here from "Claude Code"
  (`crates/flare-settings/src/page/agents.rs:107,120`). Its key and behaviour do not change.
- A new row, "AIs in the quick view". It has one checkbox per AI found on this computer, with a short note ("Signed
  in", "ChatGPT login found", "Installed, limits via agy"). Unticking hides that tab. The last ticked AI cannot be
  unticked.
  - Built (2026-12-10) as one switch row per AI (Settings rows are switches), always drawn so Find never leads to a
    missing row: an AI not found here is greyed with "Not found on this computer.". The window writes what it found
    to `flare.quickview.found_ais` for Settings to read.
  - Unticking Antigravity also restores agy's status line (see above). Ticking it again installs the helper.
- Pref: `flare.quickview.hidden_ais` (a list of `claude`, `codex`, `agy`; default empty). Unknown values are kept.
- Find words: usage, quick view, limits, codex, chatgpt, antigravity, agy.

## Prefs and ids

- `flare.quickview.provider`: `claude`, `codex` or `agy`. Junk reads as the first shown AI.
- Item ids move from `claude.*` to `ai.*`. When the sections pref is read, `claude.five_hour` becomes `ai.five_hour`,
  `claude.weekly` becomes `ai.weekly`, `claude.fable` becomes `ai.models`, and `claude.agents` becomes `ai.agents`.
  Ticks and order are kept. `ai.plan` and `ai.credits` are added unticked, after the last migrated item.
- The new ids are written only when the user next changes the pref. An older Flare that reads `ai.*` keeps them as
  unknown ids (rule 1414), adds its own `claude.*` items unticked, and falls back to its usage defaults. That is
  acceptable for a downgrade.
- `section_title` stops saying "CLAUDE USAGE". The usage section's heading in the popover is "USAGE".

## ctl

- `usage.report` gets an optional `provider` (`claude`, `codex`, `agy`). If it is missing, it means Claude, so older
  `flare-mcp` builds keep working.
- `agy` takes `quota` (bucket map, at most 16 buckets, ids at most 64 chars, fractions clamped to 0 to 1) and
  `plan_tier` (at most 40 chars).
- Grant rules are unchanged (rule 1401: `Grant::Agent` only, the tab is the token's).

## Assumptions to check first (step 0 of the plan)

- A1. One `wham/usage` call with Max's Codex login answers 200, with the fields named above. Save it as a redacted
  fixture: ids, account and email removed. Max approved this source on 2026-12-10.
- A2. The agy status line process inherits `FLARE_TAB_TOKEN`, `FLARE_CTL_PID` and `FLARE_MCP_EXE` (`cmd /c` from agy in
  a Flare tab). Check on Windows and on the Mac.
- A3. Claude's `extra_usage` when it is enabled. Only the disabled shape has been seen. Until a real enabled answer is
  seen, the parser is tolerant and reads "On".
- A4. With no original command, an empty stdout plus `stack_with_default: true` leaves agy's built-in status line as
  it was, with no blank line. If it adds a blank line, users with no status line of their own get no hook, and their
  agy data comes from `agy usage` only.
- A5. `agy -p "/credits" --output-format json` gives a machine-readable balance. Running it needs Max's OK (it is a
  second agy run). If it gives none, agy Credits stays "n/a".
- A6. The `||` fallback: with the `flare-mcp` path missing, `cmd /c` and `sh -c` run the original with its stdin
  intact. Also, on Windows, the `call` form keeps the quotes of an original like
  `powershell -NoProfile -File "C:\Users\A B\statusline.ps1"` and of a Flare path with a space, both when agy passes the
  line bare and when it wraps the line in quotes. If `call` fails, the fallback is to write a small `.cmd` shim next to
  the state file and put only its path, with no quotes, in `statusLine.command`. The shim then holds the two
  commands.
- A7. Codex stores its login in `auth.json` by default (`cli_auth_credentials_store` not set). This is not yet
  confirmed from Codex docs or source. If the default is the keyring on some platform, those users get the jsonl
  fallback (stale but setup-free) and the spec says so in `docs/quick-view.md`.
- A8. Codex jsonl records with a `limit_id` other than `codex` carry the extra model limits. All local records are
  `codex`. If this does not hold, the jsonl fallback leaves Model limits empty.
- Codex session records (review, 2026-12-11): an older record may give `resets_in_seconds` instead of `resets_at`.
  Flare counts it from the record's own `timestamp`. A record with no reset at all expires one window after its
  `timestamp` (never shown as a reset time). A jsonl reading is as old as its record (else its file's time), not as
  old as the moment Flare read it, and an older reading never replaces newer limits. Unverified against real records,
  like A8.

### Results of step 0 (2026-12-10)

| | Result |
|---|---|
| A1 | **Not run, unverified.** The build session was not allowed to call `wham/usage` with a real login. The fixture `crates/flare/tests/fixtures/codex_wham_usage.json` is synthetic, written from the field names above (Codex's OpenAPI models). The jsonl fallback and the 401/403 path cover a changed shape. Run the `#[ignore]` test once, with Max's yes, before the merge. |
| A2 | **Run on Windows, 2026-12-11** (agy 1.5.29, by the main session; `settings.json` put back byte for byte afterwards). agy runs `statusLine.command` through `cmd.exe` (process parents: `cmd.exe` under `agy.exe`). It turns every `"` in the line into `\"` first: a line with a quoted path (`call "C:\Program Files\Python314\python.exe" ...`) failed with `'\"C:\Program Files\Python314\python.exe\"' is not recognized` (agy's log, `statusline_runner.go:272`). A line with no quotes worked: the helper got agy's JSON on stdin (702 to 1168 bytes; keys `cwd`, `session_id`, `conversation_id`, `transcript_path`, `model{id, display_name, effort, ...}`, `workspace`, ...), stdin closed (EOF), and `FLARE_TAB_TOKEN`, `FLARE_CTL_PID`, `FLARE_MCP_EXE`, `FLARE_CTL_PIPE` and `FLARE_TAB_ID` all reached it. When the helper exited 1, the `( )` group ran (with empty stdin, since the helper had read it). The status line runs several times a second at start. Max's own line is unquoted (`powershell -NoProfile -ExecutionPolicy Bypass -File C:\Users\...\statusline.ps1`) and works today. So the Windows line has no quotes (step 4). Not run on the Mac. A dev build (debug assertions on) never installs or restores the hook; a release build keeps `settings.json.flare-bak` before its first write. |
| A3 | Unchanged: only the disabled shape is seen. The parser reads "On" for an enabled shape it cannot read. |
| A4 | **Not run, unverified** (Max's setup has an original, so A2's run could not check it). The spec's fallback is taken: with no original command, Flare installs **no** hook, and agy data comes from `agy usage` only. So a user with no status line of their own sees no change in agy at all. |
| A5 | **Holds.** `agy -p "/credits" --output-format json` was run once (agy 1.5.28, exit 0, 3.0 s, 379 bytes, no email). Shape: `{conversation_id, status, response: "<text>", duration_seconds, num_turns, usage{...}, command: {name, data: {remaining_credits: <integer>, upgrade_uri: "<url>"}}}`. Flare reads only `command.data.remaining_credits` and shows "N left". It runs like `agy usage --json` (worker, no window, 20 s kill, 256 KiB), right after it, only while Credits is ticked, and at most once in 30 minutes. The answer has a `conversation_id`, so each run may leave a conversation in agy's history; whether it does, and whether it costs anything, is unverified and needs Max's yes to check (review, 2026-12-11). |
| A6 | **Holds on Windows.** Checked with real `cmd /c`: with the `flare-mcp` path gone, or the program present and failing, the `\|\|` group runs the original with its stdin intact. Since A2 the Windows line has no quotes, and the tests also run it as agy hands it over (every `"` turned into `\"`); the quoted form from before A2 fails that way, which a control test shows. `sh -c` is covered by a unit test on Unix. No `.cmd` shim is needed. |
| A7 | **Holds.** Codex's `cli_auth_credentials_store` defaults to `file` (`auth.json` under `CODEX_HOME`); `keyring` and `auto` are opt-in (developers.openai.com/codex/auth and the config sample, read 2026-12-10). Keyring users get the jsonl fallback. |
| A8 | **Unverified.** No local session has a `limit_id` other than `codex`. The jsonl reader still turns such records into Model limits, so it works if they appear. |

### Card with nothing to draw (added 2026-12-10)

Model limits is a list. If it is empty (Codex with no extra limits, Claude with no Fable entry) and it is the only
usage item ticked, the usage section would draw nothing, and with Performance empty too the card would vanish (rule
1404). In that case the card draws one dim "Model limits" row reading "–", so the card can always be clicked.

## Rules (proposed; highest on the branch is 1461, so check again before the PR)

| Rule | Says |
|---|---|
| 1462 | One tick list and one order for every AI. Each AI shows the same shared items; "n/a" only for an item the AI never reports, "–" for no reading yet. |
| 1463 | Usage numbers are kept per AI. A reading from one AI never shows on another AI's tab, and "Agents working" counts only that AI's tabs. |
| 1464 | Codex: `auth.json` is read-only; the token is never refreshed, written, logged or put in a `Debug`; it is sent only to `chatgpt.com/backend-api/wham/usage`; an expired token is not sent. |
| 1465 | `agy usage` runs only while the agy tab shows, at most every 60 s, with no window, killed after 20 s. |
| 1466 | The agy hook keeps every other key of agy's settings; it is written atomically; a file that does not parse is never touched. |
| 1467 | The agy helper prints only the user's original output, always exits 0 within 4.7 s (the original gets 4.4 s), never forwards `email`, and the `||` fallback runs the original when Flare's program is gone. |
| 1468 | Hiding agy, switching the quick view off, or uninstalling Flare restores the user's exact original `statusLine`. |
| 1469 | A tab shows only for an AI found on this computer and not hidden in Settings; with one AI, there is no strip. |

## Testing

- Parse tests:
  - `wham/usage` fixture: nulls, `unlimited`, and `additional_rate_limits`.
  - jsonl: newest record, a partial last line, a passed reset, 2 MiB cap.
  - `agy usage` fixture: a missing `reset_time`, `remaining_amount`, and an unknown group.
  - agy status line `quota`: email dropped.
  - Claude plan text, Claude `extra_usage`: disabled, enabled, and junk.
- Codex token: expired means no call; the token never appears in a Debug or an error; a loopback request carries only
  the two headers; `CODEX_HOME` is used.
- agy hook, on a temp HOME:
  - Install with no `statusLine`, with a user command, with `enabled: false`, and with a file that does not parse.
  - Key order kept; install run twice is a no-op; the path moves; the user changes the line after the install.
  - Restore after each of these.
  - The `||` fallback with a missing exe (real `cmd /c` and `sh -c`).
- Helper: original stdout passed through byte for byte; a slow original is cut at 4.4 s and the run ends within 4.7 s; the `call` form with no quotes, as agy hands it over (every `"` turned into `\"`), with a Flare and a profile folder with a space (8.3 short paths); exit 0; silent with no
  `FLARE_*`.
- Items: migration of `claude.*` ids; the shared tick across tabs; "n/a" rows; agy groups under their headings; the
  last-row rule with only "n/a" ticked.
- UI tests: strip clicks do not open the popover; Left and Right keys; no strip with one AI; popover strip; Settings
  row and Find.
- Headless e2e on the hidden desktop: fake readings for all three AIs; switch tabs; the card shows each AI's numbers.
- Screenshots of the card and popover at 100 and 150 %, against the mockup.

## Differences from the mockup

- The "States" rows "not signed in" and "not started" are history: such an AI gets no tab.
- The mockup's other nine variants, "All", tab names and "Follow the focused tab" are not built.
- The mockup shows Codex with no Model limits row (an empty list draws nothing), and Claude's model limit as "Fable".
- The logos are inline paths in `AiLogos` (`quick_view.slint`), not SVG files in `crates/flare/ui/icons/` as the plan
  said: the same shapes, one fill each, and no file to load.
- The headless e2e on the hidden desktop (fake readings for all three AIs, switch tabs) is not built yet: the
  in-process glue tests (`appctl/tests/quickview_tests.rs`) and the component tests switch tabs instead.
- Screenshots: `docs/screenshots/quickview/tabs-*` (each AI in Bars and Dials, and the popover, at 100 and 150 %).
