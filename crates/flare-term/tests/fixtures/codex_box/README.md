# Codex 0.177.4 prompt box recordings (rule 1235)

Raw pty output from the real program on Windows, recorded headless by `../../agent_record.rs` on 2026-12-14, 120x40. Each
file holds the bytes from the start up to one moment; the steps are in `../../agent_stages.script`.

What they show:

- The mark `›` (bold) or `!` in shell mode, in the first column; text from the third column on every row.
- The box is rows with a background of their own, with an empty one above and below. `ruled-*`: the terminal gave no
  answer for its background colour (`FLARE_RECORD_AGENT_NO_GROUND=1`), and the box stands between two rules.
- The caret is the terminal's cursor. The placeholder is dim.
- The text wraps at `cols - 3`. A tall prompt has a dim `↑` or `↓` in the last column, no count.
- `command-picked`: a command from the menu is cyan and one step for the arrows. `file-picked` is plain text.
- `vim-normal`: recorded with `[tui] vim_mode_default = true`; the footer says `NORMAL`.

Recorded with a home folder of its own, a stand-in key and a model server on a closed port: no login, no account text and
nothing sent. Folder names and the user name are replaced by text of the same length, and a long dash by a short one (the repo allows no long ones).

To record again (no window opens):

```
FLARE_RECORD_AGENT=<empty folder> cargo test -p flare-term --test agent_record -- --ignored --nocapture record_the_fixtures_of_codex
```

`ruled-typed` and `ruled-two-lines` come from `record_codex` with `FLARE_RECORD_AGENT_NO_GROUND=1`, `vim-normal` from
`record_codex` with `FLARE_RECORD_AGENT_CONFIG` as above, each with a short script in `FLARE_RECORD_AGENT_SCRIPT`.

The recorder writes `notes.txt` and `nothing.txt` into `<empty folder>/proj` for the `file-*` stages and the key script. `FLARE_RECORD_AGENT_EXE` names the
program when it is not on PATH. After an update of the agent run `every_prompt_key_works_in_the_real_codex` the same way:
it presses every prompt key and reads what came of it.

## The dictation send's stages (2026-12-16)

`paste-lines`, `paste-sent`, `paste-working-typed` and `paste-working` come from `record_the_send_fixtures_of_*`
(`../../agent_send.script`): a bracketed paste with a line break, its Enter (the message goes to the closed port and
fails there), then words pasted and sent while a `!ping` shell command runs (the Enter queues them). `paste-vim-normal`
and the `vim-*` stages come from `record_the_vim_fixtures_of_*` (`../../agent_vim.script`) with vim on in the recorder's
own settings (`FLARE_RECORD_AGENT_CONFIG`). Same sandbox: own home, stand-in key, no login, nothing sent. Codex 0.177.4,
agy 1.5.31. agy did not turn vim on from `"vim": true`, so its NORMAL mode is still not recorded.

## The session rows' stages (2026-12-22, rule 1813)

`session-*` come from `record_the_session_fixtures_of_codex` (`../../agent_session.script`), Codex 0.177.4, the same sandbox: an empty
shell prompt, `/exit` and `/compact` typed in one write, the Enter on `/compact`, a turn that tries the closed port, and
Escape in it. `session-queue-escaped`: Escape with a message queued behind the turn: Codex sends it at once and works on.
Not a file here: under `cmd /k` the Enter on `/exit` ended the program and the shell's prompt came back.

## The question form (2026-12-24, rule 1980)

`question-*`, `async-questions`, `plan-box` and `approval-box` come from codex-cli 0.180.0, the same sandbox, but with a model
that asks: `tools/question-probe/stub_responses.py`, a fake Responses API on 127.0.0.1. All other traffic still goes to the
closed port. The words typed name the form. `status_line = []` keeps the folder's name out of the status row, where Codex
redraws it in pieces that the recorder cannot replace.

```
python tools/question-probe/stub_responses.py 48666 <log.jsonl>
export FLARE_RECORD_AGENT=<empty folder> FLARE_RECORD_AGENT_CONFIG=$'[tui]\nstatus_line = []'
export FLARE_RECORD_AGENT_ARGS=$'--no-daemon\n-c\nmodel_providers.none.base_url="http://127.0.0.1:48666/v1"'
cargo test -p flare-term --test agent_record -- --ignored --nocapture record_the_question_fixtures_of_codex
```

| Files | Run |
|---|---|
| `question-1`, `-1-none`, `-1-notes`, `-2`, `-2-down`, `-1-noted`, `-3`, `-unanswered`, `-2-own`, `-3-none-left`, `-done` | `form three`, 120 columns, `../../agent_question_codex.script` |
| `question-*-cols50`, `question-*-cols30` | the same stages with `FLARE_RECORD_AGENT_COLS` = 50 and 30 |

The others come from `record_codex` with a short script in `FLARE_RECORD_AGENT_SCRIPT` (the first steps of
`agent_question_codex.script`, then the form's name and `save`):

| Files | Run |
|---|---|
| `question-one-rows6`, `question-one-rows6-notes`, `question-one-rows6-down` | `form one`, `FLARE_RECORD_AGENT_ROWS=6`; then Tab; or Down |
| `question-one-rows8-notes` | the same with 8 rows: Down, then Tab |
| `question-one-notes-rows` | `form one`, Tab, notes of two rows (Alt+Enter) |
| `question-paged`, `question-paged-cols50`, `question-paged-rows6` | `form list`, 10 rows; 50 columns and 12 rows; `form long`, 6 rows |
| `question-tall`, `question-tall-end` | `form tall`: 60 options; then Up, to the last one |
| `question-odd` | `form odd`: a question with rows that look like the form's own |
| `question-gap` | `form gap`: an option of two paragraphs |
| `question-long-back` | `form long`, then `resize 50 40`, `resize 120 12`, `resize 120 40`; the log says after how many bytes each came |
| `plan-box`, `approval-box` | `plan` in Plan mode; `approve` outside it |
| `async-questions` | `async` outside Plan mode, with `-c model="gpt-6.3-astra"` in the arguments: Codex gives `request_user_input_async` to models it knows only |

What they show: the header "Question n/m (k unanswered)", with no count once all are answered; the full question; the
options, four columns in, with a "None of the above" added; the notes field while it is open. A long list scrolls and the
hint says "option 3/61". A question that does not fit is shown in pages ("· page 1/6", in a narrow tab "page 1/6 · Q1/1").
Sending with a question unanswered asks first. Backspace takes the choice away. "None of the above" opens the notes at
Enter. Codex refuses a question without options. No old frame stays behind after a resize.
