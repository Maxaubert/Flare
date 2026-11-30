# The status line feed for the sidebar quick view

The quick view at the foot of the vertical sidebar shows your Claude usage limits and the context of the tab in front
(issue #354; spec `docs/superpowers/specs/2026-11-30-sidebar-quick-view-design.md`). Claude Code gives these numbers
only to a **status line** command, so your status line script passes them on to Flare with one extra line.

## The quick view

A card at the foot of the vertical sidebar, above New tab. Click it (or focus it and press Enter or Space) to choose
what it shows, in which order, and whether it draws ticks or dials. Items: 5-hour limit, Weekly limit, Context (of
the tab in front), Agents working, RAM and CPU. Values turn amber at 80 % and red at 95 %. Switch it off in Settings >
Agents > Claude Code > Usage in the sidebar. It shows only with vertical tabs and an open sidebar.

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
  reset time) and the context percent. Nothing leaves your PC.
- Not sent: your prompt, the model, folders, the transcript path, costs, the session id or anything else in the JSON.
- The limits are your account's, so the newest reading from any tab is shown. The context is per tab.
- Flare keeps the numbers in memory only. After Flare restarts, the quick view shows "–" until a status line runs
  again, which happens with any Claude activity.

## It never slows your status line

`flare-mcp --status-line` prints nothing, always exits 0, and stops after 300 ms at most even when Flare does not
answer (about 15 ms when it does). Outside a Flare tab it returns at once. The same numbers are not sent again within
2 seconds.

## Where the numbers come from

Claude Code passes `rate_limits.five_hour`, `rate_limits.seven_day` (each with `used_percentage` and `resets_at`) and
`context_window.used_percentage` to the status line command (keys seen in a real run, 2026-11-30). `five_hour` can be
missing or null, for example before any use in a new window; the quick view then keeps its last reading until that
reading's reset time passes, then shows "–".
