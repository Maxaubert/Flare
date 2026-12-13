# Accounts: several logins per AI, the quick view's account row and Settings > Accounts (2026-12-13)

Builds on #386 (`feat/quickview-tabs`, the quick view's AI tabs). Rules 1533 to 1541.

## What Max asked for (his words, 2026-12-13)

- "show the account in the quick view like the email"
- "it needs a drop down since we're gonna use it to have multiple accounts for a given ai so you can easily switch"
- "in settings add a new tab called accounts, here you can manage the account, change the avatar, you can see the
  status like is it logged in etc, you can delete or remove account, add new ones there too"
- Mockups approved, then "looks good go ahead and build".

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
- Running sessions keep theirs. A switch changes only new tabs.
- The account env is part of the warm spare's key, and a spare is never adopted by a tab with account env (a spare
  warmed before a switch must not carry the old account).
- `tabs.json` keeps each local strip tab's accounts (`"accounts":{"claude":"3fa9c2d1"}`, only the non-default ones;
  hidden sessions are not kept yet and start under the accounts in use, rule 1542). A restored tab starts with the same accounts; an id that no longer exists falls back to the default.
- A restored Claude tab under an extra account with no saved session of its own starts a new Claude instead of looking
  up "the folder's newest free session" (that lookup reads the default account's history, rule 4).

### Shared setup in a new account folder

Before every session start under an extra account (and right after it is made), Flare links the account folder back to
the user's own setup. Never written into or moved in `~/.claude` or `~/.codex`:

- Claude folders, as directory junctions: `hooks`, `skills`, `plugins`, `agents`, `commands`, `output-styles` (each only
  when it exists in `~/.claude`).
- Claude files, as hard links: `settings.json`, `settings.local.json`, `CLAUDE.md`, `keybindings.json`. A file symlink
  needs admin here, and Claude may save a file by writing a new one and renaming it, which turns a hard link into a
  separate copy; so the links are made again before each session start: the user's own file wins, and a change made to
  the copy inside the account folder is replaced (the account folder is not where setup is edited). If a hard link
  cannot be made (another drive), the file is copied instead.
- Codex: junctions `prompts`, `rules`, `skills`; hard links `config.toml`, `AGENTS.md`.
- Not linked (login and history stay per account): credentials, `.claude.json`, `auth.json`, `projects`, `sessions`,
  history files, caches.
- Open issue: `~/.claude.json` also holds `mcpServers` (user-scope MCP servers) next to `oauthAccount`, so it cannot be
  linked; an extra Claude account starts without the user's own MCP servers.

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
