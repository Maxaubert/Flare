# Live account switch for Claude tabs, after Hats (2026-12-16)

> **Changed 2026-12-18 (Max: "Yes, drop the relay").** The relay below broke Remote Control in every tab. By default
> tabs now follow the live file alone (Claude Code 2.1.352 reads a changed login before its next call); the relay is a
> hidden fallback. See rules 1730 to 1734 and `docs/research/2026-12-18-claude-code-live-login-reload.md`.

## What Max asked for (his words, 2026-12-16)

- "go straight ahad i basically want his syste entirely all tabs cahgne, they dont close and resume etc all that stuff"
- "his system" is Hats by Filip Sushko (zyuzka), https://github.com/zyuzka/hats, MIT, read at 836ea10d (2026-11-09).
  Max asked on issue #381 for permission and credit (2026-12-15); no answer yet. MIT allows it with the notice kept.

## How Hats works (read from its source, 2026-12-16)

- One live login slot: the place Claude Code reads its login from (macOS keychain there). Every account also has a
  parked copy.
- A switch (`AccountStore+Activate.swift`): save the live login into the outgoing account's parked copy (so a refreshed
  token is never lost), write the incoming account's parked login into the live slot, and write its identity
  (`oauthAccount`) into Claude's state file. A failure rolls the slot back.
- A small relay on 127.0.0.1 (`GatewayHandler.swift`). Claude Code reaches it through three variables:
  `ANTHROPIC_BASE_URL=http://127.0.0.1:<port>`, `_CLAUDE_CODE_ASSUME_FIRST_PARTY_BASE_URL=1`,
  `CLAUDE_GATEWAY_ALLOW_LOOPBACK=1`. The relay forwards every request untouched (it never reads or changes the
  `Authorization` header, it only takes an 8-hex fingerprint of it).
- After a switch, the relay waits a settle time (35 s), then answers each session's next `/v1/messages` call once with
  401 (`GatewayRefusal.swift`, keyed by the `x-claude-code-session-id` header). Claude Code then reads its login again
  and goes on under the new account. Nothing closes.
- Switching by itself (`AutoSwitchPolicy.swift`): off by default; switch when the worn account passes 90% of its 5-hour
  window or 95% of its weekly one; pick the first account in the person's order that has room; usage comes from the
  OAuth usage endpoint with each account's own token, and also from the rate-limit headers the relay sees.

## Spike on this PC (2026-12-16, Claude Code 2.1.348, Windows)

Fake server on 127.0.0.1 that logs a token fingerprint; a temp `CLAUDE_CONFIG_DIR` holding fake login A; outside
traffic blocked with `HTTPS_PROXY=127.0.0.1:9`. The server answers the first `/v1/messages` with 401 and puts fake login
B in `.credentials.json` meanwhile.

- Request 1 carried A. Request 2, same session id, 0.6 s later, carried B. **Claude Code on Windows reads
  `.credentials.json` again after a 401.** Proven.
- With the three variables, an OAuth login sends `/v1/messages` through the relay.
- Not through the relay: the profile read (`/api/oauth/profile`) and the token refresh. They go to Anthropic directly.
- Not checked yet: an interactive session (the spike used `-p`), and what the welcome header shows after a switch.
  Task 1 of the plan checks both.

## Spike 2: an interactive session (2026-12-16, plan task 1, Claude Code 2.1.348, Windows)

Same fake server, now answering 200 with a short streamed reply; a temp `CLAUDE_CONFIG_DIR` with fake login A and a
fake `oauthAccount` A; the three relay variables; outside traffic blocked. Interactive `claude` ran in a ConPTY with no
window (pywinpty), driven by `tools/live-switch-spike/drive.py` against `tools/live-switch-spike/fake_api.py`.

- `/status` showed `a@example.invalid`. A prompt went out with A and got its reply.
- Then the server put fake login B in `.credentials.json` and B's `oauthAccount` in `.claude.json`, and answered the
  next `/v1/messages` (token A) with 401.
- The same session id sent the call again 0.6 s later with token B and got its reply. **An interactive session rereads
  its login after a 401 and goes on. The design holds.**
- For about a second the screen showed "API error · retrying in 1s · attempt 1/10", then the reply. Nothing closed.
- `/status` afterwards showed `b@example.invalid`: the identity is read again too.
- The welcome box at the top is drawn once at start and is not redrawn: it keeps the old account's name until the
  session starts again. Not fixable from outside; noted.

## Design

### The credential model (needs Max's yes: it changes what Flare touches)

- **All Claude tabs use one folder again: `~/.claude`.** The live login is `~/.claude/.credentials.json`; the live
  identity is `oauthAccount` in `~/.claude.json`. Extra account folders stop being where a tab runs; each keeps its
  account's parked login (`.credentials.json`) and identity. The default account gets a parked folder too
  (`accounts/claude/<default id>/`), made on its first switch away.
- Effect outside Flare: a `claude` typed in any other terminal also uses the account picked in Flare. This is what
  Hats does.
- A switch (one worker, one at a time):
  1. Read the live file's bytes. Its owner is the account whose email `~/.claude.json` names. Write those bytes to that
     account's parked file (a refreshed token is kept).
  2. Write the incoming account's parked bytes to `~/.claude/.credentials.json` (temp file, then rename), and its
     `oauthAccount` into `~/.claude.json` (read, change that one key, write back; the same merge as rule 1624).
  3. Read both back. If either fails, put the old bytes back and show "Couldn't switch. Still on X."
  4. Tell the relay: a switch happened.
- Flare copies login bytes; it never parses, logs or shows a token. Logs carry an 8-hex fingerprint at most.
  `accounts.rs`'s line "tokens are never read here" and PRIVACY.md change to say this.
- A refreshed token of the wrong account: a session that was still on account A within the settle time may refresh
  A's token and write it into the live file. Flare watches the live file. When its `refreshToken` is not the live
  account's, Flare parks those bytes under the account they belong to (matched by the parked file it came from, else
  by `oauthAccount` read through the usage API's profile call) and writes the live account back. The relay then
  answers that session once more with 401.

### The relay (`crates/flare/src/claude_relay.rs`, new)

- In the Flare process, on `127.0.0.1` with a port the OS picks, started at launch. Flare and StableFlare each run their
  own; a tab gets its own copy's port. No fixed port, no shell profile edits (Flare starts the tabs, so it sets the
  variables itself).
- Every new local Claude-capable tab's environment gets the three variables, unless the person already set
  `ANTHROPIC_BASE_URL` themself (then the tab is left alone and does not follow a switch).
- Forwards to `https://api.anthropic.com` (or the person's own `ANTHROPIC_BASE_URL` value from before Flare, kept).
  Streams both ways, never buffers a whole response. Drops hop-by-hop headers as Hats does. Body limit as Hats.
  Loopback only; a request whose `Host` is not loopback is refused (DNS rebinding).
- After a switch: wait the settle time (35 s, a constant), then answer each session's next `/v1/messages` or
  `/v1/complete` call once with 401 `authentication_error`. Sessions answered are remembered (up to 256) until the
  next switch.
- Reads the `anthropic-ratelimit-unified-*` headers of each answer and hands them to the usage side (for switching by
  itself), keyed by fingerprint, never the token.
- Tabs started before this build have no variables. After the install they are moved once the old way (rule 1544,
  `/exit` and resume), which gives them the variables. That old path stays only for such tabs and for Codex.
- If the relay can't start (port error), tabs start without the variables and the old move is used. Diag line, no
  popup.
- Flare quits: the tabs end with it, so no tab is left pointing at a dead port. A tab detached to another Flare copy
  keeps the first copy's port: it is treated like a tab without variables.

### Picking an account (quick view, unchanged look)

- A pick in the quick view's account menu does the switch above, then shows the toast (mockup B1, the StagedToast
  look, one line with Undo): "Switched to <account>. Tabs follow in 35 s." A switch by itself: "Limit reached on
  <account>. Switched to <account2>." Undo switches back the same way.
- Open Claude tabs follow within the settle time. No `/exit`, no resume, no scrollback lost.
- Removing the account in use: switches to the default first, then removes (rule 1607 order kept).

### Switching by itself (Max, 2026-12-16: "a toggle to auto swithc at the limit")

- Max's answers: the login swap "Yes, swap it"; no threshold settings, no reorder UI, the Settings page otherwise as it
  is; one toggle; toast B1; spec approved ("Approve, build it").
- Settings > Accounts gets one standard settings row under the table: a toggle "Switch account at the limit", off by
  default. Nothing else changes on that page.
- On: when the account in use reaches its limit (5-hour or weekly at 100%, or the relay sees a 429 with a
  rate-limit-reached header), switch to the first account in the Accounts table's order that is under 100% on both.
  None has room: one toast "All accounts are at their limit." and no switch. An account whose usage can't be read is
  tried last.
- Usage of accounts not in use: read from the OAuth usage endpoint with each parked login, every 10 minutes while
  switching by itself is on, and right after the relay sees a rate-limit header past a limit. Same endpoint and rules
  as today's quick view (approved source, `quickview-account-source`).
- A switch by itself shows its toast. After one, it waits at least 5 minutes before the next (no ping-pong).

### Codex and agy

Not changed. Codex tabs keep their account folder and are not moved. Hats has no Codex support to copy.

### Credit

- `NOTICE` (new) or the README's credits: "Live account switching is based on Hats by Filip Sushko
  (https://github.com/zyuzka/hats), MIT licence", with the MIT text. Ported code files carry a one-line header naming
  Hats.
- Settings > About gets the same line.

## Rules (docs/regression-rules.md, next free numbers)

- A pick moves every relay tab without closing it; a tab never gets two 401s for one switch.
- The live login is copied, never parsed, logged or shown; a failed switch restores it.
- The relay binds loopback only and refuses a non-loopback Host.
- A wrong-account refresh is parked and the live account restored.
- Tabs with their own `ANTHROPIC_BASE_URL` are never changed.

## Plan

Branch `feat/live-account-switch` on top of `feat/account-ui-choices` (#412), worktree `live-switch`. One PR.

1. Spike 2 (headless, fake server, temp folder): an interactive session under `CLAUDE_CONFIG_DIR` in a hidden pty
   (the flare-term recorder) gets the 401, rereads, goes on; note what its header shows. Stop and report if it fails.
2. `claude_relay.rs`: server (hyper or the HTTP stack Flare already has), streaming forward, loopback guard, settle and
   once-per-session 401, header sink. Tests with a fake upstream: forward byte for byte, stream, 401 once per session
   after settle and never before, Host guard, body limit.
3. Switch worker in `accounts.rs`: park, write, verify, roll back; the live-file watcher and wrong-account park. Tests
   on a temp home through `AccountsIo`'s fake (never the real `~/.claude`).
4. Tab environment: the three variables in `tab_host` account env; skip when the person set their own base URL; the
   old move only for tabs without them.
5. Switching by itself at the limit: policy (pure, tested like Hats' `AutoSwitchPolicy`), usage of parked accounts,
   cool-down.
6. UI: the one toggle row on Settings > Accounts and the B1 toast (`docs/mockups/2026-12-16-live-switch/index.html`).
   Theme tokens only.
7. Docs: this spec, the accounts spec's changed sections, rules, PRIVACY.md, features.md, NOTICE and credits.
8. Review workflow (break it), full tests, clippy, fmt; stage on top of the current combined build. Not installed.

## macOS (2026-12-22, Mac catch-up batch 4, rules 1931 to 1935)

- **The LiveSlot seam** (`live_switch.rs`): `Live::of_this_system` says where logins are kept. Windows keeps the
  files. macOS (`live_switch_macos.rs`) keeps them in the login keychain, through the Security framework
  (`SecItemCopyMatching`, `SecItemUpdate`, `SecItemAdd`, `SecItemDelete`), so a login is never in a program's
  arguments, a file or a log:
  - live: the generic-password item "Claude Code-credentials", account `$USER`. Only ever changed, never made (an item
    Flare made would be Flare's alone; Claude Code's own `security` reads of it could ask). No live item: no switch.
  - parked: the item Claude Code makes for that folder as its `CLAUDE_CONFIG_DIR`, "Claude Code-credentials-<first 8
    hex of the SHA-256 of the folder's path>" (an extra account's sign-in writes it); the parked default's is made by
    Flare on its first switch away.
  - identities stay in the `.claude.json` files, as on Windows.
- Park, write, read back byte for byte, roll back: the same `make_live` as Windows, through the slot.
- The watch looks at the item's modification date (`mdat`, attributes only, no secret) first, and reads its bytes only
  when the date moved, or could have moved within the second it last read them (rule 1933).
- `launch_allowed` is true on a Mac (rule 1934): live mode and the relay fallback run there as on Windows.
- Tests touch scratch items only ("Flare test <random>", made and deleted by each test, keychain dialogs off); a test
  build panics before touching an item whose service starts with "Claude Code-credentials".

### Not known yet (Max checks by hand)

1. **How fast a running Claude picks up a changed item.** Claude Code caches its keychain read; on Windows it rereads
   the file when its modified time changes (research note of 2026-12-18), on a Mac that is unmeasured. Steps, on the
   Mac, with two real Claude accounts listed in Flare and the relay off:
   1. Open two Claude tabs in Flare. In each, send `say only: one`. Note the account in `/status`.
   2. In the quick view, pick the other account. Note the time (T0).
   3. In tab 1 at once, and in tab 2 after 10, 30, 60 and 120 s, send `say only: two`, then run `/status`.
   4. Record when `/status` first names the new account, and whether any message failed (401, "please log in").
   5. Repeat once with `flare.accounts.liveRelay` = `1` (the relay answers each session once with 401 after 35 s).
   6. Afterwards run `security find-generic-password -s "Claude Code-credentials"` (attributes only, no `-g` or `-w`,
      so no secret is printed) to check that the live item is still there, and switch back to the account you started
      on.
   If a tab only follows after minutes, the relay fallback should be on by default on a Mac; write the result into
   `docs/research/` and this section.
2. **Keychain prompts.** Claude Code makes its items with `/usr/bin/security`, so their access list trusts that tool,
   not Flare. The first read or write of each item by Flare may show macOS's "Flare wants to use ... in your keychain"
   dialog (Always Allow ends it for that item). Check on the first switch; until then a declined prompt fails the
   switch with "Couldn't switch" and nothing changed. The other way round too: an item Flare makes (the parked
   default's) trusts Flare alone, so the quick view's `security find-generic-password` read of it (batch 3) or a
   Claude run under that folder may ask once. The watch reads the live item's bytes in the background after each
   token refresh, so such a dialog can also come up unasked; check whether it does after Always Allow.
3. **The parked item's name.** The suffix (SHA-256 of the folder's path) is what batch 3 confirmed for reading; a
   sign-in under an extra account's folder must land in the same item Flare parks to.

## Not done

- Remote tabs, hidden sessions: unchanged.
