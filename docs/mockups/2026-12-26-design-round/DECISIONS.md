# Design round 2026-12-26: what Max picked

## Right-click menus (#60): variant 1 "Calm groups", changed
- **A tab:** as drawn, but without Move to top, Close other tabs and Close tabs below. Left: New tab here, New worktree tab, Rename tab, Copy (flyout), Show in Explorer, Pin folder, Manage session (flyout), Close tab.
- **Empty sidebar space:** as drawn.
- **Arrow beside New tab:** as drawn, but the other computers are no longer rows of their own. Above "Choose a folder..." stands one row with a cloud icon, "Cloud computer". It opens a subtree with the machines. A click on a machine picks a folder there; hovering over it shows its latest sessions.
- Name: Max said "remote session or remote desktop or cloud computer. Maybe cloud computer is best".

## Past sessions (#226)
- **History search: S1 "Machine label at the right"** of `sessions-2.html`. Decided. It looks and moves like the search box of the Flare Browser app and searches all machines.
- **No history icon in the title bar** (Max changed this after round 2). It is the last row of the menu of the arrow beside New tab: the clock icon and the word "History". A click opens the search popup. Ctrl+Shift+H stays.
- A click on a session in the results opens it as a new tab (a session that is already open: go to its tab). No more mockups for this.
- A click on a recent folder opens it; hovering shows its latest sessions in a flyout. Machines work the same.
- No sessions in the menu itself, no second page in the folder window, no start page for a machine.
- Sidebar groups per machine only with two or more machines: a header with an arrow, foldable. The tabs look like normal tabs, without the machine's logo.
- The folder window becomes the main way to open a folder: walk folders and see sessions in one window, maybe in three parts. No "Other folder" button. Round 2: **W4 "Recent folders at the left"** picked (places left, folders in the middle, sessions right), with two notes:
  1. The left side is the same sidebar as in Explorer, copied automatically: the folders pinned there, in their order (Downloads and Documents only when pinned), then the drives (C, D, X). Checked on 2026-12-26: `shell:::{679f85cb-0220-4080-b29b-5540cc05aab6}` lists Quick access and `System.Home.IsPinned` tells pinned from recent; "This PC" (folder 17) lists the drives; 0.4 s for both. A Mac needs the Finder sidebar instead (not checked).
  2. It must look cleaner, "sleek and professional". Round 3: `folder-window-3.html`, **W3 "Large, with cards"** picked. Decided. What Max wants in it: the darker sidebar, icons on the folders in the middle too, the agent's icon on each session, and a clear division between the parts (he missed dividers in W2). Line icons as drawn in W3.
- Later (#493): the page by day and machine, and reading a session before opening it.

## Start screen (#59)
- Variant 6 "Terminal cells". Round 2 (`start-cells-2.html`): animation **A3 "Blocks fall in"** and colours **C1 "Like the icon"** picked, so the colours follow the app icon (D1); the theme only keeps them readable. Decided.

## Voice model library (#58)
- Variant 4 "One question" is the base, changed. Round 2 is being drawn:
- A row of chips on top: Auto-detect (the default), one per language that was added, All, and a plus chip. The plus opens a list of languages. No language list shows by default, and no "None" menu.
- A chip only shows its page: the models installed for it, the one in use, and a way to add another. It never makes anything active.
- Only a "Use" button on a model card makes a model active. The card in use has a border and a corner ribbon at the top right ("In use" or "Active").
- Auto-detect remembers the model last used there. All shows every language and model.
- Changed after round 2 (this wins over the lines above): on the first visit nothing is installed and nothing is in use. **All** is the default chip, not Auto-detect. The empty page has one very big button (choose language / set up). It opens a pop-up that asks for the language: a search field, Auto-detect at the top of the list, then all languages. After the language comes the list of models for it. "Otherwise I think the design looks good." The pop-up gets its own round (`voice-setup-3.html`).
- The very big button was too much ("way too obnoxious, I wanted like normal setup"). The empty page is calm with a normal-sized button (E1 to E4 of `voice-setup-3.html`).
- Pop-up: **P5 "Sheet from the right"** (the drawer) of `voice-setup-3.html` picked. The empty page (E1 to E4) is still open.

## Final word, 2026-12-26 (wins over everything above)
- **New tab menu:** no hover menus with sessions, not for folders and not for computers. A click on a folder opens it, as today. "Cloud computer" (cloud icon, that name) opens a subtree with only the computers. A click on a computer opens the folder window (W3), where the sessions are. The last row is "History".
- **Tab groups:** G1 (header with the arrow at the right). Max did not name one; it is the header he described and my pick.
- **Voice models, empty page:** E1 (calm, normal "Set up" button), my pick; he was told and did not object.
- "That's all for the mockups so just start building now."
