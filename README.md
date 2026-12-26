<div align="center">
  <img src="docs/assets/flare-icon.png" alt="Flare logo" width="128">

  # Flare

  A fast native terminal for AI CLIs on Windows and macOS.

  [![Windows release](https://img.shields.io/github/v/release/Maxaubert/Flare?style=flat-square&color=ff4800&label=windows)](https://github.com/Maxaubert/Flare/releases/latest)
  [![Windows 10 | 11](https://img.shields.io/badge/Windows-10%20%7C%2011-ff4800?style=flat-square)](#build)
  [![macOS 15+](https://img.shields.io/badge/macOS-15%2B-ff4800?style=flat-square&logo=apple&logoColor=white)](#build)
  [![Rust](https://img.shields.io/badge/Rust-Slint-ff4800?style=flat-square&logo=rust&logoColor=white)](#dependencies)

  [![Licence: proprietary](https://img.shields.io/badge/licence-proprietary-ff4800?style=flat-square)](LICENSE)

  [Download for Windows](https://github.com/Maxaubert/Flare/releases/latest/download/Flare-win-Setup.exe) · [Releases](https://github.com/Maxaubert/Flare/releases) · [Features](docs/features.md) · [Rules](docs/regression-rules.md)
</div>

Written in Rust with Slint. A port of Prism Terminal.

Design: [docs/superpowers/specs/2026-10-17-flare-design.md](docs/superpowers/specs/2026-10-17-flare-design.md).
Plan: [docs/superpowers/plans/2026-10-17-flare-roadmap.md](docs/superpowers/plans/2026-10-17-flare-roadmap.md).
What "done" means: [docs/parity.md](docs/parity.md). Rules: [docs/regression-rules.md](docs/regression-rules.md).
Test mapping: [docs/test-port.md](docs/test-port.md).

## Features

- Terminal tabs with a shell per tab, restore and single instance. One Flare look, with a pick for each window and terminal colour.
- Updates (one click, per user, switched off for now), the Explorer verb "Open in Flare", and a local diagnostics log (`cargo diag`; nothing leaves the PC).
- Selection on the grid: character, word, line and block (Alt drag), drag scroll and Shift to extend.
- Copy (Ctrl+C with a selection, the Copied badge, OSC 52), paste (Ctrl+V, Ctrl+Shift+V, right-click Paste) and file drop (a quoted path, never Enter).
- Find in scrollback (Ctrl+F, Ctrl+Shift+F) with highlights, the count and wrap-around.
- Links: web links and OSC 8 links, and file paths a session writes between `⟦` and `⟧` (a `:line` opens the file at that line), painted and opened by a left click through an allowlist.
- A terminal right-click menu that fits what was clicked.
- Attach files or a folder from that menu: the system picker opens and the quoted paths go into the prompt, never Enter.
- Panels: a click on a path to a picture or a text file (or "Show in side panel" in its right-click menu) shows it beside the terminal, per tab, behind a draggable splitter (fit, click for 1:1, scroll, a checkerboard under transparency; long text lines wrap, with a button in the header to turn that off). Ctrl+Shift+P shows or hides it and Ctrl+Shift+O moves the keys; Settings > Terminal > Links turns it off. While a tab's panel is closed, a faint round button in the terminal's top right opens a small menu when you point at it: Browser, Device, Files, Open a file... and Last panel. The panel's header has an "Open in" button that hands the file to its default app, or the page to your browser.
- Files: the panel can list the tab's folder as a tree, with a filter by name. A click shows a file beside the terminal, code in colours and scripts as text only, never run. Not for remote tabs or network folders.
- Agent tools: Claude in a Flare tab can show an image, a file or some text in that tab's panel (`show_image`, `show_file`, `show_text`, `open_page`, `close_panel`) through a local, per-user, per-tab control channel and the bundled `flare-mcp.exe`; no setup, nothing leaves the PC. The contract is `docs/surfaces/protocol.md`.
- Web panel: a real browser beside the terminal (Microsoft Edge WebView2, already on Windows 11), per tab, with an address bar, back, forward and reload, the page title in the header, local video at full speed and the same splitter. It hides behind Flare's own menus and dialogs (a still of the page stays in its place), the page gets its keys with Ctrl+Shift+O and gives them back with a second Escape, a page cannot open a window or ask for a permission, a download waits for your yes before anything is saved, and only http and https addresses open. Claude opens a page with `open_page` and then uses it as you would: `browser_look` gives it a screenshot and a numbered list of the page's controls and text, and `browser_click`, `browser_type`, `browser_press`, `browser_scroll`, `browser_wait` and `browser_navigate` act on those numbers, in Flare's own browser instead of your Chrome. A ribbon in the panel's head says "Claude is using this page" while it works, and your own click or key in the page stops it at once (a quick tap too). It also works in a tab that is behind, and hidden characters in a page's text (Unicode tag characters and the like) never reach the agent. Running scripts in the page (`browser_eval`) stays off until you switch on "Let agents run scripts in pages" in Settings. Type `/browser` (or `/browser docs.rs`, `/browser rust lifetimes`) in Claude to open a page or a Google search there and browse it yourself; Claude is told which page the panel shows when you next write to it, and `browser_state` lets it check. Without the runtime the panel shows the download link and nothing else changes.
- Session bridge (optional plugin, off until you turn it on): an outside assistant such as a ChatGPT dot, through OpenAI's Secure MCP Tunnel, can list your Claude sessions, answer their questions (whole forms: one option, several options, a typed answer, then the review) and permission prompts (allow once or deny only, never "don't ask again") and send them a message. Flare checks every answer against the prompt on screen and logs every answer and message. Setup: `docs/session-bridge.md`.
- Changes panel: review what an agent changed beside its terminal, from the right-click menu (or Claude itself, with `panel.open`). The header picks what you see: This session (the files Claude edited, each edit as a diff), Not committed (staged, unstaged and new files of the tab's folder, whoever changed them) or This branch (against where it left the main branch, with no fetch). Select lines of a diff, write notes on them, and "Send to agent" puts all the notes in the agent's empty prompt without pressing Enter. It works with the mouse and with the keys: the arrows, Enter to open a file, Space to select a line, Delete to take the newest note away and Ctrl+Enter (Cmd+Enter on a Mac) to send. The panel only reads: it never stages, reverts or commits. Flare reads the session's transcript and git on a worker only while that panel is open, and nothing leaves your PC. Tabs on another machine have This session only. `convo.state` on the control channel gives Claude its own tab's summary.
- Live preview and notifications: when a tab starts a local site (`http://localhost:5173/`), a Preview chip opens it in the web panel; a question from an agent you are not looking at shows a Windows notification with the tab's name and the question. Each has a switch in Settings (Offer previews of local servers, Notify me when an agent asks); nothing leaves your PC. Three more switches, off by default, notify you when such an agent finishes, fails or stops at its usage limit.
- Mini-apps and diagrams: Claude can show a small page it writes (a chart, a calculator, an explainer, a 3D viewer) with `show_html`, or draw a Mermaid diagram with `show_diagram`, in the panel beside the terminal. A page runs in a sandbox of its own: a browser profile of its own that keeps nothing, a host name of its own, a policy that blocks everything that would leave the page, no navigation and no new windows. It has no network unless Claude asks and you switch on "Let mini apps use the network" in Settings (off by default). Claude can look at its own page with `browser_look` and use it. A diagram that does not parse comes back to Claude as Mermaid's own error. Closing the panel ends the page and removes its files.
- Device panel (a Mac with Apple silicon and Xcode): a live iPhone simulator beside a tab, headless, at 60 fps with no CPU copy, that you and Claude can use; Claude's `device_*` tools boot it, look at its screen and tap, swipe and type, with a finger dot you watch, and your touch takes over at once.
- Sidebar quick view: your Claude 5-hour and weekly limits, agents working, CPU, RAM, GPU and more as ticks or dials at the foot of the sidebar; click it to choose what it shows. It also shows Codex's and Antigravity's limits. With more than one Claude or Codex account the list you open has every account's limits, and each limit says whether it will last. Flare reads them with the login each tool already keeps on your computer ([docs/quick-view.md](docs/quick-view.md)).
- Session search: Ctrl+Shift+H finds any Claude session on this computer, open or past, by words said in it, and goes to its tab or resumes it in a new one.
- Git worktree tabs: "New worktree tab" in a tab's menu makes a git worktree and opens a tab in it; Settings > Tabs lists your worktrees and removes one only when no work is lost.
- Second shell: Ctrl+Shift+J opens a plain shell under the agent, in the same tab and folder. Drag its top edge to size it, press the keys again to hide it; it keeps running.
- Plugins: anyone can add to Flare with a folder and a `plugin.json`: badges and progress on tabs, sidebar sections, buttons on tabs and in menus, a bar under the terminal, a panel, a hidden background page, tools Claude can call and, if you allow it, a program of its own. Install one from a zip file or an `https` address in Settings > Plugins, where it arrives off and shows what it asks for in plain words (typing into your terminals and running a program are marked full control); update and remove it there. Pages run in a sealed browser profile per plugin with no network unless it asks for `network`. Samples are in `sample-plugins/` (to-dos, a browser badge, what next, a player bar, session buttons, weighted progress); the contract is [docs/surfaces/plugins.md](docs/surfaces/plugins.md). Protocol 1 mods (`mod.json`) keep working ([docs/surfaces/mods.md](docs/surfaces/mods.md)). Claude itself can put a badge or a progress on its own tab with no plugin (`set_tab_badge`, `set_tab_progress`).

Details and the tests that hold each one: [docs/features.md](docs/features.md).

## Build

```
cargo build
```

## Test

```
cargo nextest run --workspace
```

Also run `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` and
`cargo deny check` before a PR.

The end-to-end suite drives the built release exe (offscreen, one profile per scenario; see [docs/e2e.md](docs/e2e.md)):

```
cargo build --release -p flare --target-dir <TARGET>
cargo run -p flare-e2e --release --target-dir <TARGET> -- --exe <TARGET>\release\flare.exe [names]
cargo run -p flare-e2e --release --target-dir <TARGET> -- perf all --exe <TARGET>\release\flare.exe
```
The performance bar, its method and the M10 verdict are in [docs/performance.md](docs/performance.md); the scaling images are in [docs/screenshots/m10/dpi/README.md](docs/screenshots/m10/dpi/README.md).

To read the diagnostics log after a run: `cargo diag` (the newest problems, with the crumbs before each), or `cargo diag -- --since 10m --all`. The flags and what each stall kind means are in [docs/diagnostics.md](docs/diagnostics.md).

## Dependencies

Each dependency is listed here with its reason, and has an entry in `THIRD-PARTY-NOTICES.md`
(generated with `cargo about generate about.hbs`) in the same PR.

- `slint`: the window, frameless chrome and widgets; its femtovg-wgpu and software renderers show the grid.
- `slint-build`: compiles the `.slint` UI files at build time.
- `wgpu`: the GPU painter; the same wgpu version Slint's `unstable-wgpu-30` uses, so one device is shared.
- `cosmic-text`: text shaping and layout for the glyph rasteriser (brings in `swash` for glyph bitmaps).
- `unicode-width`: the display width of each character, so wide cells take two columns.
- `png`: writes the `--screenshot` image.
- `image` 0.25.10 (MIT OR Apache-2.0; default features off, only png, jpeg, gif, bmp, webp and ico): decodes the pictures a panel shows and, since Surfaces stage 3, the still of a web page (a PNG) that stands in for the page while a menu is open, on a worker thread (Surfaces stage 1). `png` and `jpeg` were already in the build through Slint; the others add `gif` and its small helpers.
- `webview2-com` 0.39.1 (MIT; with its `-sys` and `-macros` crates; released 2026-03-11): the COM bindings to WebView2, the browser engine of the web panel (Surfaces stage 3). The `-sys` crate links Microsoft's static loader (`WebView2LoaderStatic.lib`, BSD 3-Clause, listed under "Bundled binaries" in the notices), so no `WebView2Loader.dll` ships. Flare never installs or updates the runtime; Windows 11 has it, and without it the panel shows a download link. It uses the `windows` crate already in the build (`=0.62.2`).
- `url` 2.5.8 is now also a direct dependency of `flare-surfaces`: the web panel's address checks (scheme, host, no login in the address).
- Mermaid 11.17.2 (MIT, released 2026-08-25; `assets/mermaid/mermaid.min.js`, the official npm build kept unchanged, with its licence and `assets/mermaid/README.md`): draws the diagrams `show_diagram` asks for (Surfaces stage 5). It is a vendored JavaScript file, not a crate: compiled into `flare.exe` with `include_bytes!`, never fetched, run only inside a mini-app's sandbox with no network. It bundles Mermaid's own dependencies (d3, dagre, cytoscape, DOMPurify and others); the hand entry in `THIRD-PARTY-NOTICES.md` (from `about.hbs`) names them. `sha2` is now also a dev dependency of `flare`, only for the test that holds the file's hash.
- three.js 0.170.0 (MIT, released 2024-10-31; `assets/three/viewer.js`, built once with esbuild 0.24.0 from `tools/model-viewer/`, with its licence and `assets/three/README.md`): draws the models `show_model` asks for (issue #36). Compiled into `flare.exe` with `include_bytes!`, never fetched, run only inside a mini-app's sandbox with no network.
- Flare Selawik (SIL OFL 1.1; Selawik 1.01 by Microsoft, released 2015-12-08, line metrics set to Segoe UI's and renamed; `assets/selawik/`, with its licence and README): the macOS UI face (rule 1232), compiled into the Mac build only with `include_bytes!` and registered through Slint's `unstable-fontique-011` feature. Windows keeps Segoe UI and never carries it.
- `pollster`: blocks on wgpu's async setup from synchronous startup code.
- `bytemuck`: casts glyph and vertex data to bytes for GPU upload.
- `log`: the logging facade used across the crates.
- `env_logger`: prints the log to the console when run from a terminal (`RUST_LOG`).
- `windows-sys`: the Win32 calls Flare makes directly (console, process memory, threads, the startup error box; M3 adds the named pipe and its DACL for the single-instance hand-off, the security identity checks, the clipboard, the shell open verb, DPI and the monitors for the window position; M4 adds the DWM backdrop and border calls and the Windows build number; M6 adds `Wdk_System_Threading`, the native process snapshot with command lines that the agent poll reads, off the UI thread).
- `windows` 0.62.2: the taskbar overlay badge (`ITaskbarList3`); already in the build graph through Slint's accessibility stack; M8 reuses it for GSMTC. Surfaces stage 7 adds its `UI_Notifications` and `Data_Xml_Dom` features (no new crate, nothing new in `Cargo.lock`) for the Windows notification a question from an agent shows; the check whether a local dev server listens uses `windows-sys`' `Win32_NetworkManagement_IpHelper`, already enabled.
- `alacritty_terminal`: terminal state, the escape-sequence parser, the grid, scrollback and reflow (owner decision, parity with Prism Terminal's xterm.js).
- `portable-pty`: the ConPTY child process and its pipes, one pty per shell tab.
- `regex`: the ported web link finder (`find_links`).
- `memchr`: the fast scan for escape bytes in the output stream.
- `base64`: decodes and encodes OSC 52 clipboard payloads.
- `url`: compares the host of an OSC 8 link, so only web links open.
- `rusty-leveldb` 4.0.1 (MIT): reads Prism Terminal's Chromium Local Storage once, from a copy made in a temp folder, for the first-run import (M7). Never writes into Prism Terminal's folders.
- `unicode-normalization` 0.1.25 (MIT OR Apache-2.0): the accent folding of Find a setting and the command help search, as JavaScript's `normalize('NFKD')` does (M7).
- `fancy-regex` (dev only, 0.19.2): the lookbehind the command help catalogue gate needs (M7).
- `uuid`: the per-shell random tab token (`FLARE_TAB_ID`).
- `getrandom` 0.2.17 (already used by `flare`): the random nonce `flare-emu-host` starts the Android agent helper with, so only the helper it started is trusted (Android PR A7).
- `serde`: derives the (de)serialisation of the state files (`tabs.json`, `window.json`, the settings file).
- `serde_json`: reads and writes those JSON state files, and encodes the single-instance hand-off message.
- `rfd`: the native folder picker for "Ask" new tabs (MIT; default features off, so on Windows it pulls only `log`, `raw-window-handle` and `windows-sys`).
- `raw-window-handle`: hands the window's handle to `rfd`, so the picker is parented to Flare's window (an unparented picker can open behind a fullscreen window).
- `sha2`: checks the bundled ConPTY files against their pinned hashes at start, and in `flare-emu-host` the Android agent helper's jar before it is pushed (Android plan PR A3).
- `tempfile` (dev only): temporary folders for the tests; never shipped.
- Bundled ConPTY 1.25.260303002 (`conpty.dll`, `OpenConsole.exe`): MIT licence, (c) Microsoft Corporation, https://github.com/microsoft/terminal. Loaded by absolute path before the first pty opens.
- `velopack`: the installer, the one-click per-user update and the first-run and uninstall hooks (`flare-update`, `crates/flare`). Its update source is still switched off (`docs/updater-flip.md` is the prepared change): the `live-updates` cargo feature is off by default (M9 D1, O28).
- `ureq` 3.4.2: `velopack`'s HTTP source (compiled in only with `live-updates`), and since M8 also a direct dependency of `flare-dictation`, which downloads a speech model or engine only after the user asks for it; and of `flare-emu-host` (Android plan PR A2b), which downloads the Android emulator, platform-tools and one system image from `dl.google.com` only after the person accepts Google's licence in Flare (`https_only`). Nothing else makes a request.
- `zip` 9.0.5 (2026-10-17, `deflate` only): the GPU pack's unzip (M8 D5), the plugin zip install, Android setup's unzip in `flare-emu-host` (PR A2b), and `device_install`'s check that an `.apk` holds `AndroidManifest.xml` (Android plan PR A5; `flare` names it directly now, it was linked through `flare-mods` already). The oldest release patched for RUSTSEC-2026-0548 (2026-11-17; 9.0.0 before, for RUSTSEC-2026-0367/0368/0369). `velopack` still pulls its own `zip` 8.6, ignored in `deny.toml` for the updater only.
- `libloading` 0.8.9: loads `ggml.dll` and `parakeet.dll` inside `flare-parakeet-host.exe` (M8 D3), the resident Parakeet host. It runs out of process, so a CUDA crash cannot take the app down.
- `objc2-metal` 0.3.2 and `objc2-io-surface` 0.3.2 (Zlib OR Apache-2.0 OR MIT; macOS only, the versions wgpu-hal already pulls in): the device panel's sim host (`flare-sim-host`, issue #248) makes its frame ring of IOSurfaces and fills it with one Metal pass per frame. `objc2` gains its `exception` feature there (for `objc2::exception::catch` around every private call), which adds `objc2-exception-helper` 0.1.1 (same licences, a few lines of C built with `cc`). `png` is now also a dependency of `flare-device` (the still pictures), and `block2`, `dispatch2`, `libloading`, `objc2-foundation` and `objc2-core-foundation` (already in the build) are used by the sim host too. `base64` (already in the build) carries a device snapshot's PNG over the sim host's control channel.
- whisper.cpp engine b5130 (MIT, `LICENSE-whisper.cpp.txt`, ggml-org): `whisper-server.exe`, `parakeet-cli.exe` and their DLLs, plus Microsoft's Visual C++ runtime DLLs (copied only when Authenticode says Microsoft). `tools/fetch-whisper.ps1` fetches the pinned zip at build time into `vendor/whisper` (gitignored) after a size and SHA-256 check; `tools/release/pack.ps1` ships it as `whisper\` beside `Flare.exe`. Nothing in the repository is compiled from it.
- Voice models (not shipped, downloaded from Hugging Face only when the user asks for one): the pinned list is `crates/flare-dictation/src/catalog.rs`, each with its commit, size and SHA-256. NB-Whisper (National Library of Norway, `NbAiLab`) and KB-Whisper (National Library of Sweden, `KBLab`) are under the Apache License 2.0.
- `flare-convo` (Surfaces stage 6) adds no crate: it uses `regex`, `serde_json`, `log`, `flare-agent` (for the transcript slug) and `windows-sys`, whose `GetFileInformationByHandle` (`Win32_Storage_FileSystem`, already enabled) gives a transcript's file index.
- `embed-resource` (build only): compiles the icon and the version resource into `Flare.exe` from `crates/flare/build.rs` (M9, Task 26).
- `roxmltree` 0.21.1 (MIT OR Apache-2.0) and `sha1_smol` 1.0.1 (BSD-3-Clause), both already in the lockfile (through `usvg` and `download-cef`): Android setup (Android plan PR A2b) reads Google's package lists with `roxmltree` in `flare-device` (its default options refuse a DOCTYPE, so no entity is expanded), and `flare-emu-host` checks each download and hashes the accepted licence with `sha1_smol` (Google's lists give only SHA-1).
- `tonic` 0.14.9, `tonic-prost` 0.14.9 (MIT), `prost` 0.14.4 (Apache-2.0), `tokio` 1.53.3 and `tokio-stream` 0.1.19 (MIT): the gRPC client of `flare-emu-host` (Android plan PR A2), the helper that talks to Google's Android emulator (`EmulatorController`, `streamScreenshot` with MMAP, `streamInputEvent`). Only that helper's crate (`crates/flare-emu-host`) uses them, so none of it is in `flare.exe`. `tonic` brings `hyper`, `h2`, `tower` and `hyper-util` (MIT). The client code is generated once by `tools/emu-proto-gen` (its own workspace: `protox`, `tonic-prost-build`, never in Flare's build or CI) from the vendored `crates/flare-emu-host/proto/emulator_controller.proto` (Apache-2.0, The Android Open Source Project, licence header kept); a test holds the proto's hash. `flare-proc` now also builds on Windows with `windows-sys` (its kill-on-close job guard).
- `memmap2` 0.9.11 (MIT OR Apache-2.0), already in the lockfile (through Slint's font stack): the Android device panel (Android plan PR A4) maps each emulator's frame region and hands it to the GPU. Its `windows` entry gains the `Win32_Graphics_Direct3D12` feature, which wgpu-hal already uses, for the zero-copy import (a D3D12 heap on the mapped view, rule 1364); on macOS `objc2-metal` gains `MTLBuffer` and `block2` for the no-copy buffer.

M4 adds no new crate: the theme, fonts and material need only what M1 to M3 already ship. The
Win32 features `Win32_Graphics_Dwm`, `Win32_UI_Controls`, `Wdk_System_SystemServices` and
`Win32_System_SystemInformation` are added to the existing `windows-sys` entry (the DWM backdrop,
the window border and the Windows build number).

## Tools

Development tools in `tools/`, never shipped in the installer:

- `tools/oracle`: Node (v24, runs the TypeScript of Prism Terminal's theme modules through its
  built-in type stripping, no install step). It writes the fixtures in `crates/flare-theme/tests/fixtures`
  and the generated `presets_data.rs` and `fonts_data.rs`, with Flare's named-colour fixes laid over the presets (rule 1490). Its README says how to regenerate them.
- `tools/pt-shot`: Playwright (from Prism's `node_modules`) drives the installed Prism Terminal to
  take the reference screenshots.

- `tools/oracle-help`: Node (v24, no install step). It generates Flare's command help catalogue and the
  search golden vectors from Prism Terminal's own help code; `node --test tools/oracle-help/` checks them.
- `tools/pt-metrics`: Node. Measures the installed Prism Terminal's Settings page (rects and computed
  style) at display scales 1 and 1.5 for the layout test (M7).
- `tools/pt-shot/pt-settings.mjs`: Playwright (from Prism's `node_modules`) takes Prism Terminal's
  Settings screenshots for the comparison (M7).
- `tools/settings-matrix`: PowerShell scripts that take Flare's Settings screenshots beside Prism
  Terminal's at every display scaling and compose them (M7).
- `tools/make-icon.py`: builds the icon files (`build/icon.ico`, `build/icon-source.png`, `docs/assets/flare-icon.png`) from the original Flare icon, `assets/icon/flare-color.svg`, the shipped app icon on both systems (the Mac's `Flare.icns` is made from `build/icon-source.png`). Regenerate with `python tools/make-icon.py` (needs `rsvg-convert` or an ImageMagick whose SVG reader is librsvg); `python -I tools/test_make_icon.py` checks it. The other designs in `assets/icon/app-icons/` are choices in Settings > Appearance > App icon, drawn at run time.
- `tools/e2e`: the `flare-e2e` harness crate (see Test above).
- `tools/release`: the release scripts (`pack.ps1`, `verify-pack.ps1`, the notes and the CI gates), see
  [docs/shipping.md](docs/shipping.md).
- `tools/oracle-update`: Node. Runs Prism Terminal's own TypeScript on a seeded corpus and writes the
  golden fixtures the Flare tests compare against. Its README says how.
- `tools/pt-perf`: Node. Measures the installed Prism Terminal the way Flare is measured, for the
  performance baseline. Its README says how.
- `tools/dpi-matrix`: every headless scene at every display scaling on both renderers, with a check
  script and contact sheets (M10). Its README says how.
- `tools/m5-compare`, `tools/m9-matrix`, `tools/visual`: scripts that check and
  compose screenshot sets for earlier milestones and audits (contact sheets, side-by-sides, contrast).
- `tools/fonts`: builds the `assets/selawik` fonts from Microsoft's Selawik release.
- `tools/model-viewer`: builds `assets/three/viewer.js`, the 3D model viewer, with esbuild.
- `tools/android-agent`: the Java source of the Android agent helper `flare-agent.jar` (Android plan PR A3) and
  `build.py`, which builds it with `javac` and the SDK's `d8` into `crates/flare-device/assets` with its hashes (a
  test checks them, so CI needs no Java). `tools/android-agent/probe` is the probe app for the frame and touch
  checks, never shipped. Its README says how.
- The scripts loose in `tools/` (`fetch-whisper.ps1`, `fetch-conpty.ps1`, `build-whisper-macos.sh`,
  `stage-install.ps1`, `shot-window.ps1`) fetch or build vendored pieces, stage a local install and
  take window screenshots. Each one's header says what it does.

## Release

A push to `main` with a new `version` in the root `Cargo.toml` publishes a GitHub release `v<version>` (the workflow is `.github/workflows/release.yml`). The steps, the gates, the installer and the signing state are in [docs/shipping.md](docs/shipping.md).

## Credits

Live account switching for Claude tabs is based on [Hats](https://github.com/zyuzka/hats) by Filip Sushko, MIT licence. The licence text and what was ported are in [NOTICE](NOTICE).

## Licence

Proprietary, see [LICENSE](LICENSE). The parts based on Hats keep its MIT notice ([NOTICE](NOTICE)).
