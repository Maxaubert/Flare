// A worker's and a service worker's own requests: `kind` is put before this file by the server.
const S = location.search.slice(1), P = location.port;
const tell = (l, t) => { if (kind === 'worker') postMessage([l, t]); };
for (const [k, h] of Object.entries({ name: 'localhost', v4: '127.0.0.1', v6: '[::1]' })) {
  for (const [scheme, port] of [['http', P], ['https', S]]) {
    const l = `${kind}-${scheme}-${k}`;
    fetch(`${scheme}://${h}:${port}/hit/${l}`).then(r => r.text()).then(t => tell(l, t), () => tell(l, 'error'));
  }
  for (const [scheme, port] of [['ws', P], ['wss', S]]) {
    const l = `${kind}-${scheme}-${k}`;
    const w = new WebSocket(`${scheme}://${h}:${port}/hit/${l}`);
    w.onmessage = m => tell(l, m.data);
    w.onerror = () => tell(l, 'error');
  }
}
