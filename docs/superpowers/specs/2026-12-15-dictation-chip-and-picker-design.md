# Dictation: the Tape chip, the any-app picker, and "Wait, then send" (2026-12-15)

One document with the spec and the plan, for one approval. Max's choices (2026-12-15):

1. In a tab, the pill becomes **variant 4, Tape**, as made final in Part A of
   `docs/mockups/2026-12-15-dictation-picker.html`.
2. Dictate from any app: the widget window becomes the same centred Tape chip. When a tab must be picked it shows
   picker **09, watermark + agent marks, tinted** (`docs/mockups/picker-round6/09-watermark-marks-tinted.html` with
   `common.css`, `common.js`, `art.js`), then folds back into the chip.
3. **No status in the picker.** No working or asking marks, no disabled rows. Every listed tab can be picked.
4. **"Wait, then send"** for a tab whose agent asks a question. Flare holds the words and delivers them once the
   question is answered. Nothing is ever typed into a question. The person sees this only as a short toast
  (3 to 8 words, section 4.1). The chip has no waiting face.

Max's answers to the first open questions (2026-12-15):

- **Q1, all agent tabs.** The picker lists Claude, Codex and Antigravity (agy) tabs. Dictated words must reach each
  agent's prompt safely. Section 5 says how, per agent, and where no safe check exists (then the words are held and
  copied, never typed).
- **Q2.** From another app, messages show as a small toast above the chip in the widget.
- **Q3 (changed by Max).** No waiting chip face and no mockups. Waiting is shown only as a quick toast of 3 to 8 words:
  "there is a question to answer, the message is sent after that". The "sent" note uses the same short style.
  Wording in section 4.1.
- **Q4.** The copy-name line shows only when two copies are listed.
- **Q5.** Held words wait 10 minutes, then they are copied with a warning.
- **Q6.** No chip pops up over other apps when held words are sent. Only Flare's toast shows it.
- **Q7.** A busy tab with unsent text in its prompt still refuses, and the words are copied.
- **Q8.** Yes: "Wait, then send" applies to dictation inside Flare's window too.

Sections 1 to 10 are the spec. Section 11 is the plan. Section 12 lists the open questions.

---

## 1. Goals and non-goals

**Goals**
- One small, textless chip for every dictation face, always at the bottom centre, in theme colours only.
- From another app: the same chip, and a compact picker that shows the tab name, a tinted agent mark and a quiet
  digit, with a faint theme-tinted Flare flame.
- The picker lists tabs that run Claude, Codex or agy (section 5). Every listed tab can be picked.
- Words for an asking tab wait and are delivered after the answer, from another app and inside Flare's window.
- Every message that the pill or the card says today still reaches the person (a toast, see section 4).
- Rule 224 still holds: words that end unsent are copied, never dropped. Quitting now also copies held words.

**Non-goals**
- No change to the key, the hook, the engine, the models, the link's authentication or the Settings page.
- No agent other than Claude, Codex and agy. Each one types only through its measured `AgentPrompt` row (section 5).
- Partial passes stay on. Their words are no longer drawn. They become the chip's accessible description, so a
  screen reader still has them (rules 86 and 94 keep their meaning).
- No new focus. The widget never takes the keyboard focus (rule 184). Digits 1 to 9 and Esc still come from the hook.

---

## 2. The chip (in a tab and in the widget)

> **Superseded for the look (2026-12-16):** Max picked the swelling blob (section 13.1, "Swelling blob"). The bars,
> the dots and the 80 / 44 / 28 px box below are the PR 1 build and no longer drawn; the faces, the timers, the
> toasts and the accessibility text stay.

Source: Part A of `2026-12-15-dictation-picker.html` (`TAPE`, `tapeDraw`, `mixes`, `tapeExit`, `DONE`, `LOOP`).

### 2.1 Box

| What | Value |
|---|---|
| Height | 28 px, corner radius 7 px |
| Width | 80 px listening, 44 px transcribing or sending, 28 px for the end glyph |
| Place in a tab | centred on the terminal area's width, bottom edge 16 px above its bottom. Never moves the grid. |
| Surface | `Theme.side-flat`; edge one hairline (`Px.hair()`) of `Theme.divider` |
| Error edge | the theme's failed agent colour at 60 percent |
| Shadow | offset y 4 px, blur 14 px; `#00000059` on dark themes, `#3c1e0a2e` on light themes (the only non-token value, as on Flare's other floating surfaces) |
| Pointer | none (no TouchArea): clicks reach the terminal |

### 2.2 Faces

| Face | Drawing | Colour |
|---|---|---|
| Listening | 17 bars, 2 px wide, 4 px pitch, round ends. The newest bar's centre is 9 px from the right edge. Height `max(2, 2.5 + v * 18)` px, `v = level^1.3`. Opacity `0.22 + 0.78 * j / 16` (oldest, left, faintest). Bars left of x = 8 px are not drawn. | `Theme.accent-hi` |
| Starting (engine warming) | the same 17 bars, flat at 2.5 px | `Theme.dim` |
| Transcribing / Sending | 3 dots, radius 2.2 px, 7 px apart, centred. Dot `i` rises `3.2 * max(0, sin(t * 7.5 - i * 0.9))` px (t in seconds). | `Theme.accent-hi` |
| Done (sent or pasted) | the dots meet in the centre and fade, then a check draws: 12 px box, 2 px round stroke, points (-5, 0.2), (-1.6, 3.6), (5, -3.6) scaled by size/12 | `Theme.accent-hi` |
| Kept (unsent, copied) | a 15 px clipboard glyph (the mockup's `clip()` path), stroke 1.7 | `Theme.text-soft` |
| Error | a 16 px struck microphone (the mockup's `micOff()` path), stroke 1.8, edge as in 2.1 | failed agent colour |
| Quiet end (Cancelled, or words held for a question) | no glyph: the chip just leaves. Held words have no face of their own (Max, Q3): the toast says it (4.1). | |

### 2.3 Motion (full)

| Step | Motion |
|---|---|
| Enter | scale 0.86 to 1 and opacity 0 to 1, 220 ms, ease-out (cubic) |
| Level history | Rust smooths the level (`shown = level > shown ? level : shown * 0.82 + level * 0.18`) on every frame and pushes `shown` into a 17-slot ring every 60 ms. The bars slide left by `frac * 4` px, where `frac` runs 0 to 1 over each 60 ms step. `frac` and the dots' phase `t` are window properties set by Rust from the same frame clock that drives `MarkMotion` (no `animation-tick()`, which the UI does not use), so both stand still when animations are off. |
| Listen to transcribe | width 80 to 44 over 300 ms ease-out; bars shrink (height times 0.2 to 1) and fade with it; dots fade in from 120 ms over 300 ms |
| Transcribe to done | width 44 to 28 and dots to the centre over 300 ms ease-out; check stroke grows from 100 ms over 350 ms ease-out |
| Hold | the end glyph stays until 920 ms after the end face began |
| Leave | 330 ms ease-in: width and height to 60 percent about the centre, 6 px down, opacity to 0. Then the chip is out of the tree. |
| Error | the error face holds 1600 ms (proposed, not in the mockup), then leaves as above. The toast keeps its own time. |

Every duration goes through `Motion.d()`.

### 2.4 Reduced motion (`Motion.reduced`)

- No enter scale, no width morph, no slide: faces swap at once.
- Bars: no scroll. Every 390 ms the ring is refilled from one sampled level times the fixed shape
  `[1, .8, .6, .9, .7, .5, .85, .65, .75, .55]` (repeated).
- Dots stand still at 70 percent opacity.
- The check appears whole. The leave is a cut 1200 ms after the end face began (the mockup's `X0 + X - 0.05`).

### 2.5 State the chip needs (Rust)

New pure module `crates/flare-dictation/src/tape.rs`:
- `LevelTape { ring: [f32; 17], shown: f32, pushed_at_ms: f64, last_frame_ms: f64 }`
  with `frame(level, now_ms)` (smooth, push every 60 ms), `reduced_sample(level, now_ms)` (every 390 ms),
  `bars() -> [f32; 17]` (soft curve applied), `clear()`.
- `ChipFace` (the number Slint reads, kept stable for the probes): `0` none, `1` listening, `2` transcribing or
  sending, `3` done, `4` kept, `5` error, `6` quiet end (also used when words are held).
- `ChipEnd { kind, began_ms }` and `leaving: bool`. The end face and the leave are stepped by two Rust timers
  (`dictation.chip-leave` at 920 ms, or 1600 ms for an error; `dictation.chip-gone` 330 ms later), so tests can
  step them without waiting.

`DictView` (`dictation_ctl.rs`) gains `face: ChipFace`, `bars: [f32; 17]`, `tape_at_ms`, `leaving: bool`,
`a11y: String`. `pill_phase` becomes `chip_face` and returns the numbers above, so `dict.pill` face 1 and 2 keep
their meaning for the e2e.

---

## 3. The picker (Dictate from any app)

Source: picker-round6 file 09 plus `common.css` and `common.js`.

### 3.1 Box and rows

| What | Value |
|---|---|
| Box | 256 px wide, padding 6 px, radius 10 px, `Theme.side-flat`, one hairline of `Theme.line`, shadow offset y 10 px blur 28 px in `#0000006b` (dark) or `#3c1e0a47` (light), clips its children |
| Row | 30 px tall, padding 0 10 px 0 9 px, 9 px between parts, radius 7 px, a 1 px transparent border |
| Agent mark | 15 px `AgentIcon` in tint mode, ink `Theme.icon` (Clawd, Codex and agy in one colour; agy's ten stripes step in opacity `0.55 + i * 0.05`) |
| Tab name | 12.5 px, weight 500, `Theme.text`, one line, ellipsis. The tab's name as the strip shows it (`flare_tabs::tab_labels`, so two "api" tabs read "api - backend" and "api - web"). |
| Digit | 11 px, weight 500, `Theme.dim`, fixed 8 px wide, centred, at the right end |
| Picked or hovered row | fill `accent` at 7 percent; border `accent` at 55 percent (light themes: full `accent`, 3:1 on Peach); name weight 600; mark and digit in `Theme.accent-ink` |
| Watermark | `AppMark` 168 px, right edge 58 px past the box's right edge, bottom 30 px under its bottom, clipped by the box. Fill `Theme.accent` on dark themes, `Theme.accent-hi` on light themes. Opacity 7 percent (light 9 percent). `accessible-role: none`. |
| Height | `2 + 12 + 30 * rows` px, plus 20 px per group line (9 rows, one copy: 284 px) |

No title, no heard words, no hint line, no folder, no status. Rows are numbered 1 to 9 in list order.

**Two or more Flare copies (Max, Q4).** One 20 px group line before each copy's rows (the copy's name, 10.5 px,
weight 600, `Theme.dim`), only when more than one copy is listed, as today. Not mocked up: drawn to these numbers.

### 3.2 Motion

- Open: the chip's own box grows from 44 x 28 (radius 7) to the picker's size (radius 10) about the bottom centre,
  350 ms ease-out. The rows fade in over the last 45 percent.
- Pick (digit or click): the picked row takes the picked look for 120 ms (proposed), then the box folds back in
  350 ms to a 44 x 28 chip with the sending dots (proposed: the mockup folds straight to the 28 px check, but a
  checked send takes up to a few seconds), then the end face (2.2).
- Esc, click away or the 30 s timeout: the box folds back to 28 x 28 and shows the kept (clipboard) glyph.
- Reduced motion: the picker appears and leaves with no morph.

### 3.3 Picker items (Rust)

`WidgetItem` loses `chip`, `reason` and `disabled` and becomes `{ header, id, n, label, agent: int }`.
`route::OverlayRow` loses `disabled`. `route::pick_rows` no longer disables a row. `service::NO_PICK_REASON` goes.
`Service::choose` no longer refuses a row. `OverlayRow.state` stays out of the UI (the crumb may still log it).

In PR 1 the list is still "tabs that run Claude with a session" (`dictation_route`). PR 2 adds Codex and agy tabs
(section 5.2), in the same PR as their delivery, so no tab is listed that Flare cannot type into.

---

## 4. Where every message goes

The chip has no words. Messages go to a toast. The toast is Flare's existing `StagedToast` (update.slint): side-flat,
hairline divider, 11.5 px text, an optional button.

- **In a tab:** one new instance, `dict-note-box`, centred on the terminal area, its bottom 8 px above the chip's
  top. It shows while the message lasts (`MESSAGE_MS` 2600 ms quiet, 12 s for a warning, as today). It is the
  `StagedToast` look as it is today (no mockup round, Max Q3).
- **From another app (Max, Q2):** the widget window draws a small toast 8 px above its chip, in the widget's inks.
  The window grows upward to hold it (section 7). Flare's main window may be hidden, so its toast is not used.
- **Held words:** in Flare's main window, see section 6.6.

| Today's text | Chip end | Toast |
|---|---|---|
| (pasted at the cursor, in a tab) | done | none |
| "Sent to X" (widget) | done | none |
| "Typed into the tab in front" | done | none |
| "Cancelled" | quiet end | none |
| "Heard nothing" | quiet end | "Heard nothing" (quiet) |
| "Not sent" (Esc, click away, 30 s) | kept | "Not sent, copied" (quiet) |
| "No Claude session to send to, copied" | kept | same words (warning); PR 2: "No agent tab to send to, copied" |
| "Not sent: <why>, copied" (refused send) | kept | same words (warning) |
| "Typed into X, press Enter there" | done | same words (warning) |
| "That tab has closed, copied" / "Not typed: that tab has closed" | kept | same words (warning) |
| "Words could not be copied" | error | same words (warning) |
| Microphone refused, no microphone, no model, engine missing or stopped, "Already dictating", "Dictation is off" | error | same words (warning) |
| Words held for a question | quiet end | "Question open. Sends after you answer." (quiet), see 4.1 and 6.6 |

PR 1 keeps every word as today, so rule 224's tests and the e2e keep their strings. Only where they are drawn
changes. PR 2 changes only the words that name Claude where the tab may now run another agent: "No Claude session
to send to" (above) and the refusals of section 5.2, which name the tab's agent ("no Codex is running in X"). Those
tests and e2e strings change in the same task. The widget's `Snapshot.title` keeps the face's words ("Listening",
"Transcribing", "Sent to alpha", the note) as the accessible label, so `dict.widget` still reads them.

### 4.1 The held-words toasts (Max, Q3)

Every toast of "Wait, then send" is 3 to 8 words, in the `StagedToast` look, with no chip face of its own. X is the
tab's name as the strip shows it; a long name is cut with an ellipsis in the toast, so the words stay short.

| When | Toast | Words | Kind and time |
|---|---|---|---|
| Words are held | "Question open. Sends after you answer." | 6 | quiet. Widget: 3 s. Main window: stays while held (6.6). |
| Several tabs hold words | "2 questions open. Sends after answers." | 6 | quiet, stays while held |
| Delivered | "Sent to X" | 3 | quiet, 2200 ms |
| Cancelled | "Cancelled. Words copied." | 3 | quiet |
| 10 minutes passed (Q5) | "Question still open. Words copied." | 5 | warning |
| The tab closed | "X closed. Words copied." | 4 | warning |
| The agent ended or changed | "X ended. Words copied." | 4 | warning |
| The delivery was refused (draft, menu, vim mode, words did not show) | "Not sent to X. Words copied." | 6 | warning |
| A second dictation would pass `SEND_MAX` | "Too long to join. Copied." | 5 | warning |

**Cancel, inside the word limit.** The main window's held toast carries one icon-only close button (an x, 16 px,
tooltip "Cancel and copy", as icon-only controls have tooltips). It adds no words. A click copies the held words
(several holds: all of them) and shows "Cancelled. Words copied." The widget's toast has no cancel: the widget is
click-through outside the picker and leaves after 3 s, and Esc is not taken outside the picker (rule 181).

---

## 5. Every agent's prompt: Claude, Codex and agy (Max, Q1)

### 5.1 What exists today, and what PR #399 adds

- Today (main) the send knows Claude only. `typeable` and `dictation_route` want `agent == "claude"` and a session id;
  `type_checked` wants `agent_under == "claude"` and reads the prompt with `flare_agent::question::prompt_draft`,
  which looks for Claude's two rules and the `❯` mark. With no box to read it falls back to a timed Enter.
- `agent_under` (the process tree under the tab's shell, `MgrProbe` in `dictation_ctl.rs`) already answers `codex`
  and `agy`.
- Only Claude has a session id. `AgentHub.sessions` is filled from Claude's hooks and Claude resume ids; Codex and
  agy carry only a resume marker (`agent_of_resume`).
- Asking reaches `Indicator::question_ids` (so `question_up` and `SendTab.state == "question"`) for all three:
  Claude by its hooks and the question watch; Codex by its title `[ ! ] Action Required` (`title.rs`); agy by its
  OSC 7501 report `state=blocked` (`osc7501.rs`), else the output scorer. `looks_like_question` and the question
  watch read Claude's screen only.
- **PR #399** (`fix/claude-prompt-box-2-1-346`, open, not merged) adds `flare_term::prompt_keys::AgentPrompt` with
  measured rows `CLAUDE`, `CODEX` (0.177.4) and `AGY` (1.5.30), `agent_prompt(kind)`, `read_prompt(agent, screen)`
  with the `Unread` reasons (`no-rule`, `one-rule`, `empty-box`, `no-mark`, `cursor-hidden`, `cursor-outside`,
  `arrows-taken`, `vim-mode`, `in-chip`), `Emulator::prompt_screen()`, and recorded fixtures
  (`tests/fixtures/claude_box`, `codex_box`, `agy_box`, from `tests/agent_record.rs` and `agent_stages.script`).
  **Everything in this section needs PR #399 merged first.** Its names may still change; PR 2 follows them.

### 5.2 Delivery per agent

One rule for all three: Flare types into an agent only when it can read that agent's prompt box, the box is empty,
and nothing else (a question, a menu, a vim mode) has the keys. Any `Unread` means "not now". The words are one
bracketed paste (`paste_of`: CRLF and CR become LF, controls taken out, so never ^K, ^C, ^D, Tab or Esc), then one
Enter (`\r`). A newline key (Codex ESC CR, agy backslash CR) is never sent: line breaks travel inside the paste.

| Check | Claude | Codex | agy |
|---|---|---|---|
| Listed when | `agent_under == claude` and a session id (as today) | the tab's agent kind is Codex and `agent_under == codex` | the tab's agent kind is agy and `agent_under == agy` |
| Same agent between the checks | the session id | stand-in: the agent's process id under the shell (`codex:<pid>`), so a restart is a change | the same, `agy:<pid>` |
| Asking (6.2) | `question_up` or `looks_like_question` | `question_up` (title "Action Required") or `read_prompt(&CODEX)` is not `Ok` | `question_up` (OSC 7501 `blocked`) or `read_prompt(&AGY)` is not `Ok` |
| Prompt empty | `read_prompt(&CLAUDE)` is `Ok` with no chars (today: `prompt_draft == Some(false)`) | `read_prompt(&CODEX)` is `Ok` with no chars (the dim placeholder is no text) | `read_prompt(&AGY)` is `Ok` with no chars |
| No box to read | as today: a timed Enter after 300 ms | refused, nothing typed, copied | refused, nothing typed, copied |
| Words refused at the start | `!`, `#` (as today) | `!` (shell mode), `/` (its command menu) | `!` (shell mode), `/` (its command menu) |
| A menu has the keys | not read today | `arrows-taken` (file menu): no Enter, refused, copied | none measured |
| Vim mode | none | `vim-mode` (NORMAL, VISUAL, REPLACE shown): refused, copied | NORMAL is not shown: see 5.4 |
| Words shown before the Enter | the box holds a draft (as today) | the box's text equals the words, or one `Pasted Content` chip | the box's text equals the words exactly, or one `Pasted text #` chip |
| The Enter took | the box is empty again, or gone (as today) | the box reads `Ok` and empty; gone is `Typed`, not `Ok` | the same as Codex |
| A working agent | Enter goes in, Claude queues the message (today) | until a recording shows that Enter queues (5.3): refused and copied in PR 2, held like a question until idle in PR 3 | the same as Codex |

`type_checked` takes the row's agent kind instead of "claude". `SendHost` gains `prompt_box(id) -> PromptBox`
(`Empty`, `Draft(text)`, `Unread(reason)`), built in the host from `read_prompt(agent_prompt(kind),
&em.prompt_screen())`; `prompt_draft` stays for Claude until PR #399's reader replaces it there too. Over the link a
remote copy runs its own `type_checked`, so an older copy that knows only Claude answers `No`, and the words are
copied.

### 5.3 Proven, and still to be measured

**Proven by PR #399's recordings** (real programs, headless, no model): reading an empty box, typed text, two
lines, a caret inside, a wrap, a tall prompt, a slash menu and a picked command, Codex's file menu (`arrows-taken`),
shell mode, Codex's vim NORMAL footer, and a long bracketed paste (CR-separated lines) that lands as a chip.

**To be measured** (new stages in `agent_stages.script`, new fixtures, recorded by `agent_record.rs`; nothing goes on
screen):

| Stage | Codex | agy | Proves |
|---|---|---|---|
| `paste-lines` | yes | yes | a paste with LF line breaks lands as text or one chip, and the box reads the same words |
| `paste-sent` | yes | yes | one `\r` after the paste sends the message and the box reads empty |
| `paste-working` | yes | yes | what `\r` does while a turn runs: queued, lost or interrupting |
| `approval`, `after-approval` | yes | yes | an approval box takes the box's place (`read_prompt` is not `Ok`), and the box is back after the answer |
| `question`, `after-question` | if it has one | if it has one | the same for a question |
| `paste-vim-normal` | yes (vim on) | yes (vim on) | whether a paste in NORMAL mode is typed text or commands |

`paste-sent`, `paste-working`, `approval` and `question` need a model's answer; how to get one is open question
Q9. Until a stage is recorded and its test passes, the row it proves stays on the safe side of the table above
(hold, refuse or copy, never type).

### 5.4 Where no safe check exists: agy's vim NORMAL mode

agy shows INSERT and VISUAL but nothing in NORMAL mode (rule 1235, `agy_box/README.md`). Flare cannot tell NORMAL
mode with vim on from no vim at all. In NORMAL mode the pasted letters may be commands.

- Until `paste-vim-normal` shows that agy types a bracketed paste as text in NORMAL mode, or Flare can read agy's vim
  setting (open question Q10), a pick of an agy tab is **held and copied**: nothing is typed, the chip shows the kept
  glyph, and the toast says "Can't type into agy yet. Copied." (warning, 6 words, the style of 4.1).
- Once one of the two is proven, agy is delivered as in 5.2, and the exact-text check after the paste stays: if the
  box does not read exactly the words, no Enter is sent, the person is warned and the words are copied.

### 5.5 Tests that prove it

- `crates/flare-term/tests/agent_box.rs`: the new fixtures read as 5.3 says (empty after `paste-sent`, `Unread` on
  `approval`, the words on `paste-lines`).
- `route.rs`: `type_checked` per kind with a fake host: Codex and agy with no box type nothing (no timed Enter);
  `!` and `/` refused; `arrows-taken` and `vim-mode` give no Enter; agy needs the exact text; a gone box after the
  Enter is `Typed`, not `Ok`; a changed process id before the Enter holds it back; a working Codex or agy tab is
  held while the working stage is unproven.
- `dictation_route` lists the three kinds, nine at most; an agy tab is held and copied while 5.4's gate is shut.
- `tests/link.rs`: a Codex tab on an older peer answers `No` and the words are copied.
- e2e (hidden desktop): the stand-in agent gains `--kind codex` and `--kind agy`, which draw the recorded boxes;
  `dictate_anywhere` picks each kind and sees the words and one Enter arrive (agy only once its gate is open).
- By hand after an agent update: `every_prompt_key_works_in_the_real_codex` and `_agy`, plus the new stages.

---

## 6. "Wait, then send"

### 6.1 What happens today (from the code)

- From another app, a picked row goes through `type_checked` (`route.rs`): Claude must run there with a session and
  not be asking; Windows must show Claude under the shell; the same tab and session must win again before the paste
  and before the Enter. Then one bracketed paste, a wait until the words show in the prompt box, one Enter at least
  300 ms later, and a wait until the box is empty (`Ok`), else `Typed` or `No`.
- An asking tab is disabled in the picker today, and `typeable` refuses it.
- A busy (working) Claude tab is allowed. The words and the Enter go in, and Claude Code queues the message.
- A prompt that already holds a draft is refused ("send or clear it first"), and the words are copied.
- In a tab, the paste does not look for a question (`Dict::paste` and the host's `paste`, which only checks that the
  tab exists; `Busy` means the app was borrowed, not that the tab is busy). It pastes at the cursor of any program,
  shells included.
- A tab of another copy is sent by that copy (`SendRemote`, answered within `link::SEND_MS`, 15 s).

### 6.2 What "asking" and "answered" mean

- **Asking:** the row "Asking" of 5.2 for the tab's agent. For Claude this is what the Claude sessions rows use
  (`claude_glue.rs`, `sessions_glue.rs`), and it is stronger than the hub's state word alone.
- **Answered:** for two polls in a row, 250 ms apart: not asking, and the agent's prompt is empty (5.2's row
  "Prompt empty"). The two polls cover chained questions (a second box that opens right after the first). A working
  Claude also shows an empty box, so delivery to Claude does not wait for the turn to end. Codex and agy also wait
  for the end of the turn until `paste-working` is proven (5.3).

### 6.3 Where the words wait

The copy that owns the tab holds them, because only it can read that tab's screen.
- `route::typeable` answers a new `SendDecision::Wait(tab)` for an asking tab, instead of `No`.
- `dictation_answers` (local or over the link) turns `Wait` into a hold on the owning copy (a `DictMsg::Hold` to its UI
  thread) and answers `SendDecision::Held(tab)`. Over the link `Held` is `{"ok": true, "target": ..., "held": true}`.
  An older copy that does not know `held` answers `No` as today, and the words are copied, as today.
- **In a tab (Max, Q8):** the in-tab paste checks "asking" first. If the tab's agent asks, the words are held in place
  mode (6.4). A tab with no agent (a shell) is pasted at the cursor as today.
- New pure module `crates/flare-dictation/src/held.rs`: `Held { tab, agent, identity, text, mode, since_ms }` and
  `HeldSends`, a map with at most one entry per tab. It decides; `dictation_ctl.rs` runs the effects.

### 6.4 Delivery

| Path | Delivered as |
|---|---|
| From another app (picked, or a lead) | `type_checked` for the tab's agent (5.2): paste, then Enter, with every check |
| In a tab | one bracketed paste at the prompt, never Enter (rule 2, rule 86), only when the agent's prompt reads empty; for agy only once 5.4's gate is open, else copied |

The delivery runs on the send worker, as today. Its answer is shown as in section 4 ("Sent to X" quietly in Flare's
toast; a refusal copies and warns).

### 6.5 Edge cases

| Case | What happens |
|---|---|
| The tab closes | words copied; toast "X closed. Words copied." (warning) |
| The agent exits, or its identity changes (Claude: `/clear` or a resume; Codex and agy: a new process id) | words copied; toast "X ended. Words copied." (warning). Words are never typed into a shell. |
| The person types in the prompt meanwhile | not delivered while the box holds a draft. Delivered once the box is empty again (the person sent or cleared their own text). |
| A second dictation for the same tab | joined to the held words with a blank line (`WAITING_JOIN`), one delivery, one Enter. If the joined text would pass `SEND_MAX` (8000), the new words are copied instead; toast "Too long to join. Copied." |
| A dictation for another tab | its own hold; holds are independent |
| Timeout (Max, Q5) | 10 minutes after the first hold: words copied; toast "Question still open. Words copied." (warning) |
| Cancel | the held toast's icon-only close button in Flare's main window (4.1): words copied, toast "Cancelled. Words copied." Esc cannot cancel: the hook takes Esc only while the picker is open (rule 181). |
| Flare quits | every held text is copied to the clipboard on the quit path, before the window closes (joined with `WAITING_JOIN`), and logged as a crumb. `copy_text` runs on a worker today, so the quit path uses a synchronous clipboard write with a short bound (500 ms). Rule 224's "quitting is not covered" is replaced. |
| Dictation is switched off | held words are copied, as rule 224 does for other waiting words |
| The delivery is refused (draft appeared, the system says no agent, words did not show, a menu or vim mode) | copied; toast "Not sent to X. Words copied." (warning; the reason goes to the crumb log) |

### 6.6 How the person sees that words wait

- No chip face for waiting (Max, Q3). From another app: the picker folds back to a 28 x 28 chip with no glyph, the
  widget toast says "Question open. Sends after you answer." for 3 s above it, then both leave (quiet end).
- Inside Flare's window (Q8): the chip takes the quiet end, and `dict-note-box` shows the same words.
- In Flare's main window, while words wait: `dict-note-box` keeps "Question open. Sends after you answer." with its
  close button (4.1), whichever tab is in front. With several holds: "2 questions open. Sends after answers." (the
  close button copies all).
- On delivery the note becomes "Sent to X" for 2200 ms. A later failure warns in the same place and, if Flare's
  window is not in front, flashes its taskbar button (the existing `flash`). **The widget never pops up again over
  other apps (Max, Q6).**

### 6.7 A busy tab

- Claude: unchanged. The words and the Enter go in at once, and Claude Code queues them.
- Codex and agy: held until the turn ends, until `paste-working` proves that Enter queues (5.3).
- **A draft in a busy tab's prompt (Max, Q7):** refused and copied, as today. It does not wait.

---

## 7. The widget window

Rules kept: never focusable, off the taskbar, topmost, shown with `SW_SHOWNOACTIVATE`, click-through except while
picking, the monitor under the pointer at that monitor's scale, parked under `--e2e` (rules 184, 185, 1139, 1344).

**Anchor (Part A's widget window).** The chip's bottom edge is 22 css px above the work area's foot, centred on it.
Every face keeps this anchor, so the chip never moves when the window changes size.

| Face | Window (css px), alpha surface | Flat surface (no alpha) |
|---|---|---|
| Chip | 116 x 56, as Part A draws it (18 each side, 14 above, 14 below; the chip's shadow is cut by about 4 px below) | 80 x 28, ground `side-flat`, square corners |
| Chip with toast | `max(116, toast_w + 36)` x `56 + 8 + toast_h`, at most 480 wide | chip and toast boxes only |
| Picker | `256 + 56` x `picker_h + 28 + 22` (28 each side and above, 22 below: down to the foot) | 256 x picker_h, no morph |

- The window is set to the larger size before a morph starts, and shrunk after the fold ends (350 ms), so a resize is
  never seen.
- A picker taller than the work area is capped and its rows scroll (rule 1344). With 30 px rows that needs a very
  short screen; the rule and its tests stay.
- `WIDGET_WIDTH` (480) and `OverlayState::height()` leave the pure crate. A new `widget_size(face, rows, groups,
  toast) -> (w, h)` in `dictation_widget.rs` replaces them, and `bounds_for` takes `(w, h)`.
- macOS: the same card in the same floating panel, placed at the bottom centre of the visible frame (rule 1139).

**Inks.** The widget has no theme store. `Inks` grows from six colours to: `side-flat`, `divider`, `line`, `text`,
`text-soft`, `dim`, `icon`, `accent`, `accent-hi`, `accent-ink`, `failed` (from `flare_theme::agent_colours`, as
`mark_colours.rs` pushes it), and `light`. They are handed over at each outside start, as today (N32). The in-tab chip
needs `failed` too: a new `dict-failed` window property, set where the mark colours are set.

---

## 8. Accessibility

| Element | Role | Label | Description |
|---|---|---|---|
| Chip | text | "Listening", "Starting the speech engine", "Transcribing", "Sending to X", "Sent to X", "Pasted", "Kept unsent, copied", or the error's words (held words have no chip label: the toast says it) | while listening: the live words (partials) |
| Picker box | list | "Send to" | |
| Row | button | "N. tab name, agent" (for example "2. docs-site, Claude", "3. api, Codex", "4. web, Antigravity") | |
| Watermark, bars, dots | none | | |
| Toast | text | its words; the close button is a button labelled "Cancel and copy" | |

Contrast: the digit uses `dim` (4.5:1 on side-flat in the three mockup themes); the picked digit uses `accent-ink`
(4.5:1 on the 7 percent fill, Peach included); the picked border is 3:1 or more.

---

## 9. Rules and tests that change

### 9.1 Regression rules (`docs/regression-rules.md`)

| Rule | Change |
|---|---|
| 2 | amend: held words are typed only after the question is answered, through the same checks |
| 86 | amend: partials are the chip's accessible description, never drawn; still only the final text is pasted |
| 182 | amend: an asking tab is held, never typed into, and delivered through every check after the answer; the send types into Claude, Codex and agy, each through its own `AgentPrompt` reader (5.2) |
| 184 | amend: the window fits each face (section 7), not 480 wide; its held tests are renamed |
| 224 | amend: notes become toasts with the same words; quitting copies held words; held words that end unsent are copied |
| 1074 | amend: "the pill keeps Prism Terminal's words" becomes "the toast keeps them" |
| 1235 | amend: the dictation send also uses `read_prompt`; the new recorded stages of 5.3 and their tests are named |
| 1344 | amend: row height 30 px, no hint line, the cap and scroll stay |
| new | **Held words:** never typed into a question; delivered once answered (6.2); copied on close, exit, identity change, timeout, cancel, switch-off and quit |
| new | **Dictation types into an agent only through its measured prompt reader:** no box to read means nothing is typed for Codex and agy; agy waits on the NORMAL-mode gate (5.4); a stage not yet recorded stays on the safe side |
| new | **The chip and the picker follow the theme:** every colour is a theme token or the failed agent colour, the flame included; no status in the picker |

`docs/parity.md`: new DIFF entries for the pill (lines 868, 877, 878) and the widget card (N18, N19), naming Max's
choice of 2026-12-15, and one for the agent list (Prism Terminal sends to Claude only).

### 9.2 Tests retired or changed

| Test | File | Becomes |
|---|---|---|
| `bars_follow_the_level_rule` | ui_tests/dictation_pill.rs | `the_tape_keeps_17_bars_and_pushes_every_60_ms` (tape.rs) |
| `live_text_shows_the_newest_words` | ui_tests/dictation_pill.rs | `the_live_words_are_the_chips_description` |
| `nothing_is_mounted_while_idle`, `the_pill_never_moves_the_grid`, `the_pill_is_mounted_in_the_window_over_the_terminal_area` | ui_tests/dictation_pill.rs | same checks, renamed for the chip |
| `the_card_is_480_wide_and_the_heights_follow_the_state` | ui_tests/dictation_widget.rs | `the_window_fits_each_face_at_all_eight_scales` |
| `texts_are_pts` | ui_tests/dictation_widget.rs | `the_accessible_labels_keep_the_old_words` |
| `a_disabled_row_has_its_title` | ui_tests/dictation_widget.rs | retired |
| `a_click_picks_a_row_and_a_disabled_row_cannot_be_picked` | ui_tests/dictation_widget.rs | `a_click_picks_any_row` |
| `the_heard_words_have_their_bar_on_the_left` | ui_tests/dictation_widget.rs | retired (no heard words) |
| `a_level_update_redraws_the_bar_only` | ui_tests/dictation_widget.rs | `a_level_update_redraws_the_chip_only` |
| `the_mic_and_the_check_are_the_size_the_glyph_says`, `the_card_wears_the_inks_it_is_given`, `a_flat_surface_paints_the_ground_behind_the_card`, `the_bounds_follow_the_scale_of_the_monitor`, `a_tall_face_stays_on_a_short_monitor`, `a_capped_pick_card_scrolls_its_rows` | ui_tests/dictation_widget.rs | kept, numbers updated |
| `a_disabled_row_cannot_be_picked` | service.rs | `an_asking_row_can_be_picked_and_its_words_are_held` |
| `never_types_into_a_shell_or_into_a_question` | route.rs | kept: a question answers `Wait` and writes nothing; now for each agent kind |
| `dictation_answers_never_types_into_a_shell_or_a_question` | service.rs | kept: a question answers `Held` and writes nothing |
| `dictation_route_lists_only_tabs_with_a_claude_the_orchestrator_first_nine_at_most` | route.rs | `dictation_route_lists_claude_codex_and_agy_tabs_the_orchestrator_first_nine_at_most` (PR 2) |
| `type_checked_types_nothing_where_windows_says_no_claude_runs` | route.rs | kept, plus the same for Codex and agy |
| OverlayState height tests | service.rs | move to `widget_size` tests |
| `widget_text_of` reading `chip` and `reason` | tools/e2e/src/scenarios/anywhere.rs | reads `label` and `agent` |
| `dict.pill` face 1 and 2, widget words "Listening", "Sent to alpha" | e2e dictation.rs, anywhere.rs | unchanged (face numbers and labels kept) |
| screenshot scenes (`dictation-pill-*`, the "No Claude session, copied" note, `disabled: None`) | dictation_scenes.rs, headless.rs `is_dictation_pill_scene` | redone for chip faces, the toast and the picker (with a Codex and an agy row) |
| stroked-glyph counts `("dictation_pill.slint", 1)`, `("dictation_widget.slint", 1)` | ui_tests/icons_misc.rs | `tape_chip.slint` and the new widget file with their new counts (check, clipboard, struck mic; no held glyph) |

### 9.3 New tests

- tape.rs: smoothing (fast up, slow down), 60 ms push, ring of 17, the reduced 390 ms sample and shape.
- Chip: each face mounts the right parts; the end face leaves after 920 ms plus 330 ms (1600 ms for an error);
  reduced motion swaps at once; every colour equals a theme token in pt-default, Peach and Tokyo Night.
- Picker: row height 30, box width 256, digit, tinted marks, the picked look, the flame's tint and opacity per theme,
  the group line only with two copies, no status anywhere, accessible labels.
- Every agent: the tests and recordings of 5.5.
- held.rs (pure, clock passed in): hold, join, cap, answered after two clear polls, a chained question keeps waiting,
  draft keeps waiting, close, exit, identity change, timeout, cancel, switch-off, quit: each copies exactly once.
- dictation_ctl: an in-tab paste into an asking tab types nothing and holds, and delivery after the answer pastes
  with no Enter (Claude and Codex; agy behind its gate); an any-app pick of an asking tab answers `Held`, then sends
  with Enter after the answer; a remote `held` round trip over the link; an old peer's `No` still copies.
- e2e (hidden desktop): `dictate_anywhere` gains a step with the stand-in agent asking a question: pick it, see
  nothing typed, answer it, see the words and the Enter arrive. The `dictation` scenario gains the same step inside
  the window (words placed, no Enter). Both run for the Claude and Codex stand-ins.

---

## 10. Risks

- **PR #399 is open.** Sections 5 and 6 need its reader. If its names or rows change before it merges, PR 2 follows
  them. PR 2 does not start until #399 is merged.
- **Recordings need a model's answer** for the sent, working, approval and question stages (Q9). Until they exist,
  Codex and agy stay on the safe side: held while working, refused with no box, copied.
- **agy's NORMAL mode cannot be seen.** Until 5.4's gate opens, agy picks are held and copied. If the gate never
  opens, agy rows only ever copy (Q10).
- **An agent update changes its box.** A new Codex or agy layout reads as `Unread`, so the send refuses and copies,
  never types blind. The by-hand key scripts (`every_prompt_key_works_in_the_real_*`) catch it after an update.
- **A question the screen does not show as one** (a new Claude Code layout). Then "answered" may come early. The
  delivery still runs `type_checked`, which refuses when the prompt box is missing or a draft is there, so the worst
  case is a refusal with the words copied, never words in a question.
- **A question the screen keeps showing after it was answered** (stale rows). The timeout copies the words.
- **The process id as Codex's and agy's identity.** A restart between the checks is caught; a second agent started
  in the same shell gets a new id and is caught too. An id reused by the system within one send is not a real case.
- **The frame clock keeps the window redrawing while listening.** Only during a recording; the software renderer
  costs more. Measure in the screenshot scenes.
- **Partial paths in Slint.** The check is drawn from computed segment ends (no dash array in Slint). A test pins its
  three points.
- **The copy on quit** is a synchronous clipboard write on the UI thread. A clipboard held by another app could delay
  the quit; the 500 ms bound caps it, and a failed copy is logged.
- **The link change.** A `held` field older copies do not know; they answer `No`, which copies. An older copy also
  refuses Codex and agy tabs, which copies. Tested both ways.
- **Short toasts say less.** "Not sent to X. Words copied." drops the reason (draft, menu, vim mode). The reason
  goes to the crumb log. A tab name is cut with an ellipsis so the toast stays short; two tabs with the same start
  could look alike, so the name is the strip's label (`tab_labels`), which already tells copies apart.
- **The widget toast has no cancel.** From another app the person can cancel only in Flare's window. Accepted:
  the 10-minute timeout copies, and the toast says the words wait.
- **Flat mode** has square corners. Accepted (only the software renderer or Windows before 22H2).

---

## 11. Implementation plan

Three PRs, in order. PR 1 is the visuals with today's behaviour. PR 2 is Codex and agy (after PR #399 merges). PR 3
is "Wait, then send". Each task ends green on `cargo fmt --all --check`,
`cargo clippy -p flare -p flare-dictation -p flare-agent -p flare-term --all-targets -- -D warnings` and
`cargo nextest run -p flare -p flare-dictation -p flare-agent -p flare-term` (the Slint UI tests run on the headless
test backend), plus the touched scenarios of the `tools/e2e` runner, parked or on the hidden desktop. Nothing is put
on screen. No mockup round comes first (Max, Q3): the chip and picker follow the picked mockups, the toasts use
today's `StagedToast` look, and the group line for two copies is drawn to 3.1.

### PR 1: the chip and the picker (`feat/dictation-tape`)

1. **tape.rs and ChipFace.** `crates/flare-dictation/src/tape.rs`, `lib.rs`. Verify: the tape.rs tests.
2. **Theme inputs.** `AgentIcon` tint mode (`tabmark.slint`); `dict-failed` and the light flag on the window; the
   widget's `Inks` grown (`dictation_widget.rs`). Verify: a UI test that tinted Clawd, Codex and agy take the ink;
   inks tests.
3. **`tape_chip.slint`.** The `TapeChip` component (sections 2.1 to 2.4; no held face) and a
   `TapeChipPreview` window. Verify: new chip UI tests at faces 1 to 6, full and reduced motion.
4. **In-tab wiring.** Replace `DictationPill` in `app.slint` with `TapeChip`; `DictView` fields, `chip_face`, the leave
   timers, `push_pill` becomes `push_chip`; remove `dictation_pill.slint`. Verify: the renamed pill tests, `dict.pill`
   probe, e2e `dictation` scenario.
5. **In-tab toast.** `dict-note-box` in `app.slint` in the `StagedToast` look, with an optional icon-only
   close button (used by PR 3), fed from controller messages through the
   table in section 4. Verify: a UI test per row of the table for the in-tab cases.
6. **Picker data.** Drop `disabled`, `chip`, `reason`; add `agent`; labels from `tab_labels` (`agent_hub.rs`
   `send_tabs` takes the strip's labels from `appctl.rs`). The list stays Claude only here. Verify: route.rs and
   service.rs tests as in 9.2.
7. **Widget card.** Rewrite `dictation_widget.slint`: chip, picker (section 3, the group line with two copies), morph,
   widget toast. Verify: widget UI tests as in 9.2 and 9.3.
8. **Widget window.** `widget_size`, the new anchor, resize before the morph and after the fold, flat mode, macOS
   placement. Remove `WIDGET_WIDTH` and `OverlayState::height`. Verify: bounds tests at eight scales, focus and style
   tests, e2e `dictate_anywhere` and `dictate_two_copies` with `widget_text_of` updated.
9. **Docs.** Rules 86, 184, 224, 1074, 1344 and the theme rule; parity DIFF entries; screenshot scenes. Verify:
   the held-by test names in each amended rule exist (grep), scenes render headless.
10. Release build (prebuilt), then ask Max with AskUserQuestion whether to stage it; on a yes,
    `pwsh tools\stage-install.ps1 -Stable -Bin <target>\release -Repo <worktree>`, confirm the installed version,
    then the merge question.

### PR 2: Codex and agy tabs (`feat/dictation-agents`, after PR 1 and PR #399)

11. **Recordings.** The new stages of 5.3 in `agent_stages.script`, recorded headless with `agent_record.rs` into
    `codex_box` and `agy_box`, the READMEs updated. Stages that need a model's answer wait for Q9. Verify: the
    fixtures exist and `agent_box.rs` reads each as 5.3 says.
12. **The prompt reader for the send.** `SendHost::prompt_box` (`Empty`, `Draft`, `Unread`) built from
    `read_prompt(agent_prompt(kind), &em.prompt_screen())` in `dictation_ctl.rs` and `service.rs`. Verify: host
    tests on the recorded screens of all three agents.
13. **Route.** `typeable`, `dictation_route` and `publish_tabs` by agent kind; the process-id identity for Codex and
    agy in `send_tabs`; `type_checked` per 5.2 (no timed Enter without a box, the refused starts, menus, vim mode,
    exact text for agy, a gone box is `Typed`); a working Codex or agy tab refused for now (PR 3 holds it); the
    words of section 4 that named Claude. Verify: the route.rs and service.rs tests of 5.5 and 9.2.
14. **agy's gate.** The 5.4 gate as one flag in the route, shut until `paste-vim-normal` or Q10 says otherwise; a
    shut gate holds and copies with the toast of 5.4. Verify: a test per state of the gate.
15. **e2e.** The stand-in agent's `--kind codex` and `--kind agy`; `dictate_anywhere` picks each. Verify: the
    scenario on the hidden desktop.
16. **Docs.** Rules 182 and 1235, the new agent rule, `features.md`, parity. Then the same build, stage question,
    version check and merge question as task 10.

### PR 3: Wait, then send (`feat/dictation-held`, after PR 2)

17. **held.rs.** The pure hold machine (section 6), with the agent kind and identity. Verify: the held.rs tests.
18. **Route and link.** `SendDecision::Wait` and `Held`; `typeable`; a working Codex or agy tab now waits like an
    asking one until `paste-working` is proven; the link's `held` field both ways. Verify: route.rs tests,
    `tests/link.rs` (new peer and old peer).
19. **Owning copy.** `DictMsg::Hold`, the 250 ms poll timer (`dictation.held`, only while something is held), the
    asking and answered checks per agent, delivery through `type_checked`; the in-tab paste's question check and the
    place-only delivery (Q8). Verify: dictation_ctl tests in 9.3.
20. **Held toasts and quit.** The toasts of 4.1 (each 3 to 8 words), the close button that cancels and copies, the
    widget toast for 3 s with the quiet end, the taskbar flash on a later failure (no widget pop-up), the copy on quit
    and on switch-off, the 10-minute timeout. Verify: a UI test per row of 4.1 that also counts its words (3 to 8,
    the tab name as one), a close-button test that copies once, a quit test that copies once.
21. **e2e.** The asking step in `dictate_anywhere` and in `dictation` (inside the window), for the Claude and Codex
    stand-ins. Verify: the scenarios on the hidden desktop.
22. **Docs.** Rules 2, 182, 224 and the new held rule. Then the same build, stage question, version check and merge
    question as task 10.

---

## 12. Open questions for Max

- **Q9. A model's answer for the recordings.** The sent, working, approval and question stages of Codex and agy need
  the agent to get an answer from a model. Recommended: a stand-in model server on localhost that answers with a
  scripted tool call (no account, no cost, nothing private in the fixtures). Other choice: Max's own login in an empty
  folder (real answers, costs a little, account text must be scrubbed).
- **Q10. agy's vim NORMAL mode.** If the recording shows that a paste in NORMAL mode runs as commands, and Flare cannot
  read agy's vim setting from its settings file, should agy rows stay in the picker with every pick held and copied,
  or be left out of the picker? Recommended: stay listed and copy, so the list matches the tab strip.
- **Q11. The held toast's words.** Recommended: "Question open. Sends after you answer." (6 words). Other choices:
  "Answer the question first, then it sends." (7) or "Waiting for your answer, then sends." (6). The other toasts
  of 4.1 follow whichever style is picked.

## 13. Answers (Max, 2026-12-15)

Max approved the spec ("Approve, build it") and answered the open questions before the build started:

- **Picker:** picker 09 (watermark and tinted agent marks): minimal, shows tab names, follows the theme, carries the
  Flare flame, no finished or question status.
- **Q8 (asking tab):** wait, then send. This also holds for dictation inside Flare, not only from another app.
- **Agents:** every agent tab is listed: Claude, Codex and agy.
- **Toast:** a small toast above the chip.
- **Q11 (held toast):** "Question open. Sends after you answer." The other toasts of 4.1 keep that short style
  (3 to 8 words).
- **Q9 (recordings):** Max's own login, run in an empty temp work folder. Before the fixtures are committed, every
  account text, email, org name, path with the user name and token is scrubbed, and a grep checks it. This is PR 2.
- **Q10 (agy):** agy rows stay listed; a pick copies with the toast until the vim NORMAL-mode gate is proven.

The PR 1 build notes, assumptions and deviations are in the PR 1 description.

### 13.1 Swelling blob (Max's pick, 2026-12-16)

After the installed #413 build Max found the bars on a dark chip too hard to see. Two rounds of mockups followed
(`docs/mockups/2026-12-16-chip-siri/` and `docs/mockups/2026-12-16-chip-siri-2/index.html`). Max: "we can only have
one indicator so no soundwaves, use the siri thing to indicate sound", then picked **variant 1, Swelling blob**.

What was built (`flare-dictation/src/tape.rs`, `crates/flare/ui/tape_chip.slint`):

| What | Value |
|---|---|
| Element | one gradient blob, nothing else, in the fixed Siri palette `#bc82f3 #f5b9ea #8d9fff #ff6778 #ffba71 #c686ff` (not theme tokens; rule 1393 amended) |
| Size | radius `12.5 + 10.5 * v + 0.9 * breath`: a 25 px pebble in silence, about 46 px loud (23.2 to 47.8 px with the breath) |
| Level | the browser's filter: `shown += (level - shown) * (1 - exp(-dt * k))`, k 22 rising, 9 falling, dt at most 0.1 s |
| Brightness | the white core `0.08 + 0.3 v (+ 0.4 bloom)` and the glow `0.16 + 0.36 v` |
| Silence | a slow breath (3.4 s, 0.9 px of radius) and a slow turn (0.45 rad/s, plus 2.8 times the level heard) |
| Working | a calm slow spin (0.32 rad/s), brightness `0.1 + 0.06 sin(1.6 t)` |
| Done | a bloom (peak at 140 ms), then a white check (2.2 px, dark outline) on a near-black disc, whole at 504 ms |
| Kept | a white clipboard on the disc, faded in from 100 ms over 350 ms |
| Error | the palette drains to `#ff3b3b` (240 to 920 ms), a white microphone on the disc fades in, the strike draws (whole at 1160 ms) |
| Light ground | a dark hairline and a soft shadow (always in the widget: its ground is another app) |
| Reduced motion | a steady 26 px blob: no swell, breath or turn; the level shows by brightness only; glyphs whole at once |
| Place | a fixed 28 px slot (rule 1395): centre and bottom never move, the blob grows about the centre |
| Widget window | 80 x 72 css px, the slot's foot 22 px up (the anchor), sized for the largest blob and its glow; a toast 8 px above the largest blob; flat surface 52 x 52 |

Deviations from the mockup, and why:
- The done and error curves are the mockup's, run over 1.4 s and 2.0 s (the mockup loops 2.8 s and 3.2 s), so the
  glyph is whole at least 400 ms before the 920 ms and 1600 ms holds end.
- The glow stops at the box's foot (30 px under the centre in a tab, 36 in the widget); the mockup's reaches 1.9 radii.
- The blob is a small image Rust paints every frame (`tape::paint`), the mockup's canvas drawing ported: Slint's
  software renderer (the fallback and every test) cannot round a gradient or clip to a circle, and Slint has no conic
  gradient or blur filter. The glyphs and the disc are Slint items.
- Kept, starting (a dim silent blob) and quiet (no glyph) have no face in the mockup; they follow done by analogy.

### 13.2 Lava and the Living pill: the "Dictation look" setting (Max, 2026-12-17)

After round 4 of mockups (`docs/mockups/2026-12-17-chip-round4/index.html`) Max picked **12 Lava** and **10 Living
pill** and asked for both to be built as options beside the blob. Settings, Dictation, While dictating, "Dictation
look": Swelling blob (default), Lava, Living pill (`flare.dictation.look`, rule 1690). Both chips use the chosen look.

What was built (`crates/flare-dictation/src/form.rs`, painted through `tape::paint` like the blob):

| What | Lava | Living pill |
|---|---|---|
| Form | a centre disc and six droplets, each blurred (sigma `max(5, 0.24 R)`), laid over each other and cut at 0.34 to 0.60 of the field's alpha, colour saturated 1.45 | a capsule `R (1 + 0.1 e)` by `R (1 - 0.5 e)` whose top and bottom ripple with the voice, filled with two runs of the palette sliding right |
| Size | `R = 24 + 30 v`: about 46 px silent, about 140 px loud (the droplets spread past R) | `R = 24 + 40 v`: a 48 px drop silent, about 141 x 64 px loud |
| Centre | the droplets are moved by their area-weighted centre, then by the opaque body's own centre (2 px grid): within 2 px of the anchor | symmetric about the anchor |
| Inside | a lit spot up left and a deep rim (the two-circle radial shade), a tinted glint | a tinted top light and deep bottom, a pale and a deep voice ribbon, a tinted glint |
| Around | an aura of the body blurred again behind it, a tinted under-shadow | a colour aura hugging the skin, a tinted under-shadow |
| Silence | a small round drop | a round drop with a small dark mic that fades as the voice rises (`0.78 (1 - ease(1.6 v))`) |
| Working | droplets turn faster at a fixed spread, three dark dots | a calm ripple, three dark dots |
| Done | mint palette, a pop, a dark check (whole at 400 ms: the mockup's curve run 1.5 times faster) | the same |
| Error | ember palette, a short shake (6 px, gone in under a second), a dark '!' | the same |
| Kept | the listening palette, a dark clipboard faded in (not in the mockup) | the same |
| Quiet, starting | a calm drop, no glyph; starting is dimmed by the chip as for the blob | the same |
| Reduced motion | still: one size per face, no shake, glyphs whole; the level is the body's opacity (0.6 to 1) | the same |

Placement: each look has its own fixed slot. A form needs about 96 css px of room about its centre, so in a tab the
slot's foot is 82 px up (the blob's is 16), and the widget's window is 192 x 192 (160 x 160 on a flat surface)
standing on the work area's foot with the slot's foot 82 px up; the blob keeps 80 x 72 and 22 px. A toast sits 8 px
above the form's 90 px reach.

Deviations from the mockup, and why:
- Lava's body drifted off its anchor in the mockup (its droplets' centre of mass wandered); here it is held on it.
- Lava swells by `30 v` instead of `40 v`: the droplets spread past R, so `40 v` made it about 190 px across (`30 v` is about 136 px on average, 145 at most).
- The canvas blurs are approximated: a disc blurred by sigma is a smoothstep over 4 sigma; the auras and the glint
  are soft steps of a distance. Lava's field is taken on a 2 css px grid and read between, to stay under 2 ms.
- The glyphs are painted into the image (dark tinted glass), not drawn by Slint.
- Kept and quiet have no face in the mockup; they follow listening.

Previews beside the mockup: `docs/mockups/2026-12-17-chip-round4/rust-previews/` holds `lava-sheet.png`,
`pill-sheet.png` and `blob-sheet.png` (silent, talking, loud, working, done, error and kept over the mockup's dark and
light grounds). `cargo test -p flare-dictation --lib form::tests::write_previews -- --ignored` writes them again, plus
one file per state and ground that is not committed.

### 13.3 Build notes for PR 2 and PR 3 (2026-12-16)

PR 2 and PR 3 were built together in one PR (`feat/dictation-wait-then-send`), on PR 1 and PR #399. What differs from
sections 5, 6 and 11:

- **Recordings (Q9).** The send stages were recorded in the recorder's own sandbox home (stand-in key, a closed model
  port, no login), not with Max's login. A real login would have written session files and refreshed tokens in the
  real `~/.codex` and `~/.gemini`. The stages that need a model answer (an approval box, a question) are not recorded;
  their state comes from the hooks and titles that already decide "asking", and the reader then holds.
- **Recorded facts.** Codex 0.177.4 keeps a pasted line break as two lines, sends on one Enter and queues an Enter
  given while a turn runs. agy 1.5.31 shows a pasted line break as the text `[13;5u` and also queues. Codex in vim
  NORMAL mode takes a paste as keys, so its reader reading "vim mode" (no prompt) is what keeps it safe. agy did not
  turn vim on from `"vim": true` in its settings, so its NORMAL mode is not recorded: the agy gate stays shut.
- **Working Codex and agy tabs wait.** Both queue an Enter while working, but the held path is the proven one; typing
  into a working Codex or agy is a later change.
- **In-window holds.** A paste inside the window into an asking tab is held in "place" mode: after the answer the words
  are pasted, never Enter, and the toast says "Words placed in X".
- **Toast name.** agy's refusals name it by its display name, "Antigravity"; the gate toast says "agy" as in 4.1.
- **Link.** A held answer is asked for with `hold` and answered with `held`; an older copy is never asked and refuses
  as before. A link that drops after a `held` answer leaves the words with the copy that holds them.
