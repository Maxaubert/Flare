// Fits each preset's sixteen to their names (rule 1490, Max 2026-12-06: "if py asks for green or ps asks for
// blue it should be green and blue"). Reads Prism Terminal's presets, writes named_ansi.json: only the slots
// that do not read as their name, each moved the least it can. The rule itself (the hue families, the chroma
// floor, the grey order, green apart from the accent) lives in crates/flare-theme/src/named.rs; the numbers
// below mirror it. Run after prep.mjs, then gen.mjs and gen_rust.mjs.
// Usage: node --no-warnings fit_named.mjs [named_ansi.json]
import { writeFileSync } from 'node:fs'
import { TERM_PRESETS } from './src/presets.ts'
import { deriveAnsi, legiblePalette } from './src/termAnsi.ts'
import { toLab, fromLab } from './src/oklab.ts'

const target = process.argv[2] ?? new URL('./named_ansi.json', import.meta.url)

// Mirrors named.rs: HSL hue families, half-open [from, to), red wraps.
const FAMILIES = { red: [340, 20], yellow: [38, 70], green: [75, 165], cyan: [165, 199], blue: [199, 245], magenta: [245, 340] }
const MIN_CHROMA = 0.04 // OKLCH chroma a hue slot must keep on its own ground
const MARGIN = 8 // degrees a moved slot lands inside its family
const LIFT_CHROMA = 0.08 // the chroma a grey hue slot is given
const ORDER = ['black', 'red', 'green', 'yellow', 'blue', 'magenta', 'cyan', 'white', 'brightBlack', 'brightRed', 'brightGreen', 'brightYellow', 'brightBlue', 'brightMagenta', 'brightCyan', 'brightWhite']

const rgb = (h) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16))
function hsl(h) {
  const [r, g, b] = rgb(h).map((v) => v / 255)
  const mx = Math.max(r, g, b), mn = Math.min(r, g, b), d = mx - mn, l = (mx + mn) / 2
  let hue = 0
  if (d) hue = mx === r ? 60 * (((g - b) / d) % 6) : mx === g ? 60 * ((b - r) / d + 2) : 60 * ((r - g) / d + 4)
  return { h: hue < 0 ? hue + 360 : hue, s: d === 0 ? 0 : d / (1 - Math.abs(2 * l - 1)) }
}
const inRange = (h, [a, b], m = 0) => (a < b ? h >= a + m && h < b - m : h >= a + m || h < b - m)
const chroma = (hex) => { const [, a, b] = toLab(hex); return Math.hypot(a, b) }
const centre = ([a, b]) => (a < b ? (a + b) / 2 : ((a + b + 360) / 2) % 360)
const dist = (x, y) => { const d = Math.abs(x - y) % 360; return Math.min(d, 360 - d) }
// Mirrors named.rs: a green reads apart from the accent when their hues are 20 degrees apart.
const APART = 20
const hueApart = (a, b) => dist(hsl(a).h, hsl(b).h) >= APART
// A colour at OKLCH (L, C, h), chroma cut until it is on screen.
function lch(L, C, h) {
  for (let c = C; c >= 0; c -= 0.002) {
    const a = c * Math.cos((h * Math.PI) / 180), b = c * Math.sin((h * Math.PI) / 180)
    const hex = fromLab([L, a, b])
    const back = toLab(hex)
    if (Math.abs(back[0] - L) < 0.01 && Math.abs(Math.hypot(back[1], back[2]) - c) < 0.01) return hex
  }
  return fromLab([L, 0, 0])
}
// Turn `hex` in OKLCH (lightness and chroma kept) the shortest way until its HSL hue is inside `fam` by the
// margin and `ok` holds; a slot far outside (over 30 degrees) goes to the family's middle instead.
// A grey slot (`from` set) is given chroma and starts from the hue of `from`, its sibling of the same name.
function turn(hex, fam, ok = () => true, from = null) {
  const [L, a, b] = toLab(hex)
  let C = Math.hypot(a, b)
  if (from) C = Math.max(C, LIFT_CHROMA)
  const [, fa, fb] = toLab(from ?? hex)
  const h0 = ((Math.atan2(fb, fa) * 180) / Math.PI + 360) % 360
  const hs = hsl(hex).h
  const far = hsl(hex).s > 0.2 && !inRange(hs, fam) && Math.min(dist(hs, fam[0]), dist(hs, fam[1])) > 30
  for (let step = 0; step <= 180; step += 0.5)
    for (const dir of [1, -1]) {
      const out = lch(L, C, h0 + dir * step)
      const h = hsl(out).h
      if (!inRange(h, fam, MARGIN) || !ok(out) || chroma(out) < MIN_CHROMA) continue
      if (far && dist(h, centre(fam)) > (fam[1] - fam[0] + 360) % 360 / 4) continue
      return out
    }
  throw new Error(`no fit for ${hex}`)
}

const out = {}
const report = []
for (const p of TERM_PRESETS) {
  const derived = !p.ansi
  const raw = { ...(p.ansi ?? deriveAnsi(p.bg, p.fg)) }
  const shown = legiblePalette(raw, p.bg)
  const next = { ...raw }
  // Greys: each black darker than each white (OKLab lightness), on the pattern of the curated light themes.
  const L = (k) => toLab(shown[k])[0]
  if (Math.max(L('black'), L('brightBlack')) >= Math.min(L('white'), L('brightWhite'))) {
    const greys = ['black', 'brightBlack', 'white', 'brightWhite'].map((k) => raw[k]).sort((x, y) => toLab(x)[0] - toLab(y)[0])
    ;[next.black, next.brightBlack, next.white, next.brightWhite] = [greys[0], greys[1], greys[3], greys[2]]
  }
  const accent = p.accent
  const accentCounts = accent && hsl(accent).s >= 0.25 && !inRange(hsl(accent).h, FAMILIES.green)
  for (const k of ORDER) {
    const name = k.replace('bright', '').toLowerCase()
    const fam = FAMILIES[name]
    if (!fam) continue
    const c = shown[k]
    const apart = (x) => !(accentCounts && name === 'green') || hueApart(legiblePalette({ x }, p.bg).x, accent)
    const weak = chroma(c) < MIN_CHROMA
    if (inRange(hsl(c).h, fam) && !weak && apart(c)) continue
    const sibling = k.startsWith('bright') ? next[name] : null
    next[k] = turn(raw[k], fam, (x) => apart(x), weak ? (sibling ?? raw[k]) : null)
  }
  const changed = ORDER.filter((k) => next[k].toLowerCase() !== raw[k].toLowerCase())
  if (!changed.length) continue
  out[p.id] = derived ? next : Object.fromEntries(changed.map((k) => [k, next[k]]))
  for (const k of changed) report.push(`${p.id}${derived ? ' (derived)' : ''} ${k}: ${raw[k]} -> ${next[k]}`)
}
writeFileSync(target, JSON.stringify(out, null, 2) + '\n')
console.log(report.join('\n'))
console.log(Object.keys(out).length, 'presets,', report.length, 'slots')
