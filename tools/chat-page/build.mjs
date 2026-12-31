// Makes the chat's page as the app does (`flare_chat::page::document`), with the fake app in it: `node build.mjs
// <folder>` writes `chat.html` there. Open it with `?play=done&t=dark` (the names are in chats.js).
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const here = fileURLToPath(new URL('.', import.meta.url)), top = join(here, '../..');
const text = (...p) => readFileSync(join(top, ...p), 'utf8');

export function build(folder) {
  const page = (f) => text('crates/flare/chat', f), nonce = 'dev';
  const fill = {
    __NONCE__: nonce, __THEME__: 'dark', __STYLE__: 'font-size:16px',
    __FONT__: readFileSync(join(top, 'assets/inter/inter-chat.woff2')).toString('base64'),
    __CSS__: page('chat.css'), __JS__: `${page('md.js')}\n${page('chat.js')}`,
  };
  const fake = `<script nonce="${nonce}">\n${text('tools/chat-page/chats.js')}\n${text('tools/chat-page/dev.js')}\n</script>\n`;
  const html = page('index.html').split(/(__[A-Z]+__)/).map((p) => fill[p] ?? p).join('').replace('<div id="said"', () => `${fake}<div id="said"`);
  mkdirSync(folder, { recursive: true });
  const file = join(resolve(folder), 'chat.html');
  writeFileSync(file, html);
  return pathToFileURL(file).href;
}
if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) console.log(build(process.argv[2] || '.'));
