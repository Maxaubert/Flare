"""Run every probe and write the measured fixtures Flare's tests read.

    uv run --with pyte --with pywinpty python tools/question-probe/collect.py

Writes crates/flare-agent/tests/fixtures/question_screens_measured.json (every shot, keyed "<run>/<shot>") and
crates/flare-term/tests/fixtures/question_form3_raw.json (the raw output of the form3 run, for Flare's own emulator).
"""

import json
import os
import re
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
SCREENS = os.path.join(ROOT, "crates", "flare-agent", "tests", "fixtures", "question_screens_measured.json")
RAW = os.path.join(ROOT, "crates", "flare-term", "tests", "fixtures", "question_form3_raw.json")

# (run name, shape, script, cols, extra probe.py arguments)
RUNS = [
    ("form3", "form3", "form3", 120),
    ("plan3", "form3", "plan3", 120),
    ("plan1", "multi1", "plan1", 120),
    ("form3-80", "form3", "form3", 80),
    ("explore", "form3", "explore", 120),
    ("digits", "form3", "digits", 120),
    ("multi1", "multi1", "multi1", 120),
    ("multi1-submit", "multi1", "multi1-submit", 120),
    ("form2", "form2", "form2", 120),
    ("single1", "single1", "single1", 120),
    ("single1-digit", "single1", "single1-digit", 120),
    ("long1-70", "long1", "long1", 70),
    # Max's live form of 2026-12-19 at his tab's width and a narrow one.
    ("test4-90", "test4", "test4", 90),
    ("test4-60", "test4", "test4", 60),
    # What else Claude Code draws around a form (rule 1795): a named session's rule under the hint, the plan's file over
    # the tab row in plan mode, a tab row that wraps, options that do not fit.
    ("test4-90-named", "test4", "test4", 90, ["--name", "my-session"]),
    ("test4-40-longname", "test4", "test4", 40, ["--name", "a long session name that does not fit the tab"]),
    ("plan1-named", "multi1", "plan1", 120, ["--name", "my-session"]),
    ("test4-90-planmode", "test4", "test4", 90, ["--mode", "plan", "--name", "my-session"]),
    ("wide4-60", "wide4", "wide4", 60, ["--rows", "60"]),
    ("wide4-40-short", "wide4", "wide4-short", 40, ["--rows", "40"]),
    # The person's own setup (probe.py --like-max: their settings with hooks inert, fullscreen, Flare's claude-plugin)
    # in auto mode at the size of their tab. Kept from the old fixture when this PC has no ~/.claude/settings.json.
    ("max150", "form3", "plan3", 150, ["--like-max", "--mode", "auto", "--rows", "42"]),
]
USER_DIR = re.compile(r"\\Users\\[^\\]+\\")
LIKE_MAX_OK = os.path.exists(os.path.join(os.path.expanduser("~"), ".claude", "settings.json"))


def run(spec, tmp):
    name, shape, script, cols, *extra = spec
    extra = extra[0] if extra else []
    out = os.path.join(tmp, f"{name}.json")
    argv = [sys.executable, os.path.join(HERE, "probe.py"), "--shape", shape, "--script", script,
            "--cols", str(cols), "--out", out, *extra]
    if name == "form3":
        argv += ["--raw", os.path.join(tmp, "raw.json")]
    subprocess.run(argv, check=True)
    with open(out, encoding="utf-8") as f:
        return name, json.load(f)


def trimmed(rows):
    while rows and not rows[-1].strip():
        rows = rows[:-1]
    return rows


def main():
    tmp = tempfile.mkdtemp(prefix="qprobe-collect-")
    runs = [r for r in RUNS if LIKE_MAX_OK or "--like-max" not in (r[4] if len(r) > 4 else [])]
    with ThreadPoolExecutor(4) as pool:
        results = list(pool.map(lambda s: run(s, tmp), runs))
    with open(SCREENS, encoding="utf-8") as f:
        old = json.load(f)
    about = None
    screens = {}
    answers = {}
    for name, shots in results:
        about = about or shots["_about"]
        # Claude's own words hold an em-dash, which the repository never carries (a test checks): a hyphen stands in.
        answers[name] = [r["tool_result"][0]["content"].replace("\u2014", "-")
                         for r in shots["_api"] if "tool_result" in r]
        for k, v in shots.items():
            if not k.startswith("_") and k != "boot":
                # Plan mode shows the plan's path: the account name in it is swapped for one of five letters.
                screens[f"{name}/{k}"] = [USER_DIR.sub(r"\\Users\\owner\\", r) for r in trimmed(v)]
    for name in {r[0] for r in RUNS} - {r[0] for r in runs}:
        answers[name] = old["_about"]["answers_sent"].get(name, [])
        screens.update({k: v for k, v in old.items() if k.startswith(f"{name}/")})
    head = {
        "claude": about["claude"],
        "measured": about["measured"],
        "how": "MEASURED, not derived: tools/question-probe (hidden ConPTY, pyte, fake local API). Keys are "
               "<run>/<shot>; each shot is the whole screen after the key its name gives.",
        "answers_sent": answers,
    }
    with open(SCREENS, "w", encoding="utf-8") as f:
        json.dump({"_about": head, **screens}, f, ensure_ascii=False, indent=1)
    with open(os.path.join(tmp, "raw.json"), encoding="utf-8") as f:
        raw = json.load(f)
    with open(RAW, "w", encoding="utf-8") as f:
        json.dump(raw, f, ensure_ascii=False)
    print("wrote", SCREENS, "and", RAW)


if __name__ == "__main__":
    main()
