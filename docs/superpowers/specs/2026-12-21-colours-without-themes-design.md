# Colours without themes: spec and plan

Date: 2026-12-21. Source: Max (chat, issue screenshot of the Background menu on Pitch), mockup
`docs/mockups/2026-12-21-colours-builder/simple.html`, code map of 2026-12-21 (four readers).

## Why

- On Pitch the Background menu showed Theme, Neutral and Deeper as one black: the names are worked out from the
  theme's own colour, and black mixed with black stays black.
- Max wants no themes: one Flare look, and every colour can be changed from there.
- Every change saves itself. No Save changes button, no Custom theme, no "discard changes?" question.

## What the person sees

Appearance page, section **Colours** (replaces section Theme). Two cards.

**Window colours**: Background, Sidebar (was Secondary), Cards (was Surface), Accent, Text, Dim text, Lines.

**Terminal colours**: Terminal background, Terminal text, Cursor, Red, Green, Yellow, Blue, Magenta, Cyan, Grey.

- Each row is a dropdown: **Flare** first (Flare's own colour), then a fixed list of named colours, then **Custom…**
  (the existing colour picker).
- Lists: Background and Accent about 20 named colours each; every other row about 12 (shades and tints of its Flare
  colour). The names are fixed colours, never worked out from another pick, so no two names paint the same colour.
- Terminal background's first item is **Same as background** (the default): the terminal follows the window
  Background.
- A pick saves at once. **Reset** shows only on a changed row and goes back to Flare. Each card has **Reset all**.
- A **terminal preview** sits under the Terminal colours card: tabs Code, PowerShell, Git, Claude. The preview has a
  fixed height, so switching tabs never moves anything (Max, 2026-12-21).
- Dropdown menus are Flare's own menu and paint in the colours in force (Max saw white browser menus in the mockup).
- Up and Down step through a dropdown (PR #435) and Tab moves from one control to the next on every settings page.

Gone: the Theme menu, Edit all colours (the editor), the Save changes button on Appearance, the switch question.

## Decisions (Max, 2026-12-21)

- Themes removed. Existing users go back to Flare: the old theme and Custom prefs are ignored and removed once.
- Bright terminal colours are worked out from the normal ones (lighter in OKLab), not rows of their own.
- Auto save everywhere on these rows.

My calls, open to change at approval:

1. **A pick is what you get.** Text, Dim text, Lines and the terminal colours paint exactly as picked; Flare does not
   lift them for contrast. Accent keeps today's lift (button text must read).
2. **Agents page Mark colours** auto-save too, so its Save changes button goes as well (it saved through the Custom
   theme, which no longer exists).
3. **Black and white of the terminal** (ANSI 0, 7, 15) stay Flare's.
4. The `--theme` start-up flag and the `theme-sample` scene go. The preset data stays in `flare-theme` for the
   colour maths tests (no user sees it).
5. Prism settings import stops importing a theme.

## How it is built

The theme is read through one funnel: `LookStore::theme_id()` then `flare_theme::look::apply_look(LookInput)`.

1. **Base.** `apply_look` always starts from the `pt-default` preset. `LookInput` drops `theme_id`, `custom` and
   `draft` and gets an overrides struct of 17 `Option<String>`.
2. **Window overrides.** `chrome_tokens_with_surface` gets a `ChromeOverrides` struct. Text replaces the raw
   foreground (everything derived follows), Dim text replaces `dim` (`dim2` and `side-dim` follow it), Lines replaces
   the line and divider ink (the Edges setting keeps its strength). Unset reads byte for byte as today, so the chrome
   oracle tests stay green.
3. **Terminal overrides.** After the base `TermTheme`: background (or the window Background), foreground, cursor,
   ANSI 1 to 6 and 8. New `bright_of(hex)` derives 9 to 14 from 1 to 6. `own_cursor` is "a Cursor is picked".
   Agent marks and diff colours follow, as they read the terminal palette.
4. **Prefs.** Window: `flare.window.{background,secondary,surface,accent,text,dim,line}`. Terminal:
   `flare.term.colour.{bg,fg,cursor,red,green,yellow,blue,magenta,cyan,grey}`. All are `ColourPref`s and in
   `LOOK_KEYS`, so a change repaints at once. On first start `flare.term.theme`, `flare.term.custom` and
   `flare.window.customColours` are removed.
5. **Page.** `appearance.rs` builds the two cards from one table of rows (id, label, sub, pref, list). New fixed
   lists in `flare-theme/src/named_colours.rs`. `actions.rs`: Choose on a colour row writes the pref (Flare clears it,
   Custom opens the picker); Reset and Reset all clear prefs.
6. **Preview.** A new Slint component `TermPreview`: four tabs, fixed height, lines of coloured text runs taken from
   the palette in force.
7. **Removal.** The theme row, editor (`ThemeEditor`), question (`AskThree`), `wall.slint`, the Save action on
   Appearance and Agents, `custom_theme.rs`, the draft and setup-state machinery in `look.rs`, and their tests.
8. **Tab through settings.** A UI test walks every page with Tab and checks that each control gets the focus once,
   in row order; any gap is fixed.

## Plan (PRs, each installed before its merge question)

| PR | What | Size |
|---|---|---|
| A | Tab reaches every control on every settings page (test, then fixes) | small |
| B | Base plus overrides in `flare-theme` and `look.rs`; new prefs; brights; old prefs removed | medium |
| C | Appearance Colours section, lists, Reset all, terminal preview; Mark colours auto-save | large |
| D | Remove the theme menu, editor, question, wall, Custom, `--theme`, scene, import rules; docs and e2e | large |

B and C ship together in one build (B alone changes nothing visible). D goes in the same build so nothing dead is
left reachable. Tests: unit tests per override (unset equals today's output), a UI test per row (pick, Reset, Reset
all), the preview's fixed height at every tab and scale, and e2e scenarios updated from `term-theme` to the new rows.
Docs: `docs/features.md` appearance part, `docs/e2e.md`, README "39 themes" line, regression rules.

## Risks

- About 200 tests name themes. Most are deleted with the code they test; the colour maths tests keep the presets.
- Picks are exact, so a person can pick unreadable text. Reset and Reset all are the way back.
