# Claude Code prompt box recordings (rule 1570)

Raw pty output from the real Claude Code 2.1.346, recorded headless by `../../claude_record.rs` on 2026-12-13.
Each file holds the bytes from the start up to one moment:

| Stage | What was typed |
|---|---|
| `empty` | nothing |
| `typed` | `hello world` (never sent) |
| `two-lines` | then `\` and Enter (a typed line break) and `second line` |
| `caret-inside` | then three Left arrows |

Sets:

- `plain-120`: a session with no name, 120x40.
- `named-120`: started with `-n "fix the login page"`, 120x40. The name sits in the top rule: `──── fix the login page ─`.
- `named-60`: a 111-character name at 60x40. The name is cut and no dash comes before it: ` a very long … ─`.

- `native-*` (2026-12-14, 120x40, rule 1618): recorded with `CLAUDE_CODE_NATIVE_CURSOR=1`, which does what the server flag
  `tengu_native_cursor` does: no reverse-video caret, the terminal's own cursor instead. Named as above, but for
  `native-plain-typed`. `typed-unfocused`: after a focus-out report. `running-typed`: `hello world` typed while a shell
  command (`!ping`) runs. `queued-placeholder`: an empty prompt with "Press up to edit queued messages". `wrapped`,
  `six-rows`, `tall-bottom`, `tall-middle` and `tall-top` (31 lines, the caret at the end, 15 and 30 rows up). `hint`
  (`/rename ` and its grey `[name]`), `chip` (a paste of 12 lines between words), `slash-menu`, `model-picker` and
  `permissions-search` (no prompt on the screen).

The recorder turns Claude's non-essential traffic off, and with that the server flags: `FLARE_RECORD_CLAUDE_FEATURES` has
no effect unless that variable is taken away, so set what a flag does by its own variable.

What the recordings show (2.1.346, settings `{"theme":"auto","tui":"fullscreen"}`):

- Claude draws on the alt screen, with mouse tracking on.
- The rules are U+2500 in `#888888`. Only the top rule carries the name.
- The mark `❯` is plain (not dim). The caret is one reverse-video cell. The terminal cursor is hidden and sits on it.
- Titles: `claude`, then the session's name (or `Claude Code`), then `✳ <name>` at rest.

Recorded with a throwaway config folder and a stand-in API key, so no login, no account text and nothing of the
owner's `~/.claude`. The working folder in the banner is replaced by `~\projects\demo---` of the same length.

To record again (no window opens; nothing is sent to Claude):

```
FLARE_RECORD_CLAUDE=<empty folder> FLARE_RECORD_CLAUDE_ARGS=$'-n\nfix the login page' \
FLARE_RECORD_CLAUDE_SETTINGS='{"theme":"auto","tui":"fullscreen"}' FLARE_RECORD_CLAUDE_COLS=120 \
cargo test -p flare-term --test claude_record -- --ignored --nocapture
```

It writes `<stage>.raw` and a per-cell `<stage>.dump` (text, reverse and dim flags, colour runs) for each stage.

More variables: `FLARE_RECORD_CLAUDE_ENV` (`NAME=value`, one per line), `FLARE_RECORD_CLAUDE_STATE` (another
`.claude.json`, `WORK` for the folder) and `FLARE_RECORD_CLAUDE_SCRIPT` (a file of steps, see `drive` in the recorder). Set
`ANTHROPIC_BASE_URL=http://127.0.0.1:9` so that a slip in a script can send nothing.

`every_prompt_key_does_its_work_in_the_real_claude` (same file) presses every prompt key in the real Claude and reads what
came of it, from the steps in `claude_keys.script`. Run it after a Claude update, with and without the native cursor.
