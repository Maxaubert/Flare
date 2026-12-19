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
    # Max's live test of 2026-12-19 (tab about 90 columns): one multi-select question, its text over two rows, four
    # options with descriptions. The bridge read it as unknown.
    "test4": [
        {
            "question": "Test of a multi-select question after the plugin restart. Pick any items. Which of these would "
                        "you like me to do next?",
            "header": "Test",
            "multiSelect": True,
            "options": [
                {"label": "Merge questions",
                 "description": "Ask merge questions one PR at a time for the PRs you have tested."},
                {"label": "Rebase quick view",
                 "description": "Rebase the quick view PRs (#386, #392, #395, #403) on the tooltip change."},
                {"label": "Next issues",
                 "description": "Start on the next items from the issue triage, such as #404 or #380."},
                {"label": "Nothing now", "description": "Just a test, do nothing."},
            ],
        }
    ],
    # Four questions with long tab labels, each option with a long label and a long description: the widest tab row and
    # the tallest page a form makes.
    "wide4": [
        {
            "question": f"Question {n}: which of these long pieces of work would you like me to pick up next, in this "
                        "session or in a new one, before the end of the day?",
            "header": header,
            "multiSelect": True,
            "options": [
                {"label": f"{word} the pull requests that are waiting for a review by you",
                 "description": "Goes through them one at a time, reads each one in full, and asks before anything is "
                                "merged into the main branch of the repository."}
                for word in ("Merge", "Rebase", "Check", "Close")
            ],
        }
        for n, header in enumerate(("Pull requests", "Next issues", "Release plan", "Housekeeping"), 1)
    ],
    # Words of the form's own hint at the start of a description.
    "hintwords": [
        {
            "question": "Which shortcuts should stay?",
            "header": "Shortcuts",
            "multiSelect": True,
            "options": [
                {"label": "Confirm", "description": "Enter to confirm a dialog."},
                {"label": "Toggle", "description": "Space to toggle a box."},
            ],
        }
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
# BEFORE (optional 4th argument): "bg" starts a background shell first (a long `node` wait, which the person's own allow
# rules let through without a prompt), so the form shows while a background task runs, as in a busy real session.
BEFORE = sys.argv[4] if len(sys.argv) > 4 else ""
BG_COMMAND = "node -e \"setTimeout(()=>{},900000)\""
# "agent": a background subagent first; its own requests (they carry this marker, and tools but not AskUserQuestion)
# are held open, so it stays running while the form shows. "long": a long reply before the form.
AGENT_MARK = "PROBE-SUBAGENT"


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
        if (BEFORE == "agent" and "AskUserQuestion" not in tools and len(tools) > 3
                and AGENT_MARK in json.dumps(body.get("messages"))):
            log({"path": path, "subagent_held": True})
            time.sleep(600)
        bg_done = results is not None and all(str(r.get("tool_use_id", "")).startswith("toolu_bg_") for r in results)
        if bg_done and "AskUserQuestion" in tools:
            log({"path": path, "bg_result": results, "ask": SHAPE})
            content = [{"type": "text", "text": "Here is the form."},
                       {"type": "tool_use", "id": f"toolu_probe_{int(time.time() * 1000)}", "name": "AskUserQuestion",
                        "input": {"questions": FORMS[SHAPE]}}]
            stop = "tool_use"
        elif results is not None:
            log({"path": path, "tool_result": results})
            content = [{"type": "text", "text": "Thanks, noted."}]
            stop = "end_turn"
        elif "AskUserQuestion" in tools and BEFORE == "agent":
            log({"path": path, "agent": True})
            content = [{"type": "tool_use", "id": f"toolu_bg_{int(time.time() * 1000)}", "name": "Agent",
                        "input": {"description": "Probe helper", "prompt": f"{AGENT_MARK}: wait.",
                                  "subagent_type": "general-purpose", "run_in_background": True}}]
            stop = "tool_use"
        elif "AskUserQuestion" in tools and BEFORE == "bg":
            log({"path": path, "bg": True})
            content = [{"type": "tool_use", "id": f"toolu_bg_{int(time.time() * 1000)}", "name": "Bash",
                        "input": {"command": BG_COMMAND, "description": "Wait in the background",
                                  "run_in_background": True}}]
            stop = "tool_use"
        elif "AskUserQuestion" in tools and BEFORE == "long":
            # A long reply before the form: the transcript runs well past one screen, as in a long session.
            log({"path": path, "ask": SHAPE, "long": True})
            text = "\n\n".join(f"Line {i}: some earlier words of a long session, enough to fill a row." for i in range(120))
            content = [{"type": "text", "text": text},
                       {"type": "tool_use", "id": f"toolu_probe_{int(time.time() * 1000)}", "name": "AskUserQuestion",
                        "input": {"questions": FORMS[SHAPE]}}]
            stop = "tool_use"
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
