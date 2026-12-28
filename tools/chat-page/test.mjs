// The tests of the chat's page: `node tools/chat-page/test.mjs [part of a name]`. Headless, with the fake app.
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { build } from './build.mjs';
import { edge, sleep } from './edge.mjs';

const dir = mkdtempSync(join(tmpdir(), 'chat-page-html-')), url = build(dir), tests = [];
const test = (name, play, body, more) => tests.push({ name, play, body, more });
const FIELD = 'document.getElementById("field")';
const sent = (p, t) => p.run((t) => app.sent.filter((m) => !t || m.t === t), t);
const tell = (p, m) => p.run((m) => app.tell(m), m);
const clear = (p) => p.run(() => { app.sent.length = 0; });
const press = async (p, sel, n = 0) => {
  const at = await p.run((sel, n) => { const e = document.querySelectorAll(sel)[n]; e?.scrollIntoView({ block: 'nearest' }); const b = e?.getBoundingClientRect(); return b && [b.x + b.width / 2, b.y + b.height / 2]; }, sel, n);
  assert.ok(at, `${sel} is not there`);
  await p.click(...at);
};
const without = ({ chat, ...m }) => m;
// Changes what the fake app says of its chat, and sends only that.
const head = (p, more, set = []) => p.run((more, set) => { Object.assign(app.chat, more); app.tell({ t: 'chat', all: false, ...app.chat, set }); }, more, set);
const HOLD = 700;

test('says that it is ready', 'done', async (p) => {
  assert.deepEqual((await sent(p))[0], { t: 'ready', chat: '' });
});

test('hostile text stays text', 'empty', async (p) => {
  const bad = '<script>window.hit = 1</script><img src=x onerror="window.hit = 1">\n\n[a](javascript:window.hit=1) [b](data:text/html,x) [c](file:///c:/x) ![d](javascript:1)\n\n`<b>x</b>` \u202egnp.exe\u202c\n\n[good.com](https://evil.example/x) ![map](https://pics.example.org/a.png)\n\n```html\n</pre><script>window.hit = 1</script>\u202e\n```';
  await p.run((bad) => {
    const c = CHATS;
    app.chat = c.make([{ k: 'me', id: '1', text: bad, files: [bad], waits: false }, { k: 'note', text: bad },
      { k: 'ai', parts: [c.text('First'), c.steps({ ...c.step('s', 'run', bad, [[bad, bad]]), ok: false }), c.text(bad)], end: 'failed', error: bad, took: 1 }],
    { title: bad, folder: bad, error: bad, state: 'failed', asks: [{ id: 'p', kind: 'permission', tool: bad, title: bad, detail: [[bad, bad]], for_chat: [bad], words: true }, { id: 'l', kind: 'plan', plan: bad, detail: [[bad, bad]], modes: [{ id: 'x', name: bad }] }], plan: { steps: [{ text: bad, state: 'doing' }] } });
    app.tell({ t: 'chat', all: true, ...app.chat });
    app.tell({ t: 'files', files: [{ id: bad, name: bad, kind: 'image', bytes: 1, thumb: 'https://evil.example/x.png' }] });
  }, bad);
  await press(p, '.took-open');
  await sleep(100);
  const r = await p.run(() => ({
    hit: window.hit, scripts: document.scripts.length, images: document.images.length, hrefs: document.querySelectorAll('[href], [src], iframe, form[action]').length,
    links: [...document.querySelectorAll('#list a')].map((a) => [a.dataset.url, a.textContent]), text: document.querySelector('#list').textContent.includes('<script>'), turned: document.querySelector('#list .ai').textContent.includes('\u202e'),
  }));
  assert.deepEqual([r.hit, r.scripts, r.images, r.hrefs, r.text, r.turned], [undefined, 2, 0, 0, true, false]);
  assert.deepEqual(r.links, [['https://evil.example/x', 'good.com (evil.example)'], ['https://pics.example.org/a.png', 'map (pics.example.org)']]);
  await clear(p);
  await press(p, '#list .ai a');
  assert.deepEqual((await sent(p)).map(without), [{ t: 'link', url: 'https://evil.example/x' }]);
});

test('a megabyte in one line does not hold the page up', 'empty', async (p) => {
  for (const s of ['x', '**a ', '[', '`', '[](', '# ', '> ', '_a', 'https://a.b)', '\u27e6', '| ']) {
    // The better of two: other work on the machine must not fail it.
    const once = () => p.run((s) => new Promise((done) => {
      const text = s.repeat(1e6 / s.length), from = performance.now();
      app.tell({ t: 'chat', all: true, ...CHATS.make([{ k: 'ai', parts: [CHATS.text(text)], end: null, error: '', took: null }]) });
      document.body.offsetHeight;
      done(performance.now() - from);
    }), s);
    const first = await once(), ms = first < 1500 ? first : Math.min(first, await once());
    assert.ok(ms < 1500, `${s}: ${ms} ms`);
  }
});

test('Markdown is drawn, and file links open files', 'markdown', async (p) => {
  const r = await p.run(() => {
    const q = (s) => [...document.querySelectorAll('.md ' + s)].map((e) => e.textContent);
    return { h: q('h1').length + q('h2').length + q('h3').length + q('h4').length + q('h6').length, b: q('strong'), i: q('em')[0], s: q('s'), code: q(':not(pre) > code'), deep: q('ol ul ol li'), tasks: q('li.task'), ticks: document.querySelectorAll('.tick.on').length, hr: q('hr').length, cells: q('td'), right: q('.right'), quote: q('blockquote li'), files: [...document.querySelectorAll('.file')].map((a) => [a.dataset.path, a.dataset.line, a.textContent]) };
  });
  assert.deepEqual(r, { h: 5, b: ['bold'], i: 'italic', s: ['struck'], code: ['code', 'localhost:3000'], deep: ['Level three'], tasks: ['Done', 'Not done'], ticks: 1, hr: 1, cells: ['a', '1', 'x', 'b | c', '22', 'y'], right: ['Right', '1', '22'], quote: ['and a list'], files: [['src/app/main.rs', '120', 'main.rs \u00b7 L120'], ['docs', null, 'docs']].map((f) => f.filter((x) => x !== null || true)) });
  await clear(p);
  await press(p, '.file');
  assert.deepEqual((await sent(p)).map(without), [{ t: 'open', path: 'src/app/main.rs', line: 120 }]);
});

test('a thousand messages stay quick, and old ones are not laid out', 'empty', async (p) => {
  const r = await p.run(async () => {
    const c = CHATS, items = [];
    for (let i = 0; i < 500; i++) items.push({ k: 'me', id: String(i), text: `Question ${i}`, files: [], waits: false }, { k: 'ai', parts: [c.text('Before'), c.steps(c.step(`s${i}`, 'read', 'Read a file')), c.text(`## Answer ${i}\n\n- one\n- two\n\n\`\`\`js\nlet a = ${i};\n\`\`\``)], end: 'done', error: '', took: 1000 });
    app.chat = c.make(items);
    const a = performance.now();
    app.tell({ t: 'chat', all: true, ...app.chat });
    document.body.offsetHeight;
    const load = performance.now() - a;
    await new Promise((r) => setTimeout(r, 200));
    const seen = [...document.querySelectorAll('.item')].filter((e) => e.firstElementChild.checkVisibility({ contentVisibilityAuto: true })).length;
    items.push({ k: 'ai', parts: [c.text('')], end: null, error: '', took: null });
    app.tell({ t: 'chat', all: false, ...app.chat, len: 1001, state: 'working', since: 0, set: [[1000, items[1000]]] });
    let worst = 0;
    for (let i = 0; i < 60; i++) {
      const b = performance.now();
      app.tell({ t: 'append', item: 1000, part: 0, text: `word${i} ` });
      await new Promise(requestAnimationFrame);
      document.body.offsetHeight;
      worst = Math.max(worst, performance.now() - b);
    }
    const log = document.getElementById('log');
    return { load, worst, end: log.scrollHeight - log.scrollTop - log.clientHeight, text: document.querySelector('.live').textContent.includes('word59'), seen, items: document.querySelectorAll('.item').length };
  });
  assert.ok(r.load < 2500, `load ${r.load}`);
  assert.ok(r.worst < 150, `frame ${r.worst}`);
  assert.ok(r.seen < 40, `${r.seen} are laid out`);
  assert.ok(r.end < 2 && r.text && r.items === 1001, JSON.stringify(r));
});

test('streamed text is the same as text that came at once', 'empty', async (p) => {
  const r = await p.run(async () => {
    const c = CHATS, all = c.plays.markdown().set[1][1].parts[0].text + '\n\n' + c.plays.done().set[1][1].parts.at(-1).text;
    const show = (text, end) => app.tell({ t: 'chat', all: true, ...c.make([{ k: 'ai', parts: [c.text(text)], end, error: '', took: null }]) });
    show(all, null);
    await new Promise(requestAnimationFrame);
    const once = document.querySelector('.md').innerHTML;
    show('', null);
    for (let i = 0; i < all.length; i += 7) { app.tell({ t: 'append', item: 0, part: 0, text: all.slice(i, i + 7) }); await new Promise((r) => setTimeout(r)); if (i % 70 === 0) await new Promise(requestAnimationFrame); }
    await new Promise(requestAnimationFrame);
    return [once, document.querySelector('.md').innerHTML];
  });
  assert.equal(r[1], r[0]);
});

test('marked text survives streaming, and the page does not jump', 'writing', async (p) => {
  const r = await p.run(async () => {
    const md = [...document.querySelectorAll('.live .md')].at(-1), node = md.querySelector('p').firstChild, log = document.getElementById('log');
    app.chat.set[1][1].parts.pop();
    app.tell({ t: 'chat', all: false, ...app.chat, set: [app.chat.set[1]] });
    getSelection().setBaseAndExtent(node, 4, node, 13);
    const top = log.scrollTop;
    for (let i = 0; i < 60; i++) { app.tell({ t: 'append', item: 1, part: 4, text: ` more\n\nand **more** ${i}` }); await new Promise(requestAnimationFrame); }
    return [String(getSelection()), log.scrollTop - top, log.scrollHeight > log.clientHeight + 500];
  });
  assert.deepEqual(r, ['old scale', 0, true]);
});

test('follows only at the end, with a button to the newest', 'done', async (p) => {
  const state = () => p.run(() => { const l = document.getElementById('log'); return [Math.round(l.scrollHeight - l.scrollTop - l.clientHeight), document.getElementById('down').hidden]; });
  const more = () => p.run(async () => {
    const n = app.chat.len++;
    app.tell({ t: 'chat', all: false, ...app.chat, state: 'working', since: 0, set: [[n, { k: 'ai', parts: [CHATS.text('New\n\n'.repeat(30))], end: null, error: '', took: null }]] });
    await new Promise((r) => setTimeout(r, 100));
  });
  assert.deepEqual(await state(), [0, true]);
  await more();
  assert.deepEqual(await state(), [0, true]);
  // A little way up is enough to be let alone.
  await p.run(() => { document.getElementById('log').scrollTop -= 10; });
  await sleep(150);
  assert.deepEqual(await state(), [10, true]);
  await p.mouse('mouseWheel', 640, 400, { deltaX: 0, deltaY: -300 });
  await sleep(300);
  const [away, hidden] = await state();
  assert.ok(away > 200 && !hidden, `${away} ${hidden}`);
  // What is read stays where it is.
  const read = () => p.run(() => { app.at ??= [...document.querySelectorAll('.live p')].find((e) => e.getBoundingClientRect().y > 200); return Math.round(app.at.getBoundingClientRect().y); }), y = await read();
  await more();
  assert.ok(Math.abs(await read() - y) < 2);
  await press(p, '#down');
  await sleep(150);
  assert.deepEqual(await state(), [0, true]);
});

test('Enter sends, Shift+Enter is a line, the field grows', 'done', async (p) => {
  const h = await p.run(`${FIELD}.offsetHeight`);
  await clear(p);
  await p.run('document.activeElement.blur()');
  await p.type('One');
  for (let i = 0; i < 4; i++) await p.key('Enter', 'Enter', 8);
  await p.type('two');
  assert.equal(await p.run(`${FIELD}.value`), 'One\n\n\n\ntwo');
  assert.ok(await p.run(`${FIELD}.offsetHeight`) > h + 40);
  await sleep(400);
  const drafts = await sent(p, 'draft');
  assert.equal(drafts.at(-1).text, 'One\n\n\n\ntwo');
  assert.ok(drafts.length < 5, 'not a message for each key');
  await p.key('Enter');
  assert.deepEqual((await sent(p, 'say')).map(without), [{ t: 'say', text: 'One\n\n\n\ntwo', files: [] }]);
  assert.equal(await p.run(`${FIELD}.value`), '');
  assert.equal(await p.run(`${FIELD}.offsetHeight`), h);
  await p.key('Enter');
  await sleep(400);
  assert.equal((await sent(p, 'say')).length, 1);
  assert.equal((await sent(p, 'draft')).length, drafts.length, 'no draft after it was sent');
});

test('Escape closes a menu first, then stops the turn', 'writing', async (p) => {
  await clear(p);
  await press(p, '.model');
  assert.equal(await p.run('document.getElementById("menu").hidden'), false);
  await p.key('Escape');
  assert.deepEqual([await p.run('document.getElementById("menu").hidden'), await sent(p, 'stop')], [true, []]);
  await p.key('Escape');
  assert.equal((await sent(p, 'stop')).length, 1);
  await head(p, { state: 'idle', since: null });
  await p.key('Escape');
  assert.equal((await sent(p, 'stop')).length, 1, 'nothing runs');
});

test('a permission waits, and no key says yes', 'asks', async (p) => {
  await clear(p);
  await press(p, '.ask .main');
  assert.deepEqual(await sent(p, 'reply'), [], 'too soon');
  await sleep(HOLD);
  for (const k of ['Enter', ' ', 'y']) await p.key(k);
  assert.deepEqual((await sent(p, 'reply')).filter((m) => m.how !== 'deny'), []);
  await p.run(`${FIELD}.value = ''`);
  await clear(p);
  // One more question: the first one keeps its place, and the buttons wait again.
  const y = () => p.run('document.querySelector(".ask .main").getBoundingClientRect().y'), was = await y();
  await p.run(() => { app.chat.asks = [app.chat.asks[0], { ...app.chat.asks[0], id: 'p2', title: 'Another' }]; });
  await head(p, {});
  assert.equal(await y(), was);
  await press(p, '.ask .main');
  assert.deepEqual(await sent(p, 'reply'), []);
  await sleep(HOLD);
  await press(p, '.ask .main');
  assert.deepEqual((await sent(p, 'reply')).map(without), [{ t: 'reply', id: 'p1', how: 'allow' }]);
  await sleep(HOLD);
  await press(p, '.ask .btn', 0);
  await sleep(HOLD);
  await press(p, '[data-do=more]');
  assert.match(await p.run('document.getElementById("menu").textContent'), /Always allow this session.*check-harbours/s);
  await p.key('Enter');
  await sleep(HOLD);
  await p.run(`${FIELD}.focus()`);
  await p.type('Use the cache');
  await p.key('Enter');
  assert.deepEqual((await sent(p, 'reply')).slice(1).map(without), [{ t: 'reply', id: 'p1', how: 'deny' }, { t: 'reply', id: 'p1', how: 'chat' }, { t: 'reply', id: 'p1', how: 'deny', words: 'Use the cache' }]);
  assert.deepEqual(await sent(p, 'say'), []);
});

test('an answer never lands on the next question', 'asks', async (p) => {
  const [a] = await p.run('app.chat.asks'), b = { ...a, id: 'p2', title: 'Another' };
  await head(p, { asks: [a, b] });
  await sleep(HOLD);
  await clear(p);
  await press(p, '.ask .main');
  await head(p, { asks: [b] });
  await sleep(HOLD);
  await p.key('Enter');
  await p.key(' ', 'Space');
  assert.deepEqual((await sent(p, 'reply')).map(without), [{ t: 'reply', id: 'p1', how: 'allow' }]);
  // Marked text elsewhere in the log does not take the click away.
  await p.run(() => getSelection().selectAllChildren(document.querySelector('.md p')));
  await press(p, '.ask .main');
  assert.equal((await sent(p, 'reply')).at(-1).id, 'p2');
});

test('what was typed is with the app before it shows another chat', 'done', async (p) => {
  await p.type('Half');
  await sleep(400);
  await clear(p);
  await p.type(' a');
  await p.type('b');
  await p.key('Tab', 'Tab', 2);
  assert.deepEqual((await sent(p)).slice(-2).map(without), [{ t: 'draft', text: 'Half ab' }, { t: 'key', code: 'Tab', mods: ['ctrl'] }]);
});

test('a long line is copied whole', 'empty', async (p) => {
  await p.run(() => app.tell({ t: 'chat', all: true, ...CHATS.make([{ k: 'ai', parts: [CHATS.text('```\n' + 'x'.repeat(30000) + '\n```')], end: 'done', error: '', took: null }]) }));
  await sleep(100);
  await press(p, '[aria-label="Copy code"]');
  assert.deepEqual([(await sent(p, 'copy'))[0].text.length, await p.run('document.querySelector("pre").textContent.length')], [30000, 20001]);
});

test('a message that is being typed does not become an answer', 'writing', async (p) => {
  await p.type('Half a sen');
  await clear(p);
  await p.run(() => { app.chat.asks = CHATS.plays.asks().asks; app.chat.state = 'needs'; });
  await head(p, {});
  await sleep(HOLD);
  await p.type('tence');
  await p.key('Enter');
  assert.deepEqual([(await sent(p, 'say')).map((m) => m.text), await sent(p, 'reply')], [['Half a sentence'], []]);
  // Not sent and left alone: it is put away, and comes back when the question is gone.
  await head(p, { asks: [], state: 'working' });
  await p.type('Later');
  await head(p, { asks: await p.run('CHATS.plays.asks().asks'), state: 'needs' });
  await sleep(1700);
  assert.deepEqual(await p.run(`[${FIELD}.value, ${FIELD}.placeholder]`), ['', 'Send feedback to decline this request']);
  await head(p, { asks: [], state: 'working' });
  assert.equal(await p.run(`${FIELD}.value`), 'Later');
});

test('without words for a no the field stays a message', 'asks', async (p) => {
  await p.run(() => { app.chat.asks[0].words = false; });
  await head(p, {});
  await sleep(HOLD);
  await p.type('Hello');
  await p.key('Enter');
  assert.deepEqual([(await sent(p, 'say')).length, (await sent(p, 'reply')).length], [1, 0]);
});

test('questions are answered one by one', 'questions', async (p) => {
  await clear(p);
  await p.key('2', 'Digit2', 1);
  assert.equal(await p.run('document.querySelectorAll("[aria-checked=true]").length'), 0, 'too soon');
  await sleep(HOLD);
  await p.key('2', 'Digit2', 1);
  await sleep(700);
  assert.match(await p.run('document.querySelector(".top").textContent'), /Checks.*2\/3/);
  await press(p, '.pick', 0);
  await press(p, '.pick', 2);
  await p.type('Lint');
  await press(p, '.pill');
  await sleep(HOLD);
  assert.equal(await p.run(`${FIELD}.className`), 'secret');
  await p.type('abc');
  await sleep(400);
  assert.deepEqual(await sent(p), [], 'a secret is no draft');
  await press(p, '[data-do=back]');
  assert.equal(await p.run(`${FIELD}.value`), 'Lint');
  await sleep(HOLD);
  await press(p, '.pill');
  await sleep(HOLD);
  await p.key('Enter');
  assert.deepEqual((await sent(p)).map(without), [{ t: 'answers', id: 'q3', answers: [['Last known tide'], ['Unit tests', 'Bundle size', 'Lint'], ['abc']] }]);
  await head(p, { asks: [], state: 'working' });
  assert.deepEqual(await p.run(`[${FIELD}.value, ${FIELD}.className, document.querySelectorAll('.pick').length]`), ['', '', 0]);
});

test('a plan is taken in a mode, or refined', 'plan', async (p) => {
  await sleep(HOLD);
  await clear(p);
  await press(p, '.plan .main');
  await sleep(HOLD);
  await press(p, '[data-do=modes]');
  await p.key('ArrowDown');
  await p.key('Enter');
  await sleep(HOLD);
  await p.type('Smaller');
  await p.key('Enter');
  assert.deepEqual((await sent(p, 'reply')).map(without), [{ t: 'reply', id: 'l1', how: 'allow' }, { t: 'reply', id: 'l1', how: 'allow', mode: 'acceptEdits' }, { t: 'reply', id: 'l1', how: 'deny', words: 'Smaller' }]);
});

test('model, mode, files, copy, changes and the switch', 'done', async (p) => {
  await clear(p);
  await press(p, '.model');
  await p.type('son');
  await p.key('Enter');
  await press(p, '.mode');
  await p.key('ArrowDown');
  await p.key('Enter');
  await press(p, '[aria-label="Attach files"]');
  await press(p, '[aria-label="Copy code"]');
  await press(p, '[aria-label="Copy table"]');
  await press(p, '.seg button', 1);
  await press(p, '.seg button', 0);
  assert.deepEqual((await sent(p)).map(without), [{ t: 'model', id: 'sonnet' }, { t: 'mode', id: 'acceptEdits' }, { t: 'pick_files' },
    { t: 'copy', text: 'export function HarbourPage({ harbour }: Props) {\n  // The archive compares years, so it needs a fixed scale.\n  return <TideChart harbour={harbour.id} keepScale={false} />;\n}' },
    { t: 'copy', text: '| Check | Result |\n| --- | --- |\n| Unit tests | 31 passed |\n| Typecheck | Clean |\n| Bundle size | +0.4 kB |' }, { t: 'side', to: 'terminal' }]);
  await clear(p);
  await head(p, { switch: 'waits' });
  await press(p, '[data-do=stop-go]');
  await press(p, '[data-do=stay]');
  assert.deepEqual((await sent(p)).map(without), [{ t: 'side', to: 'terminal', stop: true }, { t: 'side', to: 'terminal', cancel: true }]);
  await press(p, '.took-open');
  await press(p, '.sum', 1);
  await press(p, '.step');
  await clear(p);
  await press(p, '[data-do=changes]');
  assert.deepEqual((await sent(p)).map(without), [{ t: 'changes' }]);
});

test('files are shown and taken away', 'files', async (p) => {
  assert.match(await p.run('document.getElementById("files").textContent'), /tides-of-all-harbours\.csv1\.7 MB/);
  await clear(p);
  await press(p, '[aria-label="Remove chart.png"]');
  assert.deepEqual((await sent(p)).map(without), [{ t: 'drop_file', id: 'f1' }]);
  assert.equal(await p.run('document.querySelectorAll(".thumb").length'), 0);
  await p.run(`${FIELD}.focus()`);
  await p.key('Enter');
  assert.deepEqual((await sent(p, 'say')).map(without), [{ t: 'say', text: '', files: ['f2'] }]);
});

test('a paste with no text asks the app for a picture', 'done', async (p) => {
  await clear(p);
  await p.run(() => { document.activeElement.blur(); for (const text of ['', 'abc']) { const d = new DataTransfer(); if (text) d.setData('text/plain', text); document.body.dispatchEvent(new ClipboardEvent('paste', { clipboardData: d, bubbles: true, cancelable: true })); } });
  assert.deepEqual((await sent(p, 'paste')).length, 1);
  assert.equal(await p.run(`${FIELD}.value`), 'abc');
});

test('slash commands', 'done', async (p) => {
  await p.type('/con');
  assert.equal(await p.run('document.querySelectorAll("#slash button").length'), 1);
  await p.key('Enter');
  assert.equal(await p.run(`${FIELD}.value`), '/context ');
  assert.equal((await sent(p, 'say')).length, 0);
  await p.run(`${FIELD}.value = ''`);
  await p.type('/zz');
  assert.match(await p.run('document.getElementById("slash").textContent'), /No matching command/);
  await p.key('Escape');
  assert.equal(await p.run('document.getElementById("slash")'), null);
  assert.equal((await sent(p, 'stop')).length, 0);
});

test('keys that the page does not use go to the app', 'done', async (p) => {
  await clear(p);
  await p.key('t', 'KeyT', 2);
  await p.key('K', 'KeyK', 10);
  await p.key('F5', 'F5');
  await p.key('a', 'KeyA', 2);
  await p.key('1', 'Digit1', 1);
  assert.deepEqual((await sent(p)).map(without), [{ t: 'key', code: 'KeyT', mods: ['ctrl'] }, { t: 'key', code: 'KeyK', mods: ['ctrl', 'shift'] }, { t: 'key', code: 'F5', mods: [] }, { t: 'key', code: 'Digit1', mods: ['alt'] }]);
});

test('older messages come in above, and nothing moves', 'empty', async (p) => {
  const r = await p.run(async () => {
    const item = (n) => [n, { k: 'ai', parts: [CHATS.text(`Answer ${n}\n\n`.repeat(1 + n % 4))], end: 'done', error: '', took: null }], range = (a, b) => Array.from({ length: b - a }, (_, i) => item(a + i));
    app.chat = { ...CHATS.make([]), len: 300 };
    app.tell({ t: 'chat', all: true, ...app.chat, from: 200, older: true, set: range(200, 300) });
    const log = document.getElementById('log'), wait = (ms) => new Promise((r) => setTimeout(r, ms));
    await wait(200);
    log.scrollTop = 100;
    await wait(200);
    const asked = app.sent.filter((m) => m.t === 'older').length;
    const at = [...document.querySelectorAll('.item')].find((e) => e.getBoundingClientRect().bottom > 150), y = at.getBoundingClientRect().y;
    app.tell({ t: 'chat', all: false, ...app.chat, from: 0, older: false, set: range(0, 200) });
    await wait(200);
    return [asked, Math.abs(at.getBoundingClientRect().y - y) < 3, [...document.querySelectorAll('.item')].map((e) => parseInt(e.textContent.slice(7), 10)).every((n, i) => n === i), document.getElementById('earlier').textContent];
  });
  assert.deepEqual(r, [1, true, true, '']);
});

test('another chat: its own draft, and what was opened stays open', 'changes', async (p) => {
  await sleep(200);
  const r = await p.run(async () => {
    const one = app.chat, open = () => document.querySelectorAll('.diff').length, out = [open()];
    app.id = 'tab-2';
    app.show('writing');
    app.tell({ t: 'draft', text: 'Second', files: [] });
    out.push(open(), document.getElementById('field').value);
    // Late words for the first one change nothing.
    app.tell({ t: 'draft', chat: 'tab-1', text: 'Wrong', files: [] });
    app.tell({ t: 'append', chat: 'tab-1', item: 1, part: 0, text: 'WRONG' });
    app.id = 'tab-1';
    out.push(document.getElementById('field').value, document.body.textContent.includes('WRONG'));
    app.tell({ t: 'chat', all: true, ...one });
    app.tell({ t: 'draft', text: 'First', files: [] });
    out.push(open(), document.getElementById('field').value);
    return out;
  });
  assert.deepEqual(r, [1, 0, 'Second', 'Second', false, 1, 'First']);
});

test('insert, hold, copied, focus and theme', 'asks', async (p) => {
  await sleep(HOLD);
  await tell(p, { t: 'hold', ms: 300 });
  assert.equal(await p.run('document.querySelector(".ask .main").getAttribute("aria-disabled")'), 'true');
  await sleep(400);
  assert.equal(await p.run('document.querySelector(".ask .main").getAttribute("aria-disabled")'), null);
  await tell(p, { t: 'insert', text: 'said aloud' });
  assert.equal(await p.run(`${FIELD}.value`), 'said aloud');
  await p.run('document.activeElement.blur()');
  await tell(p, { t: 'focus' });
  assert.equal(await p.run('document.activeElement.id'), 'field');
  await tell(p, { t: 'theme', dark: false, tokens: { accent: '#123456', onAccent: 'x;}', bg: 'red' }, font_px: 21 });
  assert.deepEqual(await p.run(() => { const s = document.documentElement.style, c = getComputedStyle(document.body); return [document.documentElement.className, s.getPropertyValue('--accent'), s.getPropertyValue('--onAccent') === 'x;}', s.getPropertyValue('--bg'), c.fontSize]; }), ['light', '#123456', false, '', '21px']);
});

test('editing keys the window got act in the field', 'empty', async (p) => {
  const at = () => p.run(`[${FIELD}.value, ${FIELD}.selectionStart, ${FIELD}.selectionEnd]`);
  const key = (key, more = {}) => tell(p, { t: 'edit', key, ...more });
  await tell(p, { t: 'insert', text: 'one two three' });
  await key('Backspace');
  assert.deepEqual(await at(), ['one two thre', 12, 12]);
  await key('Backspace', { word: true });
  assert.deepEqual(await at(), ['one two ', 8, 8]);
  await key('Home');
  await key('Delete');
  await tell(p, { t: 'insert', text: 'O' });
  assert.deepEqual(await at(), ['One two ', 1, 1]);
  await key('End', { shift: true });
  assert.deepEqual(await at(), ['One two ', 1, 8]);
  await key('SelectAll');
  await tell(p, { t: 'insert', text: 'a\nb' });
  await key('ArrowUp');
  await key('ArrowLeft', { shift: true });
  assert.deepEqual(await at(), ['a\nb', 0, 1]);
  await key('Escape');
  assert.deepEqual(await at(), ['a\nb', 0, 1]);
});

test('marked words live on in the paragraph that is written', 'empty', async (p) => {
  const r = await p.run(async () => {
    const c = CHATS, out = [];
    for (const [had, more] of [['Some marked words and **bold te', 'xt** follow'], ['Some marked words and `co', 'de` here'], ['Some marked words and [a li', 'nk](https://a.b) x'], ['Some marked words\nand a line', '\n\nnext\n\n- a']]) {
      app.tell({ t: 'chat', all: true, ...c.make([{ k: 'ai', parts: [c.text(`First\n\n${had}`)], end: null, error: '', took: null }]) });
      await new Promise(requestAnimationFrame);
      getSelection().setBaseAndExtent(document.querySelectorAll('.live p')[1].firstChild, 5, document.querySelectorAll('.live p')[1].firstChild, 17);
      for (const x of more) { app.tell({ t: 'append', item: 0, part: 0, text: x }); await new Promise(requestAnimationFrame); }
      out.push(String(getSelection()));
    }
    return out;
  });
  assert.deepEqual(r, Array(4).fill('marked words'));
});

test('any text, streamed in any pieces, is the same as at once', 'empty', async (p) => {
  const r = await p.run(async () => {
    const T = ['*', '**', '_', '`', '```\n', '\n', '\n', '\n\n', '- ', '-', '1', '. ', '.5', '# ', '#', '> ', '|', '--', '|a|b|\n|-|-|\n|1|2|\n', 'abc', 'd e', ' ', '    ', '[x](https://a.b)', '~~', '[ ] ', '\r\n'];
    let seed = 7;
    const rnd = (n) => { seed = (seed * 1103515245 + 12345) & 0x7fffffff; return (seed >> 8) % n; }, c = CHATS, bad = [];
    const show = (text) => app.tell({ t: 'chat', all: true, ...c.make([{ k: 'ai', parts: [c.text(text)], end: null, error: '', took: null }]) });
    const kept = ['costs\n3.5 dollars\n\nx', '- a\n1.5 b', 'Intro\n**Bold** text', 'a\n#tag', '- a\n\n- b\n\nc', 'a | b\n--|--\n1 | 2\n\nz'];
    for (let i = 0; i < 300; i++) {
      let s = kept[i] || '';
      if (!s) for (let k = rnd(30) + 2; k > 0; k--) s += T[rnd(T.length)];
      show(s);
      const once = document.querySelector('.md')?.cloneNode(true);
      show('');
      // The app sends a `chat` after each piece here, so that each is drawn at once.
      for (let k = 0; k < s.length;) { const n = i < kept.length ? 1 : 1 + rnd(4); app.tell({ t: 'append', item: 0, part: 0, text: s.slice(k, k + n) }); app.tell({ ...app.last, all: false, set: [] }); k += n; }
      const now = document.querySelector('.md');
      if (once?.childNodes.length && !once.isEqualNode(now)) bad.push([s, once.innerHTML, now?.innerHTML]);
    }
    return bad.slice(0, 3);
  });
  assert.deepEqual(r, []);
});

test('no text is slow because of how it is made', 'empty', async (p) => {
  const slow = await p.run(() => {
    const R = (s, n) => s.repeat(n), out = [], c = CHATS;
    const all = { code: '` ' + R('a b \n', 80000) + 'x`', dots: R('https://a' + R('.', 19000) + 'x\n', 20), item: R('- ' + R(' ', 19000) + 'x\u2028y\n', 20), head: '# ' + R(' ', 390000) + 'x\u2028y', table: R('|a', 1000) + '|\n' + R('|-', 1000) + '|\n' + R(R('|a', 1000) + '|\n', 150), fence: R('`', 1e5) + '\n' + R(R('`', 499) + '\n', 500), lines: R('a\n\n', 130000), items: R('- a\n', 99000), rules: R('---\n', 99000), brackets: R('https://a.b/' + R(')', 3900) + ' ', 90), quotes: R(R('> ', 50) + '\n', 3900) };
    for (const [name, s] of Object.entries(all)) {
      const once = () => { const from = performance.now(); app.tell({ t: 'chat', all: true, ...c.make([{ k: 'ai', parts: [c.text(s)], end: null, error: '', took: null }]) }); document.body.offsetHeight; return performance.now() - from; };
      const a = once(), ms = a < 1500 ? a : Math.min(a, once());
      if (ms > 1500) out.push([name, Math.round(ms)]);
    }
    return out;
  });
  assert.deepEqual(slow, []);
});

test('a megabyte in every other field does not hold the page up', 'empty', async (p) => {
  const slow = await p.run(() => {
    const c = CHATS, out = [], ask = c.plays.asks().asks[0], quiz = c.plays.question().asks[0];
    for (const [kind, s] of [['one line', 'x y'.repeat(33e4)], ['lines', 'ab\n'.repeat(33e4)]]) {
      const all = {
        me: [[{ k: 'me', id: '1', text: s, files: [], waits: false }]], note: [[{ k: 'note', text: s }]], error: [[{ k: 'ai', parts: [], end: 'failed', error: s, took: 1 }]],
        failed: [[], { state: 'failed', error: s }], title: [[], { title: s, folder: s }], permission: [[], { state: 'needs', asks: [{ ...ask, detail: [['command', s]] }] }],
        question: [[], { state: 'needs', asks: [{ ...quiz, questions: [{ ...quiz.questions[0], text: s, options: [[s, s]] }] }] }], plan: [[], { state: 'needs', asks: [{ id: 'l', kind: 'plan', plan: s, detail: [], modes: [] }] }],
        step: [[{ k: 'ai', parts: [c.steps({ ...c.step('1', 'run', s, [['command', s]]), ok: null })], end: null, error: '', took: null }]],
      };
      for (const [name, [items, more]] of Object.entries(all)) {
        const once = () => { const from = performance.now(); app.tell({ t: 'chat', all: true, ...c.make(items, more) }); document.body.offsetHeight; return performance.now() - from; };
        const a = once(), ms = a < 1500 ? a : Math.min(a, once());
        if (ms > 1500) out.push([name, kind, Math.round(ms)]);
      }
    }
    return out;
  });
  assert.deepEqual(slow, []);
});

test('a link cannot hide where it goes, and its name has no link of its own', 'empty', async (p) => {
  const r = await p.run(() => {
    const c = CHATS, names = ['**good.com**', '`good.com`', 'good\\.com', 'go\u200bod.com', 'good.com.', '(good.com)', 'https://good.com', 'see https://good.com/x now', 'g\u043e\u043ed.com', '\u27e6good.com\u27e7', 'x@good.com', 'www.good.com', 'https://good.com?x=@evil.example', 'good.com#@evil.example', 'https://good.com\\\\@evil.example', 'see https://good.com?x=@evil.example now', 'https://good.com:x@evil.example', 'good.com@evil.example', 'https://good.com\uff0f@evil.example', 'good.com\uff20evil.example'], fine = ['the page', 'evil.example', 'www.evil.example/a', '**Read** `it`', '3.5', 'v2.0.1'];
    app.tell({ t: 'chat', all: true, ...c.make([{ k: 'ai', parts: [c.text([...names, ...fine].map((n) => `[${n}](https://evil.example/x)`).join('\n\n') + '\n\n[\u200b\u2060](https://evil.example/x)\n\n[src/a.rs:1](https://evil.example/x)')], end: 'done', error: '', took: null }]) });
    const a = [...document.querySelectorAll('.md a')];
    return { shown: a.filter((x) => x.querySelector('.host')).length, all: a.length, want: names.length, sum: names.length + fine.length + 2, to: [...new Set(a.map((x) => x.dataset.url))], empty: a.at(-2).textContent, inner: document.querySelectorAll('.md a a').length };
  });
  assert.deepEqual([r.shown, r.all, r.to, r.empty, r.inner], [r.want, r.sum, ['https://evil.example/x'], 'https://evil.example/x', 0]);
});

test('parts keep their order when they come one by one', 'empty', async (p) => {
  const r = await p.run(async () => {
    const c = CHATS, ai = { k: 'ai', parts: [], end: null, error: '', took: null };
    app.chat = c.make([ai], { state: 'working', since: 0 });
    app.tell({ t: 'chat', all: true, ...app.chat });
    const step = (id, ok) => ({ ...c.step(id, 'read', `Read ${id}`), ok }), frame = () => new Promise(requestAnimationFrame);
    app.tell({ t: 'append', item: 0, part: 0, text: 'One' });
    app.tell({ t: 'steps', item: 0, part: 1, set: [[0, step('a', null)], [1, step('b', null)]] });
    app.tell({ t: 'append', item: 0, part: 2, text: 'Two' });
    await frame();
    app.tell({ t: 'steps', item: 0, part: 1, set: [[1, step('b', false)]] });
    app.tell({ t: 'append', item: 0, part: 2, text: ' and' });
    app.tell({ t: 'steps', item: 0, part: 3, set: [[0, step('c', null)]] });
    // What fits nothing changes nothing.
    for (const m of [{ item: 9, part: 0 }, { item: 0, part: 9 }, { item: 0, part: 1 }, { item: -1, part: 0 }]) app.tell({ t: 'append', text: 'WRONG', ...m });
    app.tell({ t: 'steps', item: 0, part: 0, set: [[0, step('WRONG', null)]] });
    app.tell({ t: 'steps', item: 0, part: 1, set: [[7, step('WRONG', null)]] });
    app.tell({ t: 'steps', chat: 'tab-9', item: 0, part: 1, set: [[0, step('WRONG', null)]] });
    app.tell({ t: 'chat', all: false, ...app.chat, set: [[5, { k: 'note', text: 'WRONG' }]] });
    await frame();
    const live = [...document.querySelector('.item').querySelectorAll('.part')].map((e) => e.textContent.replace(/(.+)\1/, '$1'));
    app.tell({ t: 'chat', all: false, ...app.chat, set: [[0, { ...ai, parts: [c.text('One'), c.steps(step('a', true), step('b', false)), c.text('Two and'), c.steps(step('c', true))], end: 'done', took: 1000 }]] });
    app.tell({ t: 'append', item: 0, part: 0, text: 'LATE' });
    await frame();
    document.querySelector('.took-open').click();
    return [live, [...document.querySelectorAll('.part')].map((e) => e.textContent), /WRONG|LATE/.test(document.body.innerText)];
  });
  assert.deepEqual(r, [['One', 'Read 1 fileRead a', 'Two and', 'Read c'], ['One', 'Read 2 files', 'Two and', 'Read 1 file'], false]);
});

test('an answer that comes in above a waiting message pulls nobody down', 'empty', async (p) => {
  const r = await p.run(async () => {
    const c = CHATS, wait = (ms) => new Promise((r) => setTimeout(r, ms)), log = document.getElementById('log');
    const old = { k: 'ai', parts: [c.text('Old\n\n'.repeat(80))], end: 'done', error: '', took: null }, me = (id, waits) => ({ k: 'me', id, text: id, files: [], waits });
    app.chat = c.make([old, me('a', false), me('b', true)], { state: 'working', since: 0 });
    app.tell({ t: 'chat', all: true, ...app.chat });
    await wait(100);
    log.scrollTop = 200;
    await wait(100);
    app.tell({ t: 'chat', all: false, ...app.chat, len: 4, set: [[2, { ...old, parts: [c.text('New')], end: null }], [3, me('b', true)]] });
    await wait(100);
    const at = log.scrollTop;
    // One of the person's own does.
    app.tell({ t: 'chat', all: false, ...app.chat, len: 5, set: [[4, me('c', true)]] });
    await wait(100);
    return [at, log.scrollHeight - log.scrollTop - log.clientHeight < 2, [...document.querySelectorAll('.item')].slice(1).map((e) => e.querySelector('.bubble, .md').textContent)];
  });
  assert.deepEqual(r, [200, true, ['a', 'New', 'b', 'c']]);
});

test('the place in a chat is there again after another one', 'empty', async (p) => {
  const r = await p.run(async () => {
    const c = CHATS, wait = (ms) => new Promise((r) => setTimeout(r, ms)), log = document.getElementById('log');
    const item = (n) => [n, { k: 'ai', parts: [c.text(`Answer ${n}\n\n`.repeat(1 + (n * 7) % 23))], end: 'done', error: '', took: null }], range = (a, b) => Array.from({ length: b - a }, (_, i) => item(a + i));
    const first = () => app.tell({ t: 'chat', all: true, ...c.make([]), len: 300, from: 100, older: true, set: range(100, 300) });
    const old = () => app.tell({ t: 'chat', all: false, ...c.make([]), len: 300, from: 0, older: false, set: range(0, 100) });
    const at = () => { const top = log.getBoundingClientRect().top, e = [...document.querySelectorAll('.item')].find((e) => e.getBoundingClientRect().bottom > top); return [e.textContent.slice(0, 10), Math.round(e.getBoundingClientRect().top - top)]; };
    const out = [];
    for (const older of [false, true]) {
      app.id = 'tab-1';
      first();
      if (older) old();
      await wait(300);
      document.querySelectorAll('.item')[older ? 40 : 77].scrollIntoView();
      await wait(300);
      log.scrollTop += 13;
      await wait(300);
      const was = at();
      app.id = 'tab-2';
      app.show('writing');
      await wait(200);
      app.id = 'tab-1';
      app.sent.length = 0;
      first();
      await wait(100);
      if (app.sent.some((m) => m.t === 'older')) old();
      await wait(500);
      out.push([was, at()]);
    }
    return out;
  });
  for (const [was, is] of r) assert.ok(was[0] === is[0] && Math.abs(was[1] - is[1]) < 3, JSON.stringify(r));
});

test('half an answer is there again after another chat', 'questions', async (p) => {
  await sleep(HOLD);
  await press(p, '.pick', 1);
  // The app tells more in between: the next question still comes by itself.
  await head(p, { title: 'New' });
  await sleep(HOLD);
  assert.match(await p.run('document.querySelector(".top").textContent'), /2\/3/);
  await press(p, '.pick', 2);
  await p.type('Lint');
  const away = async (body) => {
    await p.run((x) => { app.kept = app.chat; app.id = 'tab-2'; app.show('done'); app.tell({ t: 'draft', text: '', files: [] }); app.id = 'tab-1'; app.chat = app.kept; if (x) Object.assign(app.chat, x); app.tell({ t: 'chat', all: true, ...app.chat }); app.tell({ t: 'draft', text: '', files: [] }); }, body);
  };
  await away();
  assert.deepEqual(await p.run(`[${FIELD}.value, document.querySelector('.top').textContent.slice(-3), [...document.querySelectorAll('.pick')].map((e) => e.getAttribute('aria-checked')).join()]`), ['Lint', '2/3', 'false,false,true']);
  // The words of a no as well, and only for that question.
  await head(p, { asks: await p.run('CHATS.plays.asks().asks') });
  await p.run(`${FIELD}.focus()`);
  await p.type('Not now');
  await away();
  assert.equal(await p.run(`${FIELD}.value`), 'Not now');
  await away({ asks: (await p.run('CHATS.plays.asks().asks')).map((a) => ({ ...a, id: 'other' })) });
  assert.equal(await p.run(`${FIELD}.value`), '');
});

test('with marked text the end is a button away', 'writing', async (p) => {
  const r = await p.run(async () => {
    const node = document.querySelector('.live p').firstChild, down = document.getElementById('down'), wait = () => new Promise((r) => setTimeout(r, 80)), log = document.getElementById('log');
    getSelection().setBaseAndExtent(node, 1, node, 5);
    app.tell({ t: 'append', item: 1, part: 4, text: '\n\nmore'.repeat(40) });
    await wait();
    const out = [down.hidden];
    down.click();
    await wait();
    return [...out, down.hidden, log.scrollHeight - log.scrollTop - log.clientHeight < 2];
  });
  assert.deepEqual(r, [false, true, true]);
});

test('the end of a turn moves nothing under a reader, and folds for the others', 'writing', async (p) => {
  await p.cmd('Emulation.setDeviceMetricsOverride', { width: 1280, height: 420, deviceScaleFactor: 1, mobile: false });
  await sleep(200);
  const r = await p.run(async () => {
    const wait = (ms) => new Promise((r) => setTimeout(r, ms)), log = document.getElementById('log'), out = [], live = app.chat.set[1][1];
    const end = () => app.tell({ t: 'chat', all: false, ...app.chat, state: 'idle', since: null, set: [[1, { ...live, end: 'done', took: 9000 }]] });
    log.scrollTop -= 60;
    await wait(200);
    const at = document.querySelectorAll('.live .md p')[1], y = at.getBoundingClientRect().y;
    getSelection().setBaseAndExtent(at.firstChild, 0, at.firstChild, 5);
    end();
    await wait(200);
    out.push(at.isConnected && Math.abs(at.getBoundingClientRect().y - y) < 2, String(getSelection()));
    getSelection().removeAllRanges();
    app.id = 'tab-2';
    app.show('writing');
    await wait(100);
    end();
    await wait(100);
    return [...out, document.querySelector('.took-open').getAttribute('aria-expanded')];
  });
  assert.deepEqual(r, [true, 'Found', 'false']);
});

test('Shift+Tab is the next mode, never the one that asks nothing', 'done', async (p) => {
  await p.run(`${FIELD}.focus()`);
  await clear(p);
  await p.key('Tab', 'Tab', 8);
  await head(p, { mode: 'auto' });
  await p.key('Tab', 'Tab', 8);
  assert.deepEqual((await sent(p)).map(without), [{ t: 'mode', id: 'acceptEdits' }, { t: 'mode', id: 'default' }]);
});

test('no control for what the app does not have', 'codex', async (p) => {
  assert.deepEqual(await p.run(() => [document.querySelectorAll('.seg, button.mode, button.model').length, document.getElementById('field').placeholder]), [0, 'Ask anything']);
});

test('every control has a name, and only picture buttons a tooltip', 'done', async (p, open) => {
  for (const play of ['done', 'questions', 'plan', 'files', 'waits', 'changes', 'asks']) {
    await p.run((play) => { app.show(play); if (play === 'files') app.tell({ t: 'files', files: [{ id: '1', name: 'a.txt', kind: 'file', bytes: 1, thumb: '' }] }); }, play);
    assert.deepEqual(await p.run(() => [...document.querySelectorAll('button, textarea, input, [tabindex="0"], [role=group]')].filter((e) => !e.hidden && !(e.getAttribute('aria-label') || e.textContent.trim())).map((e) => e.outerHTML.slice(0, 200))), [], play);
    assert.deepEqual(await p.run(() => [...document.querySelectorAll('[data-tip]')].filter((e) => e.textContent.trim()).length), 0, play);
  }
});

test('less motion', 'writing', async (p) => {
  assert.deepEqual(await p.run(() => document.getAnimations().length), 0);
}, { calm: true });

test('every state draws without an error, also when narrow', 'done', async (p) => {
  for (const w of [1500, 900, 420]) {
    await p.cmd('Emulation.setDeviceMetricsOverride', { width: w, height: 800, deviceScaleFactor: 1, mobile: false });
    for (const play of await p.run('Object.keys(CHATS.plays)')) {
      await p.run((play) => app.show(play), play);
      await sleep(30);
      assert.ok(await p.run(() => document.documentElement.scrollWidth <= innerWidth && document.getElementById('log').scrollWidth <= document.getElementById('log').clientWidth), `${play} at ${w}`);
    }
  }
});

const only = process.argv[2] || '', b = await edge();
let bad = 0;
try {
  for (const { name, play, body, more } of tests.filter((t) => t.name.includes(only))) {
    const p = await b.page(`${url}?play=${play}`, more);
    try {
      await body(p);
      assert.deepEqual(p.errors, []);
      console.log(`ok    ${name}`);
    } catch (e) {
      bad++;
      console.log(`FAIL  ${name}\n${[e.message, ...p.errors].join('\n')}`);
    }
    await p.close();
  }
} finally {
  await b.close();
  rmSync(dir, { recursive: true, force: true });
}
console.log(bad ? `${bad} failed` : 'all passed');
process.exitCode = bad ? 1 : 0;
