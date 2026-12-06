// The presets Flare ships: Prism Terminal's TERM_PRESETS with Flare's named-colour fixes (named_ansi.json,
// written by fit_named.mjs, rule 1490) laid over them. A fixed preset that PT derives (no sixteen of its own)
// carries all sixteen here, so its fix is exact. ORACLE_PT_ONLY=1 hands back PT's presets untouched, for the
// parity check (snapcheck.mjs).
import { readFileSync } from 'node:fs'
import { TERM_PRESETS as PT_PRESETS } from './src/presets.ts'

const named = JSON.parse(readFileSync(new URL('./named_ansi.json', import.meta.url), 'utf8'))

export const TERM_PRESETS = process.env.ORACLE_PT_ONLY
  ? PT_PRESETS
  : PT_PRESETS.map((p) => (named[p.id] ? { ...p, ansi: { ...(p.ansi ?? {}), ...named[p.id] } } : p))
