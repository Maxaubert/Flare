# Live account switch spike 2 (docs/superpowers/specs/2026-12-16-live-account-switch-design.md). Usage:
#   python fake_api.py <cfg dir> <log.jsonl> <swap flag file>; then python drive.py <dir holding cfg/ and work/> <claude.exe>
# Fake Anthropic API for spike 2. Logs token fingerprints only (fake tokens).
import http.server, json, hashlib, sys, time, os
CFG, LOG, FLAG = sys.argv[1], sys.argv[2], sys.argv[3]
state = {"refused": 0}
def fp(h):
    if not h: return "none"
    return hashlib.sha256(h.split(" ",1)[-1].strip().encode()).hexdigest()[:8]
def creds(tag):
    return {"claudeAiOauth": {"accessToken": f"sk-ant-oat01-FAKE-{tag}", "refreshToken": f"sk-ant-ort01-FAKE-{tag}",
            "expiresAt": int((time.time()+3600*5)*1000), "scopes": ["user:inference","user:profile","user:sessions:claude_code"],
            "subscriptionType": "max"}}
A = hashlib.sha256(b"sk-ant-oat01-FAKE-A").hexdigest()[:8]
def sse(text):
    ev = [("message_start", {"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","model":"claude-opus-4-5","content":[],"stop_reason":None,"stop_sequence":None,"usage":{"input_tokens":5,"output_tokens":1}}}),
          ("content_block_start", {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
          ("content_block_delta", {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}),
          ("content_block_stop", {"type":"content_block_stop","index":0}),
          ("message_delta", {"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":None},"usage":{"output_tokens":3}}),
          ("message_stop", {"type":"message_stop"})]
    return "".join(f"event: {e}\ndata: {json.dumps(d)}\n\n" for e,d in ev).encode()
class H(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self,*a): pass
    def handle_any(self):
        n = int(self.headers.get("content-length") or 0); body = self.rfile.read(n) if n else b""
        path = self.path.split("?")[0]; auth = fp(self.headers.get("authorization"))
        try: j = json.loads(body or b"{}")
        except Exception: j = {}
        rec = {"t": round(time.time(),2), "m": self.command, "path": path, "auth": auth, "sess": self.headers.get("x-claude-code-session-id"), "stream": j.get("stream")}
        if path in ("/v1/messages","/v1/complete"):
            if os.path.exists(FLAG) and auth == A:
                json.dump(creds("B"), open(os.path.join(CFG,".credentials.json"),"w"))
                cj = os.path.join(CFG, ".claude.json"); st = json.load(open(cj))
                st["oauthAccount"] = {"accountUuid": "00000000-0000-0000-0000-00000000000b", "emailAddress": "b@example.invalid", "organizationUuid": "00000000-0000-0000-0000-0000000000bb", "displayName": "Fake B", "organizationName": "Fake Org B"}
                json.dump(st, open(cj, "w"))
                state["refused"] += 1; rec["answer"] = 401
                open(LOG,"a").write(json.dumps(rec)+"\n")
                b = b'{"type":"error","error":{"type":"authentication_error","message":"OAuth token has expired."}}'
                self.send_response(401); self.send_header("content-type","application/json"); self.send_header("content-length",str(len(b))); self.end_headers(); self.wfile.write(b); return
            text = "PONG-" + ("A" if auth == A else "B")
            rec["answer"] = 200; open(LOG,"a").write(json.dumps(rec)+"\n")
            if j.get("stream"):
                b = sse(text); self.send_response(200); self.send_header("content-type","text/event-stream"); self.send_header("content-length",str(len(b))); self.end_headers(); self.wfile.write(b)
            else:
                b = json.dumps({"id":"msg_1","type":"message","role":"assistant","model":"claude-opus-4-5","content":[{"type":"text","text":text}],"stop_reason":"end_turn","stop_sequence":None,"usage":{"input_tokens":5,"output_tokens":3}}).encode()
                self.send_response(200); self.send_header("content-type","application/json"); self.send_header("content-length",str(len(b))); self.end_headers(); self.wfile.write(b)
            return
        rec["answer"] = 404; open(LOG,"a").write(json.dumps(rec)+"\n")
        b = b'{}'; self.send_response(404); self.send_header("content-length","2"); self.end_headers(); self.wfile.write(b)
    do_GET = do_POST = do_HEAD = do_PUT = handle_any
if __name__ == "__main__":
    json.dump(creds("A"), open(os.path.join(CFG,".credentials.json"),"w"))
    print("A", A, "B", hashlib.sha256(b"sk-ant-oat01-FAKE-B").hexdigest()[:8], flush=True)
    http.server.ThreadingHTTPServer(("127.0.0.1", 8798), H).serve_forever()
