# Live account switch, real-traffic check (review, 2026-12-16): the real interactive claude, through Flare's relay
# (`by_hand_relay_for_the_real_claude`), in front of fake_api.py (run WITHOUT its swap flag: it never answers 401).
# Usage: python relay_drive.py <dir holding cfg/ and work/> <claude.exe> <relay port file> <switch file> <settle s>
# Fake logins only; outside traffic is blocked (HTTPS_PROXY to a closed port).
import os, sys, time, re, json, threading, winpty
D, exe, PORTF, SWITCH, SETTLE = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5])
CFG = os.path.join(D, "cfg"); WORK = os.path.join(D, "work"); OUT = os.path.join(D, "screen.txt")
port = open(PORTF).read().strip()
env = {k: v for k, v in os.environ.items() if not re.match(r"^(CLAUDE|ANTHROPIC|FLARE)", k, re.I)}
env.update({"CLAUDE_CONFIG_DIR": CFG, "ANTHROPIC_BASE_URL": f"http://127.0.0.1:{port}",
            "_CLAUDE_CODE_ASSUME_FIRST_PARTY_BASE_URL": "1", "CLAUDE_GATEWAY_ALLOW_LOOPBACK": "1",
            "HTTPS_PROXY": "http://127.0.0.1:9", "HTTP_PROXY": "http://127.0.0.1:9", "NO_PROXY": "127.0.0.1,localhost",
            "DISABLE_AUTOUPDATER": "1", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1"})
p = winpty.PtyProcess.spawn([exe], cwd=WORK, env=env, dimensions=(40, 140))
buf = []
def reader():
    while True:
        try: s = p.read(4096)
        except Exception: break
        if not s:
            if not p.isalive(): break
            continue
        buf.append(s)
threading.Thread(target=reader, daemon=True).start()
def plain(t=None):
    t = "".join(buf) if t is None else t
    t = re.sub(r"\x1b\[[0-9;?]*[ -/]*[@-~]", " ", t); return re.sub(r"\x1b\][^\x07]*\x07", "", t)
def wait_for(pat, secs, since=0):
    end = time.time() + secs
    while time.time() < end:
        if re.search(pat, plain("".join(buf[since:]))): return True
        time.sleep(0.3)
    return False
def typ(s):
    for ch in s: p.write(ch); time.sleep(0.03)
    time.sleep(0.3); p.write("\r")
def creds(tag):
    return {"claudeAiOauth": {"accessToken": f"sk-ant-oat01-FAKE-{tag}", "refreshToken": f"sk-ant-ort01-FAKE-{tag}",
            "expiresAt": int((time.time() + 3600 * 5) * 1000), "scopes": ["user:inference", "user:profile", "user:sessions:claude_code"],
            "subscriptionType": "max"}}
log = []
time.sleep(6); log.append(("started", p.isalive()))
typ("say hi one"); log.append(("reply on A", wait_for(r"PONG-A", 40)))
# What Flare's switch does: the incoming login and identity into the live files, then the relay is told.
json.dump(creds("B"), open(os.path.join(CFG, ".credentials.json"), "w"))
cj = os.path.join(CFG, ".claude.json"); st = json.load(open(cj))
st["oauthAccount"] = {"accountUuid": "00000000-0000-0000-0000-00000000000b", "emailAddress": "b@example.invalid",
                      "organizationUuid": "00000000-0000-0000-0000-0000000000bb", "displayName": "Fake B", "organizationName": "Fake Org B"}
json.dump(st, open(cj, "w"))
open(SWITCH, "w").write("1")
time.sleep(SETTLE + 1)
mark = len(buf)
typ("say hi two"); log.append(("reply on B after the switch", wait_for(r"PONG-B", 60, mark)))
mark = len(buf)
typ("say hi three"); log.append(("reply on B again", wait_for(r"PONG-B", 40, mark)))
time.sleep(1)
log.append(("refusals", open(PORTF + ".refusals").read()))
open(OUT, "w", encoding="utf-8").write(plain())
print(log, flush=True)
p.write("\x03"); time.sleep(0.5); p.write("\x03"); time.sleep(1)
try: p.terminate(force=True)
except Exception: pass
