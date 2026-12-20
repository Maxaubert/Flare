import type { On } from 'claude-code'

import { register as registerContext } from './context'
import { register as registerLogin } from './login'

/**
 * The plugin's one hooks module: Claude Code refuses a hooks.json that names a second one. It registers the context
 * feed (rule 1580) and the answer to "/login" (rule 1604), each in a file of its own.
 *
 * @param on the engine's registrar
 */
export function register(on: On): void {
  registerContext(on)
  registerLogin(on)
}
