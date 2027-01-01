# The chat's engine: `crates/flare-chat` (2026-12-28)

A chat with Claude Code or Codex with no terminal between them. The crate has no window and no web engine. The app's side is
"In the app" below. The crate is the crate `fb-agents` of Flare Browser at its commit 63088c6, under a new name, plus what Flare
needs. Names and shapes are the same on purpose: carry later changes over by hand, in both directions.

| Part | What it does |
|---|---|
| `event` | What a tool says (`Event`) and what the person answers (`Reply`), the same for both tools |
| `chat` | The chat as a page draws it, built from the events: an answer's text and steps in their order, and the turn's time |
| `step` | What a step is (read, search, run, edit, web, agent) and what an edit changes |
| `page` | The page that draws a chat, and what it and the app say to each other ([chat-page.md](chat-page.md)) |
| `claude`, `codex` | Each tool's own lines to events, and answers to lines. No process in them |
| `run` | The process: its start, its pipes, its end |
| `handoff` | A shortened copy of a chat for a tool that was not in it (16,000 tokens) |
| `attach` | Pictures and files of a message, with limits |
| `offers` | The "/" menu: which commands and skills are of use here, and a message as its tool wants it |
| `history` | What was said in a session before, from Claude's own file |
| `input` | What a step was given, at most 32 KiB of it |
| `writer` | Who writes to a session now: the terminal, the chat, or nobody |

`fb-agents` has no `attach`, `history`, `input` and `writer`. There, `Run::start` takes an `adopt` that puts the process in the app's
job; here `flare_proc` holds it. Its app puts the secrets in Codex's settings itself, and its question ids have no talk in them. Since 2026-12-29 it also has no `Event::NotTaken`, `Model`, `Refused`, `Gone`, `Why` and `Behind`, and its
`offers` are in its app.

## What the app calls

| When | Call |
|---|---|
| The person sends | `offers::said(agent, &chat.commands, text)`, then `Chat::sent_with` with the person's own words and `Run::say_with` with those of `said`. `alone`: put nothing before it |
| The person answers | `Head::takes` (of the chat that the message names), `Run::reply`, and when that says yes `Chat::replied`. `Chat::answered` alone would lose the answer |
| The person stops | `Run::stop`. False: nothing runs, so nothing will end |
| The person picks a model | `Run::model` and `Chat::pick_model`. `Head::model` stays the one of the start |
| The person picks a mode | `Run::mode`. The chat shows it once the tool says so. False: this tool has none |
| Each event | `Chat::apply`, and after `TurnEnd` and `Closed` also `Chat::take_unsent` |
| `Closed`, while messages wait for the next process | `Chat::closed_before` with their ids: they stay as they are |
| The page says `commands` | See "The '/' menu". Set `Head::offers` to `Asked`, then to `Ready` or `Failed`: the page asks again only for a new "/" |

## A stop, and what was not taken

- A stop drops the messages that the tool had not taken. The engine names each (`Event::NotTaken`), marks it in the chat
  (`Item::Mine`, `unsent`) and gives it back once (`Chat::take_unsent`). A process that ends gives its own back too. A
  message said after the stop is the next turn's and stays. A turn of Codex that was done before the stop came answered the
  message it began with: that one is not given back.
- A tool may take one after all: `Took` comes late, and the mark goes. A copy for another tool leaves unsent messages out.
- **A stop has 10 s.** A tool that has not ended its turn by then is ended, and `Closed` says why. The next message
  resumes the session. That is also so while the tool still starts: with no session saved yet the resume fails with
  `Lost::Unknown`, and the app starts a new one. A second stop gives no more time.
- With nothing to stop, `stop` does nothing: a failure of the next turn never reads as a stop.

## A start

- `claude::Start::args` or `codex::Start::args` gives the arguments. The app's own go in `extra`, and stand last.
- `run::environment` gives the variables. It is `pty_env`, so the plugin, `FLARE_MCP_EXE` and the tab's token come as in a
  shell. **A secret goes in a variable, never in an argument**: other programs can read an argument.
- `Place::program` is a whole path. Finding it is the app's job (`accounts.rs`, `program_here`). An npm `.cmd` works: the
  whole tree is held, not only the script.
- The process has no window. All that it starts ends with it, and with Flare (rule 1053): a kill-on-close job on Windows,
  a session with a guard on macOS. The app's `main` sets the guard's entry already.
- `Run::start`, `Run::end` and `Attachments::add` wait for the system or the disk: call them on a worker.

## The end, and who may write

- `Event::Closed` ends the talk. It waits for the process **and all that it started**, but 30 s at most: then it comes with
  an error that says so.
- **`Event::Gone` is the last event and the only one that frees the session.** It comes right behind `Closed`, or later for a
  process that the system could not end. Never start the next process for a session before it.
- `Run::end` waits 30 s too, and says false when the process is still there.
- `Run::finish` closes its input: it ends the turn and then itself. A background task can hold it for long. Give it a time,
  then call `Run::kill`. A process that closes its output and stays is ended after 5 s.
- One program can get out: on Windows with `CREATE_BREAKAWAY_FROM_JOB`, on macOS as a daemon that left the session at once.
  `Gone` does not wait for it, also when it holds the tool's output open.
- Two processes on one Claude session lose messages with no word about it. `Writers` has one writer per session:
  1. The chat calls `take` and gets `Wait`, because the terminal has the session. The app ends the terminal's process.
  2. When that process is gone, `gone` (for the chat's own process `heard`, with each of its events) gives the chat's ticket back. Only now the chat starts. The way back is the same.
- `Event::Session` can name another session later (`/clear`). The process may still write to the one before, and nothing says
  when it has stopped. So the app takes a second ticket for the new one and keeps both until `Gone`. `Writers::moved`
  frees the old one at once: do not call it while the process runs.
- `Event::Behind(true)`: work goes on after the turn (a background task, a planned wake-up, a watch). Do not end a quiet
  process then. `false` comes when its tasks are over. A wake-up or a watch has no end that we hear: it holds until the
  process ends.
- `Writers` does not know a tool that runs outside this Flare. Codex refuses a second process by itself, Claude does not.

## Claude Code: JSON lines over pipes

`claude -p --input-format stream-json --output-format stream-json --verbose --include-partial-messages
--include-hook-events --replay-user-messages --permission-prompt-tool stdio`, with `--resume <id>` or `--session-id <id>`.

- `stdio` is not in the documentation. Without that flag a permission question is refused with no word to us.
- `can_use_tool` asks: a permission, `AskUserQuestion` or `ExitPlanMode`. `set_model`, `set_permission_mode` and
  `interrupt` are requests of ours. A `set_model` leaves the person's saved default alone, a typed `/model` does not.
- `suppress_always_allow_rule`: no yes for the chat is offered. `decision_reason` and `blocked_path` are shown.
- An agent can work on after the turn. Its open question gets a no at the turn's end, as its card goes then.
- **Its own slash commands** (`/context`, `/compact`) answer before their message comes back, and some only in a replayed
  message with `local_command_run`. `command_lifecycle` says which message began, and `<synthetic>` marks such an answer, so
  it stands under its command also when another message waits.
- `set_model` and `set_permission_mode` get a yes (`Event::Model`, `Event::Mode`) or a no (`Event::Refused`).
- Several picks of one question go back as one text, joined with ", " (`Reply::picks`).
- A plan: `Allow` leaves the mode to Claude (the app never sends it so), `AllowAs` names the mode to go on in, `DenyWith` carries the person's words.
- Hook output comes as `Event::Other` with the kind `system/hook_response`. Flare's state marks have to be read from
  there: Claude ignores `terminalSequence` in `-p`.
- `init` comes with the first message only, but a start hook names the session before that (`Event::Session`).

- **Why a turn failed** comes as `Event::Why` right before its `TurnEnd`: Claude's own word (`rate_limit`,
  `authentication_failed`) from the `error` of its message, else `rate_limit` for a result with `api_error_status` 429. It is
  never read out of the text.
- After a `compact_boundary` and in another session `Usage::context` is not known until the next answer.

## What was said before: Claude's session file

`history::find` and `history::newest` read `projects/<folder>/<session>.jsonl` in Claude's folder, from its end, on a worker. The
file is Claude's: nothing writes to it. [convo.md](convo.md) has more about its form.

- **A part** has 200 items or 4 MB of what is drawn, and begins at a message of the person's. One turn of more than 32 MB is cut.
  `Past::before` is the place where the next one ends. A line of more than 8 MB is passed over.
- Each turn is played into a `Chat` with the events of a live one, so its steps, diffs, answers and times are the same.
- **A line that is not known says nothing.** A file with nothing that is known gives no items: the app says so in one line.
- A turn with no end in the file (its process died) is `Failed` with `history::CUT_OFF`, never "You stopped".
- A message that the person took back before an answer (the next message follows the same line) is not drawn, also when that next
  one is in the part after it. A part with nothing to draw brings the one before it.
- A message said while a turn ran stands only in an `attachment` of the type `queued_command` (`commandMode` `prompt`).
- A message from a chat has `promptSource` `sdk` and no `origin`. One of a background task or of another agent has its own `origin.kind`:
  it begins a turn and is not drawn.
- Left out: thinking, what steps gave, `isMeta`, `isSidechain`, the summary of a compaction and what a `!` command printed.
- **The order is that of the file.** Turns that the person took back in the terminal (a rewind) are still in it, and are drawn.
- A picture has no name there: the chat says "Picture".
- Looked up in 80 local files of 2.1.325 to 2.1.358 on 2026-12-29: names of fields, types and closed words only, no text.
- Codex: nothing reads its history yet. `thread/resume` gives the turns; `Past` and `Desk::past` would take them as they are.

## Codex: `codex app-server`, JSON-RPC lines

- `initialize`, `account/read`, then `thread/start` or `thread/resume`, then a `turn/start` per message.
- A message during a turn is a `turn/steer`. Only its own `userMessage` item says that it was taken.
- Codex hands its environment to every command it runs. `Start::secrets` names what they must not see, and the tab's token
  is always one: `shell_environment_policy.set.<NAME> = ""` in the thread's settings.
- Codex counts its questions from 0 in each process. Our id for one also has the talk in it (`codex-<talk>-<id>`), so a late
  yes never answers a question of the next process.
- **Why a turn failed** is Codex's own `codexErrorInfo`: `usageLimitExceeded` is `rate_limit`, `unauthorized` is
  `authentication_failed`, any other one says nothing. Right before it comes `Event::Resets` with the second of the clock at
  which the used-up limit resets, from `account/rateLimits/updated`. That one says only what changed: a window it leaves out
  is as it was.
- **When Codex names the answers that it takes** (`availableDecisions`: "Ordered list of decisions the client may present for
  this prompt", its schema), the chat gives only those. With no list, or null, it takes each one. A yes for the chat is
  offered only when `acceptForSession` is in the list. With no `decline` there, a no is `cancel`, which ends the turn too.
  With no `accept` the chat has no yes to give: Codex gets a no at once, and the chat says so (`Refusal::Answers`).
- **Codex takes any text as its folder and does not look.** The chat opens and answers, and the first command that it runs
  fails: "The directory name is invalid" (os error 267). That was seen once on 2026-12-27. A test tool had read the folder
  from a pipe and left a line end behind it. A folder that is gone gives the same error, and so does one with a path of more
  than 258 characters, also when Windows has long paths on. So `folder::start_folder` looks before each start, and both the
  process and `thread/start` get what it gives: the system's slashes, none at the end, no `\\?\` before a drive (`codex.cmd`
  would start in the Windows folder with that). A folder that would be another one without `\\?\` (its name ends with a dot
  or a space) is refused.
- A refused model fails its turn, and it would fail each one after it. When the error names the model, the one before is on
  again and `Event::Refused` says so. A model counts as good once a turn with it was done.
- A skill is `$name` in a message. `offers::said` makes it from `/name`.
- The person's own Codex settings decide what it may do. It has no mode here, and it takes no words with a no.
- `forget_codex` deletes **every** session of a folder. It is for a folder that belongs to one chat. Flare's chats work in
  the person's own folders, so Flare must not call it.

## What comes out

- A word that the crate does not know is `Event::Other`, with the tool's name for it and its raw JSON. It never ends the
  run. It can hold what the person or a page wrote: never log it.
- A request that nobody here can answer gets a no, or the turn would wait for ever. For a form of an MCP server the chat
  has a note, so the person knows.
- **Answered questions stay** (`Item::Asked`), and what the tool says next is an answer of its own. They go along in the
  copy for another tool. **The answer to a secret question is kept nowhere**: `Chat::replied` writes "Answered" in its place.
- Steps that tell the person nothing get no line (`claude::quiet`): the question itself, the search for a tool, a look at
  a page of Flare Browser. Their questions for permission show as before.

## The "/" menu

- A Claude that runs says its commands itself (`Event::Commands`). Before that, `run::claude_commands` and
  `run::codex_skills` ask in a short process of their own, in the tab's folder, with no message. Give the answer to the chat as
  `Event::Commands`. Codex never says its skills by itself, so they are read so also while it runs.
- The third argument of both says that nobody waits any more. It is asked each 100 ms, and the process ends then.
- **Ask Claude only in a folder that the person trusts.** `-p` runs the folder's hooks and MCP servers without a question.
  Give `environment` no tab and no control channel for it, or its start hooks speak for the tab.
- Commands that need a terminal are left out (`HIDDEN` in `offers.rs`). `/clear` and `/init` stay: `/clear` is Claude's own
  and comes back as `Event::Session`.
- A command must go alone: with a copy of another chat before it, it is plain text.
- `Usage::context` is what the newest answer had in its context. `turn` leaves out the tool's own agents. Claude says the
  window and the turn's tokens at a turn's end only, Codex with each answer.
- Pictures: PNG, JPEG, GIF, WebP, known by their first bytes. For Claude 3.75 MB each and 15 MB together go in the message,
  a bigger one goes by its path. Codex reads pictures from their paths. Other files are named under the person's words, and
  the tool opens them under its own permissions. 20 files at most.

## In the app: `chat_ctl.rs` and `appctl/chat_glue.rs`

`Desk` holds every chat of the window: its `Chat`, its process, its sessions and its draft. It knows no window. It says what
is to be done (`Act`), and `chat_glue.rs` does that. Everything from a thread or the page comes as a `ChatMsg`.

**What is a chat.** One setting says it for new tabs: "New tabs open in" (Settings > Agents), Terminal or Chat
(owner, 2027-01-01). There is no second switch. The values of the two rows of before are both still read
(`chat_prefs::new_tab_opens_in`).

| How a tab opens | In chat mode |
|---|---|
| New tab button, Ctrl+T, the start screen, "New tab" of the empty space's menu | chat |
| A folder of the arrow menu, "New tab here" in the folder window or in a tab's menu | chat |
| A folder dropped on the window, a new worktree | chat |
| `flare open --claude` | chat, but a terminal with Remote Control |
| A folder from Explorer or the command line | terminal |
| A saved or closed tab that comes back | what it was |
| A past session (folder window, session search) | terminal: its mode is not known, see "The mode" below |
| Anything on a linked computer | terminal |

The code for the person's ways is `AppCtl::open_place`. `open_folder` is for everything else and always makes a terminal.

**A right click** on a folder of this computer, in the arrow menu or in the folder window (a folder of the list, or "New tab
here"), gives "Open in Chat" and "Open in Terminal" in both modes (`appctl/open_in_glue.rs`). It changes no setting. Where
no chat can be shown (`AppCtl::chats_here`) there is no such menu. On a Mac all stays a terminal and the setting is not
drawn: the window there cannot show a chat yet.

The tab has its shell all the same, hidden behind the page, and nothing that is typed or sent goes there.

**A chat with Codex** goes the same way, with these differences:

- Nothing opens one yet but the test switch below. A tab that was saved as one comes back as one.
- Codex names its session itself, so the ticket of a new one is taken at `Event::Ready`. That of an old one is taken before
  the start. When another Codex has the session open, the chat says so and keeps it (`Lost::Taken`).
- Trusted is: a yes in Flare before, or one in Claude. Codex's own `trust_level` is not read.
- Its usage limit has its own time (`Event::Resets`). It never switches Claude's account, never reads Claude's numbers, and
  "Continue after a usage limit" leaves it alone.
- "Compact" is refused: Codex has no "/compact".

A chat that is open stays one when the setting goes back to Terminal, also after a new start of Flare.

**A start** comes with the first message only: Off, Shell (the tab's shell gives the variables, 20 s at most), Look (is
Claude there, is the folder there, is it trusted), Folder (the question), Start, On, End, and Off again at `Gone`.

- Each start has a number. An event of an older one changes nothing, but its `Gone` still frees its sessions.
- `Runs` knows every process from before its start until `Gone`. So a tab or Flare that closes in the middle of a start leaves
  none behind. When Flare closes, all of them are ended first, and the wait for them is a part of the wait for the shells.
- **The folder question** is a permission card of Flare's own (`flare-folder-<n>`). It never goes to Claude, and no feature can
  answer it. Trusted is: a yes here before (`flare.chat.folders`), or in Claude (`.claude.json` of the tab's account,
  exactly this folder). The setting is not read from a parent folder, so Flare can ask once more than Claude would.
- The "/" list waits for the tab's shell too, 20 s at most.
- "/" in a folder with no yes starts nothing and asks nothing: `offers` is `failed`.
- A start that fails says why in the chat, and gives the messages back. It is not tried again by itself.
- The chat's folder is the one its tab was opened with. The shell behind it can go elsewhere (its profile may do so as it
  starts): that moves neither the chat nor what is saved, as Claude finds a session in its own folder only.
- A new chat gets no mode and no model: the person's own Claude settings decide, and the page says "Mode" and "Model" until
  Claude names them. What the person picks before that goes with the start.

**The mode never gets looser by itself.** A resumed session begins in the mode of the settings, whatever it had. So:

- `Desk` tells each new process the mode that the chat had (`set_permission_mode`), and gives it no message before it says yes
  (`Talk::want`). A stop in that time gives the messages back.
- When it refuses `acceptEdits`, `auto` or `bypassPermissions`, it is told `default`, and the chat has a note. When it refuses another
  one, or says nothing for a minute, it is ended and the messages come back: asking would be looser than a plan mode.
- A mode that the person picks while the agent runs shows once it said yes. A message after the pick waits for that word, a
  minute at most (`Talk::picked`). After a no it goes on only when the mode that stays asks for no less than the pick would.
  Else it comes back, and the agent goes on. A process that ends before its word leaves the pick to the next one.
- The mode is stored for its session (`flare.chat.modes`), so it is there after a new start of Flare. `bypassPermissions` is never
  stored.
- A yes to a plan names the mode from before the plan, also `dontAsk`. After `bypassPermissions`, or when nobody knows it, that is `default`.
- `bypassPermissions` is in the menu only once Claude said that it is on. Flare never gives the flag that allows it.

**The models** come with the answer to `initialize`, from the agent that runs or from the short process of the "/" list. Until then
the menu has `opus`, `sonnet` and `haiku`. `offers::model_name` makes the good name, from the id that a row stands for.

**An end.** 10 minutes with no event and no message, no turn, no question and nothing behind (`Behind`): the input closes, and
10 s later the process is ended. The next message resumes. A message in between waits for the next process. A process that
dies in a turn is not started again by itself.

**The session** goes to the tab once a message was taken in it. Before that there is nothing to resume. One that another tab
has open, as a chat or in its terminal, is refused with a line. When Claude does not know it any more, the tab forgets it.

**What Flare's other parts give a chat** (`ChatPort`) is queued. A draft goes in the field and is never sent. A message is
refused while a turn or a question is open. "Compact" and "end" wait for the turn. Files, and answers of plugins, are
refused.

**The marks.** A chat gives its own state to the agent hub (`Desk::says`, `AgentHub::on_chat_state`). The sidebar, the
notifications, the tooltips, the panels' glow and "Keep the PC awake" read it there, as for every tab. Nothing of the shell,
of a hook or of the look at the processes moves it.

| The chat | The mark |
|---|---|
| A turn runs, or a message waits | working |
| A question, a permission, a plan or the folder question is open | question, with the question's own words or the permission's title. Never the command |
| A turn is done | finished, when nobody looks at the tab |
| The person stopped it, or said no to the folder | none |
| A turn failed, the agent died, or it could not start | failed, with the word of `Event::Why` |

- What goes on behind a finished turn (`Behind`) is no work: a planned wake-up has no end, and would keep the PC awake for ever.
  When it wakes the agent, that turn is work again while the answer is written.
- The word `rate_limit` is known also for the chat in front: "Continue after a usage limit" and "Switch account at the limit" need it.

**The context and the model** of the row and of the menu's "Compact" come from the chat. The plugin's `usage.report` for the same
tab changes only the effort. The percent is known once Claude said the size of its window, at the end of a first turn.

**A usage limit.** The chat has a note with the time of the reset, once the numbers of the quick view tell it. "Continue after a
usage limit" sends its message to the chat, three times in a row at most.

**Another Claude account.** A chat that reads the live login keeps its process and follows with its next message, as a
terminal does (rule 1734). One whose shell has a folder of its own for the account (or an old relay's address, or an account
that was removed) cannot. It ends once it rests: no turn, no question, nothing behind. Its shell starts again under the new
account, plain and with no resume, and the next message goes on in the same session.

**A draft behind.** What Flare puts in the draft of a chat that the page does not show (a message that came back, the words of a
late no) stays behind the person's words, also when the page says the draft once more after that (`Desk::draft_is`).

**Not kept:** a draft lives as long as its tab.

**What was said before** (`Desk::reads_past`) is read when a chat with a session is opened: after a new start of Flare, or when its
tab comes back. No agent starts for it. The first message waits for that read, 20 s at most: Claude writes to the same file, and so
nothing in it came live too. A quiet end or a crash of the agent reads nothing: the chat still has it all. The page's `older` brings
the next part.

**By hand, with no real agent:** make an empty folder with a `claude.cmd` in it: `@node <repo>\tools\chat-page\agent.mjs %*`. In a
shell, put that folder first in `PATH`, set `FLARE_CHAT_TEST=1` and start a build with the feature, with its own profile.
Each tab that you open yourself is a chat then, whatever the setting says. The messages `run`, `which`, `plan`, `long`, `limit`, `used`, `account` and `die` each do what
their name says. `mode` says which model and mode the stand-in was given. It refuses "Auto". With `CLAUDE_CONFIG_DIR` set to a folder for the trial it
writes a session file there, so a new start of Flare shows the chat again.

For Codex: a `codex.cmd` with `@node <repo>\tools\chat-page\codex.mjs %*`, and `FLARE_CHAT_TEST=codex`. Its messages are `run`,
`which`, `wait`, `long`, `limit`, `folder` and `die`.

Tests: `appctl/tests/chat_run_tests.rs` (Codex: `chat_run_tests/codex.rs`) and `chat_state_tests.rs`, with this test program itself as the agent.

## Traps

- One result per message is not certain: after a resume an empty turn can come first. `Chat` counts on `Took`.
- Do not give a mode with a resume: it ends the plan mode that the session comes back in. `Start::args` leaves it out.
- `-p` asks nothing about the folder's trust, and runs its hooks and MCP servers. The chat needs its own trust question.
- `--bare` is to become the default of `-p` one day. It ignores the plan's sign-in and the hooks. Test each new version.
- A session born in the chat is left out of Claude's own resume list, and `is_interactive_head` of `flare-agent` skips it.
- A background shell of Claude is killed at a switch. The next resume says so in a turn of its own.
- A yes or a no within 500 ms of its question should be refused by the page: the key may have been meant for the text field.

## Where it comes from, and what is not known

Recorded with claude 2.1.358 and codex-cli 0.180.0 (2026-12-27): the talk, permissions, questions, stop, resume, the model
switch, a picture in a message, hook output, the token numbers of Claude.

Only read in the published types (Agent SDK 0.3.326, Codex's own schema), and not tried with the real tools:

- `agent_id`, `suppress_always_allow_rule`, `decision_reason` and `blocked_path` of a question
- the plan question and its answers, `set_permission_mode` in a running session and before its first message, `commands_changed`
- the `models` of the answer to `initialize` (`value`, `resolvedModel`, `displayName`, `description`)
- the name of a form's server (`mcp_server_name`), and the answers to `set_model` and `set_permission_mode`
- that Claude keeps a message that was written after an `interrupt`, and what it does with one that waits when the stop comes
  just after a turn's end
- what a real Codex says of a model that it refuses (the words in the tests are made up), and
  `skills/list` from Flare (Flare Browser uses it)
- the `error` and `api_error_status` of a turn that a usage limit ended: no limit was reached for a recording
- that a running chat uses a new live login on its next request: seen with a stand-in server only
- whether a no to `elicitation` as a plain error is what Claude expects
- `codexErrorInfo`, `account/rateLimits/updated` and `availableDecisions` of Codex: from its schema (0.180.0) only. No real
  question with a list was seen yet
- Codex's token numbers, its secret questions, and whether its `cacheWriteInputTokens` is a part of `inputTokens`
- more than one picture in a message, and the size limits
- Antigravity (`agy acp`): no driver yet
- anything of this on a Mac: the code for macOS passes the compiler and clippy from Windows, but no test ran there

`cargo run -p flare-chat --example real -- <program> <empty folder>` tries it with a real tool, by hand only. It uses a
little of the plan's limit. The tests use a stand-in: the test program itself, started again (`tests/process.rs`).
