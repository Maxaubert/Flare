import type { EngineInterface, On, SessionContextUsage, TurnStepInput } from 'claude-code'

/**
 * Flare's context feed (rule 1580). After each measurement of the session it sends the share of the context
 * window in use to the Flare tab it runs in, for the tab menu's Compact row (rule 1531). It runs
 * `$FLARE_MCP_EXE --status-line` with `{"context_window":{"used_percentage":N}}` on stdin, the same feed a
 * person's own status line uses. N is null when the window has no reading (a fresh session, or just after a
 * compact). Outside a Flare tab (no `FLARE_MCP_EXE` or `FLARE_TAB_TOKEN`) it does nothing. It writes no file.
 *
 * It also sends the model and effort of the main conversation's requests, for the sidebar row's second line (rule
 * 1820): `{"model":{"id":"claude-opus-5-6"},"effort":{"level":"high"}}`, the shape a status line gets. `effort` is null
 * for a model that takes none. They go as soon as a request names other ones, and once more with the percent that
 * follows a request. A percent with no request since (after a compact) goes without them: a /model or /effort may have
 * changed them, which a person's own status line has said by then.
 */

/**
 * The last value handed to the feed, or undefined before the first. The feed program always exits 0, so a value Flare
 * did not take (Flare busy or restarting) is sent again only once it moves. A reload or a session end starts over.
 */
let lastSent: number | null | undefined

/** The model and effort of the main conversation's last request, until the measurement after it; else undefined. */
let about: { model: { id: string }; effort: { level: string } | null } | undefined

/** `about` as last handed to the feed (its JSON); it starts over like `lastSent`. */
let aboutSent: string | undefined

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

/** What a request says of its model and effort. */
export function aboutOf(step: Pick<TurnStepInput, 'model' | 'effort'>): NonNullable<typeof about> {
  return { model: { id: step.model }, effort: step.effort === undefined ? null : { level: String(step.effort) } }
}

/** True when the model or the effort is not the one last sent. */
function aboutMoved(): boolean {
  return about !== undefined && JSON.stringify(about) !== aboutSent
}

async function compactWindowOf($: EngineInterface): Promise<number | undefined> {
  try {
    const usage = await $.session.usage({ breakdown: 'summary' })
    return usage.context.breakdown?.rawMaxTokens
  } catch {
    return undefined
  }
}

/** Sends what moved: the percent of `context` (none given: the model and effort alone) with the model and effort. */
async function feed($: EngineInterface, context?: SessionContextUsage): Promise<void> {
  const exe = await $.env.get('FLARE_MCP_EXE')
  const token = await $.env.get('FLARE_TAB_TOKEN')
  if (!exe || !token) {
    return
  }
  const percent =
    context && percentOf(context, typeof context.tokens === 'number' ? await compactWindowOf($) : undefined)
  if (!aboutMoved() && (percent === undefined || !shouldSend(lastSent, percent))) {
    return
  }
  const sent = about && JSON.stringify(about)
  const stdin = JSON.stringify({
    ...(percent !== undefined && { context_window: { used_percentage: percent } }),
    ...about,
  })
  const run = await $.process.run([exe, '--status-line'], { stdin, timeoutMs: RUN_TIMEOUT_MS })
  if (run.exitCode === 0) {
    if (percent !== undefined) {
      lastSent = percent
    }
    aboutSent = sent ?? aboutSent
  }
}

/**
 * Registers the feed on `session.measure` and, for the model and effort, on `turn.step`. It never changes or fails
 * either: a run that cannot start leaves the value unsent, and the next measurement tries again. A request goes out
 * beside the feed, never after it. A session end (a /clear too) forgets the last values, so the next session's first
 * ones are always sent.
 *
 * @param on the engine's registrar
 */
export function register(on: On): void {
  on('session.end', ($, e, next) => {
    lastSent = undefined
    about = undefined
    aboutSent = undefined
    return next(e)
  })
  on('turn.step', async function* ($, e, next) {
    // A subagent's requests may name another model: the row is the main conversation's.
    if (e.agentId !== undefined) {
      return yield* next(e)
    }
    about = aboutOf(e)
    const sending = aboutMoved() ? feed($).catch(() => {}) : undefined
    const result = yield* next(e)
    await sending
    return result
  })
  on('session.measure', async ($, e, next) => {
    const result = await next(e)
    if (e.changed.includes('context') || aboutMoved()) {
      try {
        await feed($, e.context)
      } catch {
        // Best effort: a run that cannot start sends nothing, and the next measurement tries again.
      }
    }
    if (!aboutMoved()) {
      about = undefined
    }
    return result
  })
}
