// A stand-in for `claude` in a chat, for a try by hand (docs/surfaces/chat.md, "By hand"). It calls no service.
// What it does is in the message: run (a permission), which (a question), plan, long (a slow answer), limit (the
// usage limit), used (42% of its context), account (its settings folder), mode (its mode and model), die. Else it echoes.
// As the real one it begins each time in the mode of the settings, takes another model and another mode, and has no
// "Auto" (it refuses it).
import { createInterface } from "node:readline";
import { randomUUID } from "node:crypto";
import { appendFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";

const args = process.argv.slice(2);
const at = args.findIndex((a) => a === "--session-id" || a === "--resume");
const session = at < 0 ? randomUUID() : args[at + 1];
const out = (m) => process.stdout.write(JSON.stringify(m) + "\n");
// With a settings folder of its own it keeps the session there, in the form of the real one.
const home = process.env.CLAUDE_CONFIG_DIR && join(process.env.CLAUDE_CONFIG_DIR, "projects", process.cwd().replace(/[^A-Za-z0-9]/g, "-"));
if (home) mkdirSync(home, { recursive: true });
const keep = (type, content, uuid = randomUUID()) =>
  home && appendFileSync(join(home, `${session}.jsonl`), JSON.stringify({ type, uuid, isSidechain: false, timestamp: new Date().toISOString(), message: { role: type, content } }) + "\n");
const event = (e) => out({ type: "stream_event", event: e });
const after = (name) => (args.includes(name) ? args[args.indexOf(name) + 1] : null);
const models = [
  { value: "default", resolvedModel: "claude-opus-5-6", displayName: "Default (recommended)", description: "Opus 5.6 for most work" },
  { value: "sonnet", resolvedModel: "claude-sonnet-5", displayName: "Sonnet", description: "For everyday work" },
  { value: "nova", resolvedModel: "claude-nova-7-preview", displayName: "Nova", description: "One that Flare does not know" },
];
const runs = (id) => models.find((m) => m.value === id)?.resolvedModel ?? id;
let model = runs(after("--model") ?? "default");
let mode = after("--permission-mode") ?? "default";
let timer = null;
let asked = 0;

const done = () => out({ type: "result", subtype: "success", result: "" });
const status = (m) => { mode = m; out({ type: "system", subtype: "status", permissionMode: m }); };
const ask = (tool_name, input) =>
  out({ type: "control_request", request_id: `q${++asked}`, request: { subtype: "can_use_tool", tool_name, input } });

function answer(text, ms = 40) {
  event({ type: "message_start", message: { id: randomUUID() } });
  event({ type: "content_block_start", index: 0, content_block: { type: "text", text: "" } });
  const words = text.split(/(?<= )/);
  timer = setInterval(() => {
    if (words.length) {
      event({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: words.shift() } });
    } else {
      clearInterval(timer);
      timer = null;
      keep("assistant", [{ type: "text", text }]);
      done();
    }
  }, ms);
}

function hear(m) {
  if (m.type === "control_request" && m.request.subtype === "initialize") {
    const commands = [{ name: "hello", description: "Says hello" }];
    out({ type: "control_response", response: { subtype: "success", request_id: m.request_id, response: { commands, models } } });
  } else if (m.type === "control_request" && ["set_model", "set_permission_mode"].includes(m.request.subtype)) {
    const no = m.request.mode === "auto";
    if (m.request.model) model = runs(m.request.model);
    else if (!no) mode = m.request.mode;
    const response = no ? { subtype: "error", error: "Auto mode is not available" } : { subtype: "success" };
    out({ type: "control_response", response: { ...response, request_id: m.request_id } });
  } else if (m.type === "control_request" && m.request.subtype === "interrupt") {
    clearInterval(timer);
    timer = null;
    out({ type: "result", subtype: "error_during_execution", is_error: true });
  } else if (m.type === "control_response") {
    const r = m.response.response ?? {};
    const picks = r.updatedInput?.answers;
    const then = r.updatedPermissions?.find((p) => p.type === "setMode");
    if (then) status(then.mode);
    answer(r.behavior !== "allow" ? `You said no. ${r.message ?? ""}` : picks ? `You picked ${JSON.stringify(picks)}.` : "You said yes.");
  } else if (m.type === "user") {
    const c = m.message.content;
    const text = typeof c === "string" ? c : (c.find((p) => p.type === "text")?.text ?? "");
    out({ type: "system", subtype: "init", session_id: session, model, permissionMode: mode });
    out({ type: "user", uuid: m.uuid, isReplay: true, message: m.message });
    keep("user", c, m.uuid);
    if (text === "run") ask("Bash", { command: "echo hello" });
    else if (text === "which") {
      const options = [{ label: "Red", description: "Warm" }, { label: "Blue", description: "Cold" }];
      ask("AskUserQuestion", { questions: [{ question: "Which colour?", header: "Colour", multiSelect: false, options }] });
    } else if (text === "mode") answer(`I am ${model} in the mode ${mode}`);
    else if (text === "plan") {
      status("plan");
      ask("ExitPlanMode", { plan: "1. Look\n2. Build" });
    }
    else if (text === "long") answer("one more word ".repeat(200), 100);
    else if (text === "limit") {
      const words = "You reached your limit";
      out({ type: "assistant", error: "rate_limit", message: { id: randomUUID(), model: "<synthetic>", content: [{ type: "text", text: words }] } });
      out({ type: "result", subtype: "success", is_error: true, result: words, api_error_status: 429 });
    } else if (text === "used") {
      event({ type: "message_start", message: { id: randomUUID(), model, usage: { input_tokens: 40 } } });
      event({ type: "content_block_start", index: 0, content_block: { type: "text", text: "I used 42%" } });
      event({ type: "message_delta", usage: { output_tokens: 2 } });
      const modelUsage = { [model]: { contextWindow: 100 } };
      out({ type: "result", subtype: "success", result: "", usage: { input_tokens: 40 }, modelUsage });
    } else if (text === "account") answer(`My account folder: ${process.env.CLAUDE_CONFIG_DIR || "the default one"}`);
    else if (text === "die") {
      console.error("The stand-in ended as asked");
      process.exit(3);
    } else answer(`You said: ${text}`);
  }
}

const lines = createInterface({ input: process.stdin });
lines.on("line", (l) => l.trim() && hear(JSON.parse(l)));
lines.on("close", () => process.exit(0));
