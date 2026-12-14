"""Checks the bundled Claude plugin's hooks modules with Claude Code's own tools (rules 1580 and 1604).

It renders crates/flare-agent/claude-plugin into a temp folder (placeholders swapped for real paths, the MCP
hooks and server left out), copies crates/flare-agent/claude-plugin-tests/*.test.ts into its tests folder, and runs
`claude plugin validate` and `claude plugin test` there. The shipped plugin never holds a test file.

Run: python tools/claude-plugin-test.py
"""

import glob
import json
import os
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRC = os.path.join(ROOT, "crates", "flare-agent", "claude-plugin")
TESTS = os.path.join(ROOT, "crates", "flare-agent", "claude-plugin-tests")
SYSTEM_CMD = "@@FLARE_SYSTEM_CMD@@"
MCP_EXE = "@@FLARE_MCP_EXE@@"


def render(dest: str) -> None:
    shutil.copytree(SRC, dest)
    other = "hook.sh" if os.name == "nt" else "hook.cmd"
    os.remove(os.path.join(dest, other))
    hooks_path = os.path.join(dest, "hooks", "hooks.json")
    with open(hooks_path, encoding="utf-8") as f:
        hooks = json.load(f)
    shell = os.path.join(os.environ.get("SystemRoot", "C:\\Windows"), "System32", "cmd.exe") if os.name == "nt" else "/bin/sh"
    for event, groups in list(hooks["hooks"].items()):
        for group in groups:
            group["hooks"] = [h for h in group["hooks"] if h["command"] != MCP_EXE]
            for hook in group["hooks"]:
                if hook["command"] == SYSTEM_CMD:
                    hook["command"] = shell
                    if os.name != "nt":
                        hook["args"] = ["${CLAUDE_PLUGIN_ROOT}/hook.sh"] + hook["args"][4:]
        hooks["hooks"][event] = [g for g in groups if g["hooks"]]
    hooks["hooks"] = {k: v for k, v in hooks["hooks"].items() if v}
    with open(hooks_path, "w", encoding="utf-8") as f:
        json.dump(hooks, f, indent=2)
    manifest_path = os.path.join(dest, ".claude-plugin", "plugin.json")
    with open(manifest_path, encoding="utf-8") as f:
        manifest = json.load(f)
    manifest.pop("mcpServers", None)
    with open(manifest_path, "w", encoding="utf-8") as f:
        json.dump(manifest, f, indent=2)
    os.makedirs(os.path.join(dest, "tests"))
    for test in glob.glob(os.path.join(TESTS, "*.test.ts")):
        shutil.copy(test, os.path.join(dest, "tests"))


def main() -> int:
    claude = shutil.which("claude")
    if claude is None:
        print("claude is not on PATH")
        return 1
    with tempfile.TemporaryDirectory(prefix="flare-plugin-test-") as tmp:
        dest = os.path.join(tmp, "flare-status")
        render(dest)
        for step in ("validate", "test"):
            code = subprocess.call([claude, "plugin", step, dest])
            if code != 0:
                print(f"claude plugin {step} failed: {code}")
                return code
    return 0


if __name__ == "__main__":
    sys.exit(main())
