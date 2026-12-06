// The presets Flare ships: Prism Terminal's TERM_PRESETS with Flare's named-colour fixes (named_ansi.json,
// written by fit_named.mjs, rule 1490) laid over them. A fixed preset that PT derives (no sixteen of its own)
// carries all sixteen here, so its fix is exact. The fixes are terminal colours only (Max, 2026-12-06: "it's
// just the terminal colours not the theme colours"): a preset with no accent of its own wears its blue in the
// chrome, so where its blue moves it keeps PT's blue as its accent and the chrome stays as it was.
// ORACLE_PT_ONLY=1 hands back PT's presets untouched, for the parity check (snapcheck.mjs).
import { readFileSync } from 'node:fs'
import { TERM_PRESETS as PT_PRESETS } from './src/presets.ts'
import { deriveAnsi } from './src/termAnsi.ts'

const named = JSON.parse(readFileSync(new URL('./named_ansi.json', import.meta.url), 'utf8'))

function fixed(p) {
  const fix = named[p.id]
  if (!fix) return p
  const ptBlue = (p.ansi ?? deriveAnsi(p.bg, p.fg)).blue
  const keepAccent = !p.accent && fix.blue && fix.blue !== ptBlue ? { accent: ptBlue } : {}
  return { ...p, ...keepAccent, ansi: { ...(p.ansi ?? {}), ...fix } }
}

export const TERM_PRESETS = process.env.ORACLE_PT_ONLY ? PT_PRESETS : PT_PRESETS.map(fixed)
