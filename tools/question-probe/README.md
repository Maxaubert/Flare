# question-probe

Measures how Claude Code draws its AskUserQuestion form, and drives a real `claude` through one with Flare's own
reader and planner. Nothing appears on screen: `claude` runs in a hidden ConPTY.

## Safety (do not loosen)

- A throwaway home and `CLAUDE_CONFIG_DIR` with a fake API key (`probe.py` `sandbox()`): the real `~/.claude` is never
  read or written.
- `ANTHROPIC_BASE_URL` points at `stub_api.py`, a fake Messages API on 127.0.0.1 that answers with a scripted
  `AskUserQuestion` and logs the `tool_result` Claude sends back.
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

`drive.py` exits 0 and prints what the fake API received, for example
`"Which fruits do you like?"="Apple, Cherry", ... ="teal", "Which days work for you?"="Monday, Friday"`.

After a Claude Code update, run `collect.py` and `cargo nextest run -p flare-agent --test measured_forms`; a failure
means the widget changed. What was measured, and when: `docs/session-bridge.md`, "Not verified yet".
