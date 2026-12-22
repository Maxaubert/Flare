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
