"""A fake Anthropic Messages API on 127.0.0.1 for the question probe.

Every /v1/messages call that offers the AskUserQuestion tool and ends with a plain user message gets a streamed
tool_use of AskUserQuestion with the form named by SHAPE. A call that ends with a tool_result is logged (the answers
Claude Code sends back) and answered with a short text. Any other call (titles, checks) gets a short text. Nothing
here talks to the outside world.

    python stub_api.py <port> <log.jsonl> <shape>
"""

import http.server
import json
import sys
import time

FORMS = {
    # Max's live test of 2026-12-17: several answers, a typed answer, several answers.
    "form3": [
        {
            "question": "Which fruits do you like?",
            "header": "Fruits",
            "multiSelect": True,
            "options": [
                {"label": "Apple", "description": "Crisp and sweet."},
                {"label": "Banana", "description": "Soft and yellow."},
                {"label": "Cherry", "description": "Small and red."},
                {"label": "Mango", "description": "Tropical."},
            ],
        },
        {
            "question": "What is your favourite colour? Type it if it is not listed.",
            "header": "Colour",
            "multiSelect": False,
            "options": [
                {"label": "Red", "description": "Warm."},
                {"label": "Blue", "description": "Cool."},
            ],
        },
        {
            "question": "Which days work for you?",
            "header": "Days",
            "multiSelect": True,
            "options": [
                {"label": "Monday", "description": "Start of the week."},
                {"label": "Wednesday", "description": "Midweek."},
                {"label": "Friday", "description": "End of the week."},
                {"label": "Sunday", "description": "Weekend."},
            ],
        },
    ],
    "multi1": [
        {
            "question": "Which fruits do you like?",
            "header": "Fruits",
            "multiSelect": True,
            "options": [
                {"label": "Apple", "description": "Crisp and sweet."},
                {"label": "Banana", "description": "Soft and yellow."},
                {"label": "Cherry", "description": "Small and red."},
            ],
        }
    ],
    "form2": [
        {
            "question": "Which days work for you?",
            "header": "Days",
            "multiSelect": True,
            "options": [
                {"label": "Monday", "description": "Start of the week."},
                {"label": "Friday", "description": "End of the week."},
            ],
        },
        {
            "question": "Pick a size?",
            "header": "Size",
            "multiSelect": False,
            "options": [
                {"label": "Small", "description": "Little."},
                {"label": "Large", "description": "Big."},
            ],
        },
    ],
    # A question and an option long enough to wrap in a narrow tab.
    "long1": [
        {
            "question": "When the installer finds the search service already running from an earlier version, which of "
                        "these steps should it take before it replaces the files?",
            "header": "Service",
            "multiSelect": True,
            "options": [
                {"label": "Stop the running service and wait for it to exit cleanly before going on",
                 "description": "Safe, but the search is down for a moment while the files change."},
                {"label": "Back up the index", "description": "Keeps a copy."},
            ],
        },
        {
            "question": "Pick a size?",
            "header": "Size",
            "multiSelect": False,
            "options": [
                {"label": "Small", "description": "Little."},
                {"label": "Large", "description": "Big."},
            ],
        },
    ],
    "single1": [
        {
            "question": "Pick a colour?",
            "header": "Colour",
            "multiSelect": False,
            "options": [
                {"label": "Red", "description": "Warm."},
                {"label": "Blue", "description": "Cool."},
            ],
        }
    ],
}

PORT = int(sys.argv[1])
LOG = sys.argv[2]
SHAPE = sys.argv[3]


def log(rec):
    rec["t"] = round(time.time(), 3)
    with open(LOG, "a", encoding="utf-8") as f:
        f.write(json.dumps(rec, ensure_ascii=False) + "\n")


def sse(events):
    out = []
    for e in events:
        out.append(f"event: {e['type']}\ndata: {json.dumps(e)}\n\n")
    return "".join(out).encode()


def message(content, stop, model):
    return {
        "id": "msg_probe",
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": content,
        "stop_reason": stop,
        "stop_sequence": None,
        "usage": {"input_tokens": 10, "output_tokens": 10},
    }


def stream_of(content, stop, model):
    start = message([], None, model)
    events = [{"type": "message_start", "message": start}]
    for i, block in enumerate(content):
        if block["type"] == "text":
            events.append({"type": "content_block_start", "index": i, "content_block": {"type": "text", "text": ""}})
            events.append({"type": "content_block_delta", "index": i, "delta": {"type": "text_delta", "text": block["text"]}})
        else:
            events.append({"type": "content_block_start", "index": i,
                           "content_block": {"type": "tool_use", "id": block["id"], "name": block["name"], "input": {}}})
            events.append({"type": "content_block_delta", "index": i,
                           "delta": {"type": "input_json_delta", "partial_json": json.dumps(block["input"])}})
        events.append({"type": "content_block_stop", "index": i})
    events.append({"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": None},
                   "usage": {"output_tokens": 10}})
    events.append({"type": "message_stop"})
    return sse(events)


def last_tool_results(body):
    msgs = body.get("messages") or []
    if not msgs or msgs[-1].get("role") != "user":
        return None
    c = msgs[-1].get("content")
    if not isinstance(c, list):
        return None
    res = [b for b in c if isinstance(b, dict) and b.get("type") == "tool_result"]
    return res or None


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
        if path == "/v1/messages/count_tokens":
            log({"path": path})
            return self.reply(200, "application/json", b'{"input_tokens": 10}')
        if path != "/v1/messages":
            log({"path": path, "m": self.command})
            return self.reply(404, "application/json", b'{"type":"error","error":{"type":"not_found_error","message":"no"}}')
        model = body.get("model", "claude-probe")
        tools = [t.get("name") for t in body.get("tools") or [] if isinstance(t, dict)]
        results = last_tool_results(body)
        if results is not None:
            log({"path": path, "tool_result": results})
            content = [{"type": "text", "text": "Thanks, noted."}]
            stop = "end_turn"
        elif "AskUserQuestion" in tools:
            log({"path": path, "ask": SHAPE})
            content = [{"type": "tool_use", "id": f"toolu_probe_{int(time.time() * 1000)}", "name": "AskUserQuestion",
                        "input": {"questions": FORMS[SHAPE]}}]
            stop = "tool_use"
        else:
            log({"path": path, "other": True, "tools": len(tools)})
            content = [{"type": "text", "text": "Probe"}]
            stop = "end_turn"
        if body.get("stream"):
            return self.reply(200, "text/event-stream", stream_of(content, stop, model))
        return self.reply(200, "application/json", json.dumps(message(content, stop, model)).encode())

    do_GET = do_POST = do_HEAD = do_PUT = handle_any


if __name__ == "__main__":
    http.server.ThreadingHTTPServer(("127.0.0.1", PORT), H).serve_forever()
