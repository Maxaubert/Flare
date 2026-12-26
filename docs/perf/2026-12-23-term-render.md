# Terminal output, decoration, find and software paint: measured (2026-12-23)

Branch `local/perf-term-render` (local only, not pushed). Mac mini, Apple silicon, 24 GB, shared with
other agents: load average 5.7 to 7.6 during the final runs.

## Method

- Headless release benchmarks, no window: `crates/flare-term/tests/m5_numbers.rs` (`perf_*`, `m5_*`)
  and `crates/flare-render/tests/perf_numbers.rs`, all `#[ignore]`.
  `cargo test --release -p flare-term --test m5_numbers -- --ignored --nocapture --test-threads 1`
  `cargo test --release -p flare-render --test perf_numbers -- --ignored --nocapture`
- A = `origin/main` (5d413e11) with the same benchmark files copied in, B = this branch. Separate
  target dirs. Runs interleaved A, B, A, B, A, B (3 rounds). Each printed number is already the
  median of 5 to 7 timed runs; the table gives the median of the 3 rounds.

## Results

| Workload | main (A) | branch (B) | Speed-up |
|---|---|---|---|
| decor, 200x60, unchanged screen, plain prose | 0.406 ms | < 0.0001 ms | > 1000x |
| decor, 200x60, unchanged screen, link + file mark on every line | 0.601 ms | 0.0028 ms | ~215x |
| m5 decor 200x60 (links, selection, find bar), steady mean | 0.443 ms | 0.0020 ms | ~220x |
| decor, full 10k scrollback, one new line per frame, plain prose | 0.416 ms | 0.0376 ms | 11.1x |
| decor, full 10k scrollback, one new line per frame, links on every line | 0.644 ms | 0.0969 ms | 6.6x |
| decor, 200 lines, one new line per frame, links on every line | 0.608 ms | 0.0982 ms | 6.2x |
| find CountJob "zzzz-not-there" over 10,040 rows | 39.78 ms | 3.71 ms | 10.7x |
| find_next miss over 10,040 rows | 40.45 ms | 3.88 ms | 10.4x |
| find CountJob "fox" | 40.45 ms | 5.57 ms | 7.3x |
| find CountJob "e" | 41.28 ms | 6.00 ms | 6.9x |
| selection_text over 10,040 rows | 32.18 ms | 19.99 ms | 1.6x |
| OutputBatcher::push, 32 MB plain lines | 24.29 ms | 0.88 ms | 27x |
| OutputBatcher::push, 32 MB coloured lines | 33.74 ms | 13.92 ms | 2.4x |
| Emulator::feed, 32 MB plain (MB/s) | 139.3 ms (230) | 124.4 ms (257) | 1.12x |
| Emulator::feed, 32 MB coloured | 182.2 ms | 178.9 ms | 1.02x |
| software paint_scene, 149x42 dense at 2400x1500 @2x (5,052 glyphs) | 2.276 ms | 0.968 ms | 2.35x |
| build_scene, same screen | 0.090 ms | 0.091 ms | 1x (not changed) |

The painted image hash is identical on both sides (`3ef3afdefee96e2f`).

## What changed

1. Link scan (decor): logical lines are built straight from the cells through one reused scratch
   (no String per cell). The cache is keyed by an exact signature of each line's raw rows
   (`LineLike::content_sig`), with rows counted from the line's first row, so a line that only
   moved when the scrollback is full is not read again. A frame over unchanged cells (content
   generation bumped by feed, resize, scroll, sync release and `term_mut`, plus viewport, size,
   folder and ink) reuses the last marks.
2. File-mark reader: rows without a start mark are skipped, and read rows are reused by signature.
3. Find: each line is read as text plus per-cell counts; the cell map is built only on a hit.
4. Redraw and clear scanners (`batcher.rs`, `dev_server.rs`): skip to the next ESC with memchr.
5. Software glyph blit: clip once, walk row slices, skip coverage 0, copy coverage 255.

## Security fix in the same branch

The first version of item 1 keyed rows by an unkeyed 64-bit multiply-xor hash and reused cached
marks on a key hit. Terminal output is untrusted, so a crafted collision could make a click open
another address than the one shown. Now:

- `content_sig` is exact and self-delimiting, and every cache hit compares it word for word
  (`cells::SigMap`: a per-process seeded hash only picks a bucket). Same for the file-mark rows.
- The fallback cache for buffers without signatures compares the whole built line, not a hash.
- A release and the right-click menu read the link again from the live cells with a fresh scanner
  (`Emulator::link_live_at_view`); the hover still uses the frame's marks. A press on a stale mark
  and a release on the live one differ, so nothing opens.
- Tests: `rows_that_differ_never_share_a_signature`,
  `a_click_reads_the_link_from_the_live_cells_not_the_cached_marks` (a forged cached target is
  never what a click or the menu gets), and `a_line_that_only_moved_keeps_its_marks_at_its_new_rows_without_a_new_read`.

## Where 10x was not reached, and why

- Emulator::feed: 1.02x to 1.12x. The cost is `alacritty_terminal`'s parser and grid (third-party);
  Flare's own scanners are now under 1% of it on plain text. On macOS a real flood is also bound by
  the pty handing over 1 KB per read (about 43 to 60 MB/s measured by an earlier finder), below the
  parser's 180 to 260 MB/s.
- Software paint: 2.35x. The full-frame clear and rect fills remain; the GPU painter is the default.
- Decor while streaming with a link and a file mark on every line: 6.2x to 6.6x. What is left is
  building the row signatures (once for the link scan and once for the file marks) and reading the
  file marks' text every frame. Plain prose, the common case, is 11x.
- selection_text 1.6x: not targeted.

## Looked at and left

- Agent readers per batch (screen rows, tails, prompt screen): 0.05 ms per batch on 200x50 with
  10k history, measured; not worth changing.
- build_scene per-glyph String: 0.09 ms per dense frame, measured; not worth changing.
