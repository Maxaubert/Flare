# The chat's page and the app: what they say to each other

The chat of an agent's tab is one page in the web engine. Flare holds every chat; the page only draws one and asks for
things. This file is the contract. Change it first, then both sides. The engine behind it: [chat.md](chat.md).

**Build switch.** All chat code of the app is behind `cfg(any(test, feature = "chat"))`. The release build leaves it
out. What a new tab opens in is the setting "New tabs open in".

## Rules

- Every message is one JSON object with `t` (what it is) and `chat` (the tab's id). The page drops one for a chat that it
  does not show.
- **The app acts on the chat that a message names**, also when another one is in front by now: a `say`, a `draft`, a `stop`
  or an answer may have been on its way at a tab switch. Only what acts on the window counts from the front chat alone:
  `key`, `pick_files`, `side` and `changes` (`Req::for_window`).
- **The page sends nothing but `ready` before its first `chat`.** What is in its field then stays there, and goes to that
  chat's draft. The app never guesses a chat for a message that names none.
- An answer names its question (`id`). The app takes it only while that question is open, and not in the first 500 ms.
  The page's own buttons wait 600 ms.
- Text is data. The page makes text nodes, never HTML from it. No network, no frames, one script with a nonce.
- The app checks each message against the closed list below, with its size limits. Anything else is dropped.
- Nothing of a message goes to a log: only `t`, sizes and times.

## How the page is shown

The window has one view for every chat (`Slot::chat`, `crates/flare/src/web_ctl/chat.rs`).

- **The document** is one text: `WebCtl::set_chat_doc`. The host serves it at `https://flare-chat.local/index.html` and
  refuses every other request, so nothing else can load, not even from that address. Its own `<meta>` policy with
  the nonce stays; the host adds one that lets only inline code and `data:` and `blob:` pictures in.
- **Both ways.** The page sends `chrome.webview.postMessage(JSON.stringify(message))`, a string, never an object. It
  hears `chrome.webview` `message` events whose `data` is the object. The app sends with `WebCtl::chat_post` and hears
  the raw text through `WebCtl::set_chat_hear`.
- **A page that ended comes back once by itself**, after half a second, and `ready` comes again. The page is then new and
  empty. When it ends once more, its place says so with Try again. Only that click gives it one more time by itself, so it
  cannot go round and round. A page that could not start (no Runtime, a failed load, no `ready` in 30 s) waits for the click.
- **One call fills the page:** `WebCtl::chat_show(tab, theme, chat, draft)` sends `theme`, `chat` with `all`, `draft` (with
  its files), and then what was typed meanwhile. In another order the draft would take letters away. **A real chat always
  gets `draft`, with an empty `text` when it has none:** the page waits for it to put back words for a card that went
  meanwhile. Only the test page has none. `focus` comes last, by
  itself. Until then the page gets no keyboard, and what the person types is held. `WebCtl::chat_wants` says which chat the
  page should draw and does not.
- **The page is on screen only while it draws a chat.** Before the first `chat`, also after a crash, its place says that it
  starts. So nobody types in a page that could not say whose text it is.
- **Held keys** arrive as `insert` and `edit`, in order, before or after `focus`. Enter among them is a new line and never sends.
  The page has to take both while it is hidden. Undo, redo, copy and cut are not sent: they work only with the keyboard
  in the page.
- **A refused link or a dropped file changes nothing:** the page stays as it is.

## App to page

| `t` | Fields | What it does |
|---|---|---|
| `theme` | `dark` (bool), `tokens` (`accent`, `onAccent`), `font_px` | The page has its own dark and light colours. The app gives the accent, the colour on it and the text size (14 is the size the page is drawn for) |
| `chat` | `all`, `from`, `len`, `set`, and the head fields below | The chat's state. `all`: forget what you had. `from`: the first item the page has (200 at once, 200 more for each `older`). `set`: `[index, item]` for each item that is new or changed. An index is a number that an item keeps, also when older ones come in above it. It begins at 0 in a new chat, and far above that in one that goes on with a session (`Chat::first`): what was said before gets the numbers below. An answer can come in above a message that waits: both are in `set` then, each with its new index, and the message keeps its `id`. `len`: one more than the last index. With `len` equal to `from` there is no item |
| `append` | `item`, `part`, `text` | More text at the end of a text part, so a long answer is not sent again. A `part` one past the last is a new text |
| `steps` | `item`, `part`, `set`: `[index, step]` | Steps of an answer that is being written, new or changed. A `part` one past the last is a new group. So a turn with hundreds of steps does not send them all again for each one. Both come after the `chat` of the same news, in the order of the parts |
| `draft` | `text`, `files` | The draft of this chat, sent when the page changes to it. The page takes the text once for each change: what was typed before it came stands right behind it, and the page sends the whole as `draft`. When the same chat is sent anew (`all`), the page's own text stays, and an answer that is being typed goes on in its own field. A draft that is older than what the page said in the second before it left the chat does not win: the switch away and back was faster than the app |
| `insert` | `text` | Put text in the field at the caret (dictation, notes). Never sends. While a question takes no words, the text goes to the end of the message that was put away |
| `edit` | `key`, `shift`, `word` | A key that the window got in the page's place, for the field: `Backspace`, `Delete`, `ArrowLeft`, `ArrowRight`, `Home`, `End`, `ArrowUp`, `ArrowDown`, `PageUp`, `PageDown` or `SelectAll`. `shift: true`: it selects. `word: true`: by words, and with `Home` and `End` the start or end of the whole text |
| `files` | `files` | The attached files now: `{id, name, kind: "image" or "file", bytes, thumb}`; `thumb` is a small `data:image/png` |
| `focus` | | The field takes the keys |
| `hold` | `ms` | Answer buttons wait this long before they take a click. Sent when the chat comes back from behind a terminal tab: the page drew it all the time and heard all of it, but the person did not see it |
| `copied` | `ok` | The answer to `copy` |
| `unsent` | `all`: `[{id, text, files: [name]}]` | Messages that the agent never took, because a stop or its end came first. Each comes once, after the `chat` that marks them. The page puts the texts in an **empty** field, with an empty line between two. If there is text in the field, that text stays and the messages only keep their mark in the chat. The app sends `files` too when it still has them. If another chat is in front, the app adds the texts to this chat's draft and sends no `unsent` |

Head fields of `chat`: `agent` (`claude`, `codex`), `title` (the name that the person gave the tab, else the first message on one
line and cut at 60 characters, also when that one is not loaded yet, else empty: the page says "New chat" then. Never the folder again), `folder` (its last part), `state` (`idle`, `working`,
`needs`, `starting`, `failed`), `since` (ms the turn has run, while it works), `error` (a line, for `failed`), `model`
(the pick shows at once, and the one before comes back when the agent refuses it; it is the id of the row that is on, or the agent's own id when no row fits), `model_name` (what stands by the
field: "Opus 5.6", never an id that has such a name), `models` (`[{id, name, about}]`), `mode` (the one that is on, or that the next start is given. Empty: nobody
knows it yet, and the page says "Mode" and not a guess), `modes` (`[{id, name, about}]`; the one that is on is always among them), `context` (`{used, max}` or null), `commands`
(`[{name, about, args}]`), `offers` (how far that list is: `none`, `asked`, `ready`, `failed`), `asks`, `switch` (`none`, `ready`, `waits`), `loading` (what was said in the session before is being read, and none of it is here: no greeting and no "New chat" then), `older` (more items can be loaded, from the app or from the disk), `plan`
(`{steps: [{text, state: "todo" | "doing" | "done"}]}` or null). **A field that is null or empty means the page shows
no control for it.** There are no dead buttons.

### Items

- `{k: "me", id, text, files: [name], waits, unsent}`: the person's message. `waits`: the agent has not taken it yet.
  `unsent`: it never took it. It may still do so: then `unsent` is false again, and the page takes the text out of the field
  when it still stands there as it was, also when another chat was in front meanwhile.
- `{k: "ai", parts, end, error, took}`: an answer. `parts` keeps the order in which things happened:
  - `{p: "text", text}`: Markdown.
  - `{p: "steps", steps: [{id, kind, title, input, cut, ok, diffs}]}`: steps with no text between them. `kind`: `read`,
    `search`, `run`, `edit`, `web`, `agent`, `other`. `ok`: null while it runs. `input`: `[[name, value]]`, without the
    raw texts of an edit. `cut`: the input is not whole. `diffs`: one for each file,
    `{path, add, del, more, lines: [[sign, old, new, text]]}`. `add` and `del` count all lines, `lines` has 400 at
    most (`more`: there are more). A line number is null when the tool does not say it (Claude's edits). A moved file has both names in `path`, and a file with no changed line has no `lines`.
  - `end`: null while it is written, then `done`, `stopped` or `failed` (with `error`). `took`: ms of the turn. Null for an
    answer that a message cut in two, and when it is not known: the turn's last answer has the time.
- `{k: "asked", all: [[question, answer]]}`: questions that were answered, where they were asked. An empty answer: it was
  skipped. For a secret question the answer is the word "Answered", never the answer itself. What the agent says next is an
  `ai` item of its own, and the time of the turn stands at the last one.
- `{k: "note", text}`: a line of Flare's own. Also what was refused: a form that no chat can show, a model, a mode. Also
  when a used-up limit resets.

A kind that the page does not know is drawn as nothing.

### The field

- One message for each chat. A question takes the field and the message waits. Words for a permission or a plan that goes
  away unanswered become a part of the message, after an empty line. Words for a question of the agent do not: they may be
  secret.
- Words for a card, answers and picks that were not sent live in the page alone. They are there again after another chat, but
  a crash takes them: an answer can be secret, so it is never sent as a draft.
- "/" as the first word opens the menu. `offers` says what stands there while the list is empty: "Looking for commands" or
  "The commands could not be read." With `ready` and no command there is no menu. A command that is typed in full is sent
  with Enter; Tab completes one.
- The field and the open menu name the row that the keys are on (`aria-activedescendant`). A mode is said when it is on, a
  new note when it comes.

- **The field takes the keys when a card or a menu is answered**, and when a button that has them goes with its card. The next
  Enter is for the field then, never for another card.
- **A question that ends by itself takes no key into the message.** While somebody types in it, the field stays as it is, hidden
  when the answer is secret, and Enter does nothing. After a pause of 1.5 s the message is back. For 600 ms after that, and after
  any card that went by itself, Enter sends nothing. A question that the person answered or stopped gives the field back at once.
- An open menu keeps the keys on their row when another list comes.

### Questions (`asks`)

- `{id, kind: "permission", tool, title, detail: [[name, value]], for_chat: [line], words}`. `for_chat` empty: no
  "Always allow this session". `words`: a no can carry words. The command is shown whole.
- `{id, kind: "questions", questions: [{header, text, options: [[label, about]], many, free, secret}]}`
- Flare's own question about a folder is a `permission` too: `tool` is `folder`, `for_chat` is empty and the id begins with
  `flare-folder-`. The app answers it itself.
- `{id, kind: "plan", plan, detail, modes: [{id, name}]}`: Markdown, and the modes a yes can start. A `reply` with
  no `mode` goes on in the mode from before the plan (`Talk::after_plan`).

## In Rust: `flare_chat::page`

`document` makes the page, `parse` reads its messages, `Theme::message` and `Sent` make those above. One `Sent` for each
page: `show(chat)` when it changes to a chat or was loaded anew, then `news(&chat, &head)` after each change, and `older`
for the message of that name. `page::unsent` makes that one from `Chat::take_unsent`. `Head::takes(&chat, id, &reply)`, with the head of the chat that the message names, says if an answer may go to the tool. `Chat::tick(now)` comes
before each of them. `draft`, `insert`, `files`, `focus`, `hold` and `copied` are plain: the app makes them itself.

The page in a browser, with a fake app: `node tools/chat-page/build.mjs <folder>`, then open `chat.html?play=done&t=dark`
there (the names are in `tools/chat-page/chats.js`). Its tests, in a headless Edge: `node tools/chat-page/test.mjs`.

## Page to app

| `t` | Fields | Limit |
|---|---|---|
| `ready` | | The page is loaded: the app sends `theme`, then `chat` with `all` |
| `say` | `text`, `files` (ids) | 200,000 characters. While a turn runs it goes into that turn. The app forgets the chat's draft and its attached files: no empty `draft` follows. An empty text is dropped |
| `stop` | | |
| `reply` | `id`, `how`: `allow`, `chat`, `deny`; `words` with `deny`; `mode` with `allow` of a plan. When the question is gone by now, `words` must not be lost: the chat in front gets them as `insert`, one behind in its stored draft | `words` 20,000 characters |
| `answers` | `id`, `answers`: a list of picks for each question | 20 questions |
| `model`, `mode` | `id` | One of the ids in the head. Shift+Tab in the field asks for the next mode, but never for `bypassPermissions`, and for none while `mode` is empty. The app takes only what it offers |
| `draft` | `text` | What is typed and not sent, at most every 300 ms, and at once before another chat takes the field. While a question has the field it is the message that was put away, never the answer. A crash can take the last 300 ms of it |
| `paste` | | The clipboard holds no text: the app looks for a picture and answers with `files` |
| `drop_file` | `id` | Take an attached file away |
| `pick_files` | | The app opens its file window |
| `link` | `url` | `http` and `https` only |
| `open` | `path`, `line` | A file link. The app checks the path |
| `copy` | `text` | |
| `older` | | The items before the first one. They come as a `chat` with a smaller `from`, or `older` is false in the next one: nothing more can be read. While a part is read from the disk a second `older` does nothing |
| `commands` | | The person typed "/" and `offers` is `none` or `failed`, or opened the model menu and it is `none`: the app reads the lists of commands and models. Once for each "/", also when it fails |
| `side` | `to`: `terminal` | The switch. `stop: true`: stop the turn and switch. `cancel: true`: stay |
| `changes` | | Open the Changes panel |
| `key` | `code`, `mods` | A key the page does not use, for the app's shortcuts |

One message from the page is 1 MB at most.
