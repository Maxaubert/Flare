import type { On } from 'claude-code'
import { describe, expect, mock, test } from 'claude-code/testing'

import { aboutOf, percentOf, shouldSend } from '../hooks/context'

// Run with tools/claude-plugin-test.py: it renders the plugin into a temp folder, copies this file into its
// `tests` folder and runs `claude plugin test` there. The shipped plugin never holds a test file.

type Run = { argv: readonly string[]; stdin?: string }

/** Hooks `$.process.run` and `$.session.usage` beneath the plugin: each run is recorded and exits 0. */
function engine(on: On, window: number | undefined): Run[] {
  const runs: Run[] = []
  on('process.run', (_, e) => {
    runs.push({ argv: e.argv, stdin: e.init?.stdin })
    return { value: { exitCode: 0, stdout: '', stderr: '', isStdoutTruncated: false, isStderrTruncated: false } }
  })
  on('session.usage', () => ({
    value: {
      startedAt: 0,
      context: {
        window: 200000,
        breakdown: window === undefined ? undefined : ({ rawMaxTokens: window } as never),
      },
      rateLimits: [],
    },
  }) as never)
  on('session.measure', (_, e) => ({ changed: e.changed }))
  return runs
}

function measure(tokens: number | undefined, percent?: number) {
  return {
    context: { tokens, window: 200000, percent },
    rateLimits: [],
    changed: ['context' as const],
  }
}

describe('context feed', () => {
  test('a measurement in a Flare tab sends the percent of the compaction window', async ($, on) => {
    mock.env(on, { FLARE_MCP_EXE: 'C:/Flare/flare-mcp.exe', FLARE_TAB_TOKEN: 't' })
    const runs = engine(on, 160000)
    await $.session.measure(measure(80000, 40))
    expect(runs.length).toBe(1)
    expect(runs[0]?.argv).toEqual(['C:/Flare/flare-mcp.exe', '--status-line'])
    expect(JSON.parse(runs[0]?.stdin ?? '')).toEqual({ context_window: { used_percentage: 50 } })
  })

  test('the same percent is sent once, and a compact sends null', async ($, on) => {
    mock.env(on, { FLARE_MCP_EXE: 'x', FLARE_TAB_TOKEN: 't' })
    const runs = engine(on, 100000)
    await $.session.measure(measure(31000))
    await $.session.measure(measure(31200))
    await $.session.measure(measure(undefined))
    const sent = runs.map(r => JSON.parse(r.stdin ?? '').context_window.used_percentage)
    expect(sent).toEqual([31, null])
  })

  test('a session end forgets the last value, so the next session sends its first', async ($, on) => {
    mock.env(on, { FLARE_MCP_EXE: 'x', FLARE_TAB_TOKEN: 't' })
    const runs = engine(on, 100000)
    on('session.end', () => ({ sessionId: 's' }))
    await $.session.measure(measure(52000))
    await $.session.end({ reason: 'clear' } as never)
    await $.session.measure(measure(52000))
    expect(runs.length).toBe(2)
  })

  test('outside a Flare tab nothing runs', async ($, on) => {
    mock.env(on, { FLARE_MCP_EXE: 'C:/Flare/flare-mcp.exe' })
    const runs = engine(on, 160000)
    await $.session.measure(measure(1000, 1))
    expect(runs).toEqual([])
  })

  test('a measurement that did not move the context runs nothing', async ($, on) => {
    mock.env(on, { FLARE_MCP_EXE: 'x', FLARE_TAB_TOKEN: 't' })
    const runs = engine(on, 160000)
    await $.session.measure({ ...measure(1000, 1), changed: ['cost'] })
    expect(runs).toEqual([])
  })
})

describe('model and effort (rule 1820)', () => {
  const step = (more: object) => ({ turnId: 't', index: 0, model: 'claude-opus-5-6', messageCount: 1, ...more }) as never
  const sent = (runs: Run[]) => runs.map(r => JSON.parse(r.stdin ?? ''))
  const opus = { model: { id: 'claude-opus-5-6' }, effort: { level: 'high' } }

  /** The model's answer beneath the plugin. */
  function answers(on: On): void {
    on('turn.step', async function* (_, e) {
      yield { kind: 'text', index: 0, text: 'hi' } as never
      return { turnId: e.turnId, index: e.index, answer: 'hi', toolUses: [] } as never
    })
  }
  async function run(stream: AsyncIterable<unknown>): Promise<number> {
    let chunks = 0
    for await (const _ of stream) {
      chunks += 1
    }
    return chunks
  }

  test('a request sends them at once, and only when they moved', async ($, on) => {
    mock.env(on, { FLARE_MCP_EXE: 'x', FLARE_TAB_TOKEN: 't' })
    const runs = engine(on, 100000)
    answers(on)
    expect(await run($.turn.step(step({ effort: 'high' })))).toBe(1)
    await run($.turn.step(step({ effort: 'high', index: 1 })))
    await run($.turn.step(step({ effort: 'low', index: 2 })))
    await run($.turn.step(step({ model: 'claude-sonnet-4-5', index: 3 })))
    expect(sent(runs)).toEqual([
      opus,
      { ...opus, effort: { level: 'low' } },
      { model: { id: 'claude-sonnet-4-5' }, effort: null },
    ])
  })

  test('a request never waits for them', async ($, on) => {
    mock.env(on, { FLARE_MCP_EXE: 'x', FLARE_TAB_TOKEN: 't' })
    let asked = () => {}
    const request = new Promise<void>(done => { asked = done })
    let runs = 0
    on('process.run', async () => {
      // The feed program ends only once the request is out: a hook that waited for it first would hang here.
      await request
      runs += 1
      return { value: { exitCode: 0, stdout: '', stderr: '', isStdoutTruncated: false, isStderrTruncated: false } }
    })
    on('turn.step', async function* (_, e) {
      asked()
      yield { kind: 'text', index: 0, text: 'hi' } as never
      return { turnId: e.turnId, index: e.index, answer: 'hi', toolUses: [] } as never
    })
    expect(await run($.turn.step(step({ effort: 'high' })))).toBe(1)
    expect(runs).toBe(1)
  })

  test('a feed program that cannot start leaves the answer alone', async ($, on) => {
    mock.env(on, { FLARE_MCP_EXE: 'x', FLARE_TAB_TOKEN: 't' })
    on('process.run', () => { throw new Error('no such program') })
    answers(on)
    expect(await run($.turn.step(step({ effort: 'high' })))).toBe(1)
  })

  test('a subagent request is not the tab model', async ($, on) => {
    mock.env(on, { FLARE_MCP_EXE: 'x', FLARE_TAB_TOKEN: 't' })
    const runs = engine(on, 100000)
    answers(on)
    expect(await run($.turn.step(step({ model: 'claude-haiku-4-5', agentId: 'a1' })))).toBe(1)
    expect(runs).toEqual([])
  })

  test('the percent after a request carries them, and one with no request since does not', async ($, on) => {
    mock.env(on, { FLARE_MCP_EXE: 'x', FLARE_TAB_TOKEN: 't' })
    const runs = engine(on, 100000)
    answers(on)
    on('session.end', () => ({ sessionId: 's' }))
    await run($.turn.step(step({ effort: 'high' })))
    await $.session.measure(measure(31000))
    // An /effort here is one the plugin does not know: a compact's percent must not bring the old one back.
    await $.session.measure(measure(undefined))
    await run($.turn.step(step({ effort: 'high', index: 1 })))
    await $.session.end({ reason: 'clear' } as never)
    await $.session.measure(measure(31000))
    await run($.turn.step(step({ effort: 'high', index: 2 })))
    const percent = (n: number | null) => ({ context_window: { used_percentage: n } })
    expect(sent(runs)).toEqual([opus, { ...percent(31), ...opus }, percent(null), percent(31), opus])
  })

  test('outside a Flare tab a request runs nothing', async ($, on) => {
    mock.env(on, {})
    const runs = engine(on, 100000)
    answers(on)
    expect(await run($.turn.step(step({ effort: 'high' })))).toBe(1)
    expect(runs).toEqual([])
  })

  test('a numeric effort is sent as text', () => {
    expect(aboutOf({ model: 'm', effort: 42 })).toEqual({ model: { id: 'm' }, effort: { level: '42' } })
  })
})

describe('percentOf', () => {
  test('tokens over the compaction window, rounded and clamped', () => {
    expect(percentOf({ tokens: 80000, window: 200000, percent: 40 }, 160000)).toBe(50)
    expect(percentOf({ tokens: 999999, window: 200000 }, 160000)).toBe(100)
  })
  test('with no compaction window it is the engine percent', () => {
    expect(percentOf({ tokens: 80000, window: 200000, percent: 40 }, undefined)).toBe(40)
  })
  test('no reading is null', () => {
    expect(percentOf({ window: 200000 }, 160000)).toBe(null)
  })
})

describe('shouldSend', () => {
  test('a first value, a move to or from null, or 1 point or more', () => {
    expect(shouldSend(undefined, null)).toBe(true)
    expect(shouldSend(40, 40)).toBe(false)
    expect(shouldSend(40, 41)).toBe(true)
    expect(shouldSend(40, null)).toBe(true)
    expect(shouldSend(null, null)).toBe(false)
    expect(shouldSend(null, 3)).toBe(true)
  })
})
