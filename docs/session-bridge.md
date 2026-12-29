# Session bridge: a ChatGPT dot answers your Claude sessions

Written 2026-12-05 (session bridge phases 3 and 4). Design and Phase 0 test:
`C:\Users\Admin\Documents\Claude\research\chatgpt-dots\2026-12-05-claude-session-bridge.md`.

## What it does

A ChatGPT dot (or any MCP client) reaches Flare through OpenAI's Secure MCP Tunnel and can:

| Tool | What it does | Writes? |
|---|---|---|
| `list_sessions` | Each Claude tab: id, title, folder, state, the workflows it runs (name, agents done and in all, time; rule 2042), and its pending question (id, digest, kind, text, tool, options, allowed answers) | no |
| `read_session` | The last 1 to 50 entries of a tab's conversation, each cut to 1000 characters. For a tab on a linked machine: the rows its screen shows while Claude runs there (rule 2041) | no |
| `send_message` | One line (up to 2000 characters) into a Claude tab, here or on a linked machine, also while it works (Claude queues it; the answer says `queued`) | yes |
| `answer_question` | Answers one page of an AskUserQuestion form: one option, several options, a typed answer, or the review's Submit or Cancel. For a tab on a linked machine too, when its Flare reports the question (rule 2096) | yes |
| `answer_permission` | `allow_once` or `deny` on a permission prompt, never for a tab on a linked machine | yes |

Phase 0 showed that ChatGPT does **not** ask before it calls a write tool. So Flare holds every gate itself:

- **Off until Max turns it on.** The bridge is a Flare plugin. A plugin arrives off. While it is off there is no helper
  and every tool answers "The Flare session bridge is off". Turning it off stops everything at once.
- **Only "allow once" or "deny".** Flare reads the choices on the screen when it answers. Allow once is only the choice
  that reads exactly "Yes". A "don't ask again", "this session" or "auto-accept" choice is never pressed.
- **Only the listed prompt.** An answer names the question's id and a digest of the prompt's rows (keyed anew each run).
  If the screen shows anything else (the next prompt, even with the same line and tool), nothing is pressed. A prompt is
  answered once, and never within a second of a key typed into the tab, so a repeated call cannot press a second digit
  into the next prompt.
- **Decided on the box itself.** `list_sessions` gives each prompt's `screen`: the box's own rows from its top border,
  the very text the digest covers (the tool, the whole command or edit, the choices). The hook's short preview is not
  passed on. A box with no top border on screen, or taller than 120 rows, cannot be answered.
- **Only reported options.** An AskUserQuestion answer must be one of the options the hooks reported, and the options on
  screen must match them. A digit is pressed only while the cursor is on one of them.
- **Forms, one page at a time, each key checked** (2026-12-06, rules 1500 to 1511, 1683 and 1684). A form shows one question at a
  time under its tab row, then a review. `list_sessions` says which page shows (`index` of `total`, the `tabs`, the
  `form` key). A question with several answers takes the options to tick: Flare moves the cursor with Down or Up,
  ticks with Space, then moves on: Right on Claude Code 2.1.301, Down onto "Next" and Enter on 2.1.351 (on a form of
  one question that row is "Submit", and Enter sends the answer). It never unticks, and refuses the answer when an option is ticked that
  was not asked for. A question with one answer can take a typed answer in its "Type something" row ("Type something else" on 2.1.351) (one line, at most
  500 characters, the rules of a message, not starting with a digit or a space). Its first character goes alone and must
  show in the row before the rest is typed; Enter only once the row shows exactly that text. The review takes its own
  Submit (only when it reads as complete: every question answered and listed) or Cancel, for the same form only. A
  page counts only while the widget is the lowest thing on screen: with anything under it, such as a permission box,
  nothing is pressed. Flare plans all keys from one
  reading of the screen, logs the plan before the first key, and checks the screen after every key: anything but the
  expected screen stops the answer with nothing more pressed. While an answer runs, the tab takes no other answer,
  message or input from a plugin. Not supported: notes on an option, a typed answer on a question with several
  answers, "Chat about this".
- **Only into an empty box.** A message goes only into Claude's empty prompt box, while it waits or works (rule 1802),
  never while it asks. The grey suggestion Claude shows there is not a draft (rule 2040). One line, no control or invisible characters, and never starting with `/`, `!` or `#`. Its Enter follows only when the
  box holds that text.
- **Everything is logged.** Each answer and message carried out is a line in
  `%APPDATA%\Flare\plugins-logs\session-bridge.actions.log` (time, tab, title, the whole message, or for an answer the
  key, its label, the digest and the box's rows), written before the key: no line, no key. Every refusal is in
  `session-bridge.refused.log`. The two roll apart (4 MB and 256 KB, then `.log.1`), so refused calls cannot push a
  real action out. The helper's own notes are in `%APPDATA%\Flare\plugins-logs\session-bridge.log` (on a Mac
  `~/Library/Application Support/Flare/plugins-logs/`).
- **Not for programs inside Flare (defence in depth, not a boundary).** Flare's control channel never gives these powers
  to the agent (rule S3); only a plugin that holds `input`, `tabs` and `sessions` gets them. The helper's pipe is
  owner-only, so any program that runs as you could reach it. The helper therefore refuses a client that runs under
  Flare (an agent in a tab, or anything it starts), and fails closed: a client that has ended, cannot be read, or whose
  parent has ended and that started after Flare (how a program would hide that a tab started it) is refused unless its
  chain ends at Windows' shell (`explorer.exe`). On a Mac (rule 1952) launchd adopts every orphan, so a parent of
  launchd counts as ended: an orphan made after Flare is refused unless it is an app in `/Applications` or
  `/System/Applications` (a terminal) or a process of another user (`sshd`); the walk reads every start, root's
  `login` included. A program you run outside Flare can still use it while the plugin is on: that is the tunnel's way
  in. **This is not a boundary.** A program in a tab can still ask Windows to start a
  program for it (a scheduled task, WMI, the shell; on a Mac `open -a`, `osascript`, a launchd job, or an app it puts in `/Applications`, which an administrator account may write), and that program
  is not under Flare. A real boundary needs a
  secret the agent cannot read, or a confirmation in Flare for each action: that is Max's decision (open).

## How it fits together

```
ChatGPT dot -> OpenAI -> tunnel-client (on the PC) -> flare-session-bridge.exe --mcp (stdio)
            -> owner-only pipe -> flare-session-bridge.exe --helper (started by Flare, holds the plugin token)
            -> Flare's control channel: tabs.list, session.read, tabs.answer, tabs.send
```

On a Mac the pipe is a Unix socket, `<per-user temp folder>/flare-ctl/local-<hash>-<hash>.sock` (0600, in the 0700
folder Flare's channel uses; rule 1951), and the program has no `.exe`. The plugin token stays in memory in the helper. It is never written to disk and never crosses the local pipe.

## Set it up

1. **Build the plugin** (installs nothing):
   ```
   pwsh crates\flare-session-bridge\pack.ps1
   ```
   It prints a folder (`...\session-bridge`) and a zip.
2. **Install it in Flare.** Settings, Plugins, Install from file, pick the zip. Or copy the `session-bridge` folder into
   `%APPDATA%\Flare\plugins\`. It arrives **off**.
3. **Copy the program for the tunnel.** Copy `flare-session-bridge.exe` from the folder to
   `%APPDATA%\FlareBridge\flare-session-bridge.exe`. The tunnel then never holds the plugin's own copy open, so Flare
   can update or remove the plugin.
4. **Point the tunnel at it.** In `%APPDATA%\FlareBridge\start-tunnel.ps1`, change the `$server` line from the Phase 0
   test server to:
   ```powershell
   $server = ((Join-Path $here 'flare-session-bridge.exe') -replace '\\', '/') + ' --mcp'
   ```
   Then restart the tunnel (stop `tunnel-client`, run `start-tunnel.ps1` again). Nothing else in the script changes: the
   tunnel id and key stay where they are. `toy_mcp.py` is no longer used. **Start the tunnel outside Flare** (a
   scheduled task, or a Windows Terminal window): one started from a Flare tab runs under Flare, and the helper refuses it.
5. **Turn it on.** Settings, Plugins, Session bridge. Flare shows what it asks for (Tabs, Sessions, Input, Run its own
   program). Turning it on is your approval. Turn it off to stop the bridge at once.
On a Mac: `sh crates/flare-session-bridge/pack.sh` builds the folder and zip (its `plugin.json` is
`plugin/plugin.macos.json`, with `helpers.macos`; rule 1953). Install it the same way, copy `flare-session-bridge` out
of the plugin folder for the tunnel, and start the tunnel from a Terminal, iTerm or ssh window (or before Flare starts).
A tunnel run in a tmux server or launchd agent started after Flare is refused, as an orphan made after Flare.

6. **In ChatGPT**, refresh the "Flare-Bridge" plugin's tools so it sees the five new ones.

Suggested dot instruction: "Check my Claude sessions in Flare. Answer a permission prompt with allow_once only when the
command is clearly safe and read-only; otherwise deny or tell me. Never send a message unless I asked for it."

## Check it

- Without the plugin on, any tool says the bridge is off.
- With it on, `list_sessions` lists the Claude tabs. Every write shows up in `session-bridge.actions.log`.

## Not verified yet

- That one digit key answers a permission prompt and an AskUserQuestion in the live Claude Code TUI. Flare's own
  question detection already treats a digit as a key that settles a question (`flare_agent::question::answers_question`),
  but no test drove a live prompt. Check by hand once: a harmless Bash prompt, `answer_permission` with `allow_once`.
- That `PermissionRequest` fires for every permission prompt. A permission answer needs the hook's tool; without it
  Flare refuses (the safe direction).
- That `/`, `!` and `#` are all of Claude Code's input prefixes that do something other than send a message.
- One digit picks an AskUserQuestion option: verified live on 2026-12-06 (Max's dot answered Blue for Color, and the
  form moved on to its next question).
- Forms: MEASURED on 2026-12-17 with Claude Code 2.1.351 (`tools/question-probe`: a hidden ConPTY, pyte, a fake local
  API, outside traffic blocked; fixtures `crates/flare-agent/tests/fixtures/question_screens_measured.json` and
  `crates/flare-term/tests/fixtures/question_form3_raw.json`). Max's live test that day failed because 2.1.351 redrew
  the widget, and every reader matched only the 2.1.301 tab row, so a page had no digest. What 2.1.351 does:
  - The tab row has no glyphs: `  Ask  Fruits ✔   Colour   Days   Submit`, an answered tab ending in `✔`, straight
    under a full-width rule. A form of one question shows `  Ask · Fruits`: no Submit tab, no review; its page with
    several answers ends in a "Submit" row that sends the answer, and a digit or Enter on a one-answer lone question
    sends it at once.
  - No "Chat about this" row and no rule under the options; the typed row reads "Type something else".
  - The hint changes with the cursor's row and the width ("↑/↓ to navigate · ←/→ to switch · space to toggle · esc to
    cancel" on an option with a check box, "enter to confirm · ctrl+g to edit in Notepad" on the typed row, "enter to
    confirm" on Next, "enter to select" on a one-answer option); none says "Enter to select" on a page with several
    answers. The digest leaves the hint out.
  - Down and Up move the cursor one row (as derived). Down goes on from the typed row to Next and stops there; Up on
    the first option wraps to the typed row.
  - Space ticks the cursor's row and its tab gets `✔` at once. A digit on a page with several answers toggles that
    option (it does not move on); on a one-answer page it picks and moves on. Enter on an option with a check box
    toggles it; Enter on Next moves on; Enter on the empty typed row moves the cursor to Next.
  - Right moves on only from an option's row (with or without ticks); on the typed row or Next it does nothing, and on
    a form of one question it moves the cursor onto "Submit". Left back onto a page keeps its ticks (as derived).
  - Typing on the typed row replaces "Type something else" at once (no Enter or Space first); on a page with several
    answers the row ticks itself. Enter there sends a one-answer page's typed text and moves on. A long typed answer
    wraps onto indented rows.
  - The review has no heading and no warning: `  Fruits:  Apple, Cherry` rows by tab label (a question left out reads
    "Not answered", a long answer wraps), then "1. Submit answers" and "2. Cancel". A one-answer question answered
    earlier shows its option as `Small ✔` when you go back to it.
  - End to end: `crates/flare-term/examples/question_drive.rs`, run by `tools/question-probe/drive.py`, drove a real
    claude with Flare's own pty, terminal model, reader and planner, each key checked by `check_step`; the fake API got
    Apple+Cherry, "teal" and Monday+Friday (and Apple+Cherry for a form of one question, and at 80 columns).
  - Review of 2026-12-17: the same run with `"tui": "fullscreen"` in the sandbox settings (Max's own setting) adds
    blank rows between the tab row, the question, the options and the hint; it reads the same, and `drive.py` drove it
    to the same answers at 120 and 60 columns and for a form of one question. At 60 columns the hint wraps ("... esc
    to" / "cancel"); it fits at 70 and 80. `looks_like_question` now takes the wrapped hint (rule 1683). `probe.py`
    cannot set `tui` yet: the review ran it through a wrapper over `probe.sandbox`, and no fixture holds a fullscreen
    shot.
  - Still unknown: the active tab's highlight (colour only, not read); the permission box of 2.1.351 (not
    re-measured). The 2.1.301 layout is still read as before.
  - Live miss of 2026-12-17, NOT reproduced (rule 1684). On build 49ae9f57 Max's real tab (fullscreen, auto mode,
    about 150 columns) showed a three-question form, and `tabs.list` gave only `id`, `kind` `choice` and `tool`: the
    screen read as `unknown`. `probe.py --like-max` and `drive.py --like-max` then ran his own `settings.json` (hooks
    made inert, `tui` fullscreen), a copy of the installed Flare claude-plugin (without flare-mcp), `--permission-mode
    auto` and `default`, at 150 by 45, 42 and 24 rows, and with a long reply before the form; a background shell and
    a background subagent running while the form showed only in `default` mode (in auto mode the fake gateway's
    classifier blocks the tool call). Every page had nothing under the hint (the auto-mode footer and the prompt box are hidden
    while the form shows), and the hub's own watch (`QuestionWatch` on Flare's emulator, in `question_drive`) read
    each page within 150 ms, with no output while the form waited. Fixture run `max150`. Not covered by the sandbox:
    Remote Control connected, a real login and model, flare-mcp's hooks and MCP server, his real hooks and his other
    plugins. So a
    question that reads `unknown` now writes one `question-unread` line to `diag.jsonl` (once a question, when a plugin
    reads it after a settled look or 2 s into the question): whether the watch looked since the question began,
    whether a look is pending, the alternate screen, where the tab row and the hint are (or a tab row's words without
    the rule above), and the shapes of the rows under the hint (letters `a`, digits `9`, no words). The next miss says
    which of these it is.
  - A cause that gives what both live misses gave (2026-12-17 and 2026-12-19), found 2026-12-19 on 2.1.353 (rule 1795): a session
    with a name draws a rule with that name under the hint, and every question in it read as `unknown`. The sandbox had
    run only sessions without a name. Max's form at 90 columns gives exactly his result with `--name` and reads whole
    with the fix; whether either of his tabs had a name is not known. Also measured and fixed: plan mode's "Planning: <file>"
    rows, and a tab row wrapped in a narrow tab. Fixture runs `test4-90-named`, `test4-40-longname`, `plan1-named`,
    `test4-90-planmode`, `wide4-60`, `wide4-40-short`. `question_drive` answered real forms to the end in a named
    session (also fullscreen, with wide characters in the name), in plan mode and with a wrapped tab row.
  - Not answerable: a tab too short for the whole form. Claude Code shows "↓ 3 more" in place of options (the words are
    read, an answer is refused) or cuts the form's top off ("↑ 1 more line", `unknown`). While a tab is being resized
    its rows are cut at the new width until Claude redraws (under 100 ms in the sandbox): they read as `unknown` or as a
    question with words missing, which matches no report, so it has no options and nothing is pressed. Whether Flare's
    grid can stay narrower than the pty for longer was not examined.
  - A named session also hides the "1 shell still running" line from `background.rs`, which looks for the prompt box's
    plain top rule. Not changed here.
- Forms, also unknown: a typed answer that stops after its text was typed leaves that text in the row: the person
  clears it, and the bridge refuses a typed answer while the row holds words. A review question longer than 500
  characters cannot be matched with the hooks' cut words, so that review is not answerable.
- `tabs.send` answers `enter: true` when the Enter is scheduled, not pressed. A skipped Enter is logged and leaves a
  draft, and later sends are `busy` until it is cleared.
- The permission box's layout: that its top border is a solid rule from the first column and every row inside it is
  indented. The tests paint it that way; no measured screen backs it. If the live box differs, nothing is answerable
  (the safe direction).
- That a long message shows in the box as itself or as `[Pasted text #n ...]`. If Claude Code shows it another way, the
  Enter is skipped and logged.
- That an invisible character in front of `/`, `!` or `#` would still start a command: it no longer matters, since
  `tabs.send` refuses every invisible character. Still untested: a trailing `\` (Enter becomes a new line), `@` (a
  completion menu may take the Enter) and `&`.

## Files

- `crates/flare-session-bridge/`: the program (`src/mcp.rs` the MCP side, `src/relay.rs` the five tools, `src/link.rs`
  the pipe and the link to Flare, `src/macos.rs` the Mac process facts), the plugin manifests (`plugin/plugin.json`,
  `plugin/plugin.macos.json`), `pack.ps1` and `pack.sh`. The Mac socket: `crates/flare-ctl/src/uds.rs`.
- Flare's side: `tabs.answer` and `tabs.send` (`docs/surfaces/protocol.md`), `crates/flare/src/plugin_answer.rs`,
  `crates/flare/src/appctl/answer_glue.rs`, `crates/flare-agent/src/live_prompt.rs`, and for forms
  `crates/flare-agent/src/form_widget.rs` (the page reader, the key plans and the step check), and
  `crates/flare-agent/src/question_widget.rs` (the tab row and review of both layouts).
- `tools/question-probe/`: measures Claude Code's form screens and drives a real claude end to end (README there).
- Regression rules 1444 to 1452, 1500 to 1511, 1683 and 1951 to 1953 (`docs/regression-rules.md`).
