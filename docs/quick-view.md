# The sidebar quick view: where its numbers come from

The quick view at the foot of the vertical sidebar shows your Claude usage limits and your PC's numbers
(issue #354; spec `docs/superpowers/specs/2026-11-30-sidebar-quick-view-design.md`). There are two sources:

- **The status line feed** (below): Claude Code gives the numbers only to a **status line** command, so your status
  line script passes them on to Flare with one extra line. It gives the limits, but only while a Claude Code session
  in a Flare tab runs.
- **Your Claude account** (opt-in, see "Read limits from your Claude account"): Flare asks Anthropic for the limits
  every 2 minutes, so they stay current when you use Claude on your phone or the web.

## The quick view

A card at the foot of the vertical sidebar, above New tab. It has two sections, **Claude usage** and **Performance**,
each drawn as bars or as half dials. Click the card (or focus it with Tab and press Enter or Space) to choose what it
shows:

- Tick an item to show it. The last item on the card cannot be unticked, so the card can always be clicked again.
- Each section has its own **Bars | Dials**.
- Drag an item by its grip to move it inside its section (it cannot leave it), or drag a section's grip to put
  Performance above or below Claude usage. The other rows slide aside while you drag. Keys: Alt+Up and Alt+Down move
  the item, Alt+Shift+Up and Alt+Shift+Down move its section.

Claude usage: Weekly limit, Fable limit (read from your Claude account only, so it needs "Read limits from your
Claude account" on), 5-hour limit, Agents working. Performance: CPU, CPU cores,
RAM, GPU, VRAM, GPU temp, CPU temp, Disk (the system drive), Disk activity, Network, Battery and Uptime. An item your
computer cannot read (no GPU counters, no battery, no CPU temperature source) is not listed. On a Mac, GPU, VRAM, GPU
temp, CPU temp and Disk activity are not read. The numbers are read every 2 seconds, and only those on screen.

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
offered: they belong to one session, and the card is for the whole app (Context was removed on 2026-11-30, rule 1418;
a saved choice that still names it simply drops it).

By default the card shows Weekly limit and Fable limit as bars, and CPU, RAM and GPU as dials. CPU temp is not ticked
by default: tick it in the popover (it is listed where a monitor reads it). A choice you saved before CPU temp existed
gets it unticked at the end of Performance. Percent values turn amber at
80 % and red at 95 %; a temperature at 80 °C and 95 °C; a battery when it runs low. Switch the card off in Settings >
Agents > Claude Code > Usage in the sidebar. It shows only with vertical tabs and an open sidebar.
Tabs that scroll on under the card fade out as they go.

## Set it up

Your status line script already reads the JSON that Claude Code sends on its standard input. After it reads it, pipe
the same text to `flare-mcp --status-line`. Flare sets `FLARE_MCP_EXE` in every tab, so the line works in any Flare
tab and does nothing outside Flare.

PowerShell (a `statusLine` command such as `powershell -File statusline.ps1`):

```powershell
$raw = [Console]::In.ReadToEnd()
if ($env:FLARE_MCP_EXE) { $raw | & $env:FLARE_MCP_EXE --status-line }
$d = $raw | ConvertFrom-Json
# ... the rest of your script, which prints the status line ...
```

sh or bash (macOS, Linux, Git Bash):

```sh
input=$(cat)
[ -n "$FLARE_MCP_EXE" ] && printf '%s' "$input" | "$FLARE_MCP_EXE" --status-line
# ... the rest of your script, which prints the status line ...
```

No status line yet? Make a small script with one of the forms above that ends by printing a short line, and set it as
`statusLine` in `~/.claude/settings.json` (see Claude Code's status line docs).

## What it sends, and what it does not

- Sent to the Flare tab it runs in, over Flare's local control channel: the 5-hour and weekly limits (percent used and
  reset time). Nothing from the feed leaves your PC.
- Not sent: your prompt, the model, folders, the transcript path, costs, the context, the session id or anything else
  in the JSON.
- The limits are your account's, so the newest reading from any tab is shown.
- Flare keeps the numbers in memory only. After Flare restarts, the quick view shows "–" until a status line runs
  again, which happens with any Claude activity (or, with "Read limits from your Claude account" on, until the first
  answer from your account, a moment after the card shows).

## It never slows your status line

`flare-mcp --status-line` prints nothing, always exits 0, and stops after 300 ms at most even when Flare does not
answer (about 15 ms when it does). Outside a Flare tab it returns at once. The same numbers are not sent again within
2 seconds.

## Where the numbers come from

Claude Code passes `rate_limits.five_hour` and `rate_limits.seven_day` (each with `used_percentage` and `resets_at`)
to the status line command, among other keys (seen in a real run, 2026-11-30). The feed reads only those two. `five_hour` can be
missing or null, for example before any use in a new window; the quick view then keeps its last reading until that
reading's reset time passes, then shows "–".

## Read limits from your Claude account (added 2026-11-30)

The status line feed moves only while a Claude Code session in a Flare tab is active. Use Claude on your phone or on
claude.ai and the card goes stale. Switch on **Settings > Agents > Claude Code > Read limits from your Claude account**
(or press "Read from your account" in the quick view's popover) and Flare reads the limits from your account instead.
It is off until you switch it on.

What it does:

- Every 2 minutes while the card shows (and once at once when you switch it on, when the card appears, and when you
  open the popover on a reading more than 30 seconds old), Flare sends one request:
  `GET https://api.anthropic.com/api/oauth/usage` with the header `Authorization: Bearer <token>` and
  `anthropic-beta: oauth-2025-04-20`. Nothing runs while the switch is off or the card is hidden.
- The token is Claude Code's own login: `claudeAiOauth.accessToken` in `~/.claude/.credentials.json` (or under
  `CLAUDE_CONFIG_DIR`); on macOS the login keychain item "Claude Code-credentials" first, then that file.
- From the answer Flare reads only `five_hour` and `seven_day` (percent used and reset time). Everything else in it is
  ignored.

What it sends, and what it does not:

- Sent: the token, in that one header, to `api.anthropic.com` only. No redirect is followed, so it cannot go anywhere
  else. Nothing else about you, your PC or your tabs is sent.
- Flare never refreshes the token, never writes your credentials, and never logs, prints or stores the token. It holds
  it only for the request. If the token has expired, Flare does not send it: it waits until Claude Code renews it (the
  next time you use Claude Code) and tries again when the credentials file changes, or after 5 minutes.

When it cannot read:

- The popover says why at its foot: "Not signed in to Claude Code.", "Login expired, renews when Claude Code runs.",
  "Anthropic is busy, trying again at 14:20." and so on. While the limits read fine, the popover has no foot at all.
- Anthropic busy (429 or a server error): the next try is in 10 minutes. Login refused (401 or 403), no login or an
  expired one: the next credentials change or 5 minutes. No connection: the next 2-minute tick. Never more often than
  once a minute, whatever happens.

Both sources together: the newest reading wins, whichever source it came from. A null limit (for example a 5-hour
window with no use yet) keeps the last reading until its reset time passes. With no limits reading at all, the
popover's foot says what it waits for and offers "Read from your account" (while that is off) and "How to set it up".

**The endpoint is undocumented.** Anthropic can change or remove
it at any time; the popover then says "Unexpected answer" and the status line feed keeps working. Checked with a real
call on 2026-11-30 (`crates/flare/tests/fixtures/usage_api_sample.json`). Code: `crates/flare/src/usage_api.rs`, rules
1408 to 1411 in `docs/regression-rules.md`.
