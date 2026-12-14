import type { On } from 'claude-code'

/**
 * "/login" typed in a Claude tab of Flare (rule 1604). Claude keeps one login per folder, so its own /login would
 * write over the account the tab runs on. Here Flare starts the sign-in instead: "Sign in again" for a login that no
 * longer works, else "Add account", each in a tab of its own. It runs `$FLARE_MCP_EXE --login`, which prints one word.
 * Outside a Flare tab (no `FLARE_MCP_EXE` or `FLARE_TAB_TOKEN`, or a tab that is gone) Claude's own /login runs.
 */

/** How long the program may run. It waits at most 5 s for Flare itself. */
const RUN_TIMEOUT_MS = 10000

const FAILED =
  'Flare did not answer, so no sign-in started and no account was changed. Add an account or sign in again in ' +
  'Flare under Settings > Accounts, or renew this one with "claude auth login" in this tab\'s shell.'

/** What the person reads for each of Flare's words; undefined: Claude's own /login runs. */
export function answerOf(word: string): string | undefined {
  switch (word) {
    case 'opening':
      return 'Flare opens a tab to sign in. This tab keeps its account until that is done.'
    case 'open':
      return 'A sign-in is open in another Flare tab. Finish it there.'
    case 'elsewhere':
      return (
        'This session runs in Flare on another machine, and its login works. Add another account there, under ' +
        'Settings > Accounts.'
      )
    case 'here':
    case 'outside':
      return undefined
    default:
      return FAILED
  }
}

/** True once this /login is known to be typed in a Flare tab: from then on no failure hands it to Claude. */
let inFlare = false

/**
 * Registers the answer on the built-in /login.
 *
 * @param on the engine's registrar
 */
export function register(on: On): void {
  on('command.run', { command: 'login' }, async ($, e, next) => {
    inFlare = false
    const exe = await $.env.get('FLARE_MCP_EXE')
    const token = await $.env.get('FLARE_TAB_TOKEN')
    if (!exe || !token) {
      return next(e)
    }
    inFlare = true
    const run = await $.process.run([exe, '--login'], { timeoutMs: RUN_TIMEOUT_MS })
    const text = answerOf(run.exitCode === 0 ? run.stdout.trim() : 'failed')
    return text === undefined ? next(e) : { text }
  }).catch(($, e, next) => (next.called || !inFlare ? next(e) : { text: FAILED }))
}
