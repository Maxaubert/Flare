// Headless Edge for the page's tests: its own port and a new profile folder, both gone after `close`.
import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const PLACES = [process.env.EDGE, 'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe', 'C:/Program Files/Microsoft/Edge/Application/msedge.exe', '/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge', '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'];

// One connection: `cmd` sends, `on` hears.
async function talk(url, on = () => {}) {
  const ws = new WebSocket(url), wait = new Map();
  let n = 0;
  await new Promise((yes, no) => { ws.onopen = yes; ws.onerror = no; });
  ws.onmessage = (e) => { const m = JSON.parse(e.data); if (m.id) { wait.get(m.id)?.(m); wait.delete(m.id); } else on(m); };
  // A page that is gone answers nothing any more.
  let over = false;
  ws.onclose = () => { over = true; for (const f of wait.values()) f({ error: { message: 'the page is gone' } }); wait.clear(); };
  const cmd = (method, params = {}) => new Promise((yes, no) => {
    if (over) return no(new Error(`${method}: the page is gone`));
    wait.set(++n, (m) => (m.error ? no(new Error(`${method}: ${m.error.message}`)) : yes(m.result)));
    ws.send(JSON.stringify({ id: n, method, params }));
  });
  return { cmd, ws };
}

export async function edge() {
  const dir = mkdtempSync(join(tmpdir(), 'chat-page-')), port = join(dir, 'DevToolsActivePort');
  const child = spawn(PLACES.find((p) => p && existsSync(p)), ['--headless=new', '--disable-gpu', '--no-first-run', '--remote-debugging-port=0', `--user-data-dir=${dir}`, 'about:blank'], { stdio: 'ignore' });
  const gone = new Promise((r) => child.on('exit', r));
  for (let i = 0; i < 400 && !(existsSync(port) && readFileSync(port, 'utf8').includes('\n')); i++) await sleep(50);
  const at = `http://127.0.0.1:${readFileSync(port, 'utf8').split('\n')[0]}`;

  async function page(url, { w = 1280, h = 864, scale = 1, calm = false } = {}) {
    const t = await (await fetch(`${at}/json/new?about:blank`, { method: 'PUT' })).json(), errors = [];
    const { cmd } = await talk(t.webSocketDebuggerUrl, (m) => {
      if (m.method === 'Runtime.exceptionThrown') errors.push(m.params.exceptionDetails.exception?.description || m.params.exceptionDetails.text);
      if (m.method === 'Log.entryAdded' && m.params.entry.level === 'error') errors.push(m.params.entry.text);
    });
    for (const d of ['Page', 'Runtime', 'Log']) await cmd(`${d}.enable`);
    await cmd('Emulation.setDeviceMetricsOverride', { width: w, height: h, deviceScaleFactor: scale, mobile: false });
    await cmd('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: calm ? 'reduce' : 'no-preference' }] });
    await cmd('Page.navigate', { url });
    const run = async (f, ...args) => {
      const expression = typeof f === 'string' ? f : `(${f})(${args.map((a) => JSON.stringify(a)).join(', ')})`;
      const r = await cmd('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
      if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text);
      return r.result.value;
    };
    for (let i = 0; i < 100 && !(await run('typeof app === "object" && app.sent.length > 0').catch(() => false)); i++) await sleep(50);
    await run('document.fonts.ready.then(() => 1)');
    const mouse = (type, x, y, more) => cmd('Input.dispatchMouseEvent', { type, x, y, ...more });
    const click = async (x, y) => { await mouse('mouseMoved', x, y); await mouse('mousePressed', x, y, { button: 'left', clickCount: 1 }); await mouse('mouseReleased', x, y, { button: 'left', clickCount: 1 }); };
    // A key with its text, as the keyboard gives it. `mods`: 1 alt, 2 ctrl, 4 meta, 8 shift.
    const key = async (key, code = key, mods = 0) => {
      const text = key === 'Enter' ? '\r' : key.length === 1 && !(mods & 7) ? key : undefined;
      const vk = { Enter: 13, Escape: 27, Tab: 9, Backspace: 8, ArrowUp: 38, ArrowDown: 40, ' ': 32 }[key] || (key.length === 1 ? key.toUpperCase().charCodeAt(0) : 0);
      const e = { key, code, modifiers: mods, windowsVirtualKeyCode: vk };
      await cmd('Input.dispatchKeyEvent', { type: text ? 'keyDown' : 'rawKeyDown', text, ...e });
      await cmd('Input.dispatchKeyEvent', { type: 'keyUp', ...e });
    };
    const type = async (text) => { for (const c of text) await key(c, /[a-z]/i.test(c) ? `Key${c.toUpperCase()}` : c === ' ' ? 'Space' : ''); };
    const shot = async (file) => writeFileSync(file, Buffer.from((await cmd('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
    return { cmd, run, click, mouse, key, type, shot, errors, close: () => cmd('Page.close').catch(() => {}) };
  }

  async function close() {
    const ask = async () => { const v = await (await fetch(`${at}/json/version`)).json(), { ws } = await talk(v.webSocketDebuggerUrl); ws.send('{"id":1,"method":"Browser.close"}'); await gone; };
    await Promise.race([ask().catch(() => {}), sleep(5000)]);
    // One that did not hear it.
    child.kill();
    rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 });
  }
  return { page, close };
}
