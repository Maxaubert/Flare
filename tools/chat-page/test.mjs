// The tests of the chat's page: `node tools/chat-page/test.mjs [part of a name]`. Headless, with the fake app.
// `PART=2/4`: only the second of four parts, to run them next to each other. Each has a browser of its own.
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
    app.chat = c.make([{ k: 'me', id: '1', text: bad, files: [bad], waits: false }, { k: 'note', text: bad }, { k: 'asked', all: [[bad, bad]] },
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

// The card goes with the click, and the focus with it: the next Enter must reach the field.
for (const [name, play, sel] of [
  ['Decline', 'asks', '.ask [data-do=deny]'], ['Approve', 'asks', '.ask [data-do=allow]'], ['the menu of a permission', 'asks', '[data-do=more]'],
  ['Decline of a plan', 'plan', '.plan [data-do=deny]'], ['Implement', 'plan', '.plan [data-do=allow]'], ['the menu of a plan', 'plan', '[data-do=modes]'],
]) test(`the field has the keyboard after ${name}`, play, async (p) => {
  await sleep(HOLD);
  await clear(p);
  await press(p, sel);
  if (/more|modes/.test(sel)) await p.key('Enter');
  assert.equal((await sent(p, 'reply')).length, 1);
  await head(p, { asks: [], state: 'failed', error: 'Claude was not started' });
  // The message that was not sent comes back, and Enter sends it again.
  await p.run(() => app.tell({ t: 'unsent', all: [{ id: 'm9', text: 'Hello again', files: [] }] }));
  await p.key('Enter');
  assert.deepEqual((await sent(p, 'say')).map((m) => m.text), ['Hello again']);
});

test('the field has the keyboard when a card with the focus goes by itself', 'asks', async (p) => {
  await sleep(HOLD);
  await p.run(() => document.querySelector('.ask .main').focus());
  await head(p, { asks: [], state: 'idle' });
  assert.equal(await p.run('document.activeElement.id'), 'field');
});

test('the field has the keyboard after the last answer', 'questions', async (p) => {
  const [q] = await p.run('app.chat.asks');
  await head(p, { asks: [{ ...q, id: 'one', questions: [q.questions[0]] }] });
  await sleep(HOLD);
  await press(p, '.pick', 0);
  await p.run(() => document.querySelector('.pill').focus());
  await p.key('Enter');
  await head(p, { asks: [], state: 'idle' });
  assert.equal(await p.run('document.activeElement.id'), 'field');
});

test('a pick in a menu leaves the keyboard in the field', 'done', async (p) => {
  for (const sel of ['.model', '.mode']) {
    await press(p, sel);
    await p.key('ArrowDown');
    await p.key('Enter');
    assert.equal(await p.run('document.activeElement.id'), 'field', sel);
  }
});

// A question can end by itself, in the middle of a word: the agent goes on, or its turn ends.
const secret = async (p) => {
  const [ask] = await p.run('CHATS.plays.question().asks');
  return { ...ask, questions: [{ ...ask.questions[0], options: [], free: true, secret: true }] };
};
test('a question that ends by itself takes no key into the message', 'done', async (p) => {
  const ask = await secret(p), state = () => p.run(`[${FIELD}.value, ${FIELD}.classList.contains('secret')]`);
  await p.type('Mine');
  await sleep(1700);
  await head(p, { asks: [ask], state: 'needs' });
  await clear(p);
  await sleep(HOLD);
  await p.type('hun');
  await head(p, { asks: [], state: 'working' });
  await p.type('ter2');
  await p.key('Enter');
  assert.deepEqual(await state(), ['hunter2', true], 'it stays where it was typed, and hidden');
  await sleep(1700);
  assert.deepEqual(await state(), ['Mine', false], 'the message is there again');
  const all = await sent(p);
  assert.equal(all.some((m) => m.t === 'say' || m.t === 'answers' || JSON.stringify(m).includes('ter2')), false, JSON.stringify(all));
  await sleep(HOLD);
  await p.key('Enter');
  assert.deepEqual((await sent(p, 'say')).map((m) => m.text), ['Mine']);
});

test('what is typed for a question that went is no answer to the next one', 'done', async (p) => {
  const ask = await secret(p);
  await head(p, { asks: [ask], state: 'needs' });
  await clear(p);
  await sleep(HOLD);
  await p.type('ab');
  await head(p, { asks: [{ ...ask, id: 'next' }] });
  await p.type('cd');
  await sleep(HOLD);
  await p.key('Enter');
  assert.deepEqual(await sent(p, 'answers'), []);
  await sleep(1200);
  assert.equal(await p.run(`${FIELD}.value`), '');
  // Words for a card: they are kept, and sent by nobody.
  const [card] = await p.run('CHATS.plays.asks().asks');
  await head(p, { asks: [card] });
  await sleep(HOLD);
  await p.type('Not s');
  await head(p, { asks: [], state: 'working' });
  await p.type('o');
  await p.key('Enter');
  assert.deepEqual([await sent(p, 'say'), await sent(p, 'reply')], [[], []]);
  await sleep(1700);
  assert.equal(await p.run(`${FIELD}.value`), 'Not so');
});

test('an Enter for a button that just went sends no message', 'done', async (p) => {
  const [card] = await p.run('CHATS.plays.asks().asks');
  for (const [asks, sel] of [[[card], '.ask .main'], [[await secret(p)], '.pill'], [[card], '[data-do=more]']]) {
    await p.run(`${FIELD}.focus()`);
    await p.type('Mine');
    await sleep(1700);
    await head(p, { asks, state: 'needs' });
    await sleep(HOLD);
    if (sel === '[data-do=more]') await press(p, sel); else await p.run((s) => document.querySelector(s).focus(), sel);
    await clear(p);
    await head(p, { asks: [], state: 'idle' });
    await p.key('Enter');
    assert.deepEqual([await sent(p, 'say'), await p.run(`${FIELD}.value`), await p.run('document.activeElement.id')], [[], 'Mine', 'field'], sel);
    await sleep(HOLD);
    await p.key('Enter');
    assert.equal((await sent(p, 'say')).length, 1, sel);
  }
});

test('the keys stay on their row when the list of models comes', 'done', async (p) => {
  const row = (id, name) => ({ id, name, about: '' });
  await head(p, { model: '', model_name: '', models: [row('opus', 'Opus'), row('sonnet', 'Sonnet'), row('haiku', 'Haiku')] });
  await press(p, '.model');
  await p.key('ArrowDown');
  await head(p, { models: [row('default', 'Default'), row('opus', 'Opus 5.6'), row('sonnet', 'Sonnet 5'), row('haiku', 'Haiku 5.5')] });
  await clear(p);
  await p.key('Enter');
  assert.deepEqual((await sent(p)).map(without), [{ t: 'model', id: 'sonnet' }]);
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

test('a chat that goes on: no greeting while it is read, and its numbers begin anywhere', 'empty', async (p) => {
  const r = await p.run(async () => {
    const base = 2 ** 30, out = [], hello = () => !document.getElementById('hello').hidden, name = () => document.querySelector('#head h2').textContent;
    const at = (more) => ({ ...CHATS.make([]), title: '', len: base, from: base, ...more }), wait = (ms) => new Promise((r) => setTimeout(r, ms));
    app.tell({ t: 'chat', all: true, ...at({ loading: true }) });
    out.push(hello(), name());
    const set = Array.from({ length: 40 }, (_, i) => [base - 40 + i, i % 2 ? { k: 'ai', parts: [CHATS.text(`Answer ${i}`)], end: 'done', error: '', took: null } : { k: 'me', id: `m${i}`, text: `Say ${i}`, files: [], waits: false }]);
    app.tell({ t: 'chat', all: false, ...at({ title: 'Say 0', older: true }), set: [] });
    out.push(hello());
    app.tell({ t: 'chat', all: false, ...at({ title: 'Say 0', from: base - 40, older: true }), set });
    await wait(200);
    const log = document.getElementById('log');
    out.push(hello(), document.querySelectorAll('.item').length, log.scrollHeight - log.scrollTop - log.clientHeight < 3, document.getElementById('said').textContent);
    // Nothing was in it, and nothing will come.
    app.tell({ t: 'chat', all: true, ...at({}) });
    out.push(hello(), name());
    return out;
  });
  assert.deepEqual(r, [false, '', false, false, 40, true, '', true, 'New chat']);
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
        me: [[{ k: 'me', id: '1', text: s, files: [], waits: false }]], note: [[{ k: 'note', text: s }]], asked: [[{ k: 'asked', all: [[s, s]] }]], error: [[{ k: 'ai', parts: [], end: 'failed', error: s, took: 1 }]],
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
  await sleep(1700);
  await p.run(`${FIELD}.focus()`);
  // The question went while somebody typed in it: the field waits for a pause.
  await sleep(1700);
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

test('Shift+Tab does nothing while nobody knows the mode', 'empty', async (p) => {
  await head(p, { mode: '' });
  assert.equal(await p.run('document.querySelector(".mode").textContent'), 'Mode', 'no guess');
  await p.run(`${FIELD}.focus()`);
  await clear(p);
  await p.key('Tab', 'Tab', 8);
  assert.deepEqual(await sent(p), []);
  assert.equal(await p.run('document.activeElement.id'), 'field');
});

test('the model by the field has its good name, whatever its row says', 'done', async (p) => {
  const name = () => p.run('document.querySelector(".model").textContent');
  await head(p, { model: 'default', model_name: 'Opus 5.6', models: [{ id: 'default', name: 'Default', about: 'Opus 5.6' }, { id: 'sonnet', name: 'Sonnet 5', about: '' }] });
  assert.equal(await name(), 'Opus 5.6');
  // One of no row.
  await head(p, { model: 'claude-lyra-7', model_name: 'Lyra 7' });
  assert.equal(await name(), 'Lyra 7');
  // Before the first start.
  await head(p, { model: '', model_name: '', context: null });
  assert.equal(await name(), 'Model');
});

test('the model menu shows how full the context is, and nothing while nobody knows', 'done', async (p) => {
  const meter = () => p.run(() => { const c = document.querySelector('#menu .context'); return c && [c.lastChild.textContent, c.children[1].className, c.querySelector('i').style.width]; });
  await press(p, '.model');
  assert.deepEqual(await meter(), ['62k / 200k', 'track', '31%']);
  // It follows while the menu is open.
  await head(p, { context: { used: 165000, max: 200000 } });
  assert.deepEqual(await meter(), ['165k / 200k', 'track high', '82.5%']);
  await head(p, { context: { used: 1200000, max: 1000000 } });
  assert.deepEqual(await meter(), ['1.2M / 1M', 'track full', '100%']);
  await head(p, { context: null });
  assert.equal(await meter(), null);
});

test('the model menu asks once for the list', 'done', async (p) => {
  await head(p, { commands: [], offers: 'none', models: [{ id: 'opus', name: 'Opus', about: '' }, { id: 'sonnet', name: 'Sonnet', about: '' }] });
  await clear(p);
  await press(p, '.model');
  await head(p, { offers: 'asked' });
  assert.deepEqual((await sent(p)).map(without), [{ t: 'commands' }]);
  // It comes into the open menu.
  await head(p, { offers: 'ready', models: [{ id: 'opus', name: 'Opus 5.6', about: '' }, { id: 'sonnet', name: 'Sonnet 5', about: '' }, { id: 'haiku', name: 'Haiku 5.5', about: '' }] });
  assert.deepEqual(await p.run('[...document.querySelectorAll("#menu [role=option]")].map((e) => e.textContent)'), ['Opus 5.6', 'Sonnet 5', 'Haiku 5.5']);
  await p.key('Escape');
  await press(p, '.model');
  assert.equal((await sent(p)).length, 1);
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

// What the app says when it changes the page to another chat, and what the page says then.
const go = (p, id, play, more = {}) => p.run((id, play, more) => { app.id = id; app.chat = { ...CHATS.plays[play](), ...more }; app.tell({ t: 'chat', all: true, ...app.chat }); }, id, play, more);
const value = (p) => p.run(`${FIELD}.value`);

test('what was typed just now is with the app when another chat comes', 'done', async (p) => {
  await p.type('Half');
  await sleep(400);
  await clear(p);
  await p.type(' b');
  await go(p, 'tab-2', 'done');
  await tell(p, { t: 'draft', text: 'Second', files: [] });
  await sleep(500);
  // A slow PC may have sent a part of it before.
  const all = await sent(p);
  assert.deepEqual([all.at(-1), all.every((m) => m.t === 'draft' && m.chat === 'tab-1'), await value(p)], [{ t: 'draft', chat: 'tab-1', text: 'Half b' }, true, 'Second']);
  // The same chat once more (it was sent anew): what stands there is newer than the draft that comes with it.
  await clear(p);
  await p.type(' c');
  await go(p, 'tab-2', 'done');
  await tell(p, { t: 'draft', text: 'Second', files: [] });
  await sleep(500);
  assert.deepEqual([(await sent(p, 'draft')).at(-1), await value(p)], [{ t: 'draft', chat: 'tab-2', text: 'Second c' }, 'Second c']);
  await p.run(() => { document.getElementById('field').select(); });
  await p.key('Backspace');
  await go(p, 'tab-2', 'done');
  await sleep(500);
  assert.deepEqual([(await sent(p, 'draft')).at(-1).text, await value(p)], ['', '']);
});

test('a stored draft that comes late takes no letters away', 'done', async (p) => {
  await go(p, 'tab-2', 'done');
  await clear(p);
  await tell(p, { t: 'insert', text: ' and more' });
  await tell(p, { t: 'draft', text: 'Stored', files: [] });
  assert.equal(await value(p), 'Stored and more');
  await sleep(500);
  assert.equal((await sent(p, 'draft')).at(-1).text, 'Stored and more');
});

test('a message that is too long to send is not cut by a look at another chat', 'done', async (p) => {
  await p.run(() => { app.long = 'a'.repeat(199999) + '\u{1f600}' + 'b'.repeat(9); app.tell({ t: 'insert', text: app.long }); });
  await go(p, 'tab-2', 'done');
  await tell(p, { t: 'draft', text: '', files: [] });
  const kept = (await sent(p, 'draft'))[0].text;
  assert.deepEqual([kept.length, kept.isWellFormed()], [199999, true]);
  await go(p, 'tab-1', 'done');
  await tell(p, { t: 'draft', text: kept, files: [] });
  assert.ok(await p.run(() => document.getElementById('field').value === app.long));
});

test('a page that does not know its chat sends nothing and keeps the text', 'done', async (p) => {
  // The app says nothing yet, as right after the start or a crash.
  await p.cmd('Page.navigate', { url: `${url}?quiet` });
  for (let i = 0; i < 100 && !(await p.run('app.quiet && app.sent.length > 0').catch(() => false)); i++) await sleep(50);
  await p.run(`${FIELD}.focus()`);
  await p.type('Early');
  await p.key('Enter');
  await p.key('Escape');
  await p.run('document.querySelector("[data-do=send]").click()');
  await sleep(500);
  assert.deepEqual([(await sent(p)).map((m) => m.t), await value(p)], [['ready'], 'Early']);
  await go(p, 'tab-7', 'done');
  await tell(p, { t: 'draft', text: '', files: [] });
  assert.equal(await value(p), 'Early');
  await sleep(500);
  assert.deepEqual((await sent(p)).slice(1), [{ t: 'draft', chat: 'tab-7', text: 'Early' }]);
  await p.key('Enter');
  assert.deepEqual((await sent(p, 'say')), [{ t: 'say', chat: 'tab-7', text: 'Early', files: [] }]);
});

test('text for a question that takes none waits for the next message', 'done', async (p) => {
  const [ask] = await p.run('CHATS.plays.question().asks');
  ask.questions[0].free = false;
  await p.type('Mine');
  await sleep(1700);
  await head(p, { asks: [ask], state: 'needs' });
  await clear(p);
  await tell(p, { t: 'insert', text: ' said aloud' });
  await tell(p, { t: 'edit', key: 'Backspace' });
  assert.equal(await value(p), '');
  await sleep(500);
  assert.deepEqual((await sent(p, 'draft')).map((m) => m.text), ['Mine said aloud']);
  await head(p, { asks: [], state: 'working' });
  assert.equal(await value(p), 'Mine said aloud');
});

test('keys for a question that ends by itself reach neither the message nor the next question', 'done', async (p) => {
  const [ask] = await p.run('CHATS.plays.question().asks'), one = (id) => ({ ...ask, id, questions: [{ ...ask.questions[0], free: true, secret: true }] });
  const readOnly = () => p.run(`${FIELD}.readOnly`), says = async () => [(await sent(p, 'say')).length, (await sent(p, 'answers')).length];
  await p.type('Mine');
  await sleep(1700);
  await head(p, { asks: [one('q1')], state: 'needs' });
  await sleep(HOLD);
  await clear(p);
  await p.type('my sec');
  await head(p, { asks: [], state: 'working' });
  await p.type('ret');
  await p.key('Backspace');
  await p.key('Enter');
  assert.deepEqual([await value(p), await says()], ['my secre', [0, 0]], 'it stays where it was typed');
  // It goes on as long as the person does, and words that Flare puts in are not lost.
  await sleep(1000);
  await p.type('x');
  await sleep(1000);
  await p.type('y');
  await tell(p, { t: 'insert', text: '!' });
  assert.equal(await value(p), 'my secrexy');
  await sleep(1700);
  assert.equal(await value(p), 'Mine!');
  await p.type('?');
  assert.deepEqual([await value(p), await readOnly()], ['Mine!?', false]);
  // The next question is there at once.
  await sleep(1700);
  await head(p, { asks: [one('q2')], state: 'needs' });
  await sleep(HOLD);
  await p.type('my sec');
  await head(p, { asks: [one('q3')] });
  await p.type('ret');
  await sleep(HOLD);
  await p.key('Enter');
  assert.deepEqual([await value(p), await says()], ['my secret', [0, 0]], 'the next question');
  await sleep(1700);
  assert.equal(await value(p), '', 'it is not for the next question');
  await p.type('new');
  await p.key('Enter');
  assert.deepEqual((await sent(p, 'answers')).map(without), [{ t: 'answers', id: 'q3', answers: [['new']] }]);
  // An answered question holds nothing back, nor does one that went while nobody typed.
  await head(p, { asks: [], state: 'working' });
  await p.type('a');
  assert.equal(await value(p), 'Mine!?a');
  await sleep(1700);
  await head(p, { asks: [one('q4')], state: 'needs' });
  await p.type('b');
  await sleep(1700);
  await head(p, { asks: [], state: 'working' });
  await p.type('c');
  assert.equal(await value(p), 'Mine!?ac');
  // Nor does a stop, which is the person's own.
  await sleep(1700);
  await head(p, { asks: [one('q5')], state: 'needs' });
  await p.type('b');
  await p.key('Escape');
  await head(p, { asks: [], state: 'idle' });
  await p.type('d');
  assert.equal(await value(p), 'Mine!?acd');
  // Nor a question that nobody typed in: the last keys were a message.
  await p.key('Enter');
  await head(p, { asks: [one('q6')], state: 'needs' });
  await head(p, { asks: [], state: 'working' });
  await p.type('e');
  assert.equal(await value(p), 'e');
});

test('an Enter for a card that ends by itself sends nothing', 'done', async (p) => {
  const [ask] = await p.run('CHATS.plays.asks().asks'), all = async () => (await sent(p)).filter((m) => m.t !== 'draft').map(without);
  await p.type('Mine');
  await sleep(1700);
  await head(p, { asks: [ask], state: 'needs' });
  await sleep(HOLD);
  await clear(p);
  await p.type('Not ');
  await head(p, { asks: [], state: 'working' });
  await p.type('so');
  await p.key('Enter');
  assert.deepEqual([await value(p), await all()], ['Not so', []]);
  await sleep(1700);
  assert.equal(await value(p), 'Mine\n\nNot so');
  // Nor is it a no to the next card.
  await head(p, { asks: [{ ...ask, id: 'p2' }], state: 'needs' });
  await sleep(HOLD);
  await p.type('No');
  await head(p, { asks: [{ ...ask, id: 'p3' }] });
  await p.type('t th');
  await sleep(HOLD);
  await p.type('is');
  await p.key('Enter');
  assert.deepEqual([await value(p), await all()], ['Not this', []]);
  await sleep(1700);
  assert.equal(await value(p), '');
  await p.type('No');
  await p.key('Enter');
  assert.deepEqual(await all(), [{ t: 'reply', id: 'p3', how: 'deny', words: 'No' }]);
  // The person's own no holds nothing back.
  await sleep(HOLD);
  await clear(p);
  await head(p, { asks: [], state: 'working' });
  await p.key('Enter');
  assert.deepEqual((await all()).map((m) => m.t), ['say']);
});

test('words for a card that goes away stay', 'done', async (p) => {
  const [ask] = await p.run('CHATS.plays.asks().asks'), next = { ...ask, id: 'p2' };
  await p.type('Mine');
  await sleep(1700);
  await head(p, { asks: [ask], state: 'needs' });
  await clear(p);
  await p.type('Not so');
  await head(p, { asks: [next] });
  await sleep(1700);
  assert.equal(await value(p), '', 'they are not for the next card');
  await sleep(500);
  assert.deepEqual((await sent(p, 'draft')).map((m) => m.text), ['Mine\n\nNot so']);
  await p.type('Nor so');
  await head(p, { asks: [], state: 'working' });
  await sleep(1700);
  assert.equal(await value(p), 'Mine\n\nNot so\n\nNor so');
  // The card goes while another chat is here.
  await head(p, { asks: [ask], state: 'needs' });
  await sleep(1700);
  await head(p, {});
  await p.type('Third');
  await go(p, 'tab-2', 'done');
  await tell(p, { t: 'draft', text: '', files: [] });
  await go(p, 'tab-1', 'done');
  await tell(p, { t: 'draft', text: 'Mine', files: [] });
  assert.equal(await value(p), 'Mine\n\nThird');
  // The card is still there after another chat, and goes then: its words come once.
  await sleep(1700);
  await head(p, { asks: [ask], state: 'needs' });
  await p.type('Fourth');
  await go(p, 'tab-2', 'done');
  await tell(p, { t: 'draft', text: '', files: [] });
  await go(p, 'tab-1', 'done', { asks: [ask], state: 'needs' });
  await tell(p, { t: 'draft', text: 'Mine', files: [] });
  assert.equal(await value(p), 'Fourth');
  await sleep(1700);
  await head(p, { asks: [], state: 'working' });
  assert.equal(await value(p), 'Mine\n\nFourth');
});

test('what was not taken at a stop is marked, and stands in an empty field again', 'unsent', async (p) => {
  assert.match(await p.run('document.querySelectorAll(".me")[1].textContent'), /Also test the archive\..*Not sent/s);
  const all = [{ id: 'm2', text: 'Also test the archive.', files: ['tides.csv'] }, { id: 'm3', text: 'And this', files: [] }];
  await clear(p);
  await tell(p, { t: 'unsent', all });
  assert.equal(await value(p), 'Also test the archive.\n\nAnd this');
  await sleep(500);
  assert.equal((await sent(p, 'draft')).at(-1).text, 'Also test the archive.\n\nAnd this');
  // The agent took one of them after all.
  const me = (await p.run('app.chat.set'))[2][1];
  await head(p, {}, [[2, { ...me, unsent: false }]]);
  assert.deepEqual([await value(p), await p.run('document.querySelectorAll(".me")[1].textContent.includes("Not sent")')], ['And this', false]);
  // What the person changed is the person's.
  await p.type('s');
  await head(p, {}, [[2, { ...me, id: 'm3', unsent: false }]]);
  assert.equal(await value(p), 'And thiss');
  // A field with text keeps it.
  await tell(p, { t: 'unsent', all });
  assert.equal(await value(p), 'And thiss');
});

test('answered questions stay as quiet rows', 'asked', async (p) => {
  assert.deepEqual(await p.run(() => [...document.querySelectorAll('.asked .sum')].map((e) => [...e.querySelectorAll('p')].map((x) => x.textContent))),
    [['What should the chart show for a harbour with no tide data?', 'Name only'], ['Which checks should run?', 'Skipped'], ['What is the key of the test server?', 'Answered']]);
  // A kind that this page does not know is nothing, and no error.
  await head(p, { len: 5 }, [[4, { k: 'later', what: 1 }]]);
  assert.equal(await p.run('document.querySelectorAll(".item").length'), 5);
});

test('a refused choice: the one that is on is shown, and the note is said', 'done', async (p) => {
  await head(p, { model: 'fable', model_name: 'Fable 5.2' });
  await press(p, '.model');
  const on = () => p.run('[...document.querySelectorAll("#menu [aria-selected=true]")].map((e) => e.textContent).join()');
  assert.match(await on(), /Fable/);
  await head(p, { model: 'opus', model_name: 'Opus 5.6', len: 3 }, [[2, { k: 'note', text: 'Claude did not take the model Fable 5.2.' }]]);
  assert.match(await on(), /Opus/);
  assert.deepEqual(await p.run('[document.querySelector(".model").textContent, document.getElementById("said").textContent]'), ['Opus 5.6', 'Claude did not take the model Fable 5.2.']);
  // A mode is said when it is on, not when it was asked for.
  await p.key('Escape');
  await p.run(`${FIELD}.focus()`);
  await p.key('Tab', 'Tab', 8);
  assert.match(await p.run('document.getElementById("said").textContent'), /did not take/);
  await head(p, { mode: 'acceptEdits' });
  assert.equal(await p.run('document.getElementById("said").textContent'), 'Auto-accept edits');
});

test('the commands are asked for at the first slash', 'empty', async (p) => {
  const said = () => p.run('document.getElementById("slash")?.textContent'), asked = async () => (await sent(p, 'commands')).length, { commands } = await p.run('CHATS.head');
  await head(p, { commands: [], offers: 'none' });
  assert.equal(await p.run(`${FIELD}.placeholder`), 'Ask anything. / commands');
  await clear(p);
  await p.type('/r');
  assert.deepEqual([await said(), await asked()], ['Looking for commands', 1]);
  await head(p, { offers: 'asked' });
  await head(p, { offers: 'failed' });
  await head(p, {});
  assert.deepEqual([await said(), await asked()], ['The commands could not be read.', 1], 'no loop');
  for (let i = 0; i < 2; i++) await p.key('Backspace');
  await p.type('/r');
  assert.equal(await asked(), 2);
  await head(p, { offers: 'ready', commands: [{ name: 'review-all', about: '', args: '' }, ...commands] });
  assert.equal(await p.run('document.querySelectorAll("#slash button").length'), 2);
  await p.key('ArrowDown');
  await head(p, {});
  assert.equal(await p.run('document.querySelector("#slash [aria-selected=true] b").textContent'), '/review');
  // Typed in full it is first, and Enter sends it.
  await p.type('eview');
  assert.equal(await p.run('document.querySelector("#slash [aria-selected=true] b").textContent'), '/review');
  await p.key('Enter');
  assert.deepEqual((await sent(p, 'say')).map((m) => m.text), ['/review']);
  // An agent that has none: no menu, and "/" is only text.
  await head(p, { offers: 'ready', commands: [] });
  await p.type('/r');
  assert.deepEqual([await said() ?? null, await asked()], [null, 2]);
});

test('a screen reader hears which row the keys are on', 'done', async (p) => {
  const on = () => p.run(() => { const e = document.activeElement, row = document.getElementById(e.getAttribute('aria-activedescendant')); return [e.getAttribute('role'), row && row.getAttribute('role'), row && row.textContent.trim(), row && (row.getAttribute('aria-selected') ?? row.getAttribute('aria-checked'))]; });
  await p.type('/c');
  assert.equal(await p.run(`${FIELD}.getAttribute('aria-expanded')`), 'true');
  assert.deepEqual((await on()).slice(0, 2), ['combobox', 'option']);
  const first = (await on())[2];
  await p.key('ArrowDown');
  assert.notEqual((await on())[2], first);
  await p.key('Escape');
  assert.deepEqual(await p.run(`[${FIELD}.getAttribute('aria-expanded'), ${FIELD}.hasAttribute('aria-activedescendant')]`), ['false', false]);
  await press(p, '.model');
  assert.deepEqual(await on(), ['combobox', 'option', 'Opus 5.6For the hard work', 'true']);
  await p.key('ArrowDown');
  assert.deepEqual(await on(), ['combobox', 'option', 'Fable 5.2', 'false']);
  await p.type('zz');
  assert.deepEqual(await on(), ['combobox', null, null, null]);
  await p.key('Escape');
  await press(p, '.mode');
  assert.deepEqual(await on(), ['menu', 'menuitemradio', 'SupervisedAsk before commands and file changes.', 'true']);
  await p.key('ArrowDown');
  assert.deepEqual((await on()).slice(2), ['Auto-accept editsAuto-approve edits, ask before other actions.', 'false']);
  assert.equal(await p.run('new Set([...document.querySelectorAll("[id]")].map((e) => e.id)).size === document.querySelectorAll("[id]").length'), true);
});

test('the same chat sent anew takes nothing away from a question or a card', 'done', async (p) => {
  const [ask] = await p.run('CHATS.plays.question().asks'), [card] = await p.run('CHATS.plays.asks().asks');
  ask.questions = [{ ...ask.questions[0], options: [], free: true, secret: true }];
  await p.type('Mine');
  await sleep(1700);
  await head(p, { asks: [ask], state: 'needs' });
  await clear(p);
  await p.type('hunt');
  // The answer goes on in its own field: it may be secret, and a message is sent as a draft.
  await go(p, 'tab-1', 'done', { asks: [ask], state: 'needs' });
  await p.type('er2');
  assert.deepEqual([await value(p), await p.run(`${FIELD}.classList.contains('secret')`)], ['hunter2', true]);
  await sleep(500);
  assert.equal(JSON.stringify(await sent(p)).includes('er2'), false);
  await sleep(1700);
  await head(p, { asks: [], state: 'working' });
  assert.equal(await value(p), 'Mine');
  // Words for a card that is gone in what comes now.
  await sleep(1700);
  await head(p, { asks: [card], state: 'needs' });
  await tell(p, { t: 'draft', text: 'Mine', files: [] });
  await p.type('Not so');
  await go(p, 'tab-1', 'done');
  await tell(p, { t: 'draft', text: 'Mine', files: [] });
  assert.match(await value(p), /^Mine.*\n\nNot so$/s);
  assert.equal((await value(p)).split('Not so').length, 2, 'once');
});

test('a message that was taken while another chat was here does not come back', 'unsent', async (p) => {
  const all = [{ id: 'm2', text: 'Also test the archive.', files: [] }, { id: 'm3', text: 'And this', files: [] }];
  await tell(p, { t: 'draft', text: '', files: [] });
  await tell(p, { t: 'unsent', all });
  await sleep(500);
  const text = (await sent(p, 'draft')).at(-1).text, set = await p.run('CHATS.plays.unsent().set');
  set[2][1].unsent = false;
  await go(p, 'tab-2', 'done');
  await tell(p, { t: 'draft', text: '', files: [] });
  await go(p, 'tab-1', 'unsent', { set });
  await tell(p, { t: 'draft', text, files: [] });
  assert.equal(await value(p), 'And this');
});

test('a draft that is older than what the page just said does not win', 'done', async (p) => {
  await tell(p, { t: 'draft', text: '', files: [] });
  await p.type('Half');
  await sleep(500);
  await p.type(' done');
  // Away and back before the app heard the last of it.
  await go(p, 'tab-2', 'done');
  await tell(p, { t: 'draft', text: '', files: [] });
  await go(p, 'tab-1', 'done');
  await tell(p, { t: 'draft', text: 'Half', files: [] });
  assert.equal(await value(p), 'Half done');
  await sleep(1200);
  await p.key('Enter');
  await go(p, 'tab-2', 'done');
  await tell(p, { t: 'draft', text: '', files: [] });
  await go(p, 'tab-1', 'done');
  await tell(p, { t: 'draft', text: 'Half done', files: [] });
  assert.deepEqual([await value(p), (await sent(p, 'say')).length], ['', 1], 'it was sent');
  // Later the app knows better: it put a message back that was not taken.
  await go(p, 'tab-2', 'done');
  await tell(p, { t: 'draft', text: '', files: [] });
  await sleep(1200);
  await go(p, 'tab-1', 'done');
  await tell(p, { t: 'draft', text: 'Half done', files: [] });
  assert.equal(await value(p), 'Half done');
});

const only = process.argv[2] || '', [part, parts] = (process.env.PART || '1/1').split('/').map(Number);
assert.ok(part >= 1 && part <= parts, 'PART is a number of a number, as 2/4');
const mine = tests.filter((t) => t.name.includes(only)).filter((_, i) => i % parts === part - 1), b = await edge();
let bad = 0;
// A page or a browser that says no more fails its test, with its name: nothing here waits for ever.
const within = (ms, work) => { let t; return Promise.race([work, new Promise((_, no) => { t = setTimeout(() => no(new Error(`no answer in ${ms / 1000} s`)), ms); })]).finally(() => clearTimeout(t)); };
try {
  for (const { name, play, body, more } of mine) {
    let p;
    try {
      p = await within(60000, b.page(`${url}?play=${play}`, more));
      await within(120000, body(p));
      assert.deepEqual(p.errors, []);
      console.log(`ok    ${name}`);
    } catch (e) {
      bad++;
      console.log(`FAIL  ${name}\n${[e.message, ...(p?.errors || [])].join('\n')}`);
    }
    if (p) await within(10000, p.close()).catch(() => {});
  }
} finally {
  await b.close();
  rmSync(dir, { recursive: true, force: true });
}
console.log(bad ? `${bad} of ${mine.length} failed` : `all ${mine.length} passed`);
process.exitCode = bad ? 1 : 0;
