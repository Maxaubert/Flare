"""Measure Claude Code's AskUserQuestion screens in a hidden ConPTY (no window), with a fake API and no outside traffic.

    uv run --with pyte --with pywinpty python tools/question-probe/probe.py --shape form3 --script explore --out out.json

Safety (all mandatory): a throwaway home and CLAUDE_CONFIG_DIR with a fake API key, the real ~/.claude never read or
written; ANTHROPIC_BASE_URL on the local stub (stub_api.py); every other request sent to a dead proxy
(HTTPS_PROXY=http://127.0.0.1:9); no FLARE_* variable, so a probe run from a Flare tab never reaches that Flare. See
README.md.
"""

import argparse
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time

# pyte and the pty are loaded by Term only: drive.py uses sandbox() and the stub with Flare's own pty, on Windows and
# macOS alike, with no package at all (macOS port 2026-12-23).

HERE = os.path.dirname(os.path.abspath(__file__))
FAKE_KEY = "sk-ant-api03-PROBE-FAKE-KEY-0000000000000000000000000000000000000000000000000000-FAKEAA"

KEYS = {
    "Down": "\x1b[B",
    "Up": "\x1b[A",
    "Right": "\x1b[C",
    "Left": "\x1b[D",
    "Tab": "\t",
    "Space": " ",
    "Enter": "\r",
    "Esc": "\x1b",
}


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def claude_exe():
    p = shutil.which("claude")
    if not p:
        sys.exit("claude is not on PATH")
    return p


class Term:
    def __init__(self, argv, env, cwd, cols, rows):
        import pyte
        from winpty import PtyProcess

        self.screen = pyte.Screen(cols, rows)
        self.stream = pyte.Stream(self.screen)
        self.lock = threading.Lock()
        self.raw = []
        self.last = time.time()
        self.proc = PtyProcess.spawn(argv, dimensions=(rows, cols), env=env, cwd=cwd)
        self.alive = True
        threading.Thread(target=self.pump, daemon=True).start()

    def pump(self):
        while self.alive:
            try:
                data = self.proc.read(65536)
            except EOFError:
                self.alive = False
                break
            except Exception:
                time.sleep(0.02)
                continue
            if data:
                with self.lock:
                    self.raw.append(data)
                    self.stream.feed(data)
                    self.last = time.time()

    def rows(self):
        with self.lock:
            return [r.rstrip() for r in self.screen.display]

    def raw_len(self):
        with self.lock:
            return sum(len(c) for c in self.raw)

    def settle(self, quiet=0.6, limit=15.0, since=None, react=2.5):
        """Wait until the screen is quiet. With `since` (the time a key went), first wait up to `react` seconds for
        output after that moment, so a shot never shows the screen from before the key."""
        start = time.time()
        if since is not None:
            while self.last < since and time.time() - start < react:
                time.sleep(0.02)
        while time.time() - start < limit:
            if time.time() - self.last > quiet:
                return
            time.sleep(0.05)

    def wait_for(self, text, limit=30.0):
        start = time.time()
        while time.time() - start < limit:
            if any(text.lower() in r.lower() for r in self.rows()):
                self.settle()
                return True
            time.sleep(0.1)
        return False

    def send(self, s):
        sent = time.time()
        self.proc.write(s)
        return sent

    def close(self):
        self.alive = False
        try:
            self.proc.terminate(force=True)
        except Exception:
            pass


# Inert stand-in for a hook of the person's own settings: the same event and matcher, but it runs nothing of theirs.
INERT_HOOK = "python -c \"import sys; sys.stdin.read()\""


def max_like_settings(home):
    """The person's own ~/.claude/settings.json, read only, as the sandbox's settings: every key kept, `tui` forced to
    fullscreen, and each hook command swapped for INERT_HOOK (their hooks are scripts in the real home that read and
    write it). Their plugins are not installed in the sandbox, so `enabledPlugins` loads nothing. Never reads
    .credentials.json or .claude.json."""
    real = os.path.join(os.path.expanduser("~"), ".claude", "settings.json")
    if os.path.abspath(real).startswith(os.path.abspath(home)):
        sys.exit("max_like_settings: the real home is the sandbox")
    with open(real, encoding="utf-8") as f:
        s = json.load(f)
    for groups in (s.get("hooks") or {}).values():
        for g in groups:
            for h in g.get("hooks", []):
                if h.get("type") == "command":
                    h["command"] = INERT_HOOK
                    h.pop("args", None)
    s["tui"] = "fullscreen"
    s["spinnerTipsEnabled"] = False
    return s


def flare_plugin_copy(home):
    """A copy of the installed Flare build's claude-plugin, rendered the way Flare installs it (hook commands to the
    absolute System32 cmd.exe), with no MCP server and no flare-mcp hook: outside a Flare tab they do nothing.
    Windows only: the Mac plugin is rendered another way."""
    if os.name != "nt":
        sys.exit("--like-max copies the Windows install's plugin; it is not ported to macOS")
    src = os.path.join(os.environ["LOCALAPPDATA"], "StableFlare", "current", "claude-plugin")
    dest = os.path.join(home, "flare-plugin")
    shutil.copytree(src, dest)
    cmd = os.path.join(os.environ.get("SystemRoot", r"C:\Windows"), "System32", "cmd.exe")
    hooks_path = os.path.join(dest, "hooks", "hooks.json")
    with open(hooks_path, encoding="utf-8") as f:
        hooks = json.load(f)
    for ev in list(hooks["hooks"]):
        groups = []
        for g in hooks["hooks"][ev]:
            g["hooks"] = [h for h in g["hooks"] if h.get("command") != "@@FLARE_MCP_EXE@@"]
            for h in g["hooks"]:
                if h.get("command") == "@@FLARE_SYSTEM_CMD@@":
                    h["command"] = cmd
            if g["hooks"]:
                groups.append(g)
        hooks["hooks"][ev] = groups
    with open(hooks_path, "w", encoding="utf-8") as f:
        json.dump(hooks, f, indent=1)
    man = os.path.join(dest, ".claude-plugin", "plugin.json")
    with open(man, encoding="utf-8") as f:
        m = json.load(f)
    m.pop("mcpServers", None)
    with open(man, "w", encoding="utf-8") as f:
        json.dump(m, f, indent=1)
    return dest


def claude_args(like_max, mode, home):
    """The arguments `claude` starts with: a permission mode, and in a Max-like sandbox a copy of Flare's plugin."""
    args = []
    if mode:
        args += ["--permission-mode", mode]
    if like_max:
        args += ["--plugin-dir", flare_plugin_copy(home)]
    return args


def sandbox(port, like_max=False):
    """A throwaway home with a config dir that knows the fake key, onboarding done, the work folder trusted. With
    `like_max`, the settings are the person's own (max_like_settings), fullscreen."""
    # The real path: macOS's temp folder is a link (/var -> /private/var), and claude trusts a folder by its real path.
    home = os.path.realpath(tempfile.mkdtemp(prefix="qprobe-home-"))
    cfg = os.path.join(home, ".claude")
    work = os.path.join(home, "work")
    os.makedirs(cfg)
    os.makedirs(work)
    trusted = {"hasTrustDialogAccepted": True, "hasCompletedProjectOnboarding": True, "allowedTools": []}
    projects = {work: trusted, work.replace("\\", "/"): trusted}
    conf = {
        "hasCompletedOnboarding": True,
        "theme": "dark",
        "numStartups": 5,
        "customApiKeyResponses": {"approved": [FAKE_KEY[-20:]], "rejected": []},
        "projects": projects,
        "lastReleaseNotesSeen": "99.0.0",
        "autoUpdates": False,
    }
    for name in (os.path.join(cfg, ".claude.json"), os.path.join(home, ".claude.json")):
        with open(name, "w", encoding="utf-8") as f:
            json.dump(conf, f)
    with open(os.path.join(cfg, "settings.json"), "w", encoding="utf-8") as f:
        settings = max_like_settings(home) if like_max else {"permissions": {"allow": []}, "spinnerTipsEnabled": False}
        json.dump(settings, f)
    env = {k: v for k, v in os.environ.items()
           if not k.upper().startswith(("ANTHROPIC_", "CLAUDE", "OTEL_", "FLARE_")) and k.upper() not in ("HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY", "ALL_PROXY")}
    env.update({
        "HOME": home,
        "USERPROFILE": home,
        "CLAUDE_CONFIG_DIR": cfg,
        "ANTHROPIC_BASE_URL": f"http://127.0.0.1:{port}",
        "ANTHROPIC_API_KEY": FAKE_KEY,
        "HTTPS_PROXY": "http://127.0.0.1:9",
        "HTTP_PROXY": "http://127.0.0.1:9",
        "https_proxy": "http://127.0.0.1:9",
        "http_proxy": "http://127.0.0.1:9",
        "NO_PROXY": "127.0.0.1,localhost",
        "no_proxy": "127.0.0.1,localhost",
        "DISABLE_AUTOUPDATER": "1",
        "DISABLE_TELEMETRY": "1",
        "DISABLE_ERROR_REPORTING": "1",
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
        "TERM": "xterm-256color",
    })
    return home, work, env


# A script: a list of (name, keys). keys: a KEYS name, "text:<words>", or "wait:<text>". A name of None takes no shot.
SCRIPTS = {
    # Every page of form3: each key the planner may press, and the review.
    "form3": [
        ("q1-initial", None),
        ("q1-down", "Down"),
        ("q1-up", "Up"),
        ("q1-space-apple", "Space"),
        ("q1-down2", "Down"),
        ("q1-down3", "Down"),
        ("q1-space-cherry", "Space"),
        ("q2-right", "Right"),
        ("q1-left-back", "Left"),
        ("q2-right-again", "Right"),
        ("q2-down", "Down"),
        ("q2-down-to-type", "Down"),
        ("q2-type-t", "text:t"),
        ("q2-type-teal", "text:eal"),
        ("q3-enter-typed", "Enter"),
        ("q3-space-monday", "Space"),
        ("q3-down", "Down"),
        ("q3-down2", "Down"),
        ("q3-space-friday", "Space"),
        ("review-right", "Right"),
        ("review-down", "Down"),
        ("review-up", "Up"),
        ("after-submit", "Enter"),
    ],
    # Keys the planner does not press, to know what they do: Enter on a ticked option and on Next, Up at the top, Tab,
    # Left back onto a page with a typed answer.
    "explore": [
        ("x-initial", None),
        ("x-up-at-top", "Up"),
        ("x-enter-on-option", "Enter"),
        ("x-after-enter", None),
        ("x-tab", "Tab"),
        ("x-shift-tab", "\x1b[Z"),
        ("x-down4", "Down,Down,Down,Down"),
        ("x-space-on-type", "Space"),
        ("x-down-next", "Down"),
        ("x-enter-on-next", "Enter"),
        ("x-q2-down2", "Down,Down"),
        ("x-q2-type-blue", "text:blue"),
        ("x-q2-left", "Left"),
        ("x-q2-up", "Up"),
        ("x-q2-right", "Right"),
        ("x-q2-esc-typed", "Esc"),
    ],
    # One multi-select question alone: is there a tab row, what does Right / Enter do.
    "multi1": [
        ("m1-initial", None),
        ("m1-space-apple", "Space"),
        ("m1-down", "Down"),
        ("m1-down2", "Down"),
        ("m1-space-cherry", "Space"),
        ("m1-right", "Right"),
        ("m1-review-enter", "Enter"),
    ],
    "form2": [
        ("f2-initial", None),
        ("f2-space-monday", "Space"),
        ("f2-enter-on-tick", "Enter"),
        ("f2-left", "Left"),
        ("f2-right", "Right"),
        ("f2-q2-enter-small", "Enter"),
        ("f2-review-left", "Left"),
        ("f2-review-right", "Right"),
        ("f2-review-cancel", "Down,Enter"),
    ],
    # Digit keys: on a page with several answers, on a single answer in a form, on a lone question.
    "digits": [
        ("d-q1-initial", None),
        ("d-q1-digit-2", "text:2"),
        ("d-q1-digit-1", "text:1"),
        ("d-q2-right", "Right"),
        ("d-q2-digit-2", "text:2"),
    ],
    "single1-digit": [
        ("sd-initial", None),
        ("sd-digit-2", "text:2"),
    ],
    # The lone question with several answers: Down onto its Submit row, then Enter.
    "multi1-submit": [
        ("ms-initial", None),
        ("ms-space-apple", "Space"),
        ("ms-down-to-submit", "Down,Down,Down,Down"),
        ("ms-enter-submit", "Enter"),
    ],
    # Max's live form of 2026-12-19: look, tick one, move down.
    "test4": [
        ("t4-initial", None),
        ("t4-space", "Space"),
        ("t4-down", "Down"),
    ],
    # Four long tab labels: the first page, and the review after Right on each page.
    "wide4": [
        ("w4-initial", None),
        ("w4-space", "Space"),
        ("w4-right", "Right"),
        ("w4-review", "Right,Right,Right"),
    ],
    # The same form in a tab too short for its options: the first ones, then the last ones.
    "wide4-short": [
        ("w4s-initial", None),
        ("w4s-down4", "Down,Down,Down,Down"),
    ],
    "single1": [
        ("s1-initial", None),
        ("s1-right", "Right"),
        ("s1-left", "Left"),
        ("s1-enter", "Enter"),
    ],
    "long1": [
        ("l1-initial", None),
        ("l1-space", "Space"),
        ("l1-down-to-type", "Down,Down"),
        ("l1-type-long", "text:a much longer typed answer that has to wrap onto the next row of this narrow tab"),
        ("l1-next", "Down"),
        ("l1-enter-next", "Enter"),
        ("l1-pick-small", "Enter"),
        ("l1-review", None),
    ],
}


def planned(pages):
    """A script from the keys Flare's planner presses, page by page: a shot after every key."""
    out = []
    for page, keys in pages:
        out.append((f"{page}-00-start", None))
        for i, k in enumerate(keys, 1):
            label = k[5:] if k.startswith("text:") else k
            out.append((f"{page}-{i:02d}-{label}", k))
    return out


# The keys of flare_agent::form_widget's plans for Apple+Cherry, "teal", Monday+Friday, then Submit.
SCRIPTS["plan3"] = planned([
    ("q1", ["Space", "Down", "Down", "Space", "Down", "Down", "Down", "Enter"]),
    ("q2", ["Down", "Down", "text:t", "text:eal", "Enter"]),
    ("q3", ["Space", "Down", "Down", "Space", "Down", "Down", "Down", "Enter"]),
    ("review", ["Enter"]),
])
# The lone question: Apple+Cherry, then its Submit row.
SCRIPTS["plan1"] = planned([
    ("m1", ["Space", "Down", "Down", "Space", "Down", "Down", "Enter"]),
])


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--shape", default="form3")
    ap.add_argument("--script", default=None)
    ap.add_argument("--cols", type=int, default=120)
    ap.add_argument("--rows", type=int, default=40)
    ap.add_argument("--out", required=True)
    ap.add_argument("--keys", default=None, help="comma list of keys, instead of a script (for the end-to-end run)")
    ap.add_argument("--keep", action="store_true")
    ap.add_argument("--like-max", action="store_true", help="the person's own settings (hooks inert), fullscreen, and a "
                    "copy of Flare's installed claude-plugin")
    ap.add_argument("--before", default="", help="stub_api.py BEFORE: 'bg' runs a background shell before the form")
    ap.add_argument("--mode", default=None, help="--permission-mode for claude (auto, default, ...)")
    ap.add_argument("--name", default=None, help="a session name for claude (--name)")
    ap.add_argument("--raw", default=None, help="also save the raw output and where each shot was taken in it")
    a = ap.parse_args()

    port = free_port()
    home, work, env = sandbox(port, a.like_max)
    log = os.path.join(home, "api.jsonl")
    stub = subprocess.Popen([sys.executable, os.path.join(HERE, "stub_api.py"), str(port), log, a.shape, a.before],
                            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    time.sleep(0.8)
    version = subprocess.run([claude_exe(), "--version"], capture_output=True, text=True, env=env).stdout.strip()
    shots = {"_about": {"claude": version, "cols": a.cols, "rows": a.rows, "shape": a.shape, "like_max": a.like_max,
                        "mode": a.mode, "measured": time.strftime("%Y-%m-%d"), "by": "tools/question-probe/probe.py"}}
    named = ["--name", a.name] if a.name else []
    t = Term([claude_exe(), *claude_args(a.like_max, a.mode, home), *named], env, work, a.cols, a.rows)
    try:
        if not t.wait_for("❯", 40):
            shots["boot-failed"] = t.rows()
            raise SystemExit("claude did not show its prompt")
        t.settle(1.5)
        shots["boot"] = t.rows()
        t.send("Ask me the probe questions.")
        t.settle(0.5)
        t.send("\r")
        if not t.wait_for("to cancel", 40):
            shots["no-form"] = t.rows()
            raise SystemExit("no form showed")
        t.settle(1.0)
        marks = {}
        steps = SCRIPTS[a.script or a.shape] if not a.keys else [(f"k{i}-{k}", k) for i, k in enumerate(a.keys.split(","))]
        for name, key in steps:
            if key:
                parts = [key[5:]] if key.startswith("text:") else key.split(",")
                for part in parts:
                    raw = part if key.startswith("text:") else KEYS.get(part, part.encode().decode("unicode_escape"))
                    sent = t.send(raw)
                    t.settle(0.7, since=sent)
            if name:
                shots[name] = t.rows()
                marks[name] = t.raw_len()
        time.sleep(2.0)
        t.settle(1.0)
        shots["final"] = t.rows()
    finally:
        t.close()
        stub.terminate()
        with open(log, encoding="utf-8") as f:
            shots["_api"] = [json.loads(line) for line in f if line.strip()]
        with open(a.out, "w", encoding="utf-8") as f:
            json.dump(shots, f, ensure_ascii=False, indent=1)
        if a.raw:
            with open(a.raw, "w", encoding="utf-8") as f:
                json.dump({"_about": shots["_about"], "marks": locals().get("marks", {}), "raw": "".join(t.raw)},
                          f, ensure_ascii=False)
        if not a.keep:
            shutil.rmtree(home, ignore_errors=True)
    print("saved", a.out)


if __name__ == "__main__":
    main()
