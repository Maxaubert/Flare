# Theme oracle

The oracle is Prism Terminal's own theme code, run under Node (v24 strips TypeScript types natively, so
nothing is installed). It answers the questions the Rust tests ask, so the expected values in
`crates/flare-theme/tests/fixtures/` are Prism Terminal's answers, not hand-typed numbers.

- `prep.mjs` copies the pure Prism Terminal theme modules flat into `src/` and rewrites their imports.
- `resolve.mjs`, `gen.mjs`, `gen_vectors.mjs` run them and write the JSON fixtures.
- `gen_rust.mjs` writes `crates/flare-theme/src/presets_data.rs` (generated, never edited by hand).
- `snapcheck.mjs` parses Prism Terminal's vitest `.snap` files and compares them with the oracle output.
- `flare_presets.mjs` is the one place Flare's presets part from Prism Terminal's: it lays `named_ansi.json`
  over `TERM_PRESETS`. `gen.mjs` and `gen_vectors.mjs` read the presets from it. `ORACLE_PT_ONLY=1` turns
  the layer off, for the parity check.
- `fit_named.mjs` writes `named_ansi.json`: each slot of a preset that does not read as its name (rule 1490,
  Max 2026-12-06: "if py asks for green or ps asks for blue it should be green and blue") is turned in
  OKLCH until, as drawn on its own ground, it sits in its hue family with 90% or more of its chroma; lightness
  moves only where no hue in reach holds that chroma. Black and white are not touched. A derived preset that
  needs a fix gets all sixteen. The rule's numbers live in `crates/flare-theme/src/named.rs`; the script mirrors them.

`src/` and `out/` are scratch output (see `.gitignore`).

## Commands

Run from this folder. `<PT>` is the Prism Terminal export path (the only argument that varies). On this
PC it is `Documents\Claude\Github-arkivert\PrismTerminal` (v0.58.4 there; its theme code gives the same
fixtures as v0.55.6, checked 2026-12-06).

```
node prep.mjs "<PT>"
node --no-warnings fit_named.mjs
node --no-warnings gen.mjs ..\..\crates\flare-theme\tests\fixtures
node --no-warnings gen_vectors.mjs ..\..\crates\flare-theme\tests\fixtures
node --no-warnings gen_rust.mjs ..\..\crates\flare-theme\tests\fixtures ..\..\crates\flare-theme\src\presets_data.rs
cargo fmt -p flare-theme
$env:ORACLE_PT_ONLY = '1'; node --no-warnings gen.mjs out; Remove-Item Env:ORACLE_PT_ONLY
node --no-warnings snapcheck.mjs "<PT>"
```

The parity check runs on Prism Terminal's presets alone (`out/`, written with the layer off). It must print `every preset equal: true`, `opaque custom equal: true`,
`picked grounds: snap keys 80 oracle keys 80 equal: true`, `alpha sweep diffs: 0` and
`preset chrome diffs: 0 of 156`.

The fixtures are committed; regenerate only when the parity target moves.
