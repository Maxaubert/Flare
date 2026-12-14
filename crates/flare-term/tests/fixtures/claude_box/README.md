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
