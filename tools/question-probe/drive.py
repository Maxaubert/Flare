"""End to end: Flare's own pty, terminal model and form planner answer a real `claude` (crates/flare-term/examples/
question_drive.rs), with the same safety as probe.py: a throwaway home and config with a fake key, a local fake API,
and every other request sent to a dead proxy. Prints what the fake API got back.

    cargo build -p flare-term --example question_drive
    python tools/question-probe/drive.py <path to question_drive.exe> [form3|multi1|test4|wide4] [cols] [rows] [--like-max] [--mode M] [--before bg|agent] [-- claude args]

--like-max, --mode and --before are probe.py's: the person's own settings (hooks inert), fullscreen, a copy of Flare's installed
claude-plugin, and claude's --permission-mode. Words after `--` go to claude as they are, such as
`--settings '{"tui":"fullscreen"}'` or `--name x`.
"""

import json
import os
import shutil
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from probe import HERE, claude_args, claude_exe, free_port, sandbox  # noqa: E402


def main():
    argv = sys.argv[1:]
    extra = []
    if "--" in argv:
        i = argv.index("--")
        argv, extra = argv[:i], argv[i + 1:]
    like_max = "--like-max" in argv
    argv = [a for a in argv if a != "--like-max"]
    opts = {"--mode": None, "--before": ""}
    for flag in opts:
        if flag in argv:
            i = argv.index(flag)
            opts[flag] = argv[i + 1]
            del argv[i:i + 2]
    mode, before = opts["--mode"], opts["--before"]
    exe = argv[0]
    shape = argv[1] if len(argv) > 1 else "form3"
    cols = argv[2] if len(argv) > 2 else "120"
    rows = argv[3] if len(argv) > 3 else "40"
    port = free_port()
    home, work, env = sandbox(port, like_max)
    log = os.path.join(home, "api.jsonl")
    stub = subprocess.Popen([sys.executable, os.path.join(HERE, "stub_api.py"), str(port), log, shape, before],
                            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    time.sleep(0.8)
    try:
        r = subprocess.run([exe, claude_exe(), work, shape, cols, rows, *claude_args(like_max, mode, home), *extra],
                           env=env, timeout=300, capture_output=True,
                           text=True, encoding="utf-8", errors="replace",
                           creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        print(r.stdout, end="")
        print(r.stderr, end="", file=sys.stderr)
        code = r.returncode
    finally:
        stub.terminate()
    sent = []
    if os.path.exists(log):
        with open(log, encoding="utf-8") as f:
            recs = [json.loads(x) for x in f if x.strip()]
            sent = [r["tool_result"][0]["content"] for r in recs if "tool_result" in r]
            # What the fake API saw, in order: which turn it answered how (no contents).
            print("stub log:", ", ".join("+".join(k for k in r if k not in ("path", "t", "tool_result", "bg_result"))
                                         + ("+result" if "tool_result" in r or "bg_result" in r else "")
                                         for r in recs))
    shutil.rmtree(home, ignore_errors=True)
    print("driver exit", code)
    print("the fake API got:", json.dumps(sent, ensure_ascii=False))
    sys.exit(code)


if __name__ == "__main__":
    main()
