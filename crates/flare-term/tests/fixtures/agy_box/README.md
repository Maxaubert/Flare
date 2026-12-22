# Antigravity (agy) 1.5.30 prompt box recordings (rule 1235)

Raw pty output from the real program on Windows, recorded headless by `../../agent_record.rs` on 2026-12-14, 120x40. Each
file holds the bytes from the start up to one moment; the steps are in `../../agent_stages.script`.

What they show:

- The mark `>` or `!` in shell mode, between two plain rules; text from the third column on every row.
- The caret is the terminal's cursor, with `useTerminalCursor` on or off. An empty prompt has no placeholder.
- The text wraps at `cols - 3`. A tall prompt shows `↑ 25 more lines` as its first row, `↓ 1 more lines` as its last.
- In its vim NORMAL mode the screen says nothing (INSERT and VISUAL are shown).

Recorded with a home folder of its own, a stand-in key and a model server on a closed port: no login, no account text and
nothing sent. Folder names and the user name are replaced by text of the same length, and a long dash by a short one (the repo allows no long ones).

To record again (no window opens):

```
FLARE_RECORD_AGENT=<empty folder> cargo test -p flare-term --test agent_record -- --ignored --nocapture record_the_fixtures_of_agy
```

The recorder writes `notes.txt` and `nothing.txt` into `<empty folder>/proj` for the `file-*` stages and the key script. `FLARE_RECORD_AGENT_EXE` names the
program when it is not on PATH. After an update of the agent run `every_prompt_key_works_in_the_real_agy` the same way:
it presses every prompt key and reads what came of it.

## The dictation send's stages (2026-12-16)

`paste-lines`, `paste-sent`, `paste-working-typed` and `paste-working` come from `record_the_send_fixtures_of_*`
(`../../agent_send.script`): a bracketed paste with a line break, its Enter (the message goes to the closed port and
fails there), then words pasted and sent while a `!ping` shell command runs (the Enter queues them). `paste-vim-normal`
and the `vim-*` stages come from `record_the_vim_fixtures_of_*` (`../../agent_vim.script`) with vim on in the recorder's
own settings (`FLARE_RECORD_AGENT_CONFIG`). Same sandbox: own home, stand-in key, no login, nothing sent. Codex 0.177.4,
agy 1.5.31. agy did not turn vim on from `"vim": true`, so its NORMAL mode is still not recorded.

## The session rows' stages (2026-12-22, rule 1813)

`session-*` come from `record_the_session_fixtures_of_agy` (`../../agent_session.script`), agy 1.6.1, the same sandbox: an empty
shell prompt, `/exit` and `/compact` typed in one write, the Enter on `/compact`, a turn that tries the closed port, and
Escape in it. `session-compact-sent`: "Nothing to compact yet." stands in the empty box, the caret hidden, until the next key. Recorded with
`FLARE_RECORD_AGENT_ENV=AGY_CLI_OSC7501=on`, as Flare sets it.
Not a file here: under `cmd /k` the Enter on `/exit` ended the program and the shell's prompt came back.
