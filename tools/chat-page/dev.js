'use strict';
// A fake app for the dev page: it has the message channel of the real one and answers as the app does. In the page's
// console: `app.tell({t: 'hold', ms: 900})`, `app.sent`.
const app = (() => {
  const q = new URLSearchParams(location.search), play = q.get('play') || 'done', hear = [];
  const S = { sent: [], id: 'tab-1', files: [], quiet: q.has('quiet') };
  S.tell = (m) => { if (m.t === 'chat') S.last = m; const data = structuredClone({ chat: S.id, ...m }); for (const f of hear) f({ data }); };
  S.show = (name) => { S.chat = CHATS.plays[name](); S.tell({ t: 'chat', all: true, ...S.chat }); };
  const files = [{ id: 'f1', name: 'chart.png', kind: 'image', bytes: 48211, thumb: '' }, { id: 'f2', name: 'tides-of-all-harbours.csv', kind: 'file', bytes: 1830211, thumb: '' }];
  const webview = {
    addEventListener: (t, f) => { if (t === 'message') hear.push(f); },
    postMessage: (text) => {
      const m = JSON.parse(text);
      S.sent.push(m);
      if (S.quiet) return;
      if (m.t === 'ready') {
        const accent = q.get('t') === 'light' ? 'rgb(217, 119, 42)' : 'rgb(254, 143, 52)';
        S.tell({ t: 'theme', dark: q.get('t') !== 'light', tokens: { accent, onAccent: 'rgb(11, 11, 15)' }, font_px: Number(q.get('px')) || 14 });
        S.show(play);
        S.tell({ t: 'draft', text: play === 'slash' ? '/co' : '', files: play === 'files' ? files : [] });
        S.tell({ t: 'focus' });
        if (play === 'menu') setTimeout(() => document.querySelector('.model').click(), 50);
        if (play === 'changes') setTimeout(() => { document.querySelector('.took-open').click(); document.querySelectorAll('.sum')[1].click(); document.querySelector('.step').click(); }, 50);
      } else if (m.t === 'copy') S.tell({ t: 'copied', ok: true });
      else if (m.t === 'drop_file') { S.files = files.filter((f) => f.id !== m.id); S.tell({ t: 'files', files: S.files }); }
    },
  };
  Object.defineProperty(window.chrome || (window.chrome = {}), 'webview', { value: webview, configurable: true });
  return S;
})();
