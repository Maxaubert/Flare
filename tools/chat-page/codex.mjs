// A stand-in for `codex` in a chat, for a try by hand (docs/surfaces/chat.md, "By hand"). It calls no service.
// What it does is in the message: run (a permission), which (a question), wait (until a stop or a second message),
// long (a slow answer), limit (the usage limit), folder (where it runs), die. Else it echoes.
import { createInterface } from "node:readline";
import { randomUUID } from "node:crypto";

if (process.argv[2] !== "app-server") {
  console.error("This stand-in has no terminal");
  process.exit(2);
}

const out = (m) => process.stdout.write(JSON.stringify(m) + "\n");
const waits = new Map();
let thread = "";
let folder = "";
let turn = "";
let asked = 0;
let timer = null;

const tell = (method, params) => out({ method, params: { threadId: thread, ...params } });
const item = (how, i) => tell(`item/${how}`, { turnId: turn, item: i });
const ask = (method, params, then) => {
  waits.set(asked, then);
  out({ id: asked++, method, params: { threadId: thread, turnId: turn, ...params } });
};

function end(status = "completed", error = null) {
  clearInterval(timer);
  const id = turn;
  turn = "";
  tell("turn/completed", { turn: { id, status, error } });
}

function answer(text, ms = 40) {
  clearInterval(timer);
  const id = randomUUID();
  const words = text.split(/(?<= )/);
  item("started", { type: "agentMessage", id, text: "" });
  timer = setInterval(() => {
    if (words.length) return tell("item/agentMessage/delta", { turnId: turn, itemId: id, delta: words.shift() });
    item("completed", { type: "agentMessage", id, text });
    end();
  }, ms);
}

function does(text) {
  if (text === "run") {
    const step = { type: "commandExecution", id: randomUUID(), command: "echo hello", cwd: folder };
    item("started", { ...step, status: "inProgress" });
    const params = { itemId: step.id, command: step.command, cwd: folder, reason: "To say hello" };
    ask("item/commandExecution/requestApproval", params, ({ decision }) => {
      item("completed", { ...step, status: decision === "decline" ? "declined" : "completed" });
      answer(`You said ${decision}.`);
    });
  } else if (text === "which") {
    const options = [{ label: "Red", description: "Warm" }, { label: "Blue", description: "Cold" }];
    const questions = [{ id: "c", header: "Colour", question: "Which colour?", options }];
    ask("item/tool/requestUserInput", { itemId: "q", questions }, ({ answers }) =>
      answer(answers.c ? `You picked ${answers.c.answers.join(", ")}.` : "You picked nothing."),
    );
  } else if (text === "long") answer("one more word ".repeat(200), 100);
  else if (text === "limit") {
    const resetsAt = Math.floor(Date.now() / 1000) + 3600;
    const primary = { usedPercent: 100, windowDurationMins: 300, resetsAt };
    out({ method: "account/rateLimits/updated", params: { rateLimits: { limitId: "codex", primary, secondary: null } } });
    end("failed", { message: "You reached your limit", codexErrorInfo: "usageLimitExceeded" });
  } else if (text === "folder") answer(`I run in ${process.cwd()} and was told ${folder}`);
  else if (text === "die") {
    console.error("The stand-in ended as asked");
    process.exit(3);
  } else if (text !== "wait") answer(`You said: ${text}`);
}

function hear(m) {
  const p = m.params ?? {};
  const ok = (result) => out({ id: m.id, result });
  const text = p.input?.find((i) => i.type === "text")?.text ?? "";
  const took = () => item("started", { type: "userMessage", id: randomUUID(), clientId: p.clientUserMessageId });
  if (!m.method) {
    const then = waits.get(m.id);
    waits.delete(m.id);
    then?.(m.result ?? {});
  } else if (m.method === "initialize") ok({ userAgent: "stand-in" });
  else if (m.method === "account/read") ok({ account: { type: "apiKey" }, requiresOpenaiAuth: false });
  else if (m.method === "skills/list") {
    const skills = [{ name: "hello", description: "Says hello", enabled: true }];
    ok({ data: [{ cwd: p.cwds?.[0], skills }] });
  } else if (m.method === "thread/start" || m.method === "thread/resume") {
    thread = p.threadId ?? randomUUID();
    folder = p.cwd;
    ok({ thread: { id: thread }, model: "stand-in" });
  } else if (m.method === "turn/start") {
    turn = randomUUID();
    ok({ turn: { id: turn } });
    tell("turn/started", { turn: { id: turn } });
    took();
    does(text);
  } else if (m.method === "turn/steer") {
    if (!turn) return out({ id: m.id, error: { code: -32600, message: "no active turn" } });
    ok({ turnId: turn });
    took();
    answer(`You also said: ${text}`);
  } else if (m.method === "turn/interrupt") {
    ok({});
    if (turn) end("interrupted");
  }
}

const lines = createInterface({ input: process.stdin });
lines.on("line", (l) => l.trim() && hear(JSON.parse(l)));
lines.on("close", () => process.exit(0));
