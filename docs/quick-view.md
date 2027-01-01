# The sidebar quick view: where its numbers come from

The quick view at the foot of the vertical sidebar shows your AI usage limits and your PC's numbers (issue #354; specs
`docs/superpowers/specs/2026-11-30-sidebar-quick-view-design.md` and, for the AI tabs,
`docs/superpowers/specs/2026-12-10-quick-view-provider-tabs-design.md`).

It shows the limits of **Claude**, **Codex** and **Antigravity (agy)**, one at a time. Each AI it finds on your computer
gets a logo in a small strip at the top of the card's usage section. Click a logo to show that AI. With only one AI
found, there is no strip. Nothing needs to be set up: Flare reads each AI's limits with the login that AI's own tool
already keeps on your computer.

## The quick view

A card at the foot of the vertical sidebar, above New tab. It has two sections, **Usage** and **Performance**, each
drawn as bars or as half dials. Click the card (or focus it with Tab and press Enter or Space) to choose what it shows:

- Tick an item to show it. The last item on the card cannot be unticked, so the card can always be clicked again.
- Each section has its own **Bars | Dials**.
- Drag an item by its grip to move it inside its section (it cannot leave it), or drag a section's grip to put
  Performance above or below Usage. The other rows slide aside while you drag. Keys: Alt+Up and Alt+Down move the
  item, Alt+Shift+Up and Alt+Shift+Down move its section.
- The popover has the same strip of logos under its title. It switches the card's AI too. Left and Right pick
  the AI beside the selected one, on the strip and in the popover.
- In the popover each limit also shows when it resets, how long that is from now, and its pace:
  "62% · 14:40 · in 2 h 10 m · runs out early".
- With more than one Claude or Codex account, the popover starts with the limits of each one (see
  [The limits of all your accounts](#the-limits-of-all-your-accounts)). The card itself shows the account in use only.

**Usage** has the same items, in the same order, for every AI, with one set of ticks: a tick you make on one AI's tab
is the tick on every tab.

| Item | Claude | Codex | Antigravity |
|---|---|---|---|
| Weekly | the weekly limit | the weekly window | the Gemini models' weekly limit |
| Model limits | Fable, then every other model your account has a limit for | each extra model limit, under its name | none (agy's "Claude and GPT models" limits are left out) |
| 5-hour | the 5-hour limit | the 5-hour window | the Gemini models' 5-hour limit |
| Account | the account in use: avatar and email on the left, its plan ("Max 20x") at the right edge | the same | the same |
| Credits | your extra usage ("Off", "$12.50 of $50") | your credit balance | "N left" from `/credits` |
| Agents working | Claude tabs | Codex tabs | agy tabs |

The card draws the rows in one order for every AI (Max, 2026-12-11): first the main limits, 5-hour then Weekly; then
the model limits, each group under its heading and again 5-hour then Weekly (then any other window); then Account,
Credits and Agents working in the order you set. So dragging moves only those last three; the limit rows keep their
fixed order, and a main row never sits under a model heading. There is no Plan item any more (Max, 2026-12-13): the
Account row shows the plan. A stored list that still names Plan loads fine and drops it. The Account row shows only
when the AI has an account to show, or when its last one was removed: then it says "No account" and "Add account" (rule
1601).

agy shows only its Gemini models' limits, with no heading, like the main rows of the other AIs: with the default ticks
that is one Weekly row, so agy's card is no taller than the others' (Max, 2026-12-12: "just show weekly, one weekly,
drop the other one"). Flare drops agy's other group ("Claude and GPT models") when it reads agy's answer. Codex's extra
model limits sit under their own name. "–" means no reading yet. "n/a" (dim) would mean the AI never reports that item; no item is
"n/a" today.

**Performance**: CPU, CPU cores, RAM, GPU, VRAM, GPU temp, CPU temp, Disk (the system drive), Disk activity, Network,
Battery and Uptime. An item your computer cannot read (no GPU counters, no battery, no CPU temperature source) is not
listed. On a Mac, GPU temp and CPU temp are not read (only private interfaces have them); GPU and VRAM come
from the GPU driver's own statistics, and VRAM on Apple silicon is the memory the GPU uses out of the Mac's shared RAM. The numbers are read every 2 seconds,
and only those on screen.

**CPU temperature needs Flare's helper, or LibreHardwareMonitor or HWiNFO running.** Windows has no reader for it that
works without a driver, so Flare reads it in this order:

0. **Flare's CPU temperature helper** (Windows with an AMD Ryzen CPU, Zen 1 to Zen 5). When nothing else reads the
   CPU temperature, the quick view's popover says "CPU temperature needs a helper." with **Install helper**; Settings >
   Agents has the same **Install** under Usage in the sidebar. Before Windows asks for admin rights (once), a sheet says
   what is installed: the PawnIO driver (by namazso, signed by Microsoft; downloaded from its official GitHub release
   and checked against a fixed SHA-256, only when PawnIO 2.2.0 or newer is not already on the PC) and a small Flare
   service that only reads the temperature. **FACEIT:** FACEIT's anti-cheat blocks the PawnIO driver, so FACEIT games
   do not start while PawnIO is installed. The driver stays loaded while it is installed, even when nothing reads, so
   only removing PawnIO helps: Settings > Agents > Remove, with "Also remove PawnIO" ticked (shown when Flare installed
   PawnIO), or Windows Settings > Apps > PawnIO when another app installed it. Uninstalling Flare leaves the helper: remove
   it first in Settings > Agents, or later in Windows Settings > Apps ("Flare CPU temperature helper"). Memory Integrity
   or a company policy can block PawnIO; Settings then says so and CPU temp uses the sources below.
1. [LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor) (free, open source) **0.9.4 or
   older**: its WMI data, there while it runs. Flare takes the CPU package sensor ("CPU Package" on Intel, "Core
   (Tctl/Tdie)" on AMD). LHM 0.9.5 and newer no longer publish WMI (LHM issue #2143), so use HWiNFO with those.
2. [HWiNFO](https://www.hwinfo.com/): its shared memory, there while it runs with **Shared Memory Support** on (in
   HWiNFO's settings; the free version turns it off after 12 hours). Flare takes "CPU Package" or "CPU (Tctl/Tdie)".
3. The board's ACPI thermal zone, if Windows reports one with a sensible value. This is a sensor on the board near the
   CPU, not the CPU itself, and many boards (for example ASUS boards with AMD CPUs) report none. Flare uses it only
   while no monitor has answered since Flare started.

Flare looks for these when the card first shows, and again every 30 seconds while none reads, so a monitor you start
later shows up within half a minute. You do not need to restart Flare. If none reads, CPU temp is not listed. If the
monitor stops (or HWiNFO's numbers stop changing for a minute), CPU temp leaves the card; it does not switch to the
board's sensor. Flare itself needs no admin rights to read it; installing or removing the helper asks once.

The card shows only numbers that are the same in every tab. A session's own numbers, such as its context, are not
offered (rule 1418). A Claude tab's context shows in that tab's right-click menu instead, beside **Compact** (rule 1531).

By default the card shows Weekly and Model limits as bars, and CPU, RAM and GPU as dials. Percent values turn amber at
80 % and red at 95 %; a temperature at 80 °C and 95 °C; a battery when it runs low. It shows only with an open
sidebar.

### Pace: will it last until it resets?

Flare compares the share of the limit you have used with the share of the window that had passed when it was read. More
used than passed: **runs out early**. Otherwise: **will last**. It looks only at your use so far, so it changes when your
use changes. It is a word in the popover and nothing else: it changes no colour and nothing on the card.

No word means that Flare cannot tell:

- the limit has no reset time, or Codex did not say how long its window is;
- the window has just started: the first 5 percent, which is 15 minutes of 5 hours and about 8 hours of a week;
- the reading is more than 5 minutes old;
- the limit is at 100 %, so it has run out already.

### The limits of all your accounts

When you have two or more accounts of an AI in Settings > Accounts, the popover for that AI starts with **ACCOUNTS**:
each account's 5-hour and weekly limit, with the reset time and the pace. The account in use is first and says "In use".
The others follow in the order of your list. You can only read these rows. To change the account, click the Account row
on the card. Colours are those of the other limits: amber at 80 %, red at 95 %.

A number that is not fresh never looks fresh. A reading is fresh for 5 minutes, and only when the last try worked. An
older one is dim, has no pace, and the account's row says how old it is ("2 h 10 m ago"). A limit whose reset time has
passed reads "–". The account's row also says what is wrong, if anything. When the last try failed it gives that reason,
also for an account whose last known number is 100 %:

| Words | What they mean |
|---|---|
| At its limit | the 5-hour or the weekly limit is at 100 % |
| Asking | no reading yet; Flare asks when the account's turn comes |
| Old reading | the reading's time is ahead of this computer's clock, so its age is not known |
| No limits yet | the AI answered, but gave no 5-hour or weekly limit |
| Signed out | the account has no login on this computer |
| No login to read | Flare found no login it can read, but that does not prove you are signed out (a Codex login can be in your system's keyring) |
| Login expired, renews when used | the saved Claude login has ended and Flare could not renew it; it tries again after an hour, and Claude Code renews it when you use that account |
| Login expired | the same for Codex: open Codex with that account to renew it |
| Login refused | the AI did not accept the login |
| Busy, asked again later | the AI asked for fewer calls; Flare waits 10 minutes |
| No connection | the call did not get through |
| Unexpected answer | the answer was not one Flare knows |
| Same login | the row has the same email as the account in use or a row above it, so it is not asked twice |

- **Renewed when it has ended** (Windows). A saved Claude login ends after about 8 hours without a session. Flare then
  starts Claude's own program for a second or two, with no window and no message, and that program renews the login as at
  the start of any session. It uses none of your limit. Flare does this for the account in use too, only when the login
  has already ended, and tries again after an hour when it did not work. Codex logins last about 10 days; Flare does not
  renew those.
- **After a restart** the last numbers show at once, until the first new answer. The lists show an old number dim; the card
  does not say how old it is. A limit whose reset time has passed
  shows no number until then. They are kept in `usage.json` in your Flare profile.
- **On a Mac** there is no such list for Claude: a login that is not in use can be in the keychain, where Flare does not
  look for it. Codex has the list on a Mac too.
- **Antigravity** keeps one login on this computer, so it has no list.

### How much each account has used

Two places show how much of each account's **weekly** limit is used. Neither shows the 5-hour limit.

- **The account menu** (click the Account row on the card): a small ring and the percent used. The plan is on the card's
  row and in Settings.
- **Settings > Accounts**, column **Weekly limit**: a bar, "26% used" and under it "Resets Sat 14:00" (only the time today, the date from a
  week ahead: "Resets 8 Jan 03:25").

It is the same number as Weekly on the card: 0% when nothing is used and 100% when all is used.
It is orange from 70% and red at 100%. An old number is dim, as in the popover (agy's after 6 minutes, because it is asked every 5). Until the first answer the ring or
the bar is empty, with a dash. When there is no number, a few words say why:

| Words | What they mean |
|---|---|
| Sign in again (menu), Sign in to see it (Settings) | the account is signed out, its login no longer works, or the AI refused it and the last number is over 5 minutes old |
| Renews when used | the saved login has ended and Flare could not renew it; the AI's own program renews it when you use the account |
| No weekly limit | the AI answered, but gave no weekly limit |
| Usage is off (Settings) | you turned off "Usage in the sidebar", or this AI, in Settings > Agents, so Flare asks nothing for this page |
| Not read on a Mac | a Claude login that is not in use can be in the keychain, where Flare does not look for it |
| Login changed | another login took the account's place (menu) |
| Same login, No login to read, Busy, No connection, Unexpected answer | as in the table above |

How and when the other accounts are asked is under [Claude](#claude) and [Codex](#codex).

## Settings

Settings > Agents > **Quick view**:

- **Usage in the sidebar** switches the card on or off.
- One switch per AI: **Claude**, **Codex**, **Antigravity**. Turn one off to hide its tab. An AI not found on this
  computer is greyed. The last tab shown cannot be hidden.
- Turning **Antigravity** off also puts your own agy status line back (see below).

## Claude

Two sources. The newest reading wins, whichever source it came from.

- **Your Claude account** (always on while the card shows Claude, or Settings > Accounts shows): every 2 minutes, and when you open the popover on a
  reading over 30 seconds old, Flare sends one request: `GET https://api.anthropic.com/api/oauth/usage` with
  `Authorization: Bearer <token>` and `anthropic-beta: oauth-2025-04-20`. The token is Claude Code's own login:
  `claudeAiOauth.accessToken` in `~/.claude/.credentials.json` (or under `CLAUDE_CONFIG_DIR`); on macOS the login
  keychain item of the account in use first ("Claude Code-credentials" for the default account, its own suffixed item
  for an extra one, never another account's; rule 1922). From the answer Flare reads the 5-hour and weekly limits, the
  weekly limit of each model that has its own (at most 8 besides Fable) and your extra usage (Credits). Fable is always
  shown, "–" when the answer never gave it. The plan (`subscriptionType`, `rateLimitTier`) is read from the same
  credentials file; no extra request is made for it, and it shows even when the request fails (rule 1529).
- **The status line feed** (optional): Claude Code gives its numbers to a status line command. Pipe them on to Flare
  with one line (below). It is live only while a Claude Code session runs in a Flare tab.

**Your other Claude accounts** (Windows): Flare sends the same request for each of them, with that account's own saved
login, to show [the limits of all your accounts](#the-limits-of-all-your-accounts). While the
popover or the account menu is open for Claude, or while Settings > Accounts shows, it asks one account at a time, every 2
minutes for each account. While only the card shows it asks each one every 15 minutes, so the number is there when you look. Opening one of them on a reading over 30 seconds old asks sooner. With **Switch account at the limit** on (Settings > Accounts), it also asks them every 10
minutes when none of these shows. All share one pace for each account: never twice in 60 seconds, 10 minutes after
"busy", 5 minutes after a problem with the login. That pace stays with the account when you switch.
A login that has ended is renewed first by Claude's own program (see above); Flare itself never writes one.

Sent: the token, in that one header, to `api.anthropic.com` only. No redirect is followed. Flare itself never refreshes the
token, never writes your credentials, and never logs, prints or stores the token. If it has expired, Flare does not
send it: Claude's own program renews it first.

**The endpoint is undocumented.** Anthropic can change or remove it; the popover then says "Unexpected answer".

### The status line feed

The tab menu's Compact row needs no status line: Flare's Claude plugin has a hooks module (`hooks/context.ts`, rule
1580) that sends the context in use after each turn (Claude Code 2.1.346 or newer), and the model and effort. The status line feed below is for
the 5-hour and weekly limits, and it works beside the module.

Your status line script reads the JSON Claude Code sends on its standard input. After it reads it, pipe the same text to
`flare-mcp --status-line`. Flare sets `FLARE_MCP_EXE` in every tab, so the line works in any Flare tab and does nothing
outside Flare.

PowerShell:

```powershell
$raw = [Console]::In.ReadToEnd()
if ($env:FLARE_MCP_EXE) { $raw | & $env:FLARE_MCP_EXE --status-line }
$d = $raw | ConvertFrom-Json
# ... the rest of your script, which prints the status line ...
```

sh or bash:

```sh
input=$(cat)
[ -n "$FLARE_MCP_EXE" ] && printf '%s' "$input" | "$FLARE_MCP_EXE" --status-line
# ... the rest of your script, which prints the status line ...
```

It sends only the 5-hour and weekly limits (percent used and reset time), the share of the context window in use
(`context_window.used_percentage`), the model's name and the effort level to the Flare tab it runs in, over Flare's local
control channel. The context shows in that tab's right-click menu, beside **Compact** (rule 1531), and the context, model
or effort on the tab's own sidebar row when Settings > Tabs > Second line says so; never on the card. It prints nothing, always exits 0, and stops after 300 ms at most.

## Codex

- **Login:** `auth.json` in `$CODEX_HOME`, else `~/.codex` (Windows `%USERPROFILE%\.codex`), read-only. Flare uses
  `tokens.access_token` and `tokens.account_id`. It checks the token's own expiry time first and never sends an
  expired token. Flare never refreshes it: open Codex to renew it.
- **Request:** every 2 minutes while the card shows Codex or Settings > Accounts shows, every 15 minutes while the card shows another AI: `GET https://chatgpt.com/backend-api/wham/usage` with
  `Authorization: Bearer <token>`, `ChatGPT-Account-Id: <account id>` and `User-Agent: flare`. No redirect, 10 s
  timeout. Read: the plan, the 5-hour and weekly windows, the credits balance and any extra model limits.
- **Without a request:** when the token has expired (or the login is kept in your system's keyring), Flare reads the
  newest limits Codex itself wrote in its session files (`<home>/sessions/**/*.jsonl`, the last 2 MiB of each). These
  can be old; a window whose reset time has passed reads "–". The popover says "Open Codex to refresh its login."
- **Your other Codex accounts:** the same request, each with the `auth.json` in that account's own folder, while
  the popover or the account menu is open for Codex, or while Settings > Accounts shows, and every 15 minutes while the card shows. The pace is the same as for Claude's other accounts: one at a time, every 2
  minutes, never twice in 60 seconds. Flare never refreshes or writes these logins. All Codex accounts share the session
  files, so Flare never takes the numbers in the list of accounts from there: they could be another account's.
- **The tab shows** when `auth.json` holds a ChatGPT login, or a session file holds limits. An API-key login has no
  plan limits, so it gets no tab.
- **The endpoint is undocumented.** Its shape comes from Codex's own source (read 2026-12-10).

## Antigravity (agy)

Two sources. The newest reading wins.

- **`agy usage --json`:** while the card shows agy, or Settings > Accounts shows, and no agy session has reported for 5 minutes, Flare runs your own
  `agy usage --json` at most every 5 minutes (never twice in a minute), with no window, and stops it after 20 seconds.
  While Credits is ticked it also runs `agy -p "/credits" --output-format json` and reads `remaining_credits`, at
  most once in 30 minutes (it starts agy in full). While an agy session feeds the tab, `agy usage` is quiet, so the
  credits keep their last value then. If `agy` leaves a process running, Flare waits for its output 2 seconds at most;
  after 20 seconds it ends `agy` and (on Windows) every process it started. The
  program is `agy` on your PATH, else `%LOCALAPPDATA%\agy\bin\agy.exe` (Windows) or `~/.local/bin/agy` (macOS).
- **The status line helper:** live while an agy session runs in a Flare tab. See below.

The tab shows when `~/.gemini/antigravity-cli/` exists or `agy` is found, unless agy's settings pick a Gemini API key
(`modelProvider: "gemini"`), which has no plan limits.

### The agy status line helper, and how to undo it

agy gives its quota and plan only to a status line command. To read them, Flare puts its small helper **in front of
your own agy status line**, in `~/.gemini/antigravity-cli/settings.json`. It does this only when **all** of these hold:
agy is found, the quick view is on, Antigravity is not hidden in Settings, and **you already have a status line
command**. With no status line of your own, Flare changes nothing in agy.

What it writes (Windows; macOS and Linux use the `sh` form):

```text
call C:\...\flare-mcp.exe --agy-status-line C:\...\Flare\agy-statusline.json 2>nul || (<your original command>)
```

The Windows line has no double quotes: agy turns every `"` into `\"` before `cmd` runs the line, which breaks any
quoted path (checked against agy 1.5.29, 2026-12-11). A path with a space goes in as its 8.3 short form
(`C:\PROGRA~1\...`). If no such form exists, Flare installs nothing. A command of your own that has a `"` never worked
under agy for the same reason, so Flare leaves it alone too.

On macOS and Linux it is `'.../flare-mcp' --agy-status-line '.../agy-statusline.json' 2>/dev/null || { <your original
command>`, a line break, and `}`. The brackets keep a command like `cd x && ./sl.sh` whole, so it never runs twice.
A command the brackets cannot hold safely (on Windows, a `(` or `)` not escaped with `^`, or a `"`) is left alone:
Flare installs nothing for it.

- agy names its plan (`plan_tier`, for example "Google AI Pro") a few status line runs after it starts; `agy usage`
  and `agy /credits` do not name it (checked 2026-12-12, agy 1.5.29). So agy's plan needs one agy session in a Flare
  tab; after that Flare keeps the plan name (only the name) in `flare.quickview.plans` and shows it across restarts.
- The helper passes agy's data to your own command unchanged, prints your command's output unchanged, and exits 0.
  It sends Flare only the quota and the plan, never your email, folder or conversation.
- If Flare is moved or removed, or its state file is gone, the `|| (<your original command>)` part still runs your own
  command, as before.
- Before its first change, Flare copies agy's settings file once to `settings.json.flare-bak` beside it.
- Development builds of Flare never touch agy's settings: they neither put the helper in nor take it out.
- Your original `statusLine` object is kept in Flare's profile, in `agy-statusline.json` (`%APPDATA%\Flare` on
  Windows, `~/Library/Application Support/Flare` on macOS; rule 1901). Every other key of agy's
  settings stays as it was, in its order. The file is written in one step (a temp file, then a rename).
- If you change your status line after that (a new command, or `/statusline delete`), Flare respects it.

**To undo it**, do any one of these. Each puts your original command back (other `statusLine` keys you changed since
stay as you set them) and deletes Flare's state file:

- Settings > Agents > Quick view: turn **Antigravity** off.
- Settings > Agents > Quick view: turn **Usage in the sidebar** off.
- Uninstall Flare.

## What is sent where, in short

| AI | Where to | What |
|---|---|---|
| Claude | `api.anthropic.com` | Claude Code's token, in one header; for your other accounts, each one's own token in a request of its own |
| Codex | `chatgpt.com` | Codex's token and account id, in two headers; for your other accounts, each one's own in a request of its own |
| Antigravity | nothing from Flare | Flare runs your own `agy`; what agy sends is agy's doing |

Flare keeps the numbers in memory only. No token is ever logged, saved by Flare, or sent anywhere but to the service it
belongs to. See also `PRIVACY.md` ("Usage limits").
