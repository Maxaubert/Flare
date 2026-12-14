import type { On } from 'claude-code'
import { describe, expect, mock, test } from 'claude-code/testing'

import { answerOf } from '../hooks/login'

// Run with tools/claude-plugin-test.py (see context.test.ts for how).

/** Hooks `$.process.run` and Claude's own /login beneath the plugin: what ran, and what `--login` prints. */
function engine(on: On, word: string | Error, exitCode = 0) {
  const seen = { runs: [] as (readonly string[])[], own: 0 }
  on('process.run', (_, e) => {
    seen.runs.push(e.argv)
    if (word instanceof Error) {
      throw word
    }
    return { value: { exitCode, stdout: `${word}\n`, stderr: '', isStdoutTruncated: false, isStderrTruncated: false } }
  })
  on('command.run', { command: 'login' }, () => {
    seen.own += 1
    return { text: 'own' }
  })
  return seen
}

const FLARE = { FLARE_MCP_EXE: 'C:/Flare/flare-mcp.exe', FLARE_TAB_TOKEN: 't' }

describe('/login in a Flare tab', () => {
  for (const word of ['opening', 'open', 'elsewhere']) {
    test(`Flare answers ${word}, and Claude's own never runs`, async ($, on) => {
      mock.env(on, FLARE)
      const seen = engine(on, word)
      const r = await $.command.run({ command: 'login', args: '' })
      expect(r.text).toBe(answerOf(word))
      expect(seen).toEqual({ runs: [['C:/Flare/flare-mcp.exe', '--login']], own: 0 })
    })
  }

  for (const word of ['here', 'outside']) {
    test(`${word} leaves it to Claude`, async ($, on) => {
      mock.env(on, FLARE)
      const seen = engine(on, word)
      expect((await $.command.run({ command: 'login', args: '' })).text).toBe('own')
      expect(seen.own).toBe(1)
    })
  }

  test('a Flare that does not take it never hands it to Claude', async ($, on) => {
    mock.env(on, FLARE)
    const seen = engine(on, 'opening', 1)
    expect((await $.command.run({ command: 'login', args: '' })).text).toContain('Flare did not answer')
    expect(seen.own).toBe(0)
  })

  test('a program that cannot start never hands it to Claude', async ($, on) => {
    mock.env(on, FLARE)
    const seen = engine(on, new Error('no such file'))
    expect((await $.command.run({ command: 'login', args: '' })).text).toContain('Flare did not answer')
    expect(seen.own).toBe(0)
  })

  test('outside a Flare tab nothing runs and Claude answers', async ($, on) => {
    mock.env(on, { FLARE_MCP_EXE: 'C:/Flare/flare-mcp.exe' })
    const seen = engine(on, 'opening')
    expect((await $.command.run({ command: 'login', args: '' })).text).toBe('own')
    expect(seen).toEqual({ runs: [], own: 1 })
  })
})
