import type { On } from 'claude-code'
import { describe, expect, mock, test } from 'claude-code/testing'

import { percentOf, shouldSend } from '../hooks/context'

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
