# question-probe

Measures how Claude Code draws its AskUserQuestion form, and drives a real `claude` through one with Flare's own
reader and planner. Nothing appears on screen: `claude` runs in a hidden ConPTY.

## Safety (do not loosen)

- A throwaway home and `CLAUDE_CONFIG_DIR` with a fake API key (`probe.py` `sandbox()`): the real `~/.claude` is never
  read or written.
- `ANTHROPIC_BASE_URL` points at `stub_api.py`, a fake Messages API on 127.0.0.1 that answers with a scripted
  `AskUserQuestion` and logs the `tool_result` Claude sends back.
- No `FLARE_*` variable reaches `claude`: run from a Flare tab, the plugin copy's modules would otherwise talk to that
  Flare with the tab's token.
- Every other request goes to a dead proxy: `HTTPS_PROXY` / `HTTP_PROXY` = `http://127.0.0.1:9`, `NO_PROXY` =
  `127.0.0.1,localhost`. An earlier spike without it sent fake tokens to Anthropic.

## Run

Needs `claude` on PATH and [uv](https://docs.astral.sh/uv/).

```
# One run: a form shape (stub_api.py FORMS) and a key script (probe.py SCRIPTS); a JSON of every screen.
uv run --with pyte --with pywinpty python tools/question-probe/probe.py --shape form3 --script form3 --out out.json

# Every run, written as the test fixtures:
#   crates/flare-agent/tests/fixtures/question_screens_measured.json  (screens, keyed "<run>/<shot>")
#   crates/flare-term/tests/fixtures/question_form3_raw.json          (raw output of the form3 run)
uv run --with pyte --with pywinpty python tools/question-probe/collect.py

# End to end with Flare's pty, terminal model and planner (crates/flare-term/examples/question_drive.rs).
cargo build -p flare-term --example question_drive
uv run --with pyte --with pywinpty python tools/question-probe/drive.py <target>/debug/examples/question_drive.exe form3
```

## A sandbox like the person's own setup

`probe.py` and `drive.py` take `--like-max` (and `--mode auto|default`, `--before bg|agent|long`):

- `--like-max`: the sandbox's `settings.json` is a copy of the real `~/.claude/settings.json` (read only; never
  `.credentials.json` or `.claude.json`), with `tui` set to fullscreen and every hook command swapped for one that
  runs nothing (the real hooks are scripts in the real home). `claude` also gets `--plugin-dir` with a copy of the
  installed Flare build's `claude-plugin` (`%LOCALAPPDATA%\StableFlare\current`), rendered as Flare installs it but
  without flare-mcp (no MCP server, no flare-mcp hooks). The person's other plugins are not installed in the sandbox.
- `--mode`: `claude --permission-mode`. In auto mode the fake gateway brings up a classifier billing notice before a
  tool runs; `question_drive` presses Enter on it.
- `--before`: `bg` runs a background shell first, `agent` a background subagent (its requests are held open), `long`
  writes a long reply before the form.

So it differs from the real tab in: no login or real model, no Remote Control, no flare-mcp, inert hooks, none of the
person's other plugins, and in auto mode a classifier that cannot judge (the fake gateway answers it with plain text,
so a tool call that needs it is blocked: `--before agent` starts no subagent in auto mode). Its shots
hold no personal data (check before committing a new fixture). Example, at the size of Max's tab:

```
uv run --with pyte --with pywinpty python tools/question-probe/drive.py <question_drive.exe> form3 150 42 --like-max --mode auto
```

To see how a screen reads without answering it, set `QPROBE_LOOK` to a list of sizes and keys (`60x40,Down`, `-` for
none): `question_drive` prints the question, whether it is a prompt and a form, why not, and every row, after each step.
Words after `--` go to `claude`: `--name x` for a named session, `--settings '{"tui":"fullscreen"}'`. `probe.py` takes
`--name` too.

```
QPROBE_LOOK=60x40,40x40 uv run --with pyte --with pywinpty python tools/question-probe/drive.py <question_drive.exe> wide4 90 40 -- --name my-session
```

`question_drive` also runs the hub's `QuestionWatch` on Flare's emulator and, on each page, watches 4 s with no key:
how much output came, and what the watch and `extract_question` read. `QPROBE_DUMP=1` prints every row it reads.

`drive.py` exits 0 and prints what the fake API received, for example
`"Which fruits do you like?"="Apple, Cherry", ... ="teal", "Which days work for you?"="Monday, Friday"`.

After a Claude Code update, run `collect.py` and `cargo nextest run -p flare-agent --test measured_forms`; a failure
means the widget changed. What was measured, and when: `docs/session-bridge.md`, "Not verified yet".

## agy

`stub_gemini.py` is the same for Antigravity (agy): a fake Gemini API that answers with an `ask_question` call. The
recorder is `crates/flare-term/tests/agent_record.rs`; how to run it: `crates/flare-term/tests/fixtures/agy_box/README.md`.

## Codex

`stub_responses.py` is the same for Codex: a fake Responses API that answers with a `request_user_input` call. The words
typed name the form ("form three", "form tall"). The same recorder; how to run it:
`crates/flare-term/tests/fixtures/codex_box/README.md`.
