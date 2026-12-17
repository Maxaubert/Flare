"""End to end: Flare's own pty, terminal model and form planner answer a real `claude` (crates/flare-term/examples/
question_drive.rs), with the same safety as probe.py: a throwaway home and config with a fake key, a local fake API,
and every other request sent to a dead proxy. Prints what the fake API got back.

    cargo build -p flare-term --example question_drive
    python tools/question-probe/drive.py <path to question_drive.exe> [form3|multi1] [cols]
"""

import json
import os
import shutil
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from probe import HERE, claude_exe, free_port, sandbox  # noqa: E402


def main():
    exe = sys.argv[1]
    shape = sys.argv[2] if len(sys.argv) > 2 else "form3"
    cols = sys.argv[3] if len(sys.argv) > 3 else "120"
    port = free_port()
    home, work, env = sandbox(port)
    log = os.path.join(home, "api.jsonl")
    stub = subprocess.Popen([sys.executable, os.path.join(HERE, "stub_api.py"), str(port), log, shape],
                            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    time.sleep(0.8)
    try:
        r = subprocess.run([exe, claude_exe(), work, shape, cols], env=env, timeout=300, capture_output=True,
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
            sent = [json.loads(x)["tool_result"][0]["content"] for x in f if '"tool_result"' in x]
    shutil.rmtree(home, ignore_errors=True)
    print("driver exit", code)
    print("the fake API got:", json.dumps(sent, ensure_ascii=False))
    sys.exit(code)


if __name__ == "__main__":
    main()
