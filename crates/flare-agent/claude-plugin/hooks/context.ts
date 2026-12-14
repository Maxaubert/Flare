import type { EngineInterface, On, SessionContextUsage } from 'claude-code'

/**
 * Flare's context feed (rule 1580). After each measurement of the session it sends the share of the context
 * window in use to the Flare tab it runs in, for the tab menu's Compact row (rule 1531). It runs
 * `$FLARE_MCP_EXE --status-line` with `{"context_window":{"used_percentage":N}}` on stdin, the same feed a
 * person's own status line uses. N is null when the window has no reading (a fresh session, or just after a
 * compact). Outside a Flare tab (no `FLARE_MCP_EXE` or `FLARE_TAB_TOKEN`) it does nothing. It writes no file.
 */

/**
 * The last value handed to the feed, or undefined before the first. The feed program always exits 0, so a value Flare
 * did not take (Flare busy or restarting) is sent again only once it moves. A reload or a session end starts over.
 */
let lastSent: number | null | undefined

/** How long the feed program may run. It caps itself at 300 ms. */
const RUN_TIMEOUT_MS = 5000

/**
 * The percent in use as a whole number from 0 to 100, or null with no reading. It is the tokens over the
 * compaction window (`rawMaxTokens`), the number Claude shows; Claude may compact a little before 100. With no such window it is the
 * engine's own percent over the model's window.
 */
export function percentOf(context: SessionContextUsage, compactWindow: number | undefined): number | null {
  if (typeof context.tokens !== 'number') {
    return null
  }
  let raw: number | undefined
  if (typeof compactWindow === 'number' && compactWindow > 0) {
    raw = (context.tokens * 100) / compactWindow
  } else if (typeof context.percent === 'number') {
    raw = context.percent
  }
  if (raw === undefined || !Number.isFinite(raw)) {
    return null
  }
  return Math.min(100, Math.max(0, Math.round(raw)))
}

/** True when `next` differs from `last` enough to send: a first value, a move to or from null, or 1 point or more. */
export function shouldSend(last: number | null | undefined, next: number | null): boolean {
  if (last === undefined) {
    return true
  }
  if (last === null || next === null) {
    return last !== next
  }
  return Math.abs(next - last) >= 1
}

async function compactWindowOf($: EngineInterface): Promise<number | undefined> {
  try {
    const usage = await $.session.usage({ breakdown: 'summary' })
    return usage.context.breakdown?.rawMaxTokens
  } catch {
    return undefined
  }
}

async function feed($: EngineInterface, context: SessionContextUsage): Promise<void> {
  const exe = await $.env.get('FLARE_MCP_EXE')
  const token = await $.env.get('FLARE_TAB_TOKEN')
  if (!exe || !token) {
    return
  }
  const percent = percentOf(context, typeof context.tokens === 'number' ? await compactWindowOf($) : undefined)
  if (!shouldSend(lastSent, percent)) {
    return
  }
  const stdin = JSON.stringify({ context_window: { used_percentage: percent } })
  const run = await $.process.run([exe, '--status-line'], { stdin, timeoutMs: RUN_TIMEOUT_MS })
  if (run.exitCode === 0) {
    lastSent = percent
  }
}

/**
 * Registers the feed on `session.measure`. It never changes the measurement and never fails it: a run that cannot
 * start leaves the value unsent, and the next measurement tries again. A session end (a /clear too) forgets the last
 * value, so the next session's first one is always sent.
 *
 * @param on the engine's registrar
 */
export function register(on: On): void {
  on('session.end', ($, e, next) => {
    lastSent = undefined
    return next(e)
  })
  on('session.measure', async ($, e, next) => {
    const result = await next(e)
    if (e.changed.includes('context')) {
      try {
        await feed($, e.context)
      } catch {
        // Best effort: a run that cannot start sends nothing, and the next measurement tries again.
      }
    }
    return result
  })
}
