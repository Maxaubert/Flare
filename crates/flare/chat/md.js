'use strict';
// An answer's Markdown as nodes. `Md.parse(text)` gives blocks, `Md.draw(blocks, parent)` puts them in the page. The
// text only ever becomes text nodes: nothing here reads or writes HTML. Every loop goes forward once, so a hostile
// text (a megabyte in one line, thousands of open marks) costs no more than a plain one of its size.
const Md = (() => {
  const DEPTH = 6;
  // Marks that turn the direction of what follows: a name or an address could be made to look like another.
  const clean = (s) => s.replace(/[\u202a-\u202e\u2066-\u2069]/g, '');
  // A line longer than anybody reads is cut where it is shown (a copy has all of it): a megabyte of rare letters or
  // brackets in one line holds the page for many seconds.
  const LINE = 20000, LINES = 20000, CELLS = 20000;
  function short(s) {
    if (s.length <= LINE) return s;
    const all = s.split('\n'), some = all.length > LINES ? [...all.slice(0, LINES), '\u2026'] : all;
    return some.map((l) => (l.length > LINE ? `${l.slice(0, LINE)}\u2026` : l)).join('\n');
  }
  // More than anybody reads: it is shown as it came.
  const big = (s) => s.length > 400000 || (s.length > LINES && s.split('\n').length > LINES);
  const web = (u) => {
    try {
      const x = new URL(u);
      return (x.protocol === 'https:' || x.protocol === 'http:') && x.hostname ? x : null;
    } catch { return null; }
  };

  // ---- Text in a line ----

  // `find.x(from)`: the first place at or after `from` where the closer x stands. Asked with a growing `from`, it reads
  // the text once.
  function finder(s) {
    const at = new Map();
    const next = (key, from, search) => {
      let p = at.get(key);
      if (p === undefined || (p !== -1 && p < from)) at.set(key, p = search(from));
      return p;
    };
    const char = (c, from) => next(c, from, (f) => s.indexOf(c, f));
    const run = (c, n, from) => next(c + n, from, (f) => {
      for (let i = s.indexOf(c, f); i !== -1;) {
        let e = i + 1;
        while (s[e] === c) e++;
        const len = e - i;
        if (c === '`') { if (len === n) return i; } else if (i > 0 && !/\s/.test(s[i - 1]) && !(c === '_' && /\w/.test(s[e] || ''))) {
          if (len === n) return i;
          // "**bold *and more***": the last two of the three close the bold.
          if (len === 3 && n === 2) return i + 1;
          if (len === 3 && n === 1) return i;
        }
        i = s.indexOf(c, e);
      }
      return -1;
    });
    return { char, run };
  }

  // The address in `](address "title")` from `i`: [address, the place after the bracket].
  function address(s, i) {
    while (s[i] === ' ') i++;
    const from = s[i] === '<' ? ++i : i;
    let deep = 0;
    for (; i < s.length && i - from < 4000; i++) {
      const c = s[i];
      if (c === '(') deep++;
      else if (c === ')') { if (!deep) return [s.slice(from, i), i + 1]; deep--; } else if (c === '>' || c === ' ') {
        const url = s.slice(from, i), rest = /^>?(?: +"[^"\n]{0,500}")? *\)/.exec(s.slice(i, i + 510));
        return rest ? [url, i + rest[0].length] : null;
      } else if (c === '[' || c === '<' || c === '\n') return null;
    }
    return null;
  }

  // `src/a.ts:12` as a file and its line. A server's `localhost:3000` is none.
  function file(s) {
    if (s.length > 1000) return null;
    const m = /^(.*[^:/\\\s]):(\d{1,7})(?:[-:]\d{1,7})?$/.exec(s);
    if (!m || s.includes('://') || /^[\d.]+$/.test(m[1]) || /^\s|["<>|?*\n]/.test(m[1])) return null;
    const name = m[1].split(/[\\/]/).pop();
    if (!/\.\w{1,12}$/.test(name) && !/[\\/]/.test(m[1])) return null;
    if (!/[\\/]/.test(m[1]) && /\.(?:com|org|net|io|dev|local|localhost|app|no)$/i.test(name)) return null;
    return { path: m[1], line: Number(m[2]) };
  }

  // The words of a drawn text, for a look at what a reader sees.
  const words = (list) => list.map((n) => n.v ?? (n.c ? words(n.c) : '')).join('');
  // The site that the name of a link says it goes to, or null. What does not show in it hides nothing.
  function says(name) {
    if (name.length > 4000) return '';
    const s = name.replace(/[\p{C}\p{M}\u115f\u1160\u3164\uffa0]/gu, '').replace(/^[^\p{L}\p{N}]+|[^\p{L}\p{N}/]{1,50}$/gu, '');
    // What stands before an @ is a user's name only while no / \ ? or # came: a reader sees "good.com?@bad.com" as good.com.
    const m = /^(?:[a-z]+:\/\/)?(?:[^\s/\\?#@]*@)?([\p{L}\p{N}_-]+(?:[.\u3002\uff0e][\p{L}\p{N}_-]+)+)(?:[/\\:?#]\S*)?$/iu.exec(s) || /https?:\/\/(?:[^\s/\\?#@]*@)?([^\s/\\:?#]+)/i.exec(s);
    // "3.5" and "v2.0.1" are versions.
    if (!m || /^v?\d+(?:\.\d+){1,2}$/i.test(m[1])) return null;
    const u = web(`https://${m[1]}`);
    return u ? u.hostname : m[1].toLowerCase();
  }
  // Without the marks at its end that end the sentence. The bracket that closes the sentence is not the address's.
  function ended(u) {
    let e = u.length, open = 0;
    for (const c of u) if (c === '(') open++; else if (c === ')') open--;
    for (; e; e--) {
      const c = u[e - 1];
      if (c === ')' && open < 0) open++; else if (!'.,;:!?*_~]'.includes(c)) break;
    }
    return u.slice(0, e);
  }

  const STOP = /[`*_~[!\\h\u27e6]/g, PLAIN = /https?:\/\/[^\s<>"'`\u27e6\u27e7]+/y;
  // `bare`: the name of a link, which has no link of its own in it.
  function inline(src, depth = 0, bare = false) {
    const s = depth ? src : short(src), out = [], find = finder(s);
    const text = (v) => {
      const l = out[out.length - 1];
      if (l && l.t === 'text') l.v += v; else if (v) out.push({ t: 'text', v });
    };
    if (depth > DEPTH) { text(s); return out; }
    const link = (u, label, image) => {
      // The name of a link may not hide where it goes: a name that is another address gets the real one beside it.
      let c = inline(label, DEPTH - 2, true);
      const name = words(c), site = says(name), own = (s) => s.replace(/^www\./, '');
      if (!name.replace(/[\p{C}\p{Z}]/gu, '')) c = [{ t: 'text', v: image ? 'Picture' : u.href }];
      const host = image || (site !== null && own(site) !== own(u.hostname)) ? u.host : '';
      out.push({ t: 'a', href: u.href, host, c });
    };
    let i = 0;
    while (i < s.length) {
      STOP.lastIndex = i;
      const m = STOP.exec(s);
      if (!m) break;
      text(s.slice(i, m.index));
      i = m.index;
      const c = s[i];
      let n = 1;
      if (c === 'h') {
        PLAIN.lastIndex = i;
        const hit = bare || /\w/.test(s[i - 1] || '') ? null : PLAIN.exec(s);
        if (hit) {
          const u = ended(hit[0]), to = web(u);
          if (to) { out.push({ t: 'a', href: to.href, host: '', c: [{ t: 'text', v: u }] }); i += u.length; continue; }
          n = hit[0].length;
        }
      } else if (c === '\\') {
        if (/[\\`*_{}[\]()#+\-.!~|>]/.test(s[i + 1] || '')) { text(s[i + 1]); i += 2; continue; }
      } else if (c === '\u27e6') {
        const e = find.char('\u27e7', i), v = e === -1 || e - i > 1100 ? '' : s.slice(i + 1, e).trim();
        if (v && !bare && !v.includes('\n')) { const f = file(v) || { path: v, line: null }; out.push({ t: 'file', ...f }); i = e + 1; continue; }
      } else if (c === '`') {
        while (s[i + n] === '`') n++;
        const e = find.run('`', n, i + n);
        if (e !== -1) {
          let v = s.slice(i + n, e).replace(/\n/g, ' ');
          if (v[0] === ' ' && v.endsWith(' ') && v.trim()) v = v.slice(1, -1);
          const f = bare ? null : file(v);
          out.push(f ? { t: 'file', ...f } : { t: 'code', v });
          i = e + n;
          continue;
        }
      } else if (c === '[' || (c === '!' && s[i + 1] === '[')) {
        const from = c === '!' ? i + 2 : i + 1, e = find.char(']', from), b = find.char('[', from);
        if (e !== -1 && s[e + 1] === '(' && (b === -1 || b > e)) {
          const a = address(s, e + 2), u = a && web(a[0]);
          if (u) { link(u, s.slice(from, e), c === '!'); i = a[1]; continue; }
          if (a) { text(s.slice(i, a[1])); i = a[1]; continue; }
        }
      } else if (c === '*' || c === '_' || c === '~') {
        while (s[i + n] === c) n++;
        const opens = !/\s/.test(s[i + n] || ' ') && !(c === '_' && /\w/.test(s[i - 1] || ''));
        const e = opens && n <= (c === '~' ? 2 : 3) ? find.run(c, n, i + n) : -1;
        if (e !== -1) {
          const inside = inline(s.slice(i + n, e), depth + 1, bare);
          if (c === '~') out.push({ t: 's', c: inside });
          else if (n === 3) out.push({ t: 'b', c: [{ t: 'i', c: inside }] });
          else out.push({ t: n === 2 ? 'b' : 'i', c: inside });
          i = e + n;
          continue;
        }
      }
      text(s.slice(i, i + n));
      i += n;
    }
    text(s.slice(i));
    return out;
  }

  // ---- Blocks ----

  const FENCE = /^ {0,3}(`{3,}|~{3,})\s*([\w+#.-]*)/, ITEM = /^(\s*)([-*+]|\d{1,9}[.)])(?:\s+(.*))?$/s, HEAD = /^ {0,3}(#{1,6})(?:[ \t]+(.*))?$/s;
  const rule = (l) => l.length < 500 && /^ {0,3}([-*_])(?:[ \t]*\1){2,}[ \t]*$/.test(l);
  const quote = (l) => /^ {0,3}>/.test(l);
  const split = (l) => {
    let t = l.trim();
    if (t.startsWith('|')) t = t.slice(1);
    if (t.endsWith('|') && !t.endsWith('\\|')) t = t.slice(0, -1);
    return t.split(/(?<!\\)\|/);
  };
  const marks = (l, next) => {
    if (next === undefined || next.length > 5000 || !l.includes('|') || !next.includes('-') || !/^[\s|:-]+$/.test(next)) return null;
    const m = split(next).map((c) => c.trim());
    return m.every((c) => /^:?-+:?$/.test(c)) && m.length <= 200 && m.length === split(l).length ? m : null;
  };
  const cells = (l) => split(l).map((c) => inline(c.trim().replace(/\\\|/g, '|')));

  // `at` of each block is the line it starts on.
  function parse(src, depth = 0) {
    const lines = (depth ? src : clean(src)).split('\n'), out = [];
    const special = (i) => {
      const l = lines[i];
      return FENCE.test(l) || HEAD.test(l) || rule(l) || ITEM.test(l) || quote(l) || marks(l, lines[i + 1]);
    };
    const pad = (l) => /^\s*/.exec(l)[0].length;
    let i = 0;
    while (i < lines.length) {
      const l = lines[i], at = i;
      let m;
      if (!l.trim()) { i++; continue; }
      if ((m = FENCE.exec(l))) {
        const body = [], c = m[1][0], least = m[1].length;
        const ends = (x) => { const t = x.trim(); return t.length >= least && pad(x) < 4 && t.length < 500 && [...t].every((y) => y === c); };
        // A block that is not closed yet (the answer is still being written) goes to the end.
        for (i++; i < lines.length && !ends(lines[i]); i++) body.push(lines[i]);
        i++;
        out.push({ t: 'code', lang: m[2], v: body.join('\n'), at });
      } else if ((m = HEAD.exec(l))) {
        out.push({ t: 'h', n: m[1].length, c: inline((m[2] || '').trim().replace(/(?:^|\s)#{1,20}$/, '')), at });
        i++;
      } else if (rule(l)) { out.push({ t: 'hr', at }); i++; } else if (quote(l) && depth < DEPTH) {
        const body = [];
        for (; i < lines.length && quote(lines[i]); i++) body.push(lines[i].replace(/^ {0,3}> ?/, ''));
        out.push({ t: 'quote', c: parse(body.join('\n'), depth + 1), at });
      } else if ((m = ITEM.exec(l)) && depth < DEPTH) {
        const base = m[1].length, ordered = /\d/.test(m[2]), items = [];
        const same = (x) => { const n = x === undefined ? null : ITEM.exec(x); return n && n[1].length <= base + 1 && /\d/.test(n[2]) === ordered && !rule(x) ? n : null; };
        while (i < lines.length && (m = same(lines[i]))) {
          const inner = m[1].length + m[2].length + 1, task = /^\[([ xX])\]\s+/.exec(m[3] || '');
          const body = [task ? m[3].slice(task[0].length) : m[3] || ''];
          for (i++; i < lines.length; i++) {
            const n = lines[i];
            if (!n.trim()) {
              const after = lines[i + 1];
              if (after !== undefined && after.trim() && pad(after) >= inner) { body.push(''); continue; }
              break;
            }
            if (pad(n) > base + 1) body.push(n.slice(Math.min(pad(n), inner)));
            else if (special(i)) break;
            else body.push(n.trim());
          }
          items.push({ done: task ? task[1] !== ' ' : null, c: parse(body.join('\n'), depth + 1) });
          let j = i;
          while (j < lines.length && !lines[j].trim()) j++;
          if (same(lines[j])) i = j;
        }
        out.push({ t: ordered ? 'ol' : 'ul', from: ordered ? parseInt(ITEM.exec(l)[2], 10) : 1, items, at });
      } else if ((m = marks(l, lines[i + 1]))) {
        const side = m.map((c) => (c.endsWith(':') ? (c.startsWith(':') ? 'center' : 'right') : ''));
        const head = cells(l), rows = [];
        for (i += 2; i < lines.length && lines[i].includes('|') && lines[i].trim() && rows.length * head.length < CELLS; i++) rows.push(cells(lines[i]).slice(0, head.length));
        out.push({ t: 'table', head, rows, side, at });
      } else {
        const body = [l.trimStart()];
        for (i++; i < lines.length && lines[i].trim() && !special(i); i++) body.push(lines[i].trimStart());
        out.push({ t: 'p', c: inline(body.join('\n')), at });
      }
    }
    return out;
  }

  // ---- Nodes ----

  function el(tag, parent, cls) {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    parent.append(e);
    return e;
  }
  function act(e, what, name) {
    e.dataset.do = what;
    e.tabIndex = 0;
    e.setAttribute('role', 'link');
    if (name) e.setAttribute('aria-label', name);
  }
  function put(list, parent) {
    for (const n of list) {
      if (n.t === 'text') n.v.split('\n').forEach((v, k) => { if (k) el('br', parent); if (v) parent.append(v); });
      else if (n.t === 'code') el('code', parent).textContent = n.v;
      else if (n.t === 'file') {
        const a = el('a', parent, 'file'), name = n.path.split(/[\\/]/).filter(Boolean).pop() || n.path;
        act(a, 'open', n.line ? `${n.path}, line ${n.line}` : n.path);
        a.dataset.path = n.path;
        if (n.line) a.dataset.line = n.line;
        a.append(Md.icon('file'), n.line ? `${name} \u00b7 L${n.line}` : name);
      } else if (n.t === 'a') {
        const a = el('a', parent, 'link');
        act(a, 'link');
        a.dataset.url = n.href;
        put(n.c, a);
        if (n.host) el('span', a, 'host').textContent = ` (${n.host})`;
      } else put(n.c, el({ b: 'strong', i: 'em', s: 's' }[n.t], parent));
    }
  }
  // One node for each block.
  function draw(blocks, parent) {
    const line = (tag) => { const e = el(tag, parent); e.dir = 'auto'; return e; };
    for (const b of blocks) {
      if (b.t === 'p') put(b.c, line('p'));
      else if (b.t === 'h') put(b.c, line('h' + b.n));
      else if (b.t === 'hr') el('hr', parent);
      else if (b.t === 'quote') draw(b.c, el('blockquote', parent));
      else if (b.t === 'code') {
        const box = el('div', parent, 'code'), bar = el('div', box, 'bar');
        el('span', bar, 'lang').textContent = b.lang;
        const wrap = Md.button('wrap', 'wrap-text', 'Wrap lines');
        wrap.setAttribute('aria-pressed', 'true');
        bar.append(wrap, Md.button('copy-code', 'copy', 'Copy code'));
        const pre = el('pre', box);
        pre.tabIndex = 0;
        const c = el('code', pre), v = short(b.v);
        c.textContent = v;
        if (v !== b.v) c.dataset.all = b.v;
      } else if (b.t === 'table') {
        const box = el('div', parent, 'table'), t = el('table', el('div', box, 'wide')), h = el('tr', el('thead', t)), body = el('tbody', t);
        const cell = (tag, row, c, k) => { const e = el(tag, row, b.side[k]); e.dir = 'auto'; put(c, e); };
        b.head.forEach((c, k) => cell('th', h, c, k));
        for (const r of b.rows) { const tr = el('tr', body); r.forEach((c, k) => cell('td', tr, c, k)); }
        box.append(Md.button('copy-table', 'copy', 'Copy table'));
      } else {
        const l = el(b.t, parent);
        if (b.t === 'ol' && b.from !== 1) l.start = b.from;
        for (const it of b.items) {
          const li = el('li', l, it.done === null ? '' : 'task');
          li.dir = 'auto';
          if (it.done !== null) { const c = el('span', li, it.done ? 'tick on' : 'tick'); c.setAttribute('role', 'img'); c.setAttribute('aria-label', it.done ? 'Done' : 'Not done'); }
          // A line of its own in an item needs no paragraph's room around it.
          if (it.c.length && it.c[0].t === 'p') { put(it.c[0].c, li); draw(it.c.slice(1), li); } else draw(it.c, li);
        }
      }
    }
  }
  // chat.js gives the pictures and the buttons that have one.
  return { parse, inline, draw, file, clean, short, big, icon: null, button: null };
})();
if (typeof module !== 'undefined') module.exports = Md;
