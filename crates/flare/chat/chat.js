// The page of one chat. The app holds the chat; this draws it and asks for things (docs/surfaces/chat-page.md). Text
// from a chat becomes text nodes only.
(() => {
  const $ = (id) => document.getElementById(id);
  const root = document.documentElement, log = $('log'), list = $('list'), tail = $('tail'), field = $('field'), menuBox = $('menu');
  const mac = /mac/i.test(navigator.platform), calm = matchMedia('(prefers-reduced-motion: reduce)');
  const HOLD = 600, MESSAGE = 200000, MESSAGE_BYTES = 1024 * 1024, WORDS = 20000;
  const now = () => performance.now();

  // ---- Nodes ----

  const ICONS = {
    'chevron-right': ['m9 18 6-6-6-6'],
    'chevron-down': ['m6 9 6 6 6-6'],
    'chevron-left': ['m15 18-6-6 6-6'],
    copy: [['rect', {'width': '14', 'height': '14', 'x': '8', 'y': '8', 'rx': '2', 'ry': '2'}], 'M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2'],
    check: ['M20 6 9 17l-5-5'],
    paperclip: ['m16 6-8.414 8.586a2 2 0 0 0 2.829 2.829l8.414-8.586a4 4 0 1 0-5.657-5.657l-8.379 8.551a6 6 0 1 0 8.485 8.485l8.379-8.551'],
    shield: ['M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z'],
    hammer: ['m15 12-9.373 9.373a1 1 0 0 1-3.001-3L12 9', 'm18 15 4-4', 'm21.5 11.5-1.914-1.914A2 2 0 0 1 19 8.172v-.344a2 2 0 0 0-.586-1.414l-1.657-1.657A6 6 0 0 0 12.516 3H9l1.243 1.243A6 6 0 0 1 12 8.485V10l2 2h1.172a2 2 0 0 1 1.414.586L18.5 14.5'],
    'square-pen': ['M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7', 'M18.375 2.625a1 1 0 0 1 3 3l-9.013 9.014a2 2 0 0 1-.853.505l-2.873.84a.5.5 0 0 1-.62-.62l.84-2.873a2 2 0 0 1 .506-.852z'],
    terminal: ['M12 19h8', 'm4 17 6-6-6-6'],
    'message-circle': ['M2.992 16.342a2 2 0 0 1 .094 1.167l-1.065 3.29a1 1 0 0 0 1.236 1.168l3.413-.998a2 2 0 0 1 1.099.092 10 10 0 1 0-4.777-4.719'],
    search: ['m21 21-4.34-4.34', ['circle', {'cx': '11', 'cy': '11', 'r': '8'}]],
    eye: ['M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0', ['circle', {'cx': '12', 'cy': '12', 'r': '3'}]],
    globe: [['circle', {'cx': '12', 'cy': '12', 'r': '10'}], 'M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20', 'M2 12h20'],
    bot: ['M12 8V4H8', ['rect', {'width': '16', 'height': '12', 'x': '4', 'y': '8', 'rx': '2'}], 'M2 14h2', 'M20 14h2', 'M15 13v2', 'M9 13v2'],
    x: ['M18 6 6 18', 'm6 6 12 12'],
    'circle-alert': [['circle', {'cx': '12', 'cy': '12', 'r': '10'}], ['line', {'x1': '12', 'x2': '12', 'y1': '8', 'y2': '12'}], ['line', {'x1': '12', 'x2': '12.01', 'y1': '16', 'y2': '16'}]],
    ellipsis: [['circle', {'cx': '12', 'cy': '12', 'r': '1'}], ['circle', {'cx': '19', 'cy': '12', 'r': '1'}], ['circle', {'cx': '5', 'cy': '12', 'r': '1'}]],
    'corner-up-right': ['m15 14 5-5-5-5', 'M4 20v-7a4 4 0 0 1 4-4h12'],
    'wrap-text': ['m16 16-3 3 3 3', 'M3 12h14.5a1 1 0 0 1 0 7H13', 'M3 19h6', 'M3 5h18'],
    file: ['M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z', 'M14 2v5a1 1 0 0 0 1 1h5'],
    wrench: ['M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.106-3.105c.32-.322.863-.22.983.218a6 6 0 0 1-8.259 7.057l-7.91 7.91a1 1 0 0 1-2.999-3l7.91-7.91a6 6 0 0 1 7.057-8.259c.438.12.54.662.219.984z'],
    'circle-check': [['circle', {'cx': '12', 'cy': '12', 'r': '10'}], 'm16 9-5.5 5.5L8 12'],
    circle: [['circle', {'cx': '12', 'cy': '12', 'r': '10'}]],
    'loader-circle': ['M21 12a9 9 0 1 1-6.219-8.56'],
    send: [['path', {'d': 'M12 19.7V4.3M12 4.3 5.1 11.1M12 4.3l6.9 6.8', 'stroke-width': '3.1'}]],
    stop: [['rect', {'x': '4', 'y': '4', 'width': '16', 'height': '16', 'rx': '3'}]],
  };
  const MARKS = {
    claude: ['0 0 256 257', 'm50.228 170.321 50.357-28.257.843-2.463-.843-1.361h-2.462l-8.426-.518-28.775-.778-24.952-1.037-24.175-1.296-6.092-1.297L0 125.796l.583-3.759 5.12-3.434 7.324.648 16.202 1.101 24.304 1.685 17.629 1.037 26.118 2.722h4.148l.583-1.685-1.426-1.037-1.101-1.037-25.147-17.045-27.22-18.017-14.258-10.37-7.713-5.25-3.888-4.925-1.685-10.758 7-7.713 9.397.649 2.398.648 9.527 7.323 20.35 15.75L94.817 91.9l3.889 3.24 1.555-1.102.195-.777-1.75-2.917-14.453-26.118-15.425-26.572-6.87-11.018-1.814-6.61c-.648-2.723-1.102-4.991-1.102-7.778l7.972-10.823L71.42 0 82.05 1.426l4.472 3.888 6.61 15.101 10.694 23.786 16.591 32.34 4.861 9.592 2.592 8.879.973 2.722h1.685v-1.556l1.36-18.211 2.528-22.36 2.463-28.776.843-8.1 4.018-9.722 7.971-5.25 6.222 2.981 5.12 7.324-.713 4.73-3.046 19.768-5.962 30.98-3.889 20.739h2.268l2.593-2.593 10.499-13.934 17.628-22.036 7.778-8.749 9.073-9.657 5.833-4.601h11.018l8.1 12.055-3.628 12.443-11.342 14.388-9.398 12.184-13.48 18.147-8.426 14.518.778 1.166 2.01-.194 30.46-6.481 16.462-2.982 19.637-3.37 8.88 4.148.971 4.213-3.5 8.62-20.998 5.184-24.628 4.926-36.682 8.685-.454.324.519.648 16.526 1.555 7.065.389h17.304l32.21 2.398 8.426 5.574 5.055 6.805-.843 5.184-12.962 6.611-17.498-4.148-40.83-9.721-14-3.5h-1.944v1.167l11.666 11.406 21.387 19.314 26.767 24.887 1.36 6.157-3.434 4.86-3.63-.518-23.526-17.693-9.073-7.972-20.545-17.304h-1.36v1.814l4.73 6.935 25.017 37.59 1.296 11.536-1.814 3.76-6.481 2.268-7.13-1.297-14.647-20.544-15.1-23.138-12.185-20.739-1.49.843-7.194 77.448-3.37 3.953-7.778 2.981-6.48-4.925-3.436-7.972 3.435-15.749 4.148-20.544 3.37-16.333 3.046-20.285 1.815-6.74-.13-.454-1.49.194-15.295 20.999-23.267 31.433-18.406 19.702-4.407 1.75-7.648-3.954.713-7.064 4.277-6.286 25.47-32.405 15.36-20.092 9.917-11.6-.065-1.686h-.583L44.07 198.125l-12.055 1.555-5.185-4.86.648-7.972 2.463-2.593 20.35-13.999-.064.065Z'],
    codex: ['100 100 411 411', ['path', { 'fill-rule': 'evenodd', d: 'M252.794 108.802C289.191 99.0484 326.265 110.305 351.148 135.135C385.113 126.072 422.85 134.862 449.492 161.505C476.136 188.149 484.925 225.888 475.862 259.85V259.854C500.696 284.735 511.95 321.81 502.198 358.207C492.447 394.602 464.161 421.084 430.215 430.217C421.083 464.162 394.603 492.448 358.206 502.199C321.812 511.951 284.734 500.693 259.852 475.864C225.887 484.927 188.15 476.137 161.507 449.495C134.864 422.851 126.073 385.111 135.136 351.149C110.304 326.266 99.0496 289.192 108.801 252.795C118.552 216.4 146.84 189.918 180.784 180.785C189.917 146.841 216.396 118.553 252.794 108.802ZM374.292 407.145C374.292 411.271 372.092 415.086 368.517 417.148L283.723 466.102C302.487 480.585 327.555 486.459 352.217 479.852C386.997 470.532 410.068 439.312 410.555 405.006V317.717C410.555 315.08 409.125 312.621 406.843 311.303L374.292 292.509V407.145ZM251.868 415.897C248.296 417.959 243.893 417.959 240.317 415.897L155.526 366.942C152.366 390.436 159.811 415.08 177.866 433.136H177.863C203.325 458.594 241.896 462.962 271.85 446.232L347.449 402.586C349.735 401.268 351.148 398.8 351.148 396.163V358.579L251.868 415.897ZM368.602 220.628C366.319 219.309 363.474 219.318 361.191 220.637L328.641 239.431L427.921 296.749C431.496 298.811 433.697 302.627 433.697 306.752V404.661C455.622 395.654 473.244 376.881 479.851 352.218C489.169 317.442 473.668 281.85 444.201 264.274L368.602 220.628ZM177.303 206.34C155.377 215.348 137.756 234.122 131.148 258.783C121.832 293.561 137.331 329.153 166.799 346.727L242.398 390.373C244.68 391.692 247.525 391.684 249.807 390.366L282.357 371.572L183.078 314.253C179.504 312.189 177.303 308.375 177.303 304.251V206.34ZM259.849 279.145V331.858L305.5 358.213L351.15 331.858V279.145L305.5 252.789L259.849 279.145ZM327.276 144.9C308.512 130.418 283.445 124.543 258.782 131.15C224.002 140.471 200.931 171.691 200.445 205.995V293.286C200.445 295.923 201.875 298.381 204.158 299.7L236.707 318.493V203.856C236.707 199.731 238.909 195.916 242.483 193.853L327.276 144.9ZM433.137 177.867C407.675 152.407 369.103 148.038 339.149 164.769L263.55 208.415C261.265 209.734 259.852 212.202 259.852 214.838V252.423L359.132 195.105C362.703 193.041 367.108 193.041 370.682 195.105L455.473 244.06C458.635 220.567 451.189 195.922 433.135 177.867H433.137Z' }]],
  };
  const NS = 'http://www.w3.org/2000/svg';
  function icon(name, cls) {
    const s = document.createElementNS(NS, 'svg'), mark = MARKS[name];
    s.setAttribute('viewBox', mark ? mark[0] : '0 0 24 24');
    s.setAttribute('aria-hidden', 'true');
    if (mark || cls) s.setAttribute('class', [mark && 'mark ' + name, cls].filter(Boolean).join(' '));
    for (const p of mark ? [mark[1]] : ICONS[name]) {
      const [tag, set] = typeof p === 'string' ? ['path', { d: p }] : p, e = document.createElementNS(NS, tag);
      for (const k in set) e.setAttribute(k, set[k]);
      s.append(e);
    }
    return s;
  }
  // h('div.a.b', { attribute: value }, ...what is in it). False and null are left out.
  function h(what, set, ...kids) {
    const [tag, ...cls] = what.split('.'), e = document.createElement(tag);
    if (cls.length) e.className = cls.join(' ');
    if (tag === 'button') e.type = 'button';
    for (const k in set) if (set[k] !== null && set[k] !== undefined && set[k] !== false) e.setAttribute(k, set[k]);
    e.append(...kids.flat().filter((k) => k !== null && k !== undefined && k !== false && k !== '').map((k) => (typeof k === 'string' ? Md.clean(k) : k)));
    return e;
  }
  // A button with only a picture has a name for a screen reader, and a tooltip.
  const pic = (what, act, name, i, set) => h('button.' + what, { 'data-do': act, 'aria-label': name, 'data-tip': name, ...set }, icon(i));
  Md.icon = icon;
  Md.button = (act, i, name) => pic('icon', act, name, i);

  // Makes `a` the same as `b` and keeps the nodes that stay: a selection, the focus and a scroll in them live on.
  function grow(a, b) {
    // One question never turns into another: a button that has the focus would answer the wrong one.
    if (a.nodeName !== b.nodeName || (a.dataset && a.dataset.ask) !== (b.dataset && b.dataset.ask)) return a.replaceWith(b);
    if (a.nodeType === 3) {
      if (a.data === b.data) return;
      // Only what is different is put in: what stands before it stays marked.
      let n = 0;
      while (n < a.data.length && a.data[n] === b.data[n]) n++;
      a.replaceData(n, a.data.length - n, b.data.slice(n));
      return;
    }
    for (const { name } of [...a.attributes]) if (!b.hasAttribute(name)) a.removeAttribute(name);
    for (const { name, value } of [...b.attributes]) if (a.getAttribute(name) !== value) a.setAttribute(name, value);
    kids(a, [...b.childNodes]);
  }
  function kids(a, want) {
    want.forEach((n, i) => { const had = a.childNodes[i]; if (had) grow(had, n); else a.append(n); });
    while (a.childNodes.length > want.length) a.lastChild.remove();
  }
  const fill = (e, ...want) => kids(e, want.flat().filter(Boolean));

  // ---- To the app ----

  const port = window.chrome && window.chrome.webview;
  // False: the message did not go, and whoever sends keeps what the person wrote. A page that does not know its chat yet
  // can only say that it is there: the app could not tell whose message it is.
  function post(t, set) {
    if (!S.id && t !== 'ready') return false;
    const m = JSON.stringify({ t, chat: S.id, ...set });
    if (m.length > MESSAGE_BYTES || (m.length > MESSAGE_BYTES / 4 && new Blob([m]).size > MESSAGE_BYTES)) return false;
    if (port) port.postMessage(m);
    return true;
  }

  // ---- The state ----

  const EMPTY = { agent: 'claude', title: '', folder: '', state: 'idle', since: null, error: '', model: '', model_name: '', models: [], mode: '', modes: [], context: null, commands: [], offers: 'ready', asks: [], switch: 'none', loading: false, older: false, plan: null, len: 0, from: 0 };
  // What a reader opened, where the reader was, and what is half answered, for each chat: it is there again when the
  // chat is.
  const kept = new Map();
  const fresh = (id) => ({
    id, head: EMPTY, items: new Map(), files: [], ui: kept.get(id) || { open: new Set(), shut: new Set(), top: null, quiz: new Map(), words: null, back: [], old: [], text: '' },
    base: null, stick: true, asked: false, target: null, stash: '', slash: null, wants: false, drafted: '', filled: false, late: [], goal: null,
    // The question that the person answered last, and when one ended by itself.
    done: null, lost: -1e9,
  });
  let S = fresh('');
  let holdTill = 0, lastKey = -1e9, menu = null;
  const held = () => now() < holdTill;
  function hold(ms) {
    holdTill = Math.max(holdTill, now() + ms);
    setTimeout(() => { if (!held()) drawAnswers(); }, ms + 20);
  }
  // Every button that answers waits: a click that was meant for what stood there before must not count.
  const answer = (set) => ({ ...set, 'aria-disabled': held() || (set && set['aria-disabled']) ? 'true' : null });

  function took(ms) {
    const s = Math.max(1, Math.floor(ms / 1000)), m = Math.floor(s / 60), hour = Math.floor(m / 60);
    return hour ? `${hour}h ${m % 60}m` : m ? `${m}m ${s % 60}s` : `${s}s`;
  }
  const busy = () => S.head.state === 'working' || S.head.state === 'needs';
  const agentName = () => (S.head.agent === 'codex' ? 'Codex' : 'Claude');

  // ---- Items ----

  // Markdown that grows: what stands before the last block is done and is not read again.
  class Text {
    constructor() { this.el = h('div.md'); this.text = ''; this.at = 0; this.n = 0; }
    set(text) {
      text = text.replace(/\r\n?/g, '\n');
      if (text === this.text) return;
      if (!text.startsWith(this.text) || !this.text || this.big) { this.at = 0; this.n = 0; this.big = false; if (this.el.firstChild && this.el.className !== 'md') this.el.className = 'md'; }
      this.text = text;
      const rest = text.slice(this.at);
      if (Md.big(rest)) {
        this.big = true;
        this.el.className = 'md plain';
        fill(this.el, document.createTextNode(Md.clean(Md.short(text))));
        return;
      }
      const blocks = Md.parse(rest), box = document.createDocumentFragment();
      Md.draw(blocks, box);
      const nodes = [...box.childNodes];
      nodes.forEach((n, i) => { const had = this.el.childNodes[this.n + i]; if (had) keep(had, n); else this.el.append(n); });
      while (this.el.childNodes.length > this.n + nodes.length) this.el.lastChild.remove();
      // The last line may be half of one: "1." begins a list, "1.5 m" does not. Until it ends, what stands before it is
      // not done.
      let done = blocks.length - 1, i = 0;
      if (done > 0 && !rest.includes('\n', this.line(rest, blocks[done].at))) done--;
      if (done > 0) {
        i = this.line(rest, blocks[done].at);
        this.at += i;
        this.n += done;
      }
    }
    // Where line `n` begins.
    line(s, n) { let i = 0; while (n--) i = s.indexOf('\n', i) + 1; return i; }
  }
  // As `grow`, and a code block whose lines are not wrapped stays so.
  function keep(a, b) {
    if (a.classList && a.classList.contains('long') && b.classList.contains('code')) { b.classList.add('long'); b.querySelector('[data-do=wrap]').setAttribute('aria-pressed', 'false'); }
    grow(a, b);
  }

  const KIND = {
    read: ['eye', (n) => `read ${n} file${n > 1 ? 's' : ''}`],
    search: ['search', (n) => `searched code ${n} time${n > 1 ? 's' : ''}`],
    run: ['terminal', (n) => `ran ${n} command${n > 1 ? 's' : ''}`],
    edit: ['square-pen', (n) => `changed ${n} file${n > 1 ? 's' : ''}`],
    web: ['globe', (n) => `searched the web ${n} time${n > 1 ? 's' : ''}`],
    agent: ['bot', (n) => `ran ${n} subagent${n > 1 ? 's' : ''}`],
    other: ['wrench', (n) => `used ${n} tool${n > 1 ? 's' : ''}`],
  };
  const kind = (s) => KIND[s.kind] || KIND.other;
  function sum(steps) {
    const by = new Map();
    for (const s of steps) by.set(s.kind, (by.get(s.kind) || 0) + (s.kind === 'edit' ? Math.max(1, s.diffs.length) : 1));
    const all = [...by].map(([k, n]) => (KIND[k] || KIND.other)[1](n)), last = all.pop();
    const text = all.length ? `${all.join(', ')} and ${last}` : last;
    return [by.size > 1 ? 'hammer' : kind(steps[0])[0], text[0].toUpperCase() + text.slice(1)];
  }
  const runs = (s) => {
    const cmd = s.kind === 'run' && (s.input.find(([n]) => n === 'command') || [])[1], first = cmd && /^\s*["']?([^\s"']{1,200})/.exec(cmd);
    return first ? `Running ${first[1].split(/[\\/]/).pop()}` : s.title;
  };
  const shine = (text) => h('span.name.shine', { 'data-text': text }, text);
  const slot = (i) => h('span.slot', null, icon(i));

  // `alone`: the step's name says which file it is.
  function drawDiff(d, alone) {
    const rows = d.lines.map(([sign, old, neu, text]) => h(sign === '+' ? 'tr.p' : sign === '-' ? 'tr.m' : 'tr', null,
      h('td', null, String((sign === '-' ? old : neu) ?? sign)), h('td', null, text)));
    if (d.more) rows.push(h('tr.rest', null, h('td'), h('td', null, 'There are more lines')));
    return [
      h('div.count', null, h('span', null, d.add ? h('span.plus', null, `+${d.add}`) : null, d.add && d.del ? ' ' : null, d.del ? h('span.minus', null, `-${d.del}`) : null),
        alone ? null : h('span.path', null, d.path), h('button.btn.small', { 'data-do': 'changes' }, 'Open diff')),
      rows.length && h('div.diff', { tabindex: 0, 'aria-label': `What changed in ${d.path}` }, h('table', null, h('tbody', null, rows))),
    ].filter(Boolean);
  }
  // The command alone needs no name.
  const named = (fields) => fields.flatMap(([n, v]) => [n === 'command' ? null : h('b', null, n), h('p', null, v)]);
  function drawStep(s, live) {
    const more = s.diffs.length || s.input.length, open = more && S.ui.open.has('s' + s.id), bad = s.ok === false;
    return [
      h(bad ? 'button.step.bad' : 'button.step', { 'data-do': more ? 'fold' : null, 'data-key': 's' + s.id, 'aria-expanded': more ? String(open) : null, 'aria-label': bad ? `${s.title}, failed` : null },
        slot(bad ? 'circle-alert' : kind(s)[0]), live && s.ok === null ? shine(s.title) : h('span.name', null, s.title), more ? icon('chevron-right', 'turn') : null),
      open ? h('div.about', null, s.diffs.flatMap((d) => drawDiff(d, s.diffs.length === 1 && s.title.endsWith(d.path))), s.input.length ? h('div.sheet', null, named(s.input), s.cut ? h('b', null, 'There is more') : null) : null) : null,
    ].filter(Boolean);
  }
  function drawSteps(steps, live) {
    const at = live ? steps.filter((s) => s.ok === null) : [], done = steps.filter((s) => !at.includes(s)), out = [];
    if (done.length) {
      const [i, text] = sum(done), key = 'g' + steps[0].id, open = S.ui.open.has(key);
      out.push(h('button.sum', { 'data-do': 'fold', 'data-key': key, 'aria-expanded': String(open) }, slot(i), h('span.name', null, text)));
      if (open) out.push(h('div.steps', null, done.flatMap((s) => drawStep(s, live))));
    }
    for (const s of at) out.push(h('div.sum', null, slot(kind(s)[0]), shine(runs(s))));
    return out;
  }

  const said = (item) => item.parts.filter((p) => p.p === 'text').map((p) => p.text).join('\n\n');
  function drawAnswer(it, n) {
    const { item, el } = it, live = item.end === null, last = n === S.head.len - 1;
    const texts = item.parts.map((p, i) => (p.p === 'text' ? i : -1)).filter((i) => i >= 0), final = texts.length ? texts[texts.length - 1] : 0;
    // The work before the answer folds away when it is done. What was stopped stays open until something follows.
    const can = !live && final > 0, key = 'f' + n;
    const open = !can || S.ui.open.has(key) || (item.end !== 'done' && last && !S.ui.shut.has(key));
    const time = item.took === null || item.took === undefined ? '' : took(item.took);
    const label = item.end === 'stopped' ? (time ? `You stopped after ${time}` : 'You stopped this response') : time ? `Worked for ${time}` : 'Worked';
    let head = null;
    if (live) { if (S.base !== null && n === liveAt()) head = h('div.took', null, clock()); } else if (can) head = h('div.took', null, h('button.took-open', { 'data-do': 'fold', 'data-key': key, 'aria-expanded': String(open) }, label, icon(open ? 'chevron-down' : 'chevron-right')));
    else if (item.end === 'stopped') head = h('div.took', null, h('span', null, label));

    el.className = live ? 'item ai live' : 'item ai';
    const want = [head];
    it.parts.length = Math.min(it.parts.length, item.parts.length);
    item.parts.forEach((p, i) => {
      let had = it.parts[i];
      if (!had || had.p !== p.p) had = it.parts[i] = { p: p.p, el: h('div.part'), text: p.p === 'text' ? new Text() : null };
      if (had.text && !had.text.el.parentNode) had.el.append(had.text.el);
      if (!open && i < final) return;
      if (had.text) had.text.set(p.text); else fill(had.el, drawSteps(p.steps, live));
      want.push(had.el);
    });
    if (item.end === 'failed') want.push(h('div.alert', { role: 'alert' }, icon('circle-alert'), h('div', null, Md.short(item.error) || 'This did not work.')));
    if (!live && texts.length) want.push(h('div.row', null, pic('icon', 'copy-item', 'Copy message', 'copy', { 'data-n': n })));
    place(el, want);
  }
  // The nodes `want` in this order. Those that are there already are not moved.
  function place(el, want) {
    const old = [...el.childNodes].filter((c) => !want.includes(c)), nodes = [];
    for (const w of want.filter(Boolean)) {
      const same = w.parentNode === el ? null : old.find((o) => o.nodeName === w.nodeName && o.className === w.className && !w.classList.contains('part'));
      if (same) { old.splice(old.indexOf(same), 1); grow(same, w); }
      nodes.push(same || w);
    }
    for (const o of old) o.remove();
    let at = el.firstChild;
    for (const n of nodes) if (n === at) at = at.nextSibling; else el.insertBefore(n, at);
  }
  function drawItem(n) {
    const it = S.items.get(n), { item } = it;
    if (item.k === 'ai') return drawAnswer(it, n);
    if (item.k === 'note') { it.el.className = 'item divider'; return fill(it.el, document.createTextNode(Md.clean(Md.short(item.text)))); }
    if (item.k === 'asked') {
      it.el.className = 'item asked';
      return fill(it.el, item.all.map(([q, a]) => h('div.sum', null, slot('message-circle'), h('div', null, h('p', null, Md.short(q)), h('p', null, Md.short(a) || 'Skipped')))));
    }
    if (item.k !== 'me') return fill(it.el);
    it.el.className = item.waits || item.unsent ? 'item me waits' : 'item me';
    fill(it.el,
      item.files.length ? h('div.attached', null, item.files.map((f) => h('span', null, icon('file'), f))) : null,
      item.text ? h('div.bubble', { dir: 'auto' }, Md.short(item.text)) : null,
      h('div.row', null, item.unsent ? h('span', null, 'Not sent') : item.waits ? h('span', null, 'Not taken yet') : null, item.text ? pic('icon', 'copy-item', 'Copy message', 'copy', { 'data-n': n }) : null));
  }

  const clock = () => h('span.clock', null, `Working for ${took(now() - S.base)}`);
  setInterval(() => {
    if (S.base === null || document.hidden) return;
    const text = `Working for ${took(now() - S.base)}`;
    for (const c of document.querySelectorAll('.clock')) if (c.textContent !== text) c.firstChild.data = text;
  }, 500);

  // The answer that is written. Messages that wait stand under it.
  function liveAt() {
    for (let n = S.head.len - 1; n >= S.head.from; n--) { const it = S.items.get(n); if (it && it.item.k === 'ai') return it.item.end === null ? n : -1; }
    return -1;
  }

  function drawTail() {
    const { state, asks } = S.head, live = liveAt() !== -1, out = [];
    if (state === 'starting') out.push(h('div.sum', null, slot('loader-circle'), shine(`Starting ${agentName()}`)));
    else if (busy() && !live && S.base !== null) out.push(h('div.took', null, clock()));
    for (const a of asks) {
      if (a.kind === 'permission') out.push(drawPermission(a));
      else if (a.kind === 'plan') out.push(drawPlan(a));
      else out.push(h('div.sum', null, slot('message-circle'), shine('Input requested')));
    }
    fill(tail, out);
  }

  // ---- Questions ----

  function drawPermission(a) {
    return h('div.ask', { role: 'group', 'aria-label': a.title, 'data-ask': a.id },
      h('div.what', null, icon('shield'), h('span', null, a.title)),
      a.detail.length ? h('div.cmd', { tabindex: 0, 'aria-label': 'What it would do' }, named(a.detail)) : null,
      h('div.do', null,
        h('button.btn', answer({ 'data-do': 'deny', 'data-id': a.id }), 'Decline'),
        h('button.btn.main', answer({ 'data-do': 'allow', 'data-id': a.id }), 'Approve'),
        a.for_chat.length ? pic('btn.square', 'more', 'More ways to approve', 'ellipsis', answer({ 'data-id': a.id, 'aria-haspopup': 'menu', 'aria-expanded': String(!!menu && menu.key === 'more' + a.id) })) : null));
  }
  const plans = new Map();
  function drawPlan(a) {
    let p = plans.get(a.id);
    if (!p) { plans.clear(); plans.set(a.id, p = new Text()); }
    p.set(a.plan);
    const long = a.plan.length > 900 || a.plan.split('\n').length > 20, open = !long || S.ui.open.has('p' + a.id), some = a.modes.length > 1;
    // The text's nodes are read, not moved: `fill` compares.
    return h('div.plan', { role: 'group', 'aria-label': 'Plan', 'data-ask': a.id },
      h('div.what', null, h('span.badge', null, 'Plan'), pic('icon', 'copy-plan', 'Copy plan', 'copy', { 'data-id': a.id })),
      h(open ? 'div.body' : 'div.body.short', null, p.el.cloneNode(true)),
      a.detail.length ? h('div.cmd', null, named(a.detail)) : null,
      h('div.do', null,
        long ? h('button.btn', { 'data-do': 'fold', 'data-key': 'p' + a.id, 'aria-expanded': String(open) }, open ? 'Collapse plan' : 'Expand plan') : null,
        h('button.btn', answer({ 'data-do': 'deny', 'data-id': a.id }), 'Decline'),
        h('button.btn.main', answer({ 'data-do': 'allow', 'data-id': a.id, 'data-mode': a.modes.length === 1 ? a.modes[0].id : null }), a.modes.length === 1 ? `Implement, ${a.modes[0].name}` : 'Implement'),
        some ? pic('btn.square', 'modes', 'Implement in a mode', 'ellipsis', answer({ 'data-id': a.id, 'aria-haspopup': 'menu', 'aria-expanded': String(!!menu && menu.key === 'modes' + a.id) })) : null));
  }

  // Who gets what is typed: the chat, or the question that is open.
  const wanted = () => {
    const a = S.head.asks[0];
    if (!a) return null;
    return a.kind === 'questions' || (a.kind === 'permission' && a.words) || (a.kind === 'plan' && S.head.agent !== 'codex') ? a : null;
  };
  let settling = 0;
  function settle() {
    clearTimeout(settling);
    const a = wanted(), id = a ? a.id : null;
    if ((S.target ? S.target.id : null) === id) { S.target = a; return; }
    // Somebody is typing a message: it must not turn into an answer in the middle of a sentence.
    const quiet = now() - lastKey;
    // The other way round as well: what is typed for a question that ended by itself goes nowhere else. It may be secret.
    const alone = S.target && S.done !== S.target.id && !askOf(S.target.id);
    if ((!S.target || alone) && field.value && quiet < 1500) { settling = setTimeout(() => { settle(); drawDock(); }, 1520 - quiet); return; }
    if (alone) { S.lost = now(); S.ui.quiz.delete(S.target.id); }
    if (!S.target) S.stash = field.value;
    // Words for a card that is gone were not sent with it: they are a message now, behind the one that was put away.
    if (S.target && S.target.kind !== 'questions') S.stash = join(S.stash, field.value);
    S.target = a;
    const words = S.ui.words;
    setField(!a ? S.stash : a.kind === 'questions' ? quiz(a).text[quiz(a).at] || '' : words && words[0] === a.id ? words[1] : '');
    // They are in the field now, once.
    if (a && words && words[0] === a.id) S.ui.words = null;
    if (!a) S.stash = '';
    draftSoon();
  }
  function quiz(a) {
    let q = S.ui.quiz.get(a.id);
    if (!q) S.ui.quiz.set(a.id, q = { at: 0, picks: a.questions.map(() => new Set()), text: a.questions.map(() => '') });
    return q;
  }
  const answered = (a, q) => q.picks[q.at].size > 0 || (a.questions[q.at].free && !!q.text[q.at].trim());
  function pick(a, n) {
    const q = quiz(a), one = a.questions[q.at];
    if (held() || n >= one.options.length) return;
    const p = q.picks[q.at], had = p.has(n);
    if (!one.many) p.clear();
    if (had) p.delete(n); else p.add(n);
    drawDock();
    const at = q.at;
    if (!one.many && !had && at < a.questions.length - 1) setTimeout(() => { if (S.target && S.target.id === a.id && q.at === at && p.has(n)) go(S.target, 1); }, calm.matches ? 0 : 200);
  }
  function go(a, by) {
    const q = quiz(a), last = a.questions.length - 1;
    if (by > 0 && (held() || !answered(a, q) || q.text[q.at].length > WORDS)) return;
    if (by > 0 && q.at === last) {
      const all = a.questions.map((one, i) => {
        const text = one.free ? q.text[i].trim() : '', picks = [...q.picks[i]].sort((x, y) => x - y).map((n) => one.options[n][0]);
        return text ? (one.many ? [...picks, text] : [text]) : picks;
      });
      post('answers', { id: a.id, answers: all });
      S.done = a.id;
      hold(HOLD);
      drawAnswers();
      return field.focus();
    }
    q.at = Math.min(last, Math.max(0, q.at + by));
    if (S.target && S.target.id === a.id) setField(q.text[q.at]);
    hold(by > 0 ? 250 : 0);
    drawAnswers();
  }
  function drawQuiz(a) {
    const q = quiz(a), one = a.questions[q.at], n = a.questions.length, open = !S.ui.shut.has('q' + a.id);
    return h('div.up', { role: 'group', 'aria-label': one.header || 'Question', 'data-ask': a.id },
      h('div.top', null, h('span', null, one.header || 'Question'), n > 1 ? h('span', null, `${q.at + 1}/${n}`) : null,
        pic('icon', 'shut', open ? 'Hide the question' : 'Show the question', 'chevron-down', { 'data-key': 'q' + a.id, 'aria-expanded': String(open) })),
      open ? h('div.quiz', { role: one.many ? 'group' : 'radiogroup', 'aria-label': one.text }, h('p', null, one.text), one.options.map(([label, about], i) =>
        h('button.pick', answer({ 'data-do': 'pick', 'data-n': i, role: one.many ? 'checkbox' : 'radio', 'aria-checked': String(q.picks[q.at].has(i)) }),
          h('span.dot'), h('div', null, label, about ? h('small', null, about) : null), i < 9 ? h('kbd', null, `${mac ? '\u2325' : 'Alt+'}${i + 1}`) : null))) : null);
  }
  function drawAnswers() { const at = document.activeElement; drawTail(); drawDock(); caught(at); }
  // A button that goes takes the focus with it, and no key reaches the page's field then: the field takes it.
  function caught(had) { if (had && had !== document.body && !had.isConnected && document.activeElement === document.body) field.focus(); }

  // ---- The field and what stands on it ----

  const small = (act, name, set, cls = 'button.ghost') => h(cls, { 'data-do': act, ...set }, name);
  function drawDock() {
    const { head, target } = S, ask = head.asks[0], q = ask && ask.kind === 'questions' ? ask : null, up = [];
    if (head.state === 'failed' && head.error) up.push(h('div.note.bad', { role: 'alert' }, icon('circle-alert'), h('p', null, Md.short(head.error))));
    const most = target ? WORDS : MESSAGE, long = field.value.length > most;
    if (long) up.push(h('div.note.bad', { role: 'alert' }, icon('circle-alert'), h('p', null, `This is too long to send: ${most.toLocaleString('en')} characters at most.`)));
    if (head.switch === 'waits') up.push(h('div.note', null, icon('terminal'), h('p', null, 'Switches when this turn ends'), small('stay', 'Stay here'), small('stop-go', 'Stop and switch', null, 'button.ghost.main')));
    const steps = head.plan ? head.plan.steps : [];
    let todo = null;
    if (steps.length) {
      const open = S.ui.open.has('todo'), doing = steps.find((s) => s.state === 'doing') || steps.find((s) => s.state === 'todo');
      todo = h('div.up', { role: 'group', 'aria-label': 'Tasks' },
        h('div.top', null, h('span', null, open || !doing ? 'Tasks' : doing.text), h('span', null, `${steps.filter((s) => s.state === 'done').length}/${steps.length}`),
          pic('icon', 'fold', open ? 'Hide the tasks' : 'Show the tasks', 'chevron-down', { 'data-key': 'todo', 'aria-expanded': String(open) })),
        open ? h('div.quiz.todo', null, steps.map((s) => h('div.' + s.state, { 'aria-label': `${s.text}, ${s.state === 'done' ? 'done' : s.state === 'doing' ? 'in progress' : 'to do'}` }, icon(s.state === 'done' ? 'circle-check' : s.state === 'doing' ? 'loader-circle' : 'circle'), h('span', null, s.text)))) : null);
    }
    fill($('bars'), todo, up.length ? h('div.up', null, up) : null);
    slash();
    fill($('panel'), q ? drawQuiz(q) : S.slash ? drawSlash() : null);
    field.setAttribute('aria-expanded', String(!!S.slash));
    points(field, S.slash && document.getElementById(`cmd${S.slash.at}`));

    fill($('files'), S.files.map((f) => (f.kind === 'image'
      ? h('div.thumb', { 'aria-label': f.name, role: 'group' }, /^data:image\/png;base64,/.test(f.thumb || '') ? h('img', { src: f.thumb, alt: f.name }) : icon('file'), pic('icon', 'drop', `Remove ${f.name}`, 'x', { 'data-id': f.id }))
      : h('div.paper', null, icon('file'), h('span', null, f.name), h('small', null, size(f.bytes)), pic('icon', 'drop', `Remove ${f.name}`, 'x', { 'data-id': f.id })))));

    const text = !!field.value.trim(), to = target && target.kind, one = to === 'questions' ? target.questions[quiz(target).at] : null;
    field.readOnly = !!one && !one.free;
    field.classList.toggle('secret', !!one && one.secret);
    field.placeholder = one ? (!one.free ? 'Choose an option' : one.options.length ? 'Type your own answer, or leave this blank to use the selected option' : 'Type your answer')
      : to === 'permission' ? 'Send feedback to decline this request' : to === 'plan' ? 'Add feedback to refine the plan'
        : head.commands.length || head.offers !== 'ready' ? 'Ask anything. / commands' : 'Ask anything';
    field.setAttribute('aria-label', one ? one.text : to ? field.placeholder : `Message to ${agentName()}`);

    const model = head.models.find((m) => m.id === head.model), name = head.model_name || (model ? model.name : head.model), mode = head.modes.find((m) => m.id === head.mode);
    const can = head.models.length > 1 || head.context, open = (k) => ({ 'aria-haspopup': 'menu', 'aria-expanded': String(!!menu && menu.key === k) });
    const end = [];
    if (q) {
      const z = quiz(q);
      if (z.at) end.push(pic('tool', 'back', 'Previous question', 'chevron-left'));
      end.push(h('button.pill', answer({ 'data-do': 'next', 'aria-disabled': answered(q, z) && !long ? null : 'true' }), z.at === q.questions.length - 1 ? 'Submit' : 'Next'));
    }
    const ready = (text || S.files.length) && !long && !(one && one.free === false);
    if (busy() && (q || !ready)) end.push(pic('round.stop', 'stop', 'Stop', 'stop'));
    else if (!q) end.push(pic('round.send', 'send', to ? 'Send feedback' : busy() ? 'Steer message' : 'Send message', busy() ? 'corner-up-right' : 'send', { 'aria-disabled': ready ? null : 'true' }));
    $('foot').className = q ? 'asks' : '';
    fill($('foot'), pic('tool', 'files', 'Attach files', 'paperclip'),
      head.mode || head.modes.length ? h(head.modes.length > 1 ? 'button.tool.mode' : 'span.tool.mode', head.modes.length > 1 ? { 'data-do': 'modes-menu', ...open('mode') } : null, icon('shield'), h('span', null, mode ? mode.name : head.mode || 'Mode')) : null,
      h('div.gap'),
      name || head.models.length ? h(can ? 'button.tool.model' : 'span.tool.model', can ? { 'data-do': 'models', ...open('model') } : null, icon(head.agent === 'codex' ? 'codex' : 'claude'), h('span', null, name || 'Model')) : null,
      end);
  }
  const size = (n) => (n >= 1048576 ? `${(n / 1048576).toFixed(1)} MB` : n >= 1024 ? `${Math.round(n / 1024)} KB` : `${n} B`);

  function fit() {
    field.style.height = 'auto';
    field.style.height = `${field.scrollHeight}px`;
  }
  function setField(text) { field.value = text; field.setSelectionRange(text.length, text.length); fit(); }

  // The slash commands stand on the field while the first word is one.
  function slash() {
    const { commands, offers } = S.head, m = !S.target && (commands.length || offers !== 'ready') && /^\/([^\s]{0,60})$/.exec(field.value);
    if (!m) { S.closed = null; S.wants = false; }
    if (!m || S.closed === field.value) { S.slash = null; return; }
    // Asked for once for each "/", also when it fails.
    if (!S.wants && !commands.length && (offers === 'none' || offers === 'failed')) S.wants = post('commands');
    const had = S.slash;
    if (had && had.word === m[1] && had.of === commands) return;
    const w = m[1].toLowerCase(), all = commands.filter((c) => c.name.toLowerCase().includes(w));
    const rank = ({ name }) => (name.toLowerCase() === w ? 2 : name.toLowerCase().startsWith(w) ? 1 : 0);
    all.sort((a, b) => rank(b) - rank(a));
    const one = had && had.word === m[1] && had.all[had.at];
    S.slash = { word: m[1], of: commands, all: all.slice(0, 100), at: 0 };
    // A new list under an open menu: the keys stay on their row.
    if (one) S.slash.at = Math.max(0, S.slash.all.findIndex((c) => c.name === one.name));
  }
  const noSlash = () => (S.head.commands.length || S.head.offers === 'ready' ? 'No matching command.' : S.head.offers === 'failed' ? 'The commands could not be read.' : 'Looking for commands');
  const drawSlash = () => h('div.up', null, h('div.slash', { role: 'listbox', id: 'slash', 'aria-label': 'Commands' }, S.slash.all.length ? S.slash.all.map((c, i) =>
    h('button', { role: 'option', id: `cmd${i}`, tabindex: -1, 'data-do': 'slash', 'data-n': i, 'aria-selected': String(i === S.slash.at) }, h('b', null, `/${c.name}`), h('span', null, [c.args, c.about].filter(Boolean).join('  ')))) : h('p', null, noSlash())));
  function useSlash(n) {
    const c = S.slash && S.slash.all[n];
    if (!c) return;
    setField(`/${c.name} `);
    typed();
    field.focus();
  }

  // ---- Head ----

  function drawHead() {
    const { title, folder, switch: sw, state, len, from, loading, older } = S.head, name = title || (loading ? '' : 'New chat');
    fill($('head'), folder ? h('span.folder', null, folder) : null, folder ? h('span.slash', { 'aria-hidden': 'true' }, '/') : null, h('h2', null, name),
      sw === 'none' ? null : h('div.seg', { role: 'group', 'aria-label': 'Show this session as' },
        h('button', { 'aria-pressed': 'true', 'data-do': sw === 'waits' ? 'stay' : null }, 'Chat'), h('button', { 'aria-pressed': 'false', 'data-do': 'terminal' }, 'Terminal')));
    const empty = S.id !== '' && len === from && !loading && !older && !S.head.asks.length && state !== 'starting';
    document.body.classList.toggle('empty', empty);
    $('hello').hidden = !empty;
    if (empty) fill($('hello'), folder ? [h('span.wide', null, 'What should we build in '), h('span.slim', null, 'What should we build?'), h('b', null, folder), h('span.wide', null, '?')] : h('span', null, 'What should we build?'));
    fill($('earlier'), S.head.older ? h('button.ghost', { 'data-do': 'older' }, 'Load earlier messages') : null);
  }

  // ---- Menus ----

  function openMenu(m, from) {
    menu = { at: 0, query: '', ...m, from, now: m.rows, rows: m.rows() };
    menuBox.className = m.models ? 'models' : '';
    menuBox.setAttribute('role', m.models ? 'dialog' : 'menu');
    menuBox.setAttribute('aria-label', m.name);
    menuBox.tabIndex = -1;
    menuBox.removeAttribute('aria-activedescendant');
    menuBox.hidden = false;
    menuBox.textContent = '';
    const on = menu.rows.findIndex((r) => r.on);
    menu.at = Math.max(0, on);
    drawMenu();
    // The space over or under the button, whichever is there.
    const b = from.getBoundingClientRect(), up = b.top > innerHeight - b.bottom;
    menuBox.style.maxHeight = `${Math.min(440, (up ? b.top : innerHeight - b.bottom) - 16)}px`;
    menuBox.style.top = up ? 'auto' : `${b.bottom + 6}px`;
    menuBox.style.bottom = up ? `${innerHeight - b.top + 6}px` : 'auto';
    const w = menuBox.offsetWidth;
    menuBox.style.left = `${Math.max(8, Math.min(innerWidth - w - 8, m.left ? b.left : b.right - w))}px`;
    (menuBox.querySelector('input') || menuBox).focus();
    drawAnswers();
  }
  function closeMenu(back = true) {
    if (!menu) return;
    const from = menu.from, key = menu.key;
    menu = null;
    menuBox.hidden = true;
    drawAnswers();
    if (!back) return;
    // The button may have been drawn anew.
    const same = from.isConnected ? from : [...document.querySelectorAll('[aria-haspopup]')].find((b) => key.endsWith(b.dataset.id || '\0'));
    (same || field).focus();
  }
  const shown = () => { const w = menu.query.trim().toLowerCase(); return w ? menu.rows.filter((r) => `${r.name} ${r.id}`.toLowerCase().includes(w)) : menu.rows; };
  function drawMenu() {
    const rows = shown(), c = menu.models && S.head.context;
    menu.at = Math.min(menu.at, Math.max(0, rows.length - 1));
    const find = menu.models && menu.rows.length > 1 ? menuBox.querySelector('.find') || h('div.find', null, icon('search'), h('input', { placeholder: 'Search models...', 'aria-label': 'Search models', spellcheck: 'false', role: 'combobox', 'aria-controls': 'rows', 'aria-expanded': 'true', 'aria-autocomplete': 'list' })) : null;
    const list = h('div.rows', { id: 'rows', ...(menu.models ? { role: 'listbox', 'aria-label': menu.name } : {}) }, rows.map((r, i) => h(i === menu.at ? 'button.at' : 'button', answerIf(menu.answers, { id: `row${i}`, ...(menu.models ? { role: 'option', 'aria-selected': String(r.on) } : { role: r.on === undefined ? 'menuitem' : 'menuitemradio', 'aria-checked': r.on === undefined ? null : String(r.on) }), tabindex: -1, 'data-do': 'choose', 'data-n': i }),
      menu.models ? icon(S.head.agent === 'codex' ? 'codex' : 'claude') : null, h('div', null, r.name, r.on && menu.models ? icon('check', 'check') : null, r.about ? h('small', null, r.about) : null), r.on && !menu.models ? icon('check', 'check') : null)));
    const none = menu.rows.length && !rows.length ? h('p.none', null, 'No model with that name') : null;
    const part = c ? c.used / c.max : 0, context = c ? h('div.context', null, h('span', null, 'Context'), h(part >= .9 ? 'div.track.full' : part >= .8 ? 'div.track.high' : 'div.track', null, h('i', { style: `width:${Math.min(100, part * 100).toFixed(1)}%` })), h('span', null, `${short(c.used)} / ${short(c.max)}`)) : null;
    if (find && find.parentNode !== menuBox) menuBox.prepend(find);
    const rest = [list, none, context].filter(Boolean), from = find ? 1 : 0;
    rest.forEach((n, i) => { const had = menuBox.childNodes[from + i]; if (had) grow(had, n); else menuBox.append(n); });
    while (menuBox.childNodes.length > from + rest.length) menuBox.lastChild.remove();
    const at = menuBox.querySelector('.at');
    // The focus stays in the search or on the box: this says which row the keys are on.
    points(menuBox.querySelector('input') || menuBox, at);
    if (at) at.scrollIntoView({ block: 'nearest' });
  }
  const points = (e, row) => { if (row) e.setAttribute('aria-activedescendant', row.id); else e.removeAttribute('aria-activedescendant'); };
  const answerIf = (yes, set) => (yes ? answer(set) : set);
  const short = (n) => (n >= 1e6 ? `${+(n / 1e6).toFixed(1)}M` : n >= 1000 ? `${Math.round(n / 1000)}k` : String(n));
  function choose(n) {
    const r = shown()[n];
    if (!r || (menu.answers && held())) return;
    const act = menu.pick;
    closeMenu(false);
    act(r.id);
    field.focus();
  }

  // ---- The scroll ----

  const room = () => log.scrollHeight - log.scrollTop - log.clientHeight;
  // No jump while text is being marked.
  const marking = () => { const s = getSelection(); return s && !s.isCollapsed && s.anchorNode && log.contains(s.anchorNode); };
  function follow() {
    if (S.stick && !marking()) log.scrollTop = log.scrollHeight;
    const b = $('down'), away = (!S.stick || marking()) && room() > 60;
    if (b.hidden === away) { b.hidden = !away; fill(b, away ? [icon('chevron-down'), document.createTextNode('Scroll to end')] : []); }
  }
  let seen = 0;
  log.addEventListener('scroll', () => {
    const top = log.scrollTop;
    // Going up lets go at once, also by a little; only the way down to the end takes hold again.
    if (room() < 2 || (top > seen && room() < 24)) S.stick = true; else if (top < seen - 1) { S.stick = false; S.back = false; }
    seen = top;
    if (top < 400 && !S.stick) older();
    follow();
  }, { passive: true });
  function older() {
    if (!S.head.older || S.asked) return;
    S.asked = true;
    post('older');
  }
  new ResizeObserver(() => {
    root.style.setProperty('--dock', `${$('dock').offsetHeight}px`);
    follow();
  }).observe($('dock'));
  new ResizeObserver(follow).observe($('column'));
  new ResizeObserver(() => { fit(); follow(); }).observe(document.body);

  // ---- From the app ----

  let dirty = new Set(), frame = 0;
  function later(n) {
    dirty.add(n);
    if (!frame) frame = requestAnimationFrame(flush);
  }
  function flush() {
    cancelAnimationFrame(frame);
    frame = 0;
    const all = dirty;
    dirty = new Set();
    for (const n of all) if (S.items.has(n)) drawItem(n);
    follow();
  }

  const HEAD = Object.keys(EMPTY);
  function onChat(m) {
    if (m.all || m.chat !== S.id) {
      if (!m.all) return;
      // The app has the old chat's message before the new one takes the field.
      draft();
      if (S.id) {
        S.ui.top = S.stick ? null : S.goal || spot();
        S.ui.words = S.target && S.target.kind !== 'questions' && field.value ? [S.target.id, field.value] : S.ui.words;
        S.ui.text = message();
        kept.delete(S.id); kept.set(S.id, S.ui); if (kept.size > 50) kept.delete(kept.keys().next().value);
      }
      const same = m.chat === S.id, old = S, early = S.id ? '' : field.value;
      closeMenu(false);
      clearTimeout(settling);
      S = fresh(m.chat);
      if (same) { S.files = old.files; S.drafted = old.drafted; S.filled = old.filled; if (old.target) { field.value = old.stash; lastKey = -1e9; } } else setField(early);
      list.textContent = '';
      dirty.clear();
      plans.clear();
      S.stick = S.ui.top === null;
      S.goal = S.ui.top;
      seen = 0;
    }
    const was = S.head, head = {};
    for (const k of HEAD) head[k] = m[k] ?? EMPTY[k];
    S.head = head;
    S.base = head.since === null ? null : now() - head.since;
    const first = [...S.items.keys()].reduce((a, b) => Math.min(a, b), Infinity), anchor = head.from < first && S.items.get(first), y = anchor && anchor.el.getBoundingClientRect().top;
    for (const n of [...S.items.keys()]) if (n >= head.len || n < head.from) { S.items.get(n).el.remove(); S.items.delete(n); }
    const set = (m.set || []).filter(([n]) => n >= head.from && n < head.len).sort((a, b) => b[0] - a[0]);
    // An answer can come in above a message that waits: that message is not a new one.
    const mine = new Set([...S.items.values()].map((i) => i.item.id));
    let sent = false;
    for (const [n, item] of set) {
      let it = S.items.get(n);
      if (it && it.item.k !== item.k) { it.el.remove(); it = null; }
      if (!it) {
        it = { el: h('div.item'), parts: [] };
        let next = n + 1;
        while (next < head.len && !S.items.has(next)) next++;
        list.insertBefore(it.el, S.items.has(next) ? S.items.get(next).el : null);
        if (item.k === 'me' && !mine.has(item.id) && !m.all && head.from >= was.from) sent = true;
      }
      // The work does not fold away under somebody who reads or marks it.
      if (item.k === 'me' && !item.unsent) untake(item.id);
      if (item.k === 'note' && !m.all && !it.item && n >= was.len) say(Md.short(item.text));
      if (it.item && it.item.k === 'ai' && it.item.end === null && item.end !== null && ((!S.stick && !S.back) || marking())) S.ui.open.add('f' + n);
      it.item = item;
      S.items.set(n, it);
      dirty.add(n);
    }
    // The one that was last may have to fold, and the live one shows the time.
    for (const n of [was.len - 1, head.len - 1, liveAt()]) if (S.items.has(n)) dirty.add(n);
    if (sent) S.stick = true;
    if (head.from < was.from || !head.older) S.asked = false;

    // The one that has the field goes when the field does (`settle`).
    for (const id of S.ui.quiz.keys()) if (!askOf(id) && !(S.target && S.target.id === id)) S.ui.quiz.delete(id);
    const ids = (x) => x.asks.map((a) => a.id).join('\n');
    if (ids(was) !== ids(head)) {
      hold(HOLD);
      if (was.asks.some((a) => a.id !== S.done && !askOf(a.id))) {
        S.lost = now();
        // Its button may become another one in the same place: the keys must not be on that.
        const on = document.activeElement;
        if (on && on.closest('[data-ask], .pill')) field.focus();
      }
      if (menu && menu.answers) { closeMenu(false); field.focus(); }
      // One is answered: who was at the end follows it again.
      if (S.back && head.asks.length < was.asks.length) { S.stick = true; S.back = false; }
      // What stands there keeps its place when one more question comes under it.
      if (was.asks.length && head.asks.length > was.asks.length && was.asks.every((a, i) => a.id === head.asks[i].id)) { S.back = S.back || S.stick; S.stick = false; }
      else if (head.asks.length && !was.asks.length) say(`${agentName()} needs you: ${head.asks[0].title || (head.asks[0].kind === 'plan' ? 'a plan' : 'a question')}`);
    } else if (was.state !== head.state && !m.all) {
      if (head.state === 'idle') say(`${agentName()} is done`);
      if (head.state === 'working' && was.state === 'idle') say(`${agentName()} is working`);
      if (head.state === 'failed') say(`${agentName()} cannot go on`);
    }
    if (was.mode !== head.mode && !m.all && document.activeElement === field) { const on = head.modes.find((x) => x.id === head.mode); if (on) say(on.name); }
    settle();
    strays();
    drawHead();
    drawAnswers();
    if (menu && !menu.answers) {
      // Another list under an open menu: the keys stay on their row.
      const had = shown()[menu.at];
      menu.rows = menu.now();
      menu.at = Math.max(0, shown().findIndex((r) => (had ? r.id === had.id : r.on)));
      drawMenu();
    }
    flush();
    if (anchor && anchor.el.isConnected && !S.stick) log.scrollTop += anchor.el.getBoundingClientRect().top - y;
    seek();
  }
  // The item at the top of what is read, and how far from the top it stands. Not a number of pixels from the chat's start:
  // what was not drawn yet has only a guessed height.
  function spot() {
    const top = log.getBoundingClientRect().top;
    for (const [n, { el }] of [...S.items].sort((a, b) => a[0] - b[0])) { const b = el.getBoundingClientRect(); if (b.bottom > top) return [n, b.top - top]; }
    return null;
  }
  // Goes to where the reader was. The items on the way get their real height only when they are drawn, so it takes a few
  // frames; and what was older than the page has now is asked for.
  function seek(times = 8) {
    if (!S.goal) return;
    const [n, y] = S.goal, it = S.items.get(n), mine = S;
    if (!it) { if (n < S.head.from && S.head.older) older(); else S.goal = null; return; }
    log.scrollTop += it.el.getBoundingClientRect().top - log.getBoundingClientRect().top - y;
    if (times) requestAnimationFrame(() => { if (S === mine) seek(times - 1); }); else S.goal = null;
  }
  for (const t of ['wheel', 'pointerdown', 'keydown']) window.addEventListener(t, () => { S.goal = null; }, { passive: true, capture: true });
  const say = (text) => { $('said').textContent = text; };
  // The part that a message is about. One that is not there yet comes at the end.
  function partOf({ item, part }, make) {
    const it = S.items.get(item), parts = it && it.item.k === 'ai' && it.item.end === null && it.item.parts;
    if (!parts) return null;
    if (part === parts.length) parts.push(make());
    return parts[part];
  }

  const IN = {
    theme(m) {
      root.className = m.dark ? 'dark' : 'light';
      const t = m.tokens || {};
      for (const k of ['accent', 'onAccent']) if (typeof t[k] === 'string' && CSS.supports('color', t[k])) root.style.setProperty(`--${k}`, t[k]);
      if (m.font_px > 0) root.style.fontSize = `${Math.min(40, Math.max(8, m.font_px)) * 16 / 14}px`;
      fit();
    },
    chat: onChat,
    append(m) {
      const p = partOf(m, () => ({ p: 'text', text: '' }));
      if (!p || p.p !== 'text') return;
      p.text += m.text;
      later(m.item);
    },
    steps(m) {
      const p = partOf(m, () => ({ p: 'steps', steps: [] }));
      if (!p || p.p !== 'steps') return;
      for (const [n, s] of m.set) if (n <= p.steps.length) p.steps[n] = s;
      later(m.item);
    },
    // Once for each time the page changes to a chat. What was typed before it came stands behind it, as if it had come in
    // time; after that the page's own text is the newer one.
    draft(m) {
      S.files = m.files || [];
      if (!S.filled) {
        S.filled = true;
        S.drafted = m.text || '';
        // The app's draft may be older than what the page said just before it left this chat, or the start of one that was
        // too long to send: the page's own text is the newer one then.
        const { text, old } = S.ui, stale = old.some(([t, at]) => t === S.drafted && now() - at < 1000);
        const had = stale || (S.drafted && text.length > MESSAGE && text.startsWith(S.drafted)) ? text : S.drafted;
        put(had + message());
        strays();
        S.late.splice(0).forEach(untake);
        draftSoon();
      }
      drawDock();
    },
    unsent(m) {
      const all = m.all.filter((u) => u.text);
      if (!all.length || message()) return;
      S.ui.back = all.map((u) => [u.id, u.text]);
      put(backText());
      draftSoon();
      drawDock();
    },
    insert(m) {
      // The question takes no words, nor does one that is gone and still in the field: they are for the message that was put away.
      const gone = S.target && S.target.kind === 'questions' && !askOf(S.target.id);
      if (field.readOnly || gone) { S.stash += m.text; draftSoon(); return; }
      const { selectionStart: a, selectionEnd: b, value: v } = field;
      field.value = v.slice(0, a) + m.text + v.slice(b);
      field.setSelectionRange(a + m.text.length, a + m.text.length);
      typed();
    },
    // An editing key the window got in the page's place, done as the browser does it in the field.
    edit(m) {
      if (field.readOnly) return;
      field.focus();
      const sel = getSelection(), word = m.word === true;
      const go = (dir, by, n = 1) => { for (let i = 0; i < n; i++) sel.modify(m.shift === true ? 'extend' : 'move', dir, by); };
      const cut = (dir) => {
        if (field.selectionStart === field.selectionEnd) sel.modify('extend', dir, word ? 'word' : 'character');
        field.setRangeText('', field.selectionStart, field.selectionEnd, 'end');
      };
      switch (m.key) {
        case 'Backspace': cut('backward'); break;
        case 'Delete': cut('forward'); break;
        case 'ArrowLeft': go('backward', word ? 'word' : 'character'); break;
        case 'ArrowRight': go('forward', word ? 'word' : 'character'); break;
        case 'Home': go('backward', word ? 'documentboundary' : 'lineboundary'); break;
        case 'End': go('forward', word ? 'documentboundary' : 'lineboundary'); break;
        case 'ArrowUp': go('backward', 'line'); break;
        case 'ArrowDown': go('forward', 'line'); break;
        case 'PageUp': go('backward', 'line', 8); break;
        case 'PageDown': go('forward', 'line', 8); break;
        case 'SelectAll': field.select(); break;
        default: return;
      }
      typed();
    },
    files(m) { S.files = m.files || []; drawDock(); },
    focus() { if (!menu) field.focus(); },
    hold(m) { hold(Math.min(5000, Math.max(0, m.ms || 0))); drawAnswers(); },
    copied(m) {
      const b = copying;
      copying = null;
      if (!b || !b.isConnected) return;
      b.replaceChildren(icon(m.ok ? 'check' : 'x'));
      b.dataset.tip = m.ok ? 'Copied' : 'That did not work';
      say(b.dataset.tip);
      setTimeout(() => { b.replaceChildren(icon('copy')); b.dataset.tip = b.getAttribute('aria-label'); }, 1500);
    },
  };
  function hear(m) {
    if (!m || typeof m !== 'object' || !Object.hasOwn(IN, m.t)) return;
    if (m.t !== 'theme' && m.t !== 'chat' && m.chat !== S.id) return;
    IN[m.t](m);
  }

  // ---- What is typed ----

  const join = (a, b) => [a, b].filter((t) => t.trim()).join('\n\n');
  // The person's message: in the field, or put away while a question has it.
  const message = () => (S.target ? S.stash : field.value);
  function put(text) { if (S.target) S.stash = text; else setField(text); }
  // The messages that were not sent and stand in the field again.
  const backText = () => S.ui.back.map(([, text]) => text).join('\n\n');
  // The agent took one after all: it goes out of the field, if nobody changed what stands there.
  function untake(id) {
    const { back } = S.ui;
    if (!back.some(([i]) => i === id)) return;
    // Its text is still on its way, with the draft.
    if (!S.filled && !message()) { S.late.push(id); return; }
    const as = message() === backText();
    S.ui.back = back.filter(([i]) => i !== id);
    if (as) { put(backText()); draftSoon(); } else S.ui.back = [];
  }
  // Words for a card that went while the page drew this chat anew, or another one: a part of the message, as in `settle`.
  function strays() {
    const { words } = S.ui;
    if (!S.filled || !words || S.head.asks.some((a) => a.id === words[0])) return;
    S.ui.words = null;
    put(join(message(), words[1]));
    draftSoon();
  }
  // What the app may still have as the draft, and since when it is not so any more.
  function outdated() { S.ui.old = [...S.ui.old.filter(([, at]) => now() - at < 1000), [S.drafted, now()]]; }
  let drafting = 0, drafted = -1e9;
  function draft() {
    clearTimeout(drafting);
    drafting = 0;
    const text = message();
    // Half a letter at the cut would make the whole message unreadable.
    if (text === S.drafted || !post('draft', { text: text.slice(0, MESSAGE).replace(/[\ud800-\udbff]$/, '') })) return;
    drafted = now();
    outdated();
    S.drafted = text;
  }
  function draftSoon() { if (!drafting && message() !== S.drafted) drafting = setTimeout(draft, Math.max(0, 300 - (now() - drafted))); }
  // What was just typed must be with the app before it shows something else.
  function draftNow() { if (drafting) draft(); }
  window.addEventListener('blur', draftNow);
  function typed() {
    lastKey = now();
    if (S.target && S.target.kind === 'questions') { const q = quiz(S.target); q.text[q.at] = field.value; } else draftSoon();
    fit();
    drawDock();
  }
  field.addEventListener('input', typed);

  function send() {
    const text = field.value.trim(), a = S.target;
    // The question is gone, and this was for it.
    if (a ? !askOf(a.id) : now() - S.lost < HOLD) return;
    if (a && a.kind === 'questions') return go(a, 1);
    if (a) {
      if (!text || held() || text.length > WORDS) return;
      if (!post('reply', { id: a.id, how: 'deny', words: text })) return;
      S.done = a.id;
      setField('');
      hold(HOLD);
      return drawAnswers();
    }
    if ((!text && !S.files.length) || field.value.length > MESSAGE) return;
    if (!post('say', { text, files: S.files.map((f) => f.id) })) return;
    clearTimeout(drafting);
    drafting = 0;
    setField('');
    S.files = [];
    outdated();
    S.drafted = '';
    S.ui.back = [];
    S.stick = true;
    drawDock();
    follow();
  }

  // ---- Clicks ----

  let copying = null;
  function copy(text, b) {
    if (!text) return;
    copying = b;
    if (!post('copy', { text })) IN.copied({ ok: false });
  }
  const askOf = (id) => S.head.asks.find((a) => a.id === id);
  // The question goes with its turn, and the person did that: the field is for the message at once.
  function stop() { post('stop'); if (S.target) S.done = S.target.id; }
  function reply(id, set) {
    if (held() || !askOf(id)) return;
    post('reply', { id, ...set });
    S.done = id;
    hold(HOLD);
    drawAnswers();
    // The card goes now. The next thing that is typed is for the field.
    field.focus();
  }
  const row = (r) => `| ${[...r.children].map((c) => c.textContent.replace(/\|/g, '\\|')).join(' | ')} |`;
  const DO = {
    fold(b) {
      const { open, shut } = S.ui, k = b.dataset.key, was = b.getAttribute('aria-expanded') === 'true';
      if (was) { open.delete(k); shut.add(k); } else { open.add(k); shut.delete(k); }
      // What the reader opens stays under the pointer.
      if (log.contains(b)) S.stick = false;
      const i = b.closest('.item');
      if (i) for (const [n, it] of S.items) { if (it.el === i) drawItem(n); } else drawAnswers();
      if (room() < 24) S.stick = true;
      follow();
    },
    shut(b) { const k = b.dataset.key; if (!S.ui.shut.delete(k)) S.ui.shut.add(k); drawDock(); },
    down() { S.stick = true; getSelection().removeAllRanges(); follow(); field.focus(); },
    older,
    changes: () => post('changes'),
    link: (b) => post('link', { url: b.dataset.url }),
    open: (b) => post('open', { path: b.dataset.path, line: b.dataset.line ? Number(b.dataset.line) : null }),
    wrap(b) { const on = b.closest('.code').classList.toggle('long'); b.setAttribute('aria-pressed', String(!on)); },
    'copy-code': (b) => { const c = b.closest('.code').querySelector('pre code'); copy(c.dataset.all || c.textContent, b); },
    'copy-table'(b) { const [head, ...rows] = b.closest('.table').querySelectorAll('tr'); copy([row(head), `|${' --- |'.repeat(head.children.length)}`, ...rows.map(row)].join('\n'), b); },
    'copy-item'(b) { const { item } = S.items.get(Number(b.dataset.n)); copy(item.k === 'me' ? item.text : said(item), b); },
    'copy-plan': (b) => copy((askOf(b.dataset.id) || {}).plan, b),
    allow: (b) => reply(b.dataset.id, { how: 'allow', ...(b.dataset.mode ? { mode: b.dataset.mode } : {}) }),
    deny: (b) => reply(b.dataset.id, { how: 'deny' }),
    more(b) {
      const a = askOf(b.dataset.id);
      openMenu({ key: 'more' + a.id, name: 'More ways to approve', answers: true, rows: () => [{ id: 'chat', name: 'Always allow this session', about: a.for_chat.join('\n') }], pick: () => reply(a.id, { how: 'chat' }) }, b);
    },
    modes(b) {
      const a = askOf(b.dataset.id);
      openMenu({ key: 'modes' + a.id, name: 'Implement in a mode', answers: true, rows: () => a.modes.map((m) => ({ id: m.id, name: m.name })), pick: (mode) => reply(a.id, { how: 'allow', mode }) }, b);
    },
    pick: (b) => pick(S.head.asks[0], Number(b.dataset.n)),
    next: () => go(S.head.asks[0], 1),
    back: () => go(S.head.asks[0], -1),
    stop,
    send,
    files: () => post('pick_files'),
    drop: (b) => post('drop_file', { id: b.dataset.id }),
    slash: (b) => useSlash(Number(b.dataset.n)),
    'modes-menu': (b) => openMenu({ key: 'mode', name: 'Mode', left: true, rows: () => S.head.modes.map((m) => ({ ...m, on: m.id === S.head.mode })), pick: (id) => { if (id !== S.head.mode) post('mode', { id }); } }, b),
    models: (b) => { if (!S.head.commands.length && S.head.offers === 'none') post('commands'); openMenu({ key: 'model', name: 'Model', models: true, rows: () => S.head.models.length > 1 ? S.head.models.map((m) => ({ ...m, on: m.id === S.head.model })) : [], pick: (id) => { if (id !== S.head.model) post('model', { id }); } }, b); },
    choose: (b) => choose(Number(b.dataset.n)),
    terminal: () => { draftNow(); if (S.head.switch === 'ready') post('side', { to: 'terminal' }); },
    'stop-go': () => { draftNow(); post('side', { to: 'terminal', stop: true }); },
    stay: () => post('side', { to: 'terminal', cancel: true }),
  };
  document.addEventListener('click', (e) => {
    const b = e.target.closest('[data-do]');
    if (menu && !menuBox.contains(e.target)) { const own = b && b === menu.from; closeMenu(false); if (own) return; }
    if (!b || b.getAttribute('aria-disabled') === 'true') {
      if (!b && e.target.closest('#box') && !e.target.closest('button')) field.focus();
      return;
    }
    // The end of a selection over a link or a row is no click on it.
    if (e.detail && marking() && getSelection().containsNode(b, true)) return;
    DO[b.dataset.do](b);
  });
  // A press on a button takes no focus from the field.
  // One on a button that still waits must not leave the focus there: the next Enter would say yes.
  document.addEventListener('mousedown', (e) => { if (e.target.closest('#dock button, [aria-disabled=true]')) e.preventDefault(); });
  $('box').addEventListener('submit', (e) => e.preventDefault());
  menuBox.addEventListener('input', (e) => { menu.query = e.target.value; menu.at = 0; drawMenu(); });
  menuBox.addEventListener('mousemove', (e) => {
    const b = e.target.closest('[data-do=choose]');
    if (b && Number(b.dataset.n) !== menu.at) { menu.at = Number(b.dataset.n); drawMenu(); }
  });
  for (const t of ['dragover', 'drop']) document.addEventListener(t, (e) => e.preventDefault());
  document.addEventListener('contextmenu', (e) => { if (!e.target.closest('textarea, input') && getSelection().isCollapsed) e.preventDefault(); });

  // ---- Keys ----

  const EDIT = new Set(['KeyA', 'KeyC', 'KeyV', 'KeyX', 'KeyZ', 'KeyY', 'Backspace', 'Delete', 'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Home', 'End', 'Insert', 'Enter', 'Space']);
  function step(e, n, at, move, take) {
    const by = { ArrowDown: 1, ArrowUp: -1 }[e.key];
    if (by) move((at + by + n) % Math.max(1, n)); else if (e.key === 'Enter' || (e.key === 'Tab' && !e.shiftKey)) take(at); else return false;
    e.preventDefault();
    return true;
  }
  // The next mode, as in the terminal. A key alone never turns every question off: that mode is picked in the menu.
  function nextMode() {
    const all = S.head.modes.filter((m) => m.id !== 'bypassPermissions'), m = all[(all.findIndex((m) => m.id === S.head.mode) + 1) % all.length];
    // Not known yet: a next one could ask for less than the person's own settings do.
    if (!S.head.mode || !m || m.id === S.head.mode) return;
    post('mode', { id: m.id });
  }
  document.addEventListener('keydown', (e) => {
    if (e.isComposing || e.keyCode === 229) return;
    const { key } = e, altgr = e.getModifierState('AltGraph'), typing = key.length === 1 && ((!e.ctrlKey && !e.altKey && !e.metaKey) || altgr || (mac && e.altKey && !e.ctrlKey && !e.metaKey));
    if (key === 'Escape') {
      e.preventDefault();
      if (menu) return closeMenu();
      if (S.slash) { S.closed = field.value; return drawDock(); }
      if (e.repeat) return;
      if (busy()) stop();
      return;
    }
    if (menu) {
      if (step(e, shown().length, menu.at, (at) => { menu.at = at; drawMenu(); }, choose)) return;
      if (typing || EDIT.has(e.code)) return;
      if (key === 'Tab') return e.preventDefault();
    }
    const alt = e.altKey && !e.ctrlKey && !e.metaKey && !altgr, digit = alt && /^Digit([1-9])$/.exec(e.code), a = S.head.asks[0];
    if (digit && a && a.kind === 'questions' && !S.ui.shut.has('q' + a.id)) { e.preventDefault(); if (!e.repeat) pick(a, Number(digit[1]) - 1); return; }
    if (e.target === field && !e.ctrlKey && !e.altKey && !e.metaKey && !/^F\d+$/.test(key)) {
      // A command that is typed in full is sent.
      const full = key === 'Enter' && S.slash && S.slash.all.length && field.value === `/${S.slash.all[S.slash.at].name}`;
      if (S.slash && S.slash.all.length && !e.shiftKey && !full && step(e, S.slash.all.length, S.slash.at, (at) => { S.slash.at = at; drawDock(); const on = document.querySelector('#slash [aria-selected=true]'); if (on) on.scrollIntoView({ block: 'nearest' }); }, useSlash)) return;
      if (key === 'Tab' && e.shiftKey && S.head.modes.length > 1) { e.preventDefault(); if (!e.repeat) nextMode(); return; }
      if (key === 'Enter' && !e.shiftKey) { e.preventDefault(); if (!e.repeat) send(); return; }
      if (key === 'PageUp' || key === 'PageDown') { e.preventDefault(); log.scrollBy({ top: (key === 'PageUp' ? -.9 : .9) * log.clientHeight }); }
      return;
    }
    const link = e.target.closest && e.target.closest('a[data-do]');
    if (link && key === 'Enter') { e.preventDefault(); return DO[link.dataset.do](link); }
    if (typing) { if (key !== ' ' || !e.target.closest('button, a, [tabindex="0"]')) if (!e.target.closest('textarea, input')) field.focus(); return; }
    if (/^F\d+$/.test(key) || ((e.ctrlKey || e.metaKey || (alt && !mac)) && key.length > 0 && !['Control', 'Alt', 'Shift', 'Meta', 'AltGraph'].includes(key))) {
      if ((e.ctrlKey !== e.metaKey) && !e.altKey && EDIT.has(e.code) && !(e.shiftKey && /^Key[AXY]$/.test(e.code))) {
        // As in a terminal. The engine has another use for these keys.
        if (e.shiftKey && e.code === 'KeyC') { e.preventDefault(); document.execCommand('copy'); return; }
        // Text that is marked in the log can be copied; for the rest the field is the place.
        if (e.code === 'KeyV' && !e.target.closest('textarea, input')) field.focus();
        return;
      }
      if (alt && ['ArrowLeft', 'ArrowRight', 'Backspace'].includes(e.code) && mac) return;
      e.preventDefault();
      draftNow();
      post('key', { code: e.code, mods: [e.ctrlKey && 'ctrl', e.altKey && 'alt', e.shiftKey && 'shift', e.metaKey && 'meta'].filter(Boolean) });
    }
  });
  document.addEventListener('paste', (e) => {
    if (e.target.closest && e.target.closest('#menu')) return;
    const text = e.clipboardData ? e.clipboardData.getData('text/plain') : '';
    if (!text) { e.preventDefault(); if (!field.readOnly) post('paste'); return; }
    if (e.target !== field) { e.preventDefault(); field.focus(); if (!field.readOnly) IN.insert({ text }); }
  });

  // ---- Tooltips, on buttons with only a picture ----

  const tip = $('tip');
  let tipping = 0;
  function untip() { clearTimeout(tipping); tip.hidden = true; }
  function tipFor(e, wait) {
    const b = e.target.closest && e.target.closest('[data-tip]');
    untip();
    if (!b) return;
    tipping = setTimeout(() => {
      if (!b.isConnected || b.getAttribute('aria-expanded') === 'true' && b.getAttribute('aria-haspopup')) return;
      tip.textContent = b.dataset.tip;
      tip.hidden = false;
      const r = b.getBoundingClientRect(), t = tip.getBoundingClientRect();
      tip.style.left = `${Math.max(4, Math.min(innerWidth - t.width - 4, r.left + r.width / 2 - t.width / 2))}px`;
      tip.style.top = `${r.top - t.height - 6 > 4 ? r.top - t.height - 6 : r.bottom + 6}px`;
    }, wait);
  }
  document.addEventListener('pointerover', (e) => tipFor(e, 500));
  document.addEventListener('focusin', (e) => { if (e.target.matches(':focus-visible')) tipFor(e, 0); });
  for (const t of ['pointerdown', 'focusout', 'keydown']) document.addEventListener(t, untip);
  log.addEventListener('scroll', untip, { passive: true });

  if (port) port.addEventListener('message', (e) => hear(typeof e.data === 'string' ? JSON.parse(e.data) : e.data));
  drawHead();
  drawDock();
  post('ready');
})();
