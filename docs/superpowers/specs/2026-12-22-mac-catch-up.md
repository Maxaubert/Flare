# Mac catch-up after the December Windows work (2026-12-22)

Main moved from `5ddd315d` to `64d93706` (479 commits, built on Windows). macOS CI (clippy, nextest, e2e) is green,
so nothing fails to build: the gaps are features that are stubbed, gated `cfg(windows)` or never measured on a Mac.
Found by a 12-agent audit (6 finders, 6 adversarial verifiers), 2026-12-22. Full list with evidence:
`~/Documents/Claude/research/flare/2026-12-22-flare-mac-gap-audit.md`.

## Plan: one PR per batch (approved by Max 2026-12-22: all batches, keychain writes allowed)

| # | Batch | What changes on macOS | Size |
|---|---|---|---|
| 1 | Shell scripts and paths | zsh/bash/fish add `--allow-account-switch` on a restored or moved Claude resume (rule 1543); agy status-line state file goes to `~/Library/Application Support/Flare`, not `$TMPDIR` (it read `APPDATA`) | S |
| 2 | Child processes | agy, account and git runs: kill the whole process group on timeout (`killpg`), "low" priority via `setpriority`; `gh`/Homebrew `git` found when Flare starts from Finder (login-shell PATH, cached); no `/usr/bin/git` call without the Command Line Tools (no install dialog); network volumes skipped (`statfs` without `MNT_LOCAL`) | S-M |
| 3 | Claude accounts on the keychain | Extra accounts' login and plan read from their own keychain item (attributes only, no secret, no prompt); quick view limits use the active account's item, never the default one; removing an account deletes its item; "this PC" wording; "Switch account at the limit" hidden until 4 lands | M |
| 4 | Live account switch | `LiveSlot` with a keychain implementation (`security-framework`, nothing in argv): park, write, verify, roll back as on Windows; watch by item fingerprint; then `launch_allowed` on macOS. First a spike on this Mac: how fast a running Claude picks up a changed item (it caches keychain reads) | L |
| 5 | Quick view stats | GPU load and VRAM via IOKit `IOAccelerator` `PerformanceStatistics`; disk activity via `IOBlockStorageDriver` `Statistics` (what `iostat` reads); public, no root | M |
| 7 | Session bridge | Helper and MCP backend on macOS over the existing Unix socket (`flare-ctl` uds); a local listener with peer-uid and parent checks that survive launchd reparenting; `helpers.macos` in the plugin, a `pack.sh` | L |
| 8 | Web panel (CEF) | Agent file chooser refused unless allowed and the agent told; HTTP sign-in dialog; client certificate never auto-picked; person's click hands a held dialog over; print/share/file refusals reported (`WebEvent::Withheld`); engine diagnostics logged (rule 1790) | M-L |
| 9 | Menus and remote | Mac Sessions menu gets counts, grey-with-reason items and the Remote Control "All sessions" flyout (rule 1723); a Mac viewing a PC's Claude gets the reverse wheel pacing (rule 1616) | M |

Every batch: tests that fail without the change, regression rules and `docs/parity.md` updated, Windows behaviour
unchanged, Windows and macOS CI green, then the merge question per PR.

## Not ported

- Game mode (`limits.set`): Max, 2026-12-22, "drop it". macOS has no per-process CPU cap; the plugin keeps saying "Game mode is for Windows only."
- CPU and GPU temperature in the quick view, and the temperature helper (SMC/IOHID sensors are private).
- Pause media while dictating (MediaRemote locked since macOS 15.4).
- Browser-died auto reopen (rules 1786 to 1788, 1797): the CEF host already recovers its own way.

## Measured by hand, not code

Codex/agy prompt keys, the typed-answer row hint, the question and Remote Control screens were measured only in a
Windows ConPTY. Mac re-measure, 2026-12-23 (Claude Code 2.1.357, Codex 0.165.0, in a pty, headless, sandboxed):

- Question forms: `tools/question-probe/drive.py` now runs on a Mac (no package needed; the sandbox trusts the work
  folder by its real path, `/private/var/...`). Flare's own pty, terminal model and planner answered all four shapes
  (form3, multi1, test4, wide4) at 120x40, 60x40 and fullscreen, 12 of 12, and the fake API got the right answers.
  This covers the question screens and the typed-answer row ("Type it if it is not listed").
- Codex prompt keys: `agent_record.rs` now runs on a Mac and plans the keys as the Mac build does (`KeyOs::HOST`).
  Every key works in Codex 0.165.0 except undo: Codex logs the F7 Flare sends as an unhandled key (script lines 22
  and 126; 27 and 29 follow from it). Windows was measured on 0.177.4, and the installed Codex is older than the
  current 0.179.0, so this needs a run on an up-to-date Codex before Flare's Mac undo for Codex is changed.
- Not measured on a Mac: agy (not installed) and the Remote Control screens (they need a signed-in Claude).
