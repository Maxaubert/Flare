# Accounts: several logins per AI, the quick view's account row and Settings > Accounts (2026-12-13)

Builds on #386 (`feat/quickview-tabs`, the quick view's AI tabs). Rules 1533 to 1545.

## What Max asked for (his words, 2026-12-13)

- "show the account in the quick view like the email"
- "it needs a drop down since we're gonna use it to have multiple accounts for a given ai so you can easily switch"
- "in settings add a new tab called accounts, here you can manage the account, change the avatar, you can see the
  status like is it logged in etc, you can delete or remove account, add new ones there too"
- Mockups approved, then "looks good go ahead and build".
- Later the same day: "i want old tabs to update to the new account, i usually wanna use it when my weekly usage is up".
  So a switch now moves the open Claude tabs too (see "Moving open tabs"); the first build's "running sessions keep
  theirs" is gone.

Approved mockups (copied into this branch):

- `docs/mockups/2026-12-13-quickview-account-avatars.html`, variant H (light rounded squares): the quick view's account
  row and its menu.
- `docs/mockups/2026-12-13-settings-accounts.html` (the one table): Settings > Accounts.
- Context only: `2026-12-13-quickview-account-7.html` (take 7a), `2026-12-13-quickview-account.html`.

Max's picks and corrections, followed exactly:

- Quick view, take 7a: one row in the card: avatar, email, then " · <plan>" in dim text. No caret: the whole row is
  the button. A click opens a menu, upward when the card sits at the sidebar's foot, never off the window. One line per
  account (avatar, email, " · plan" dim, a check on the one in use). Last line "Add account" with a plain "+", the same
  height as the account lines. Hover on every line and on the row.
- One default avatar only: the account's first letter, dark on a light rounded square (`#e8e6e3` ground, `#1a1a1a`
  letter: H's first grey only; H's other two greys are not used). The only other choice is the user's own picture. No
  preset colours.
- Settings: a rail page "Accounts" after Agents. One table for every AI: avatar | Account (email, plus a small
  read-only "In use" tag on the active one) | AI | Plan | Status | ⋯. The page never picks the active account (no
  radio, no "Use this account"): only the quick view switches. The mockup's `.radio` and `.edit` styles are leftovers
  and are not built.
- Status: a small dot with a soft halo, the words in the dot's colour, and "Checked N min ago" under Signed in. Signed in
  (green; the halo breathes slowly unless Windows animations are off), Login expired (amber, a "Sign in again" button),
  Signed out (red, a "Sign in" button), Checking... (a small grey spinning ring, still when animations are off).
- ⋯ menu, words only: "Change avatar...", "Use the default avatar", "Sign in again", "Open its folder", a separator,
  "Remove account" in red. Remove asks inline in the row: "Remove <email>?" with Cancel and Remove.
- "Change avatar..." and a click on the avatar open the Windows file picker at once (PNG, JPG). The picture is copied
  into Flare's data and shown cropped to the rounded square.
- "+ Add account" under the table asks which AI (a small menu: Claude, Codex), then opens a new Flare tab that runs that
  AI's own sign-in in a fresh folder for the account.

## Facts (verified 2026-12-13, `research/flare/2026-12-13-multi-account-logins.md`)

- Claude: the login is `<config dir>/.credentials.json`, the account is `oauthAccount` in `.claude.json`. For the
  default account these are `~/.claude/.credentials.json` and `~/.claude.json`; for a `CLAUDE_CONFIG_DIR=<dir>` they are
  `<dir>/.credentials.json` and `<dir>/.claude.json`. Email: `oauthAccount.emailAddress`. Plan: `planDisplayName`
  (Max's file says "Ultra"), else the old `subscriptionType` + `rateLimitTier` ("Max 20x"). `claude auth status`
  prints JSON with `loggedIn`. `claude auth login` signs in.
- Codex: the login is `<CODEX_HOME>/auth.json`; the email is in `tokens.id_token`'s JWT payload (`email`). `codex login
  status` says "Logged in ..." or "Not logged in". `codex login` signs in. Codex is a `.cmd` shim on this PC.
- agy: one Windows Credential Manager entry (`gemini:antigravity`); `GEMINI_HOME` does not move it. `agy login
  --status` prints "Signed in as <email> (Google OAuth).". Several agy accounts are NOT built now.
- File symlinks need admin on this PC (tested: "Administrator privilege required"). Directory junctions and hard links
  do not. A hard link survives an in-place write but a write-then-rename replaces it with a separate file (tested).

## Design

### The store (`flare-settings` `accounts.rs`, pure)

`<profile>/accounts.json` (the profile folder of `startup::profile_dir`, never a fixed FlareStable path), written
atomically (`atomic.rs`):

```json
{"version":1,
 "claude":{"active":"default","list":[{"id":"default","email":"a@b","plan":"Ultra","avatar":null,"dir":null},
                                       {"id":"3fa9c2d1","email":"w@c","plan":"Pro","avatar":"avatars/claude-3fa9c2d1.png",
                                        "dir":"accounts/claude/3fa9c2d1"}]},
 "codex":{...}, "agy":{...}}
```

- Every AI always has its default account (`id` "default", `dir` none): the user's normal home, never removed or moved.
- An extra account's id is 8 lower-case hex characters; its folder is `<profile>/accounts/<ai>/<id>/`. Ids and paths
  are checked on read (only `[0-9a-f]{8}` or "default"; `dir` must be exactly `accounts/<ai>/<id>`; `avatar` exactly
  `avatars/<ai>-<id>.png`): anything else is dropped, so no path in the file can point outside the profile.
- `email` and `plan` are caches from the last read, shown until the next read. The email is an `Email` type whose
  `Debug` hides it.
- agy keeps only its default account (`active` always "default").
- Junk or a missing file reads as the defaults; never a crash.

### Reading an account (`flare` `accounts.rs`, on workers)

- Claude: email and plan from `.claude.json` (`oauthAccount.emailAddress`, `planDisplayName`), else the plan from the
  credentials. Codex: the email from `auth.json`'s `tokens.id_token` (decoded locally, no signature check). agy: the
  email from `agy login --status`.
- `usage_api::plan_from` now prefers `planDisplayName` from the account's `.claude.json`, falling back to the old
  `subscriptionType` + `rateLimitTier` text (so Max sees "Ultra", not "Max 20x").

### Status (Settings only)

Checks run only while Settings > Accounts shows: once when it opens, then every 5 min while it stays open. One worker
at a time, one account after another, each program with no console window (`CREATE_NO_WINDOW`), below-normal
priority, stdin closed, a 20 s budget, and its whole process tree killed on a timeout (`agy_usage::run_for`, extended
with environment edits and the priority). For Claude the run removes `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN` and
`CLAUDE_CODE_OAUTH_TOKEN`, and sets `CLAUDE_CONFIG_DIR` for an extra account. Signals:

| AI | Signed in | Login expired | Signed out |
|---|---|---|---|
| Claude | `loggedIn: true` | `loggedIn: false` while `.credentials.json` exists, or the active account's usage answer was 401/403 | `loggedIn: false`, no credentials file |
| Codex | "Logged in" | "Not logged in" while `auth.json` exists, or the active account's usage answer was 401/403 | "Not logged in", no `auth.json` |
| agy | "Signed in as" | (none) | anything else |

A past `expiresAt` alone is not "Login expired": that is only an old access token, refreshed on the next start.
"Checked N min ago" is the time of the last check. The quick view never runs these checks.

### Which account a session uses

- New tabs get `CLAUDE_CONFIG_DIR=<account dir>` and/or `CODEX_HOME=<account dir>` when that AI's active account is not
  the default; an inherited value of the same name (any case) is replaced. The default account adds nothing: today's
  behaviour exactly.
- A switch in the quick view also moves the open Claude tabs to the new account (rule 1544, "Moving open tabs" below).
  Codex and agy tabs keep the account they started with.
- The account env is part of the warm spare's key, and a spare is never adopted by a tab with account env (a spare
  warmed before a switch must not carry the old account).
- `tabs.json` keeps each local strip tab's accounts (`"accounts":{"claude":"3fa9c2d1"}`, only the non-default ones;
  hidden sessions are not kept yet and start under the accounts in use, rule 1542). A restored tab starts with the same accounts; an id that no longer exists falls back to the default.
- Every account of an AI shares one store of conversations (rule 1543), so a restored Claude tab under an extra account
  resumes its saved session and, with none saved, the folder's newest free session, as a tab of the default account
  does. The lookup reads the account's folder (its `projects` is a junction to `~/.claude/projects`), then the user's
  own store.

### Shared setup in a new account folder

Before every session start under an extra account (and right after it is made), Flare links the account folder back to
the user's own setup. Nothing in `~/.claude` or `~/.codex` is written or moved, but for Claude's two settings files
("Shared settings" below):

- Claude folders, as directory junctions: `hooks`, `skills`, `plugins`, `agents`, `commands`, `output-styles`, `themes` (each only
  when it exists in `~/.claude`).
- Claude files, as hard links: `settings.json`, `settings.local.json`, `CLAUDE.md`, `keybindings.json`. A file symlink
  needs admin here, and Claude may save a file by writing a new one and renaming it, which turns a hard link into a
  separate copy; so the links are made again before each session start. A change made to the settings in the account
  folder is carried into the user's file first; a changed `CLAUDE.md` or `keybindings.json` is kept aside. If a hard link
  cannot be made (another drive), the file is copied instead.
- Codex: junctions `prompts`, `rules`, `skills`; hard links `config.toml`, `AGENTS.md`.
- Not linked (the login stays per account): credentials, `.claude.json`, `auth.json`, caches, sqlite databases.
- The conversations are shared too (rule 1543, below).
- `~/.claude.json` holds the setup next to `oauthAccount`, so it cannot be linked. It is filled instead (below).

### Filled setup in `.claude.json` (rule 1624, 2026-12-15)

Max: "for each new account I have to set up Claude Code again". With the links, Flare fills the account's own
`.claude.json` from the default account's. What is and is not copied is in rule 1624. Seen with Claude Code 2.1.347 in
throwaway folders with a made-up login and no network:

- `hasCompletedOnboarding` alone decides the first-run screens; `lastOnboardingVersion` is not needed. The theme itself is
  in `settings.json`, which is linked. `projects[path].hasTrustDialogAccepted` decides the trust question, and
  `customApiKeyResponses` the API key question. A refused trust is not stored, so false is no answer. `/logout` sets
  `hasCompletedOnboarding` to false again; the next relink fills it.
- The fill comes before the sign-in: that is `claude auth login`, which shows its link the same with a filled file.
- Claude saves by a temp file and a rename, under a lock: the folder `.claude.json.lock`. It waits about 1.3 s for a held
  one, then saves anyway, and its save at exit takes none. So Flare also looks again just before it writes; only a save
  in that last moment (microseconds) could be lost. A running Claude keeps names added from outside.
- `settings.json` is saved by a rename too, so a setting changed inside an extra account (a theme picked in `/theme`) goes
  in that account's copy. Since 2026-12-15 it is shared (rule 1625, "Shared settings" below).
- Not proven: the question about imports from outside a folder never came up in the trials, so its two flags are copied
  without a seen effect.
- Codex 0.177.4 showed no such problem: with the linked `config.toml` and a made-up key it started at its prompt, and
  with no login it asks only for the login. It saves `config.toml` by a rename too, so what it saves inside an extra
  account is replaced at the next relink.

### Shared settings (rule 1625, 2026-12-15)

Max was asked what should happen to a setting changed inside an extra account and chose: "Share across accounts: a setting
changed in any account applies to all of them. Flare would write the change into your main ~/.claude/settings.json, which
it never does today." The rules of the merge, the refusals and the triggers are in rule 1625; the code is
`crates/flare/src/account_settings.rs`. Why it is so:

- **A remembered version, not the newest file.** A hard link also breaks when the user's own file is saved by a rename, so
  an account can hold an old copy that nobody changed. The version in common, one per account, tells the two apart and
  shows what was removed.
- **The order is: user's file, the account's text remembered, link, the version in common remembered.** A stop right after
  the first step only merges the same change again. A later one finds the account's text unchanged, so the user's file
  wins. Remembering first would lose the change.
- **The user's file wins a conflict.** It holds the hooks and permissions, so a guess never replaces what is there. The
  account's copy is kept, so nothing is lost.
- **No version in common: nothing is added either.** An account not used for weeks can hold a permission rule that was
  removed since. Adding what only the account has would bring it back.
- **The backup is in the profile, not in `~/.claude`.** That folder can be a dotfiles repo, and the file can hold secrets.
- Seen with Claude Code 2.1.347 in throwaway folders: `claude plugin disable` under one account reaches the user's file and
  the other account. A running Claude reads the file again before it saves, so a setting shared while its `/theme` menu
  was open was not lost, and `/permissions` in it listed a rule added outside. Whether every setting takes effect in a
  running session is not proven, so count on the next start.
- Known limits: between the last look and the rename there is a moment (microseconds) in which a save could be lost. A value
  edited in place in the user's file and then set back in an account to what it was before, with no share in between,
  reads as unchanged: the user's file wins. The same way a rule added in place, saved along by an account's Claude and then
  removed in the user's file comes back, when no share ran in between. Two Flares (Flare and StableFlare) that write in the
  same moment are not kept apart by a lock.
- Removing most settings at once inside an extra account is not shared: it looks like a file started over.

### Shared conversations (rule 1543, 2026-12-13)

Max: "i want old tabs to update to the new account, i usually wanna use it when my weekly usage is up". A tab can only
continue its conversation under another account if that account sees it, so every account of an AI shares the user's
own conversations. Made with the shared setup (at the account's creation, at start for the account in use, at each
session start under it, and on a switch):

- Claude: junctions `projects` (the transcripts `--resume` reads), `todos`, `file-history` (each only when it exists in
  `~/.claude`); `history.jsonl` (the Up key's prompts) as a hard link made once.
- Codex: junctions `sessions`, `archived_sessions`; `history.jsonl` and `session_index.jsonl` as hard links made once.
- A history file is linked only when the account has none, and never made again: Claude and Codex add lines to it in
  place, and a copy the account has of its own is left as it is, so no line is ever lost. Another drive: not shared.
- An account folder made before the sharing may hold a real `projects` (or `sessions`): it is renamed aside inside the
  account folder (`projects.own`, then `projects.own-2`), never merged into and never moved into `~/.claude`. Those
  older sessions are then not resumed by Flare (they stay on disk, also when the account is removed: rule 1602).
- sqlite files (Codex's `state_*.sqlite` and the like) are never linked: two programs on one database through a hard
  link would break its journal.
- None of this writes, moves or removes anything in `~/.claude` or `~/.codex`. Removing an account unlinks the junctions
  first; deleting its hard-link names never touches the user's files.
- Claude resumes get `--allow-account-switch` (Claude Code's flag "When resuming, let your claude.ai account continue a
  session that was started with another account or an API key", `claude --help`, 2.1.346) whenever this PC has more
  than one Claude account: the restore's line in pwsh, Windows PowerShell and cmd, and the "Start Claude" rows' typed
  line. With one account every command line is exactly as before (an older Claude Code may not know the flag). The help
  adds "(only works with --print)". A probe only showed that the parser knows the flag; whether an interactive resume
  under another account needs it, honours it or rejects it is untested (it needs two real logins, and Max must try it
  before the merge). The Mac shells (zsh, bash, fish) add it too: `FLARE_RESUME_ID` carries `switch:<id>` and the
  integration runs `claude --resume <id> --allow-account-switch` (rule 1902).

### Moving open tabs (rule 1544, 2026-12-13)

A pick in the quick view's Claude account menu moves every open Claude tab to the new account, continuing the same
conversation:

1. The tabs taken: local strip tabs whose Claude runs with a known session id. Plain shells, remote tabs, hidden
   sessions and tabs of Codex or agy are not touched. A tab already under the new account has nothing to do.
2. Each one waits until the new account is signed in (the default always; an extra one when its last check said Signed
   in, or with no check yet when its last read found `.credentials.json`). Switching to a Signed out or Login expired
   account works, but no tab moves to it until it is signed in (it would land in a login prompt); the read that runs on
   the switch, or a check on the Accounts page, lets the moves go on. "Login expired" is known only after a check
   (rule 1536), so an expired login with its file still there may be moved to.
3. Each one waits until Claude is idle with an empty prompt box: no turn running, no question or permission prompt, no
   text typed. A busy tab is never interrupted; it is checked again on every terminal update and moves the moment it
   rests.
4. Then the "Claude sessions" runner ends it the safe way (rule 1381): "/exit" typed only into the empty box, and the
   Enter only once the box reads exactly "/exit". A draft, a question or a lost box meanwhile puts the tab back to
   waiting.
5. Once the shell is back at its prompt, the tab gets a new shell, as a restored tab starts: the same tab, the folder
   the session started in (its hooks' first folder, else the tab's folder), the tab's other account variables and the
   new Claude account's (`CLAUDE_CONFIG_DIR`, none for the default), resuming the same session id through
   `FLARE_RESUME_ID` with `--allow-account-switch`. The new shell's environment carries the account, so a later
   `claude` typed there uses it too. Its account is saved in `tabs.json`.
6. The latest switch wins: a waiting tab takes the newest target; a switch back to the account the tab has cancels its
   move. A tab whose "/exit" is already under way starts again under the newest choice.

What shows: nothing beyond a normal resume (the restore's reveal while Claude draws the conversation again). A waiting
tab shows nothing new. The old shell's scrollback goes with it, as on a restore.

Safety (rule 1545, review 2026-12-13):

- Only a Claude in a shell whose new start can resume it moves (pwsh, Windows PowerShell, cmd, the macOS shells). A
  Claude in WSL or an unknown shell is never ended. The new shell is the tab's own kind, never the default shell picked
  since.
- Once "/exit" and its Enter went to Claude, the move is committed: a shell slower than the runner's 15 s wait still
  starts again under the newest pick the moment its prompt shows.
- A tab moves to an extra account only after the switch's worker linked that account's conversations again. A failed
  link holds the moves until the next switch. A relink never makes a removed account's folder again, and link work on
  account folders runs one at a time.
- An End the person picks in the "Claude sessions" menu drops the tab's move, and a tab with such an End under way is
  never handed to the runner by a move.
- Removing the account in use in Settings falls back to the default account and moves the open Claude tabs as a pick
  does.

Not moved (open): Codex tabs, because Flare cannot see Codex's prompt box and so cannot end it safely.

### Adding an account

"+ Add account" (Settings) and "Add account" (the quick view's menu) make a new id and folder, write the shared links,
save the entry (email empty), and open a new Flare tab in the user's home folder with that account's env, whose shell
starts `claude auth login` or `codex login` (fixed words, like the resume markers; no reveal curtain, no agent or
session is set, and the tab restores as a plain shell). The new row reads "Signed out" until its first check; its
email comes with the next read (the page's next check, or the quick view's next open). In the quick view the menu's
"Add account" adds one for the AI the card shows; for agy it is absent (a dim line "agy keeps one login on this PC for
now." in its place in Settings, and no "Add account" line in agy's menu).

### Removing an account

Asked inline ("Remove <email>?" Cancel / Remove). The default account has no Remove (its ⋯ has "Change avatar...",
"Use the default avatar", "Sign in again", "Open its folder"). agy's row has only the avatar items and "Sign in again".
Remove: when it is the active account, the default becomes active first. Then every link at the folder's top level is
unlinked on its own (junctions with `remove_dir`, hard links with `remove_file`; never following one), Flare checks that
no link is left, and only then deletes the folder. A file held open by a session still running under the account makes
the delete fail: the row stays and the folder is left as it is; the entry is removed only when the folder is gone.

### The quick view

- A new usage item "Account" (`ai.account`), ticked by default and placed after Plan. A stored list without it gets it
  after `ai.plan`, ticked, once (it is then in the list, so an untick stays).
- The card row: a 20 px rounded square (radius 6) avatar, the email, " · <plan>" in dim; 30 px tall, the whole row one
  button with its own hover; it never opens the popover.
- The menu (`QuickAccountMenu`): above the row when the card is at the window's foot (always for the sidebar card),
  never off the window; one 32 px line per account (avatar, email, " · plan", a check on the active), then a hairline
  and "Add account" with a "+" at the same height. Escape, a press outside, or a pick closes it. Up and Down walk,
  Enter picks.
- A pick makes that account active for its AI: the usage numbers of that AI are cleared, the account source reads the
  new account's credentials file (Claude) or `CODEX_HOME` (Codex), read only; an answer that was in flight for the old
  account is dropped (answers carry the account's id). A status line report from a tab under another account is not
  taken. The kept plan is the account's (`plan` in accounts.json), not the AI's.
- No polling of inactive accounts.

### Settings > Accounts

- Rail page "Accounts" after Agents (icon: a person). One section, the table: a heading row (Account, AI, Plan,
  Status) and one row per account, the default accounts first, then extra accounts in the order they were added. Then
  the row "Add account" (with a "+"), and for agy the note line.
- Row: avatar 26 px (radius 7), email with "In use" tag, the AI's logo and name, plan, status, ⋯. Hover on the row.
- The add row opens a small menu (Claude, Codex) under it.

### Privacy

Emails stay on this PC: never in diag logs, crumbs, the status line path, e2e probes or anything sent away. The
`Email` type's `Debug` hides it. Tokens are never read by the account readers (only `loggedIn`, the email and the plan
fields). PRIVACY.md gets a bullet.

### Tests and safety

Fixtures and temp folders only. The app's own tests and `--e2e` never start a real program and never read the real
`~/.claude`, `~/.codex`, `~/.gemini` or Credential Manager: every read and run goes through an `AccountsIo` trait with a
fake for tests and scenes (as `MachinesIo`/`SceneMachinesIo`). Headless only.

## Plan

1. `flare-settings`: `accounts.rs` (the store, ids, paths, parsing), the Accounts page model (`page/accounts.rs`,
   `BlockModel::AccountHead`/`Account`, layout heights), the rail page and icon, the add row, `ai.account` in the quick
   view's items with its one-time tick.
2. `flare` `accounts.rs`: readers (Claude, Codex, agy), the status runner (through `run_for`), links, add, remove, the
   env for a tab, the IO trait and its fake.
3. Spawn: `flare-term` start extras (env + a fixed first line), `TabHost::spawn_with`, the warm key, `tabs.json`
   `accounts`, the restore.
4. Usage follows the active account: `usage_api` and `codex_usage` read the active dir; answers tagged; `plan_from`
   prefers `planDisplayName`.
5. Quick view: the card row, the menu, the glue.
6. Settings page: the table, the ⋯ menu (red Remove), the inline confirm, the file picker, the status worker, the add
   menu.
7. Rules 1533 to 1541, `docs/features.md`, PRIVACY.md, screenshots of the card row with its menu and of the page.
8. (2026-12-13, Max's follow-up) Shared conversations and `--allow-account-switch` (rule 1543), moving open Claude
   tabs on a switch (`account_moves.rs`, rule 1544).

## Changed 2026-12-14: remove the account in use, and "/login"

Max: "i should be able to remove the active account in settings", then "Remove and sign out". Where this section and the
text above differ, this section holds (rules 1600 to 1609 and 1617 in `docs/regression-rules.md`).

- The default Claude and Codex account has Remove too; a yes signs it out with the AI's own command. agy has none.
- The next account takes over; with none left the page and the quick view say "No account".
- A removed default account is listed again once its home is signed in again.
- An extra account's folder is deleted once no tab's shell names it (rule 1602). A shell at its prompt starts again on the
  account in use (rule 1608); one made again by a program is deleted when it holds no login and no conversations (1609).
- "/login" in a Claude tab opens Flare's own sign-in (issue #402), and a changed or shared login is said on its row.

## Changed 2026-12-16: one live Claude login and the relay (spec `2026-12-16-live-account-switch-design.md`)

On Windows, with the relay running, these sections above change:

- **Which account a session uses:** every Claude tab runs with `~/.claude` (no `CLAUDE_CONFIG_DIR`) and the relay's three
  variables. The account in use is whichever login is live there. An extra account's folder holds its parked login and
  identity; the default's parked copy is `accounts/claude/default`, made on its first switch away.
- **Reading an account:** the live account is read from the home files, a parked default from
  `accounts/claude/default`, an extra one from its folder (`claude_read_dir`). `accounts/claude/live` names the live one.
- **Moving open tabs:** a pick no longer ends tabs. Only a Claude tab without the relay's variables (older than this
  build, or from another Flare) moves, once, the rule 1544 way. Codex is unchanged.
- **Adding an account / sign-in:** the live account signs in at home; any other into its parked folder.
- **Removing an account:** the one in use leaves the list, the next one is made live (its login parked in the removed
  one's folder, which goes as before). Signing out a parked default deletes its parked login only.
- **Privacy:** the login file is copied whole between the live place and the parked folders; it is never parsed for
  anything but the one profile call of the watch (rule 1665), never logged or shown.

