# Claude Code reads a changed live login by itself (2026-12-18)

Source: a probe run on 2026-12-18 for the live account switch (rules 1730 to 1734), on Windows 11, with
Claude Code **2.1.352** (`claude.exe`, interactive, in a hidden ConPTY). Fake logins and a fake API only: no real login
or credentials file was read. Decision: Max, 2026-12-18 ("Yes, drop the relay").

## Why it mattered

Claude Code turns Remote Control off whenever `ANTHROPIC_BASE_URL` does not point at api.anthropic.com. The binary
says: "ANTHROPIC_BASE_URL is set and does not point at api.anthropic.com ... (_CLAUDE_CODE_ASSUME_FIRST_PARTY_BASE_URL
does not apply to Remote Control.)" The relay (rules 1660 to 1664) set that variable in every Claude tab, so `/rc` and
`remoteControlAtStartup` broke everywhere.

## What the probe found

- Before each API request, a running session reads `~/.claude/.credentials.json` again **when its modified time
  changed**. New bytes with the old modified time put back were ignored; a touch with the same bytes was picked up. It
  is a check before each request, not a file watcher.
- It also reads `oauthAccount` in `~/.claude.json` again: a later call used the new account's organization id.
- Inside one turn: a login written while the model answered with `tool_use` was used by the follow-up request of the
  same turn, 50 ms later. A reply already streaming finished normally on the old login; the next request used the new.
- Near expiry (a margin of at least 150 s, probably 5 minutes) a session reads the file again whatever the modified
  time, and takes a valid login it finds there instead of refreshing. A refresh goes straight to
  `platform.claude.com`, never through a base URL.
- With the relay's variables set, the old 401 path still works on 2.1.352 (a 401, then a retry 0.55 s later on the new
  login).
- Flare's switch already does what is needed: `live_switch::make_live` writes the live file through `write_verified`
  (a temp file and a rename, so the modified time changes) and merges `oauthAccount`.

## What it means for Flare

- New tabs get no relay variables (rule 1730); the relay is a hidden fallback (rule 1731).
- A session still on the old login may refresh it and write it back right after a switch: the watch looks every 3 s
  for 5 minutes after each switch (rule 1732).
- Without the relay there are no per-call `anthropic-ratelimit-unified-*` headers: switching by itself reads the
  OAuth usage call, a tab's `rate_limit` stop and a spent status line instead (rule 1733).
- macOS: the live login there is a keychain item with no modified time. Not tested; the Mac keeps the old move.

## Caveats

- Undocumented behaviour, tested on 2.1.352 on Windows only. A later Claude Code may change it; the relay fallback
  (`flare.accounts.liveRelay` = `1`) is there for that. A cheap guard: run this probe again on new Claude Code versions.
- The static read of the binary gave no answer (Bun bytecode). Property names seen: `credentialsChangedOnDisk`,
  `lastCredentialsMtimeMs`, `lastOwnSavedAccessToken`, `pending401Handlers`. `USER_CREDENTIALS_CHANGED` belongs to the
  bundled AWS sign-in SDK, not to Claude's own login.
- **Remote Control after a switch is untested.** A running Remote Control session registered under account A may keep
  working, register again or drop when the login changes. It needs one test with real accounts, approved by Max: no
  relay, a tab with Remote Control, a switch, then a message from the phone.
