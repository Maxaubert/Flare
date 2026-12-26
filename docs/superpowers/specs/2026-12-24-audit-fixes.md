# Audit fixes: spec and plan (2026-12-24)

Owner's order (2026-12-24): fix everything, in parallel, reviewed by a swarm, checked, then merged.

## Scope

184 items: #475 (113), #474 (23), the open older audits #274 to #279, #307 and #309 to #312 (47), and #70.
Every item gets one of these results, with the reason, in the issue it came from: fixed, already fixed, wrong, not on
`main`, not worth it, or waiting for the owner. Nothing is dropped without a line.

In: every bug that is still true, the small cleanups, the docs and CI items, and #70 part 1 (the Windows system caret).

Not in, unless the owner says so:

| Item | Why |
|---|---|
| Rewriting git history (old screenshots, the author email) | Needs a force push to `main`. New screenshots can stay out without it. |
| Code signing (#275) | Costs money and needs an account. |
| Items in Mac-only code | This PC cannot build or run them. They go to the Mac session as one list. |
| #70 part 2 (UI Automation) | A separate, larger feature. |
| Large splits (`run_window`, `AppCtl`, the long functions) | They move the code that the other fixes and the open Mac PRs edit. A later wave. |

## Rules for every fix

- The smallest right fix, in the code's own style. No new features and no change the owner can see, unless the finding is
  about exactly that.
- A test that fails before the fix, or one line that says why none is possible. Shared tests must pass on a Mac.
- A fix never weakens a limit or a security check. A finding against a rule in `docs/regression-rules.md` is not fixed; it
  is reported.

## Lanes

The base is `main` plus the four waiting PRs (#462, #463, #466, #476), so the fixes do not conflict with them. Each lane has
its own worktree and owns its files. Two lanes never edit the same file; the final split is computed from the checked list.

| Lane | About |
|---|---|
| A. Plugins | permission after a maker change, plugin storage, install |
| B. Devices and emulators | device panel, emulator host, attach retries |
| C. Terminal, web, Windows layer | terminal, shells, browser panel, font list, #70 |
| D. Accounts, updates, dictation | account and usage readings, update timeouts, media |
| E. App core | `crates/flare`: start-up, remote sessions, Settings, git marks |
| F. Cleanup | dead code, duplicates, unused dependencies, CI, docs, private addresses |

## Order of work

1. **Check (read only, running):** 27 Haiku agents, 14 Sonnet agents and one Opus judge decide what is still true and design
   each fix.
2. **Build, all lanes at once.** Editing is parallel. Compiling is not: all worktrees share one build folder, so cargo runs
   queue. Agents check only the crates they changed.
3. **Review, all lanes at once:** a swarm of Haiku and Sonnet reviewers on each lane's diff, by angle (correctness, races,
   security, platform, tests, rules). Opus tries to disprove each finding. Real ones are fixed.
4. **Join:** the lanes are stacked in one line, so the tested code is the merged code. One writer adds the rule texts, to
   avoid the conflicts of the last weeks.
5. **Prove:** format, clippy, the full test suite, all headless end-to-end scenarios, a release build and CI on Windows and
   Mac. No test takes the screen.
6. **Install, then merge:** one staged build with everything in it. After the install, one merge question per PR: first the
   four waiting ones, then the lanes in order.
7. **Close out:** each audit issue gets its results. An issue is closed only with the owner's yes.

## Risks

- **Many small fixes at once.** Each keeps its own commit, so one can be taken out alone.
- **Timing tests fail on a busy PC.** The full suite runs only when nothing else does.
- **Open Mac PRs touch some of the same files.** The overlap is mapped. Where a Mac PR already fixes an item, it is left to
  that PR.
