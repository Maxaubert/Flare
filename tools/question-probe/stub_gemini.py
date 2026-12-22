"""A fake Gemini API on 127.0.0.1 for recording agy's question screen (crates/flare-term/tests/agent_record.rs).

A streaming call that offers the ask_question tool and ends with the person's words gets that call, with the form named
by SHAPE. A call that ends with a tool's answer is logged and gets a short text, and so does any other call. Nothing here
talks to the outside world.

    python stub_gemini.py <port> <log.jsonl> <shape>
"""

import http.server
import json
import sys

FORMS = {
    # Short, one that wraps, several answers.
    "form3": [
        {"question": "Pick a colour?", "options": ["Red", "Blue"], "is_multi_select": False},
        {
            "question": "When the installer finds the search service already running from an earlier version, which of "
                        "these steps should it take before it replaces the files on the disk?",
            "options": ["Stop the service", "Back up the index", "Ask first"],
            "is_multi_select": False,
        },
        {"question": "Which days work for you?", "options": ["Monday", "Wednesday", "Friday"], "is_multi_select": True},
    ],
    "single1": [{"question": "Pick a colour?", "options": ["Red", "Blue"], "is_multi_select": False}],
}

# More options than a pane shows, a question of two paragraphs, and marks a program may draw as styles.
FORMS["tall2"] = [
    {"question": "Which of these files should go?", "options": [f"file number {n}" for n in range(1, 61)],
     "is_multi_select": False},
    {"question": "The `cache` folder is **old**.\n\nMay I clear it now, before the build?",
     "options": ["Yes", "No"], "is_multi_select": False},
]
# A question with a numbered list of its own, and options that wrap.
FORMS["list2"] = [
    {"question": "Two ways are open:\n\n1. Rebuild it.\n2. Patch it.\n\nWhich one do you want?",
     "options": ["(Recommended) Rebuild the whole index from the files on the disk, which takes a few minutes but "
                 "leaves nothing of the old one behind", "Patch it"], "is_multi_select": False},
    {"question": "Pick a size?", "options": ["Small", "Large"], "is_multi_select": True},
]

PORT, LOG, SHAPE = int(sys.argv[1]), sys.argv[2], sys.argv[3]


def log(rec):
    with open(LOG, "a", encoding="utf-8") as f:
        f.write(json.dumps(rec, ensure_ascii=False) + "\n")


class H(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def reply(self, code, ctype, data):
        self.send_response(code)
        self.send_header("content-type", ctype)
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def handle_any(self):
        n = int(self.headers.get("content-length") or 0)
        raw = self.rfile.read(n) if n else b""
        path = self.path.split("?")[0]
        try:
            body = json.loads(raw) if raw else {}
        except ValueError:
            body = {}
        log({"m": self.command, "path": path, "body": body})
        if "enerateContent" not in path:
            return self.reply(404, "application/json", b'{"error":{"code":404,"message":"no","status":"NOT_FOUND"}}')
        tools = [f.get("name") for t in body.get("tools") or [] for f in t.get("functionDeclarations") or []]
        last = ((body.get("contents") or [{}])[-1].get("parts") or [{}])
        answered = any("functionResponse" in p for p in last)
        if "ask_question" in tools and not answered:
            part = {"functionCall": {"name": "ask_question", "args": {"questions": FORMS[SHAPE]}}}
        else:
            part = {"text": "Thanks, noted."}
        out = {
            "candidates": [{"content": {"role": "model", "parts": [part]}, "finishReason": "STOP", "index": 0}],
            "usageMetadata": {"promptTokenCount": 10, "candidatesTokenCount": 10, "totalTokenCount": 20},
            "modelVersion": "stand-in",
        }
        if "stream" in path:
            return self.reply(200, "text/event-stream", b"data: " + json.dumps(out).encode() + b"\r\n\r\n")
        return self.reply(200, "application/json", json.dumps(out).encode())

    do_GET = do_POST = do_HEAD = do_PUT = handle_any


if __name__ == "__main__":
    http.server.ThreadingHTTPServer(("127.0.0.1", PORT), H).serve_forever()
