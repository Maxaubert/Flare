# accesskit_windows 0.34.0, patched for Flare

This is accesskit_windows 0.34.0 as published on crates.io (MIT OR Apache-2.0), used through `[patch.crates-io]` in the
workspace `Cargo.toml`. Only `src/` (without its tests), the README and a trimmed `Cargo.toml` (no examples or
dev-dependencies) are kept. The first commit of this folder is the published source, so the diff after it is the patch.

The version must be the one Slint uses (`i-slint-backend-winit` to `accesskit_winit` to this crate). When a Slint update
moves it, cargo says that the patch is not used, and the terminal's element is gone: take the new version here too.

## The change: one element of the application's own (issue #70)

A window has one root provider for UI Automation. AccessKit answers `WM_GETOBJECT` with its own, which holds Slint's
controls only, and Slint gives no way to add to it. The terminal is not a Slint control, so a screen reader or a
magnifier found nothing where the keyboard was.

`src/embed.rs` is new: `set_embedded(hwnd, element)` gives a window one element, `root_of(hwnd)` gives the element its
root (nothing until a tool has asked for it), and `last_child_of_root(hwnd)` gives the neighbour before it. The rest
only asks it, and each place is marked `Flare:`.

- `src/node.rs`: the element is the root's last child (`Navigate`), has the focus while it says it has the keyboard
  (`GetFocus`), and answers for a point that no control covers (`ElementProviderFromPoint`).
- `src/adapter.rs`: `handle_wm_getobject` notes that a tool has asked for the root. `QueuedEvents` notes whether it
  tells that the root has the focus, and `raise` then says so to the element last (`Embedded::focus_told`): AccessKit
  does not know that the element has the keyboard, and a tool would stay at the window. This is so when Slint's tree
  arrives after a tool's first question, and after a move, a resize or a system menu.
- `src/subclass.rs`: the entry goes with the window, or with the adapter when that goes first.
- `src/text.rs`: a range that a tool passes to another range is checked to be AccessKit's own (`own_range`), and any
  other is an invalid argument. Upstream casts without a check, because it takes itself for the only provider in the
  process.

Without an element every answer is upstream's. AccessKit's own nodes, their order and their events do not change. The
element is never called with AccessKit's tree lock or the registry's lock held, so it may call back.

Held by `crates/flare-win/tests/uia_embed.rs`. Drop this copy when AccessKit takes an element from outside its tree.

## The licence files

The published crate has none. The texts here are copied from the repository's `THIRD-PARTY-NOTICES.md`:
`LICENSE-APACHE` is the text of accesskit_winit, `LICENSE-MIT` is the one listed for this crate (a template with an
open copyright line), and `LICENSE.chromium` is the Chromium licence as BoringSSL gives it (its year is 2015). The
copyright lines for this crate are at the top of each source file.
