# Design round of 2026-12-26: spec and plan

The owner picked these from mockups on 2026-12-26 and said "just start building now". The picks are fixed. Mockups (not in git) are named by page and variant. Where a mockup shows something else, this text wins.

## 1. Start screen (#59)
- The mark and the title become the word FLARE built from blocks: 9 x 11 px blocks on a 10 x 12 px grid, 339 px wide, as wide as the list. The list, its keys and the footer do not change.
- **Motion:** the blocks fall in and pile up into the word once when the screen opens (mockup A3). Then nothing moves and nothing is drawn. Reduced motion: the finished word at once.
- **Colours** follow the app icon: letters take the icon's background colour, the feet its two flame colours (C1). Black, white or grey that would not show becomes the theme's text colour. A black flame on a bright icon is white hot on dark themes and stays black on light ones. Other colours are made lighter on dark themes and darker on light ones until they reach 3 to 1. Yellow on a light theme stays yellow with a thin edge in the text colour. One pure function, tested over every icon and every theme.
- A change of theme or icon recolours the word at once.

## 2. Menus (#60)
- **A tab:** New tab here, New worktree tab | Rename tab | Copy (flyout: folder path, branch name, session ID), Show in Explorer or Finder, Pin folder | Manage session (flyout, as now) | Close tab. Rows that plugins or a pull request add keep working. Lines only between groups. Move to top, Close other tabs and Close tabs below are not in the menu.
- **Empty sidebar space** (new): New tab, Choose a folder..., Reopen closed tab | Second line (flyout with the choices of Settings > Tabs), Hide sidebar | Settings.
- **Arrow beside New tab:** Cloud computer (cloud icon; a flyout with the linked computers, only when there is one), Choose a folder... | the folders with their pins | New worktree tab, Reopen closed tab | History (clock icon, last row).
- A click on a folder opens it. A click on a computer opens the folder window on it. No sessions in any menu.
- **Rename tab:** the name is typed in place in the sidebar, Enter keeps it, Escape does not, an empty name gives the automatic name back. It is saved with the tab.
- The Mac's own menus get the same rows where they have them today.

## 3. Past sessions on every computer (#226)
- One data layer lists past agent sessions: title, last words, folder, branch, agent, time, and whether a tab holds it or it works now. By folder, newest first, or by words. It reads what the present session search reads.
- A linked computer answers the same through a new host method, only when it says it can. An older Flare there: one quiet line, never an error window. Answers are bounded in number, length and time.
- Titles and words are shown only while a window that needs them is open, and are never logged.

## 4. History search
- The present search sheet gets the look and motion of mockup S1: 640 px, high in the window, rounded, latest sessions before you type, two-line rows, the computer's label at the right. With no linked computer there are no labels.
- All computers are searched together. This computer's results come at once, the others' when they answer. One that does not answer gives one quiet line with "Try again".
- Enter or a click opens the session as a new tab on its computer. A session a tab holds: go to that tab. Ctrl+Shift+H and the History row open it.

## 5. Folder window
- Mockup W3 "Large, with cards": darker places at the left, folders with icons in the middle, sessions as cards with the agent's icon at the right, "New tab here" at the top right. Clear dividers between the three parts. No Cancel button: Escape or a click outside closes it. For Choose a folder... on this computer and for every linked computer. It replaces the present folder window.
- **Places on Windows** are copied from Explorer each time the window opens: the pinned folders of Quick access in their order (not the recent ones), then the drives. On a Mac: the Finder sidebar's folders if they can be read without a permission question, else the usual ones, then the volumes. A linked computer sends its own.
- One click goes into a folder. Keys: arrows, Enter, Backspace up, letters jump, Ctrl+Enter new tab, Tab next part, Escape closes. States: loading, no answer, no sessions, long names, many folders.
- Everything slow is off the UI thread.

## 6. Computer groups in the sidebar
- Only when open tabs are on two or more computers. Header (mockup G1): logo, name, arrow at the right; "Offline" beside the name. Tabs inside look like normal tabs without the computer's logo.
- A folded group shows on its header the marks of its tabs (needs you, working, finished, failed) and their number; if the front tab is inside, the header is tinted. Folded groups are remembered. Tabs are dragged inside a group, groups by their header. Ctrl+Tab still reaches every tab.

## 7. Voice models (#58)
- Settings > Dictation gets a row that opens the page "Voice models" with a back row. It replaces the Speech models card and the Spoken language setting.
- **Chips:** All (first and default), the added ones (Auto-detect or a language), then plus. A chip only shows; only "Use" on a card makes a model active. One model is in use. Its card has the accent border and a diagonal corner ribbon "In use" (R1).
- **Cards (M5):** the installed models, last a dashed card "Add a model".
- **Nothing installed:** calm page (E1): small microphone, "No voice model yet", "Choose your language and then a model.", a normal "Set up" button.
- **Setup (P5):** a drawer from the right. Language first: a search field, Auto-detect on top, all languages. Then that language's models, the best for this PC first, with size and speed. Download with progress and cancel, shown in the drawer and on the page. Then "Use".
- The model in use with its chip also sets the language: Auto-detect listens for any, a language only for that one. Someone who has a model and a language today keeps both. The model in use cannot be uninstalled. Parakeet detects the language itself, so it is only under All and Auto-detect.
- **New models**, pinned by commit and SHA-256 (Apache 2.0, checked on 2026-12-26 at Hugging Face): NB-Whisper Large, Medium, Small, Base (Norwegian, also English) and KB-Whisper Large, Medium, Small (Swedish). No made-up numbers: speed words come only from facts the app has.

## Plan
1. Four lanes at the same time, each on its own branch: A = 3, then 4 and 5; B = 2 and 6; C = 7; D = 1. B calls two entry points that A fills: open the folder window on a computer, and open History.
2. Every lane has unit and window tests, and a scene drawn off screen that is compared with the picked mockup: dark theme, light theme, long names, empty state.
3. Join in one branch, rule numbers from 1989, every gate green, a review with fresh eyes, fixes.
4. One pull request, a build for the owner to try, then the merge question.

Not now: a page by day and computer, and reading a session before opening it (#493).
