"""Run every probe and write the measured fixtures Flare's tests read.

    uv run --with pyte --with pywinpty python tools/question-probe/collect.py

Writes crates/flare-agent/tests/fixtures/question_screens_measured.json (every shot, keyed "<run>/<shot>") and
crates/flare-term/tests/fixtures/question_form3_raw.json (the raw output of the form3 run, for Flare's own emulator).
"""

import json
import os
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
SCREENS = os.path.join(ROOT, "crates", "flare-agent", "tests", "fixtures", "question_screens_measured.json")
RAW = os.path.join(ROOT, "crates", "flare-term", "tests", "fixtures", "question_form3_raw.json")

# (run name, shape, script, cols)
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
]


def run(spec, tmp):
    name, shape, script, cols = spec
    out = os.path.join(tmp, f"{name}.json")
    argv = [sys.executable, os.path.join(HERE, "probe.py"), "--shape", shape, "--script", script,
            "--cols", str(cols), "--out", out]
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
    with ThreadPoolExecutor(4) as pool:
        results = list(pool.map(lambda s: run(s, tmp), RUNS))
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
                screens[f"{name}/{k}"] = trimmed(v)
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
