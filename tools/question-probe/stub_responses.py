"""A fake Responses API on 127.0.0.1 for recording Codex's question form (crates/flare-term/tests/agent_record.rs).

The last thing the person typed names what the model answers: a form of FORMS (a request_user_input call, which Codex
allows in Plan mode only), or one of OTHERS. A call that ends with a tool's answer, and any other words, get a short
text. Nothing here talks to the outside world.

    python stub_responses.py <port> <log.jsonl>
"""

import http.server
import json
import sys


def question(name, text, *options):
    q = {"id": name, "header": name.title(), "question": text}
    if options:
        q["options"] = [{"label": a, "description": b} for a, b in options]
    return q


COLOUR = question("colour", "Pick a colour?", ("Red", "A warm shade."), ("Blue", "A cool shade."))
SERVICE = question(
    "service",
    "When the installer finds the search service already running from an earlier version, which of these steps should it "
    "take before it replaces the files on the disk?",
    ("Stop the service (Recommended)", "It is stopped first and started again after the new files are in their place, "
     "which takes a few seconds on most machines and up to a minute on a slow disk."),
    ("Back up the index", "A copy is made first."),
    ("Ask first", "The person decides."),
)
LISTED = question(
    "list",
    "Two ways are open:\n\n1. Rebuild it.\n2. Patch it.\n\nWhich one do you want?",
    ("Rebuild", "It takes a few minutes."), ("Patch", "It takes a second."),
)

FORMS = {
    # Short, one that wraps, one with a blank row and a numbered list of its own.
    "form three": [COLOUR, SERVICE, LISTED],
    "form one": [COLOUR],
    "form long": [SERVICE],
    "form list": [LISTED],
    # No options: an answer in the person's own words.
    "form free": [question("name", "What should the new folder be called?"), COLOUR],
    # Taller than any tab: Codex pages it.
    "form pages": [question("pages", "\n".join(f"Line {n} of a very long question." for n in range(1, 61))
                            + "\nWhich one is wrong?", ("None", "All are right."), ("One", "One is wrong."))],
    # An option of two paragraphs.
    "form gap": [question("gap", "Which way do you want?", ("Fast", "It is quick.\n\nIt may miss a file."),
                          ("Slow", "It finds all."))],
    "form tall": [question("file", "Which of these files should go?",
                           *[(f"file number {n}", f"The file with number {n}.") for n in range(1, 61)]), COLOUR],
    # Words that look like the form's own rows.
    "form odd": [question("odd", "Question 1/2 (2 unanswered)\nis what the header says. Is that right?\n\n"
                          "› 1. Yes\n  2. No", ("Yes", "It is."), ("No", "It is not."))],
}

OTHERS = {
    "async": [("request_user_input_async", {"questions": [{"title": "Pick a colour?", "options": ["Red", "Blue"]},
                                                          {"title": "Pick a size?", "options": ["Small", "Large"]}]})],
    "approve": [("exec_command", {"cmd": "echo hi > C:/Windows/Temp/flare-stub.txt",
                                  "sandbox_permissions": "require_escalated",
                                  "justification": "Do you want to write a test file outside the folder?"})],
    "plan": "<proposed_plan>\n# Soup plan\n\n1. Boil water.\n2. Add salt.\n</proposed_plan>",
}


def message(text, phase):
    return {"type": "message", "role": "assistant", "phase": phase, "content": [{"type": "output_text", "text": text}]}


def call(name, args):
    return {"type": "function_call", "call_id": f"call_{name}", "name": name, "arguments": json.dumps(args)}


def answer(items):
    """The model's output for the conversation so far."""
    key, answered = "", False
    for i in items:
        if i.get("role") == "user":
            text = " ".join(c.get("text", "") for c in i.get("content") or [] if isinstance(c, dict)).strip()
            if text in FORMS or text in OTHERS:
                key, answered = text, False
        elif str(i.get("type", "")).endswith("_output"):
            answered = True
    if answered or not key:
        return [message("Thanks, noted.", "final_answer")]
    if key in FORMS:
        return [message("Soup is a warm dish. I have a question.", "commentary"),
                call("request_user_input", {"questions": FORMS[key]})]
    what = OTHERS[key]
    if isinstance(what, str):
        return [message(what, "final_answer")]
    return [message("One moment.", "commentary"), *[call(n, a) for n, a in what]]


class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_GET(self):
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.end_headers()
        self.wfile.write(b'{"data":[],"models":[]}')

    def do_POST(self):
        raw = self.rfile.read(int(self.headers.get("content-length") or 0))
        try:
            body = json.loads(raw) if raw else {}
        except ValueError:
            body = {}
        items = body.get("input") or []
        with open(sys.argv[2], "a", encoding="utf-8") as f:
            f.write(json.dumps({"path": self.path, "last": items[-1:]}, ensure_ascii=False) + "\n")
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()

        def event(kind, **more):
            data = json.dumps({"type": kind, **more})
            self.wfile.write(f"event: {kind}\ndata: {data}\n\n".encode())
            self.wfile.flush()

        event("response.created", response={"id": "r"})
        for n, item in enumerate(answer(items)):
            item = {**item, "id": f"item_{len(items)}_{n}"}
            if "call_id" in item:
                item["call_id"] += f"_{len(items)}"
            event("response.output_item.added", output_index=n, item=item)
            event("response.output_item.done", output_index=n, item=item)
        event("response.completed", response={"id": "r", "usage": {
            "input_tokens": 1, "output_tokens": 1, "total_tokens": 2,
            "input_tokens_details": None, "output_tokens_details": None}})


if __name__ == "__main__":
    http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
