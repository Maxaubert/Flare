# Test suite and build time (2026-12-23, Mac)

Measured on the Mac (Apple M5 Pro, 18 cores, 24 GB). Other agents' builds shared the machine, so every
comparison ran baseline and change back to back (A/B/A/B) and the load average is given. Branch
`local/perf-tests-build`, base `origin/main` 5d413e11.

## What was slow

`cargo test` builds the dev profile, where everything ran at opt-level 0. `sample` on the slowest tests showed:

- `raster::tests::the_uncovered_set_is_bounded` (flare-render, about 90 s): almost all its time was in `read_fonts`
  (font parsing in the dependencies), unoptimised.
- The splitter drag tests at 225% (about 60 s and 50 s): 55% of the time was the per-pixel unpremultiply after each
  render (`buf.iter().flat_map(straight_rgba).collect()`, an iterator chain that is very slow unoptimised), 28% the
  tests' own pixel queries (`Frame::count_where`, `Frame::near`), and only 7.5% Slint's software renderer.
- The headless and dictation scenes (35 to 42 s): the same unpremultiply, then Slint's renderer, which is generic
  over the pixel type and so is compiled into flare at opt-level 0, and flare-render's CPU painter.

## The change

- `[profile.dev.package."*"] opt-level = 2`: every dependency is optimised in the dev and test profile.
- A new crate, `flare-soft-frame`, holds the software frames of the headless scenes and the UI harness behind
  functions that are not generic (`blank`, `draw`, `unpremultiply`, `rgba8_buffer`) and the harness `Frame` with its
  pixel queries (each a thin generic shell over a `&dyn Fn` loop). It and flare-render get opt-level 2.
- flare itself and every other workspace crate stay at opt-level 0, so editing them rebuilds as fast as before.
  Debug assertions and overflow checks stay on everywhere. Release builds are unchanged.
- The output is byte for byte the same: `unpremultiply` is tested against the old per-pixel formula over every
  alpha, and the whole flare suite passes.

## Results

Each test in its own process, as nextest runs it (nextest is not installed on this Mac; a script ran
`<test binary> <name> --exact` four at a time). Running the whole flare suite in one libtest process is not a valid
check: it exhausts the 6144 threads a macOS process may have and 513 tests fail with "failed to spawn thread".

| Workload | Before | After | Speed-up |
|---|---|---|---|
| `the_uncovered_set_is_bounded`, median of 3 | 91.9 s | 2.8 s | 33x |
| flare-render lib tests, 4 threads (2 runs each) | 85.4 to 89.6 s | 2.8 to 3.0 s | 30x |
| Splitter drag over a picture at 225%, median of 3 | 58.7 s | 1.4 s | 42x |
| Splitter drag over a text file at 225%, median of 3 | 50.0 s | 1.5 s | 33x |
| Dictation models scenes, median of 3 | 42.1 s | 6.9 s | 6.1x |
| Dictation pill scenes, median of 3 | 35.9 s | 4.3 s | 8.3x |
| Update scenes at every scaling, median of 3 | 40.2 s | 3.6 s | 11x |
| Those five flare tests together | 226.9 s | 17.7 s | 12.8x |
| Whole flare bin suite, 3954 tests, wall, load about 5 to 7 | 419.6 s | 174.8 s | 2.4x |
| Whole flare bin suite, wall, load about 23 to 25 | 755.3 s | 317.3 s | 2.4x |
| Whole flare bin suite, summed test time (quiet run) | 1642 s | 686 s | 2.4x |
| Tests over 1 s, summed (quiet run) | 1142 s | 285 s | 4.0x |

No test failed before or after in either suite run.

Build cost, cold `cargo test -p flare --bin flare --no-run` in an empty target dir, 4 jobs (one run each):

| | Before | After |
|---|---|---|
| Wall | 248 s | 353 s |
| CPU (user) | 506 s | 1097 s |
| Peak memory | 9.2 GB | 10.3 GB |
| flare crate (from `--timings`) | 106.2 s | 105.8 s |
| flare-render | 1.4 s | 5.9 s |
| flare-soft-frame | (none) | 6.3 s |

The extra cold time is the dependencies, built once per cache: CI's rust-cache keeps them, so it is paid on the
first run after a Cargo.lock or profile change. An edit to flare costs the same as before (the flare unit is
unchanged); an edit to flare-render costs about 4.5 s more.

## Why the whole suite is 2.4x, not 10x

After the change the summed test time is 686 s. 402 s of it is tests under 1 s each (median 0.15 s), and most of
that is a fixed cost: one web test alone in a fresh process takes 0.14 s, while 144 of them in one process take
5.6 s (39 ms each), so about 0.1 s per process goes to first-use setup (the Slint platform, fonts, the fixture).
The longest remaining tests wait in real time, not on the CPU, and took the same before and after:
`accounts_page` sign-in and switch tests (11 to 15.5 s), `mods_tests::plugin_answer` form answers (6 to 14 s),
`host_wake::tests::real` (7.4 s). Reaching 10x on the whole suite needs those waits and the per-process setup cut,
which changes what tests do, not how fast code runs.

## Not done, and why

- Sharing one CEF dev bundle across the Mac CEF tests (`crates/flare-web/tests/cef_macos.rs`,
  `crates/flare-cef/tests/engine_macos.rs`): nextest runs each test in its own process, so a `OnceLock` shares
  nothing; it would need a cross-process lock. Each test also gets its own bundle directory, which may be what keeps
  their Chromium profiles apart. Not measured: it starts Chromium.
- `debug = "line-tables-only"` for the dev profile: a debugging trade-off for the owner (no variables in a
  debugger). The cold build above shows the flare crate alone is 106 s of the 248 s, so expect a modest gain.
- Moving the Slint-generated UI out of flare into its own crate: large refactor, and the flare unit is not slower
  than before.
- `[profile.dev.package.flare] opt-level = 1`: would speed the remaining UI tests but slows every flare edit, the
  thing the dev profile is for.

## How to measure again

- Slow tests: `<test binary> <name> --exact -q`, timed, for the five tests above, before and after.
- Whole suite: list with `<test binary> --list`, then run each name in its own process, four at a time, and add up
  the times (the script used is described above; nextest does the same).
- Find hot spots: `sample <pid> 10` on a running test binary, then sort by top of stack.
