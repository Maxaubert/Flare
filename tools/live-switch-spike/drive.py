# Runs interactive claude in a ConPTY (no window), types prompts, records the screen stream.
import os, sys, time, re, threading, winpty
D = sys.argv[1]; CFG = os.path.join(D,"cfg"); WORK = os.path.join(D,"work"); FLAG = os.path.join(D,"swap.flag"); OUT = os.path.join(D,"screen.txt")
env = {k:v for k,v in os.environ.items() if not re.match(r"^(CLAUDE|ANTHROPIC|FLARE)", k, re.I)}
env.update({"CLAUDE_CONFIG_DIR": CFG, "ANTHROPIC_BASE_URL": "http://127.0.0.1:8798", "_CLAUDE_CODE_ASSUME_FIRST_PARTY_BASE_URL": "1",
            "CLAUDE_GATEWAY_ALLOW_LOOPBACK": "1", "HTTPS_PROXY": "http://127.0.0.1:9", "HTTP_PROXY": "http://127.0.0.1:9",
            "NO_PROXY": "127.0.0.1,localhost", "DISABLE_AUTOUPDATER": "1", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1"})
envblock = "\0".join(f"{k}={v}" for k,v in env.items()) + "\0"
exe = sys.argv[2]
p = winpty.PtyProcess.spawn([exe], cwd=WORK, env=env, dimensions=(40,140))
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
def plain(): 
    t = "".join(buf); t = re.sub(r"\x1b\[[0-9;?]*[ -/]*[@-~]", " ", t); t = re.sub(r"\x1b\][^\x07]*\x07", "", t); return t
def wait_for(pat, secs):
    end = time.time()+secs
    while time.time() < end:
        if re.search(pat, plain()): return True
        time.sleep(0.3)
    return False
def typ(s):
    for ch in s: p.write(ch); time.sleep(0.03)
    time.sleep(0.3); p.write("\r")
log = []
time.sleep(6); log.append(("started", p.isalive()))
open(OUT+".boot","w",encoding="utf-8").write(plain())
typ("/status"); time.sleep(4); open(OUT+".status1","w",encoding="utf-8").write(plain()); p.write("\x1b"); time.sleep(1)
typ("say hi one"); log.append(("pong A", wait_for(r"PONG-A", 40)))
open(FLAG,"w").write("1")
typ("say hi two"); log.append(("pong B after swap", wait_for(r"PONG-B", 40)))
time.sleep(2)
mark=len(buf)
typ("/status"); time.sleep(4); open(OUT+".status2","w",encoding="utf-8").write("".join(buf[mark:])); p.write("\x1b"); time.sleep(1)
open(OUT,"w",encoding="utf-8").write(plain())
print(log, flush=True)
p.write("\x03"); time.sleep(0.5); p.write("\x03"); time.sleep(1)
try: p.terminate(force=True)
except Exception: pass
