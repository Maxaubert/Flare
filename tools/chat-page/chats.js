'use strict';
// Recorded chats for the dev page: what the app sends for each state (docs/surfaces/chat-page.md).
const CHATS = (() => {
  const models = [['opus', 'Opus 5.6', 'For the hard work'], ['fable', 'Fable 5.2', ''], ['sonnet', 'Sonnet 5.6', ''], ['haiku', 'Haiku 5.5', 'Quick']].map(([id, name, about]) => ({ id, name, about }));
  const modes = [['default', 'Supervised', 'Ask before commands and file changes.'], ['acceptEdits', 'Auto-accept edits', 'Auto-approve edits, ask before other actions.'], ['auto', 'Auto', 'Approve routine actions, ask about others.'], ['bypassPermissions', 'Full access', 'Allow commands and edits without prompts.']].map(([id, name, about]) => ({ id, name, about }));
  const commands = [['compact', 'Make the history shorter', ''], ['context', 'Show what fills the context', ''], ['init', 'Write a file with what the project is', ''], ['review', 'Look at the changes', '[branch]']].map(([name, about, args]) => ({ name, about, args }));
  const head = {
    agent: 'claude', title: 'Smooth tide chart', folder: 'tidemark', state: 'idle', since: null, error: '', model: 'opus', model_name: 'Opus 5.6', models, mode: 'default', modes,
    context: { used: 62000, max: 200000 }, commands, asks: [], switch: 'ready', loading: false, older: false, from: 0, plan: null,
  };
  const step = (id, kind, title, input = [], more = {}) => ({ id, kind, title, input, cut: false, ok: true, diffs: [], ...more });
  const text = (t) => ({ p: 'text', text: t }), steps = (...s) => ({ p: 'steps', steps: s });
  const diff = {
    path: 'src/chart/scale.ts', add: 2, del: 1, more: false, lines: [
      [' ', 40, 40, 'export function useScale(data: Point[], last: Last) {'], ['-', 41, null, '  const next = data.length ? extent(data) : [0, 1];'],
      ['+', null, 41, '  const next = data.length ? extent(data) : last.current;'], ['+', null, 42, '  last.current = next;'], [' ', 42, 43, '  return scaleLinear().domain(next).nice();'], [' ', 43, 44, '}']],
  };
  const me = { k: 'me', id: 'm1', text: 'The tide chart jumps when I switch harbour. Find out why and fix it.', files: [], waits: false };
  const work = [
    text('I will read the chart code first, then watch what the scale does when the harbour changes.'),
    steps(step('1', 'run', 'Run git log', [['command', 'git log --oneline -5 src/chart']]), step('2', 'search', 'Search for useScale', [['pattern', 'useScale']]), step('3', 'run', 'Run pnpm test', [['command', 'pnpm test src/chart']])),
    text('Found it. The scale is reset to zero on every load, before the numbers arrive.'),
    steps(step('4', 'edit', 'Edit src/chart/scale.ts', [], { diffs: [diff] }), step('5', 'edit', 'Edit src/chart/TideChart.tsx', [], { diffs: [{ ...diff, path: 'src/chart/TideChart.tsx' }] })),
  ];
  const answer = `The chart no longer jumps. It drew once with no data, so the scale fell back to zero and then sprang up.

## What changed

- **Keep the last scale.** The old range stays until the new data is ready, in \`src/chart/scale.ts:41\`.
- **Move, do not jump.** The change takes 180 ms, and no time at all with \`prefers-reduced-motion\`.
- **Empty harbours.** A harbour with no data shows its name and no line.

| Check | Result |
|---|---|
| Unit tests | 31 passed |
| Typecheck | Clean |
| Bundle size | +0.4 kB |

To get the old way back for one chart, turn it off there:

\`\`\`tsx
export function HarbourPage({ harbour }: Props) {
  // The archive compares years, so it needs a fixed scale.
  return <TideChart harbour={harbour.id} keepScale={false} />;
}
\`\`\`

I also switched between all 14 harbours by hand. Want me to open a pull request?`;
  const live = (...more) => ({ k: 'ai', parts: [...work, ...more], end: null, error: '', took: null });
  const done = { k: 'ai', parts: [...work, text(answer)], end: 'done', error: '', took: 134000 };
  const permission = { id: 'p1', kind: 'permission', tool: 'Bash', title: 'Command approval', detail: [['command', 'node scripts/check-harbours.mjs --all --live']], for_chat: ['Commands that start with: node scripts/check-harbours.mjs'], words: true };
  const questions = {
    id: 'q1', kind: 'questions', questions: [{
      header: 'Empty harbour', text: 'What should the chart show for a harbour with no tide data?', many: false, free: true, secret: false,
      options: [['Name only', 'Keep the frame and the harbour name, and draw no line.'], ['Last known tide', 'Draw the newest saved curve in grey with its date.'], ['Hide the chart', 'Close the gap and move the list up.']],
    }],
  };
  const three = {
    id: 'q3', kind: 'questions', questions: [questions.questions[0],
      { header: 'Checks', text: 'Which checks should run?', many: true, free: true, secret: false, options: [['Unit tests', ''], ['Typecheck', ''], ['Bundle size', '']] },
      { header: 'Key', text: 'What is the key of the test server?', many: false, free: true, secret: true, options: [] }],
  };
  const plan = {
    id: 'l1', kind: 'plan', plan: `## Keep the scale while a harbour loads

1. Keep the last range in \`src/chart/scale.ts:41\`.
2. Move to the new range in 180 ms.
   - No time at all with reduced motion.
3. Test a harbour with no data.

- [x] Read the chart code
- [ ] Write the test`, detail: [], modes: modes.slice(0, 3),
  };
  const make = (items, more) => ({ ...head, len: items.length, set: items.map((x, i) => [i, x]), ...more });
  const every = `# Heading one\n## Heading two\n### Heading three\n#### Heading four\n###### Heading six\n\nText with **bold**, *italic*, ~~struck~~, \`code\`, a [link](https://example.com/page), https://example.com/plain and ![a tide map](https://images.example.org/map.png).\n\n> A quote\n> with *two* lines\n>\n> - and a list\n\n1. One\n   - Level two\n     1. Level three\n2. Two\n\n- [x] Done\n- [ ] Not done\n\n---\n\n| Left | Right | Middle |\n|:--|--:|:-:|\n| a | 1 | x |\n| b \\| c | 22 | y |\n\n\u27e6src/app/main.rs:120\u27e7 and \u27e6docs\u27e7, but \`localhost:3000\` is a server.`;
  return {
    head, step, text, steps, make, diff,
    plays: {
      empty: () => make([], { title: '' }),
      writing: () => make([me, live(text('The old scale now stays until the new data is ready. I added a test for the harbour switch and one for a harbour with no data. While they run, this is what was wrong: the chart drew once with no data, so the scale fell back to zero and'), steps(step('6', 'run', 'Run pnpm test', [['command', 'pnpm test']], { ok: null })))], { state: 'working', since: 82000 }),
      done: () => make([me, done]),
      asks: () => make([me, live(text('The fix is in. The last check gets live tide data for all 14 harbours from the network, so I need your OK.'))], { state: 'needs', since: 96000, asks: [permission] }),
      question: () => make([me, live(text('The jump is fixed. One thing is yours to decide before I finish.'))], { state: 'needs', since: 101000, asks: [questions] }),
      questions: () => make([me, live()], { state: 'needs', since: 101000, asks: [three] }),
      menu: () => make([me, done]),
      changes: () => make([me, done]),
      plan: () => make([me, live(text('Here is what I would do.'))], { state: 'needs', since: 41000, mode: 'plan', modes: [...modes, { id: 'plan', name: 'Plan', about: 'Make a plan first and change nothing.' }], asks: [plan] }),
      slash: () => make([me, done]),
      files: () => make([me, done]),
      waits: () => make([me, live(), { ...me, id: 'm2', text: 'Also test the archive.', files: ['tides.csv'], waits: true }], { state: 'working', since: 12000, switch: 'waits', plan: { steps: [{ text: 'Read the chart code', state: 'done' }, { text: 'Keep the last scale', state: 'doing' }, { text: 'Test the switch', state: 'todo' }] } }),
      stopped: () => make([me, { ...live(), end: 'stopped', took: 15000 }]),
      asked: () => make([me, { ...live(), end: 'done' }, { k: 'asked', all: [[questions.questions[0].text, 'Name only'], ['Which checks should run?', ''], [three.questions[2].text, 'Answered']] }, { k: 'ai', parts: [text('Then I will keep the frame and the name.')], end: 'done', error: '', took: 8000 }]),
      unsent: () => make([me, { ...live(), end: 'stopped', took: 15000 }, { ...me, id: 'm2', text: 'Also test the archive.', files: ['tides.csv'], unsent: true }, { k: 'note', text: 'Claude did not take the model Fable 5.2.' }]),
      failed: () => make([me, { ...live(), end: 'failed', took: 15000, error: 'The usage limit is reached. It resets at 14:00.' }, { k: 'note', text: 'The session was started again' }], { state: 'failed', error: 'The tool did not start. Its folder is not there.' }),
      starting: () => make([me], { state: 'starting' }),
      markdown: () => make([me, { k: 'ai', parts: [text(every)], end: 'done', error: '', took: 3000 }]),
      codex: () => make([me, done], { agent: 'codex', model: 'gpt', models: [], modes: [], context: null, commands: [], switch: 'none' }),
    },
  };
})();
