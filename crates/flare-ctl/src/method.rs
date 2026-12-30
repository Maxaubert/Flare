//! The method names of protocol v1, as one enum. A name on the wire that is not here is
//! `unknown_method`. Adding a method is adding a variant: the grant table and the timeout table below
//! are exhaustive matches, so the compiler names every place that needs a decision.

use std::time::Duration;

use crate::grant::Permission;

/// Default time a request may take before the server answers `timeout`.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);
/// Time for the `browser.*` methods (page loads, waits).
pub const BROWSER_TIMEOUT: Duration = Duration::from_secs(60);
/// Time for `browser.fill` and `secret.ask`: the person answers Flare's own dialog (it waits at most a minute), then
/// the page is filled.
pub const FILL_TIMEOUT: Duration = Duration::from_secs(90);
/// Time for `mods.call`: the mod's page has 30 s, and a page that has to be opened first needs a few more.
pub const MOD_CALL_TIMEOUT: Duration = Duration::from_secs(40);
/// Time for the long `remote.*` calls a viewer makes over ssh (`remote.open`, `remote.ls`, `remote.fetch`, remote
/// sessions PR 2 on): the host starts a shell, lists a folder or reads a file before it answers.
pub const REMOTE_CALL: Duration = Duration::from_secs(60);
/// Time for `device.boot` (device panel PR 5): a cold boot answers when the device is booted, up to 120 s, and the
/// call allows a little more so the answer is Flare's own `busy` rather than the channel's `timeout`.
pub const DEVICE_BOOT_TIMEOUT: Duration = Duration::from_secs(130);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Method {
    Hello,
    TabsList,
    /// A badge on a tab: a small glyph in Flare's outlined chip (plugins phase 1). The agent's own tab only.
    TabsBadgeSet,
    TabsBadgeClear,
    /// A progress chip on a tab: a static pill, never at the tab's foot (the agent's mark lives there).
    TabsProgressSet,
    TabsProgressClear,
    /// The items of one of a plugin's sidebar sections (plugins phase 4), drawn by Flare in the sidebar's look.
    SidebarSet,
    /// The state of one of a plugin's actions, on one tab or on every tab (plugins phase 4).
    ActionsSet,
    /// The last entries of a Claude session's conversation in a tab (plugins phase 5), under `sessions`.
    SessionRead,
    /// Text typed into a tab's shell as one paste, and an Enter after it when asked (plugins phase 5), under `input`.
    /// The only way a caller outside Flare's own interface writes into a shell (rule 2's plugin exception).
    TabsInput,
    /// Answers the question a tab shows (session bridge, phase 3): a permission prompt with `allow_once` or `deny` only,
    /// an AskUserQuestion with one of the options its hooks reported. Under `input`, and only with `tabs` and `sessions`
    /// too (`Grant::may_answer`). Flare checks the question's id and its screen again before it presses one digit.
    TabsAnswer,
    /// Sends a message to a Claude tab that waits for one (session bridge, phase 3): one line, no control character, into
    /// Claude's empty prompt box, then Enter. Under `input`, with `tabs` and `sessions` too.
    TabsSend,
    /// A plugin's own small store (plugins phase 5): what it keeps, read back. No permission, never the agent's.
    StorageGet,
    StorageSet,
    /// A plugin's strip under a tab's terminal (plugins phase 6), shown and hidden, under `bar`. One bar a tab.
    BarShow,
    BarHide,
    /// How one agent's tab icon moves while it works, a motion from Flare's fixed list (owner decision 2026-10-26),
    /// under `agent-looks`. Last writer wins; a plugin turned off takes its motions with it.
    AgentsMotionSet,
    AgentsMotionClear,
    PanelOpen,
    PanelClose,
    PanelState,
    ViewImage,
    ViewFile,
    ViewText,
    /// A mini-app: a page the agent wrote (Surfaces stage 5).
    ViewHtml,
    /// A Mermaid diagram (Surfaces stage 5).
    ViewDiagram,
    /// A sound file or a public https address in Flare's audio player (plugins phase 6).
    ViewAudio,
    /// A .glb, .gltf or .stl file in Flare's 3D viewer (issue #36).
    ViewModel,
    BrowserOpen,
    BrowserNavigate,
    BrowserLook,
    BrowserClick,
    BrowserType,
    BrowserPress,
    BrowserScroll,
    BrowserWait,
    BrowserEval,
    /// An arrow over the page at what the person must do themselves (2026-11-10, rule 254): it never clicks and cannot
    /// type, and it is not a job.
    BrowserPoint,
    /// A plugin fills a saved login into a tab's web page (under `fill`): only a page whose address matches the
    /// login's, and only after the person allowed it in Flare's own dialog. The values go to the page only.
    BrowserFill,
    /// The address of a tab's web page, for a plugin that is to pick a login for it (under `fill`).
    BrowserFillPage,
    /// A plugin asks the person for a secret (a master password) in Flare's own masked field (under `fill`); the
    /// text goes back to that plugin only and is never kept or logged.
    SecretAsk,
    /// A plugin says whether the secret it asked for with `verify` was right (under `fill`): Flare shows a check, puts
    /// the field back with an error line (and the call waits for the next answer), or ends the question (rule 1274).
    SecretResult,
    /// A short notice from a plugin under the title bar (`notice.show`, 2026-11-17): one line, its logo, a close button,
    /// gone after 6 s. Under `actions`, never the agent's.
    NoticeShow,
    /// Flare's whole top bar in one colour from Flare's own list (`chrome.tint {color}` or `{off: true}`, 2026-12-16),
    /// under `chrome`. A name, never a hex; the newest tint wins and a plugin turned off takes its tint with it.
    ChromeTint,
    /// Holds back every program in Flare's tabs (`limits.set {cpu}`, 2026-12-16), under `limits`: a CPU cap for all of
    /// them together, the idle priority class, low memory and very low I/O priority. Windows only. The newest wins.
    LimitsSet,
    /// Takes the caller's limit away (`limits.clear`); another plugin's older one then holds, else nothing.
    LimitsClear,
    /// Reserved: what Flare knows about the conversation of the tab.
    ConvoState,
    /// The agent's own hooks report the question its tab is about to show or shows (question bridge, phase 2): the
    /// tool, a short preview of its input, and an AskUserQuestion's options. Write only, and only from the agent for
    /// its own tab: nothing is read back, so rule S3 stands. Flare cleans and caps every field again.
    ConvoQuestion,
    /// Reserved, UI only: a mod answers a tool call the agent made.
    ToolsRespond,
    /// Reserved, UI only (never over the pipe): bytes into a shell. Rules 1 and 2.
    ShellInput,
    /// Reserved, UI only: change a setting.
    SettingsSet,
    /// Reserved, UI only: enable or disable a mod.
    ModsEnable,
    /// The tools the enabled mods offer the agent (`flare-mcp` lists them). The agent's, not a mod's.
    ModsTools,
    /// The agent calls one mod tool by its agent-facing name (`mod_<id>_<tool>`) and waits for the mod's page
    /// to answer.
    ModsCall,
    /// The first line of a remote link (remote sessions, 2026-11-12): both ends say their remote protocol, their
    /// machine and their Flare version. Only a connection that came in on `flare --serve-remote`'s own stdio may
    /// send it, and it is what gives that connection the remote grant; on the pipe it is `forbidden`.
    RemoteHello,
    /// A new tab on the host in a host folder, with an optional Claude session to resume (remote sessions PR 2).
    RemoteOpen,
    /// One host folder's names, bounded (the folder picker of a later PR).
    RemoteLs,
    /// `remote.sessions`: the host's past agent sessions, newest first, by folder or by words.
    RemoteSessions,
    /// `remote.places`: the folders and drives the host's own file manager keeps at its side.
    RemotePlaces,
    /// The host's shell tabs: id, folder, title, the agent's state word and session.
    RemoteTabs,
    /// Starts following a host tab's output: its size and the sequence number its output has reached.
    RemoteAttach,
    /// Stops following a host tab. Never ends its session (rule 280).
    RemoteDetach,
    /// Typing on a host tab as a list of typed intents (key, text, paste), never raw bytes (rule 279).
    RemoteInput,
    /// The viewer's size for a host tab: the host tab takes it and its window stops refitting it (rule 282).
    RemoteResize,
    /// A host tab's output since a sequence number, polled (rule 281).
    RemoteOutput,
    /// A host tab's screen and scrollback tail as text, for a viewer whose `since` fell out of the ring.
    RemoteSnapshot,
    /// Closes a host tab the way a person's close does: an agent at work asks first (rule 48).
    RemoteClose,
    /// The host's tabs as the host's own agent marks say them: a state word, the agent, its session, folder, title and
    /// the question's words (remote sessions PR 4, rule 294). Polled by the viewer every second or two.
    RemoteStatus,
    /// What is said in a host tab's Claude session, as numbered entries after a number (remote sessions PR 4, rule
    /// 297). The host finds and reads the transcript; no host path crosses the link.
    RemoteConvo,
    /// One chunk of a file a host tab's link names (remote sessions PR 6, rule 303): read on the host from the tab's
    /// folder or the host's temp folder only, by the path as the host resolves it.
    RemoteFetch,
    /// One chunk of a file the viewer copies to the host (a dropped file, a pasted image; remote sessions PR 6, rule
    /// 304): written into the tab's own upload folder on the host, under a name the host cleans.
    RemotePut,
    /// The hidden session a `remote.open` with this `open_id` made, by its tab id now (rule 1307): after the host's
    /// Flare restarted, its opener finds the session again. Only hidden sessions are searched; `no_tab` when none holds
    /// the id.
    RemoteFind,
    /// Compacts a hidden session's Claude the way its own tab menu does (rule 1581): the host's runner types `/compact`
    /// only into an idle Claude's empty prompt box. Answers `ok`, `busy` or `not_claude`; it never waits for a turn.
    RemoteCompact,
    /// The viewer says it takes the browser calls of a hidden session's agent (or no longer does). It holds for this
    /// connection only, which must follow the tab.
    RemoteWebReady,
    /// Hands the viewer the browser calls that wait on a tab, in order, each once.
    RemoteWebTake,
    /// One part of the viewer's answer to a browser call: the answer first, then its picture in pieces.
    RemoteWebAnswer,
    /// Opens a tab in this Flare that shows a session on another machine (remote sessions PR 5): a machine named in
    /// `machines.json`, a folder there and an optional Claude session to resume. The agent's (owner decision: no
    /// prompt) and the `flare open --on` command's. The opened tab takes no typing from either (rule 299).
    OpenRemoteSession,
    /// Opens a tab in a folder of this computer with a new Claude in it, Remote Control on and a first message given
    /// (rule 1827): the `flare open <folder> --claude` command's. No agent tool calls it, but the command says hello with
    /// no token, so the agent grant reaches it. The opened tab takes no typing from the caller.
    OpenClaudeHere,
    /// The devices this computer can run (device panel, issue #248, PR 5; Android emulators since Android plan PR A5),
    /// under `device`: the agent's only (rule 1322). Each with its `kind` ("iPhone", "iPad", "Android").
    DeviceList,
    /// Boots a device headless and shows it in the caller's own tab's panel; answers once it is booted.
    DeviceBoot,
    /// Shuts down the device in the caller's panel, only one Flare booted, and closes the panel.
    DeviceShutdown,
    /// The device's picture (PNG at point size, dp size on Android: rule 1367), its filtered UI tree with refs and
    /// its own buttons.
    DeviceLook,
    /// The UI tree only.
    DeviceUi,
    DeviceTap,
    DeviceSwipe,
    DeviceType,
    /// A hardware button or one key. Each source has its own buttons; another's is `unavailable` (rule 1371).
    DevicePress,
    /// Launches (or brings to front) an installed app: a bundle id, or an Android package name.
    DeviceLaunch,
    /// Installs a simulator `.app` from the tab's folder or DerivedData, or an Android `.apk` from the tab's folder.
    DeviceInstall,
    /// Booted or not, live or still and why, frames a second, the last takeover.
    DeviceState,
    /// Installs the staged build the way a click on "Build ready" does, once every agent is idle (2026-11-20, rule
    /// 1326): it arms the install and answers at once (`armed`, `installing`, `none` or `refused`, the commit and who
    /// signed it). The agent's and the `flare --install-staged` command's; no permission opens it.
    InstallStaged,
    /// The numbers a Claude Code or agy status line passes on (`usage.report`, sidebar quick view, rules 1400 and
    /// 1463): the account's limits, for the `provider` named (none: Claude). The agent's tab token only.
    UsageReport,
    /// "/login" was typed in the Claude tab (rule 1604): Flare opens "Sign in again" for that tab's account when its
    /// login does not work, else "Add account", and answers at once what it does. The agent's tab token only.
    AccountsLogin,
    /// The tabs for the person's own tools (`flare sessions`, issue #61): each tab's name, folder, machine, agent, session
    /// id, state and when that state last changed. Never a question's words, a prompt or a tab's secret. The lister grant's
    /// only: `tabs.list` still gives the agent its own tab alone (S3).
    SessionsList,
}

/// What a method belongs to, which decides which grants may call it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Namespace {
    Hello,
    Tabs,
    /// What a caller draws on a tab (badges and progress), under the `decorate` permission. Its own namespace, so
    /// nothing of it rides on the open `Tabs` one.
    Decor,
    Panel,
    View,
    Browser,
    Convo,
    Tools,
    /// The agent's view of the mods' tools (`mods.tools`, `mods.call`): the agent and the app, never a mod.
    AgentTools,
    /// Methods only the app's own UI may call (settings, shell input, mod management).
    Ui,
    /// A plugin's sidebar sections (`sidebar.set`), under `sidebar`.
    Sidebar,
    /// A plugin's buttons and menu items (`actions.set`), under `actions`.
    Actions,
    /// A plugin's strip under a terminal (`bar.show`, `bar.hide`), under `bar`.
    Bar,
    /// What is said in Claude sessions (`session.read`), under `sessions`.
    Session,
    /// Typing into a tab's shell (`tabs.input`), under `input`. Its own namespace, so it never rides on the open
    /// `Tabs` one.
    Input,
    /// A plugin's own store (`storage.get`, `storage.set`): every plugin's, with no permission, and never the agent's
    /// (design 13). It holds only what the plugin put there.
    Storage,
    /// How the agents' tab icons move while they work (`agents.motion.*`), under `agent-looks`. Never the agent's.
    Agents,
    /// A login filled into a web page and a secret asked of the person (`browser.fill`, `browser.fill.page`,
    /// `secret.ask`), under `fill`. Never the agent's.
    Fill,
    /// A plugin's short notice under the title bar (`notice.show`), under `actions`: the answer to what the person
    /// clicked. Never the agent's.
    Notice,
    /// Flare's top bar in a colour of Flare's list (`chrome.tint`), under `chrome`. Never the agent's.
    Chrome,
    /// The limits on the programs in Flare's tabs (`limits.set`, `limits.clear`), under `limits`. Never the agent's.
    Limits,
    /// A remote link's methods (`remote.*`, remote sessions): only the remote grant, which only the serve stdio path
    /// issues, enters it. No permission opens it, so no mod or plugin can ask for it.
    Remote,
    /// What a caller opens in this Flare for the person (`open.remote`, remote sessions PR 5; `open.claude`, rule 1827):
    /// the agent's and the app's. No permission opens it, so no mod or plugin reaches it, and neither does a remote link or the bridge.
    Open,
    /// The device panel's agent tools (`device.*`, issue #248 PR 5): the agent's only. No permission opens it, so no
    /// mod or plugin reaches it (rule 1322), and neither does a remote link, the bridge or the app's own UI.
    Device,
    /// The staged build (`install.staged`, rule 1326): the agent's and the app's. No permission opens it, so no mod or
    /// plugin reaches it, and neither does a remote link or the bridge.
    Install,
    /// The status line feed for the sidebar quick view (`usage.report`, rule 1401): the agent's and the app's. No
    /// permission opens it, so no mod or plugin writes the numbers the card shows, and neither does a remote link or the
    /// bridge.
    Usage,
    /// The accounts (`accounts.login`, rule 1604): the agent's tab only, and only to ask the person to sign in. No
    /// permission opens it, so no mod or plugin reaches it, and neither does a remote link or the bridge.
    Accounts,
    /// The list of the tabs for the person's own tools (`sessions.list`, issue #61): only the lister grant, which only
    /// the list key gives, enters it. No permission opens it, so no mod or plugin reaches it, and neither does the agent, a
    /// remote link or the bridge. Not [`Namespace::Session`], which is what is said in a session.
    SessionList,
}

impl Namespace {
    /// Every namespace.
    pub const ALL: [Namespace; 28] = [
        Namespace::Hello,
        Namespace::Tabs,
        Namespace::Decor,
        Namespace::Panel,
        Namespace::View,
        Namespace::Browser,
        Namespace::Convo,
        Namespace::Tools,
        Namespace::AgentTools,
        Namespace::Ui,
        Namespace::Sidebar,
        Namespace::Actions,
        Namespace::Bar,
        Namespace::Session,
        Namespace::Input,
        Namespace::Storage,
        Namespace::Agents,
        Namespace::Fill,
        Namespace::Notice,
        Namespace::Chrome,
        Namespace::Limits,
        Namespace::Remote,
        Namespace::Open,
        Namespace::Device,
        Namespace::Install,
        Namespace::Usage,
        Namespace::Accounts,
        Namespace::SessionList,
    ];

    /// The one permission that opens this namespace to a plugin. `None` for the open ones (`hello`, `tabs.list`), for a
    /// plugin's own store (every plugin's, see `Grant::may_enter`), for the agent's tools and for the app's own: no
    /// permission reaches those.
    pub fn permission(self) -> Option<Permission> {
        match self {
            Namespace::Hello
            | Namespace::Tabs
            | Namespace::AgentTools
            | Namespace::Ui
            | Namespace::Storage
            | Namespace::Remote
            | Namespace::Open
            | Namespace::Device => None,
            Namespace::Install
            | Namespace::Usage
            | Namespace::Accounts
            | Namespace::SessionList => None,
            Namespace::Decor => Some(Permission::Decorate),
            Namespace::Panel => Some(Permission::Panel),
            Namespace::View => Some(Permission::View),
            Namespace::Browser => Some(Permission::Browser),
            Namespace::Convo => Some(Permission::Convo),
            Namespace::Tools => Some(Permission::Tools),
            Namespace::Sidebar => Some(Permission::Sidebar),
            Namespace::Actions => Some(Permission::Actions),
            Namespace::Bar => Some(Permission::Bar),
            Namespace::Session => Some(Permission::Sessions),
            Namespace::Input => Some(Permission::Input),
            Namespace::Agents => Some(Permission::AgentLooks),
            Namespace::Fill => Some(Permission::Fill),
            // A notice is the answer to a plugin's own button or menu item, so it rides on `actions` (2026-11-17): a
            // new permission would make a plugin that asks for it fail to install on every older Flare.
            Namespace::Notice => Some(Permission::Actions),
            Namespace::Chrome => Some(Permission::Chrome),
            Namespace::Limits => Some(Permission::Limits),
        }
    }
}

impl Method {
    /// Every method, in documentation order.
    pub const ALL: [Method; 94] = [
        Method::Hello,
        Method::TabsList,
        Method::TabsBadgeSet,
        Method::TabsBadgeClear,
        Method::TabsProgressSet,
        Method::TabsProgressClear,
        Method::SidebarSet,
        Method::ActionsSet,
        Method::SessionRead,
        Method::TabsInput,
        Method::TabsAnswer,
        Method::TabsSend,
        Method::StorageGet,
        Method::StorageSet,
        Method::BarShow,
        Method::BarHide,
        Method::AgentsMotionSet,
        Method::AgentsMotionClear,
        Method::PanelOpen,
        Method::PanelClose,
        Method::PanelState,
        Method::ViewImage,
        Method::ViewFile,
        Method::ViewText,
        Method::ViewHtml,
        Method::ViewDiagram,
        Method::ViewAudio,
        Method::ViewModel,
        Method::BrowserOpen,
        Method::BrowserNavigate,
        Method::BrowserLook,
        Method::BrowserClick,
        Method::BrowserType,
        Method::BrowserPress,
        Method::BrowserScroll,
        Method::BrowserWait,
        Method::BrowserEval,
        Method::BrowserPoint,
        Method::BrowserFill,
        Method::BrowserFillPage,
        Method::SecretAsk,
        Method::SecretResult,
        Method::NoticeShow,
        Method::ChromeTint,
        Method::LimitsSet,
        Method::LimitsClear,
        Method::ConvoState,
        Method::ConvoQuestion,
        Method::ToolsRespond,
        Method::ShellInput,
        Method::SettingsSet,
        Method::ModsEnable,
        Method::ModsTools,
        Method::ModsCall,
        Method::RemoteHello,
        Method::RemoteOpen,
        Method::RemoteLs,
        Method::RemoteSessions,
        Method::RemotePlaces,
        Method::RemoteTabs,
        Method::RemoteAttach,
        Method::RemoteDetach,
        Method::RemoteInput,
        Method::RemoteResize,
        Method::RemoteOutput,
        Method::RemoteSnapshot,
        Method::RemoteClose,
        Method::RemoteStatus,
        Method::RemoteConvo,
        Method::RemoteFetch,
        Method::RemotePut,
        Method::RemoteFind,
        Method::RemoteCompact,
        Method::RemoteWebReady,
        Method::RemoteWebTake,
        Method::RemoteWebAnswer,
        Method::OpenRemoteSession,
        Method::OpenClaudeHere,
        Method::DeviceList,
        Method::DeviceBoot,
        Method::DeviceShutdown,
        Method::DeviceLook,
        Method::DeviceUi,
        Method::DeviceTap,
        Method::DeviceSwipe,
        Method::DeviceType,
        Method::DevicePress,
        Method::DeviceLaunch,
        Method::DeviceInstall,
        Method::DeviceState,
        Method::InstallStaged,
        Method::UsageReport,
        Method::AccountsLogin,
        Method::SessionsList,
    ];

    /// The wire name.
    pub fn name(self) -> &'static str {
        match self {
            Method::Hello => "hello",
            Method::TabsList => "tabs.list",
            Method::TabsBadgeSet => "tabs.badge.set",
            Method::TabsBadgeClear => "tabs.badge.clear",
            Method::TabsProgressSet => "tabs.progress.set",
            Method::TabsProgressClear => "tabs.progress.clear",
            Method::SidebarSet => "sidebar.set",
            Method::ActionsSet => "actions.set",
            Method::SessionRead => "session.read",
            Method::TabsInput => "tabs.input",
            Method::TabsAnswer => "tabs.answer",
            Method::TabsSend => "tabs.send",
            Method::StorageGet => "storage.get",
            Method::StorageSet => "storage.set",
            Method::BarShow => "bar.show",
            Method::BarHide => "bar.hide",
            Method::AgentsMotionSet => "agents.motion.set",
            Method::AgentsMotionClear => "agents.motion.clear",
            Method::PanelOpen => "panel.open",
            Method::PanelClose => "panel.close",
            Method::PanelState => "panel.state",
            Method::ViewImage => "view.image",
            Method::ViewFile => "view.file",
            Method::ViewText => "view.text",
            Method::ViewHtml => "view.html",
            Method::ViewDiagram => "view.diagram",
            Method::ViewAudio => "view.audio",
            Method::ViewModel => "view.model",
            Method::BrowserOpen => "browser.open",
            Method::BrowserNavigate => "browser.navigate",
            Method::BrowserLook => "browser.look",
            Method::BrowserClick => "browser.click",
            Method::BrowserType => "browser.type",
            Method::BrowserPress => "browser.press",
            Method::BrowserScroll => "browser.scroll",
            Method::BrowserWait => "browser.wait",
            Method::BrowserEval => "browser.eval",
            Method::BrowserPoint => "browser.point",
            Method::BrowserFill => "browser.fill",
            Method::BrowserFillPage => "browser.fill.page",
            Method::SecretAsk => "secret.ask",
            Method::SecretResult => "secret.result",
            Method::NoticeShow => "notice.show",
            Method::ChromeTint => "chrome.tint",
            Method::LimitsSet => "limits.set",
            Method::LimitsClear => "limits.clear",
            Method::ConvoState => "convo.state",
            Method::ConvoQuestion => "convo.question",
            Method::ToolsRespond => "tools.respond",
            Method::ShellInput => "shell.input",
            Method::SettingsSet => "settings.set",
            Method::ModsEnable => "mods.enable",
            Method::ModsTools => "mods.tools",
            Method::ModsCall => "mods.call",
            Method::RemoteHello => "remote.hello",
            Method::RemoteOpen => "remote.open",
            Method::RemoteLs => "remote.ls",
            Method::RemoteSessions => "remote.sessions",
            Method::RemotePlaces => "remote.places",
            Method::RemoteTabs => "remote.tabs",
            Method::RemoteAttach => "remote.attach",
            Method::RemoteDetach => "remote.detach",
            Method::RemoteInput => "remote.input",
            Method::RemoteResize => "remote.resize",
            Method::RemoteOutput => "remote.output",
            Method::RemoteSnapshot => "remote.snapshot",
            Method::RemoteClose => "remote.close",
            Method::RemoteStatus => "remote.status",
            Method::RemoteConvo => "remote.convo",
            Method::RemoteFetch => "remote.fetch",
            Method::RemotePut => "remote.put",
            Method::RemoteFind => "remote.find",
            Method::RemoteCompact => "remote.compact",
            Method::RemoteWebReady => "remote.web.ready",
            Method::RemoteWebTake => "remote.web.take",
            Method::RemoteWebAnswer => "remote.web.answer",
            Method::OpenRemoteSession => "open.remote",
            Method::OpenClaudeHere => "open.claude",
            Method::DeviceList => "device.list",
            Method::DeviceBoot => "device.boot",
            Method::DeviceShutdown => "device.shutdown",
            Method::DeviceLook => "device.look",
            Method::DeviceUi => "device.ui",
            Method::DeviceTap => "device.tap",
            Method::DeviceSwipe => "device.swipe",
            Method::DeviceType => "device.type",
            Method::DevicePress => "device.press",
            Method::DeviceLaunch => "device.launch",
            Method::DeviceInstall => "device.install",
            Method::DeviceState => "device.state",
            Method::InstallStaged => "install.staged",
            Method::UsageReport => "usage.report",
            Method::AccountsLogin => "accounts.login",
            Method::SessionsList => "sessions.list",
        }
    }

    /// The method for a wire name, if the protocol has it.
    pub fn parse(name: &str) -> Option<Method> {
        Method::ALL.into_iter().find(|m| m.name() == name)
    }

    pub fn namespace(self) -> Namespace {
        match self {
            Method::Hello => Namespace::Hello,
            Method::TabsList => Namespace::Tabs,
            Method::TabsBadgeSet
            | Method::TabsBadgeClear
            | Method::TabsProgressSet
            | Method::TabsProgressClear => Namespace::Decor,
            Method::SidebarSet => Namespace::Sidebar,
            Method::ActionsSet => Namespace::Actions,
            Method::SessionRead => Namespace::Session,
            Method::TabsInput | Method::TabsAnswer | Method::TabsSend => Namespace::Input,
            Method::StorageGet | Method::StorageSet => Namespace::Storage,
            Method::BarShow | Method::BarHide => Namespace::Bar,
            Method::AgentsMotionSet | Method::AgentsMotionClear => Namespace::Agents,
            Method::PanelOpen | Method::PanelClose | Method::PanelState => Namespace::Panel,
            Method::ViewImage
            | Method::ViewFile
            | Method::ViewText
            | Method::ViewHtml
            | Method::ViewDiagram
            | Method::ViewAudio
            | Method::ViewModel => Namespace::View,
            Method::BrowserOpen
            | Method::BrowserNavigate
            | Method::BrowserLook
            | Method::BrowserClick
            | Method::BrowserType
            | Method::BrowserPress
            | Method::BrowserScroll
            | Method::BrowserWait
            | Method::BrowserEval
            | Method::BrowserPoint => Namespace::Browser,
            Method::BrowserFill
            | Method::BrowserFillPage
            | Method::SecretAsk
            | Method::SecretResult => Namespace::Fill,
            Method::NoticeShow => Namespace::Notice,
            Method::ChromeTint => Namespace::Chrome,
            Method::LimitsSet | Method::LimitsClear => Namespace::Limits,
            Method::ConvoState | Method::ConvoQuestion => Namespace::Convo,
            Method::ToolsRespond => Namespace::Tools,
            Method::ModsTools | Method::ModsCall => Namespace::AgentTools,
            Method::ShellInput | Method::SettingsSet | Method::ModsEnable => Namespace::Ui,
            Method::RemoteHello
            | Method::RemoteOpen
            | Method::RemoteLs
            | Method::RemoteSessions
            | Method::RemotePlaces
            | Method::RemoteTabs
            | Method::RemoteAttach
            | Method::RemoteDetach
            | Method::RemoteInput
            | Method::RemoteResize
            | Method::RemoteOutput
            | Method::RemoteSnapshot
            | Method::RemoteClose
            | Method::RemoteStatus
            | Method::RemoteConvo
            | Method::RemoteFetch
            | Method::RemotePut
            | Method::RemoteFind
            | Method::RemoteCompact
            | Method::RemoteWebReady
            | Method::RemoteWebTake
            | Method::RemoteWebAnswer => Namespace::Remote,
            Method::OpenRemoteSession | Method::OpenClaudeHere => Namespace::Open,
            Method::DeviceList
            | Method::DeviceBoot
            | Method::DeviceShutdown
            | Method::DeviceLook
            | Method::DeviceUi
            | Method::DeviceTap
            | Method::DeviceSwipe
            | Method::DeviceType
            | Method::DevicePress
            | Method::DeviceLaunch
            | Method::DeviceInstall
            | Method::DeviceState => Namespace::Device,
            Method::InstallStaged => Namespace::Install,
            Method::UsageReport => Namespace::Usage,
            Method::AccountsLogin => Namespace::Accounts,
            Method::SessionsList => Namespace::SessionList,
        }
    }

    /// How long the server lets a request run before it answers `timeout`.
    pub fn timeout(self) -> Duration {
        match self.namespace() {
            // A page or a diagram is answered when it has loaded (and drawn): as long as a browser call.
            Namespace::Browser => BROWSER_TIMEOUT,
            // The person answers Flare's dialog, then the page is filled; the page's address is answered at once.
            Namespace::Fill if self != Method::BrowserFillPage => FILL_TIMEOUT,
            Namespace::View
                if matches!(
                    self,
                    Method::ViewHtml | Method::ViewDiagram | Method::ViewModel
                ) =>
            {
                BROWSER_TIMEOUT
            }
            // The mod's page has 30 s to answer (`flare_mods::hub::CALL_TIMEOUT`); the channel lets the
            // handler run a little longer, so the answer is the app's own, with the mod's name in it.
            Namespace::AgentTools if self == Method::ModsCall => MOD_CALL_TIMEOUT,
            // The host starts a shell, reads a folder or moves a file's chunk before it answers: `REMOTE_CALL`. A remote
            // link's short calls (the hello, the polls, typing) get the default.
            Namespace::Remote
                if matches!(
                    self,
                    Method::RemoteOpen
                        | Method::RemoteLs
                        | Method::RemoteSessions
                        | Method::RemoteFetch
                        | Method::RemotePut
                ) =>
            {
                REMOTE_CALL
            }
            Namespace::Remote => DEFAULT_TIMEOUT,
            // A boot waits for the device (up to 120 s); every other device call is as long as a browser call (a
            // touch may wait 20 s for a cold input connection, a look for the first UI tree after a boot).
            Namespace::Device if self == Method::DeviceBoot => DEVICE_BOOT_TIMEOUT,
            Namespace::Device => BROWSER_TIMEOUT,
            _ => DEFAULT_TIMEOUT,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn names_are_unique_and_round_trip() {
        let mut seen = HashSet::new();
        for m in Method::ALL {
            assert!(seen.insert(m.name()), "duplicate {}", m.name());
            assert_eq!(Method::parse(m.name()), Some(m));
        }
        assert_eq!(seen.len(), Method::ALL.len());
    }

    #[test]
    fn names_follow_their_namespace() {
        for m in Method::ALL {
            let prefix = m.name().split('.').next().unwrap();
            let ok = match m.namespace() {
                Namespace::Hello => prefix == "hello",
                Namespace::Tabs => prefix == "tabs",
                Namespace::Decor => prefix == "tabs",
                Namespace::Panel => prefix == "panel",
                Namespace::View => prefix == "view",
                Namespace::Browser => prefix == "browser",
                Namespace::Convo => prefix == "convo",
                Namespace::Tools => prefix == "tools",
                Namespace::AgentTools => prefix == "mods",
                Namespace::Ui => matches!(prefix, "shell" | "settings" | "mods"),
                Namespace::Sidebar => prefix == "sidebar",
                Namespace::Actions => prefix == "actions",
                Namespace::Bar => prefix == "bar",
                Namespace::Session => prefix == "session",
                Namespace::Input => prefix == "tabs",
                Namespace::Storage => prefix == "storage",
                Namespace::Agents => prefix == "agents",
                Namespace::Fill => matches!(prefix, "browser" | "secret"),
                Namespace::Notice => prefix == "notice",
                Namespace::Chrome => prefix == "chrome",
                Namespace::Limits => prefix == "limits",
                Namespace::Remote => prefix == "remote",
                Namespace::Open => prefix == "open",
                Namespace::Device => prefix == "device",
                Namespace::Install => prefix == "install",
                Namespace::Usage => prefix == "usage",
                Namespace::Accounts => prefix == "accounts",
                Namespace::SessionList => prefix == "sessions",
            };
            assert!(ok, "{} is filed under the wrong namespace", m.name());
        }
    }

    #[test]
    fn unknown_names_do_not_parse() {
        for n in [
            "",
            "Hello",
            "panel",
            "panel.",
            "browser.fly",
            "view.image ",
            "tabs.list.x",
            "tabs.badge",
            "tabs.badge.set.x",
        ] {
            assert_eq!(Method::parse(n), None, "{n:?}");
        }
    }

    #[test]
    fn browser_calls_get_the_long_timeout() {
        assert_eq!(Method::BrowserWait.timeout(), BROWSER_TIMEOUT);
        assert_eq!(Method::ViewImage.timeout(), DEFAULT_TIMEOUT);
        // A mini-app is answered when its page has loaded, a diagram when it has drawn.
        assert_eq!(Method::ViewHtml.timeout(), BROWSER_TIMEOUT);
        assert_eq!(Method::ViewDiagram.timeout(), BROWSER_TIMEOUT);
        assert_eq!(Method::ViewModel.timeout(), BROWSER_TIMEOUT);
        assert!(BROWSER_TIMEOUT > DEFAULT_TIMEOUT);
    }

    #[test]
    fn a_fill_waits_for_the_persons_answer_and_the_page_address_does_not() {
        assert_eq!(Method::BrowserFill.timeout(), FILL_TIMEOUT);
        assert_eq!(Method::SecretAsk.timeout(), FILL_TIMEOUT);
        // A wrong answer's secret.result waits for the person's next try.
        assert_eq!(Method::SecretResult.timeout(), FILL_TIMEOUT);
        assert_eq!(Method::BrowserFillPage.timeout(), DEFAULT_TIMEOUT);
        assert!(FILL_TIMEOUT > Duration::from_secs(60));
    }

    #[test]
    fn every_method_and_namespace_is_listed_once() {
        assert_eq!(Method::ALL.len(), 94);
        assert_eq!(Namespace::ALL.len(), 28);
        for (i, ns) in Namespace::ALL.iter().enumerate() {
            assert!(!Namespace::ALL[..i].contains(ns), "{ns:?} twice");
        }
        for m in Method::ALL {
            assert!(Namespace::ALL.contains(&m.namespace()), "{}", m.name());
        }
    }

    #[test]
    fn remote_hello_is_a_short_call_and_the_long_remote_calls_have_their_own_time() {
        assert_eq!(Method::RemoteHello.namespace(), Namespace::Remote);
        assert_eq!(Method::parse("remote.hello"), Some(Method::RemoteHello));
        assert_eq!(Method::RemoteHello.timeout(), DEFAULT_TIMEOUT);
        assert!(REMOTE_CALL > DEFAULT_TIMEOUT);
        assert_eq!(Namespace::Remote.permission(), None);
        // The host starts a shell or reads a folder before it answers; the polls and typing are short.
        for m in [
            Method::RemoteOpen,
            Method::RemoteLs,
            Method::RemoteSessions,
            Method::RemoteFetch,
            Method::RemotePut,
        ] {
            assert_eq!(m.timeout(), REMOTE_CALL, "{}", m.name());
        }
        for m in [
            Method::RemotePlaces,
            Method::RemoteTabs,
            Method::RemoteAttach,
            Method::RemoteDetach,
            Method::RemoteInput,
            Method::RemoteResize,
            Method::RemoteOutput,
            Method::RemoteSnapshot,
            Method::RemoteClose,
            Method::RemoteStatus,
            Method::RemoteConvo,
            Method::RemoteFind,
            Method::RemoteCompact,
            Method::RemoteWebReady,
            Method::RemoteWebTake,
            Method::RemoteWebAnswer,
        ] {
            assert_eq!(m.timeout(), DEFAULT_TIMEOUT, "{}", m.name());
            assert_eq!(m.namespace(), Namespace::Remote, "{}", m.name());
            assert_eq!(Method::parse(m.name()), Some(m));
        }
    }

    /// Remote sessions PR 5: opening a remote tab is answered as soon as the tab is there (its link connects on its own
    /// worker), so it takes the default time; it is no `remote.*` method and no permission opens it.
    #[test]
    fn open_remote_is_a_short_call_of_its_own_namespace() {
        assert_eq!(
            Method::parse("open.remote"),
            Some(Method::OpenRemoteSession)
        );
        assert_eq!(Method::OpenRemoteSession.namespace(), Namespace::Open);
        assert_eq!(Method::OpenRemoteSession.timeout(), DEFAULT_TIMEOUT);
        assert_eq!(Namespace::Open.permission(), None);
        // Rule 1827: `open.claude` is its sibling.
        assert_eq!(Method::parse("open.claude"), Some(Method::OpenClaudeHere));
        assert_eq!(Method::OpenClaudeHere.namespace(), Namespace::Open);
        assert_eq!(Method::OpenClaudeHere.timeout(), DEFAULT_TIMEOUT);
    }

    /// Rule 1326: `install.staged` answers at once (it arms the install; it never waits for idle) and no permission
    /// opens it.
    #[test]
    fn install_staged_is_a_short_call_of_its_own_namespace() {
        assert_eq!(Method::parse("install.staged"), Some(Method::InstallStaged));
        assert_eq!(Method::InstallStaged.namespace(), Namespace::Install);
        assert_eq!(Method::InstallStaged.timeout(), DEFAULT_TIMEOUT);
        assert_eq!(Namespace::Install.permission(), None);
        assert_eq!(Method::parse("install"), None);
    }

    /// Issue #61: `sessions.list` is answered from what the window knows, so it is a short call, and no permission opens
    /// it. It is filed apart from `session.read`, which `sessions` opens.
    #[test]
    fn sessions_list_is_a_short_call_of_its_own_namespace() {
        assert_eq!(Method::parse("sessions.list"), Some(Method::SessionsList));
        assert_eq!(Method::SessionsList.namespace(), Namespace::SessionList);
        assert_eq!(Method::SessionsList.timeout(), DEFAULT_TIMEOUT);
        assert_eq!(Namespace::SessionList.permission(), None);
        for n in ["sessions", "session.list", "sessions.list.x"] {
            assert_eq!(Method::parse(n), None, "{n:?}");
        }
    }

    /// `notice.show` (2026-11-17) is a short call of its own namespace, opened by `actions`.
    #[test]
    fn notice_show_is_a_short_call_under_actions() {
        assert_eq!(Method::parse("notice.show"), Some(Method::NoticeShow));
        assert_eq!(Method::NoticeShow.namespace(), Namespace::Notice);
        assert_eq!(Method::NoticeShow.timeout(), DEFAULT_TIMEOUT);
        assert_eq!(Namespace::Notice.permission(), Some(Permission::Actions));
        assert_eq!(Method::parse("notice"), None);
        assert_eq!(Method::parse("notice.hide"), None);
    }

    #[test]
    fn a_mod_tool_call_waits_for_the_mods_30_seconds_and_a_listing_does_not() {
        assert_eq!(Method::ModsCall.timeout(), MOD_CALL_TIMEOUT);
        assert!(MOD_CALL_TIMEOUT > Duration::from_secs(30));
        assert_eq!(Method::ModsTools.timeout(), DEFAULT_TIMEOUT);
    }

    /// Device panel PR 5: twelve `device.*` methods under their own namespace, no permission, the boot's long time.
    #[test]
    fn device_methods_are_named_under_device() {
        let device: Vec<Method> = Method::ALL
            .into_iter()
            .filter(|m| m.namespace() == Namespace::Device)
            .collect();
        assert_eq!(device.len(), 12);
        for m in &device {
            assert!(m.name().starts_with("device."), "{}", m.name());
            assert_eq!(Method::parse(m.name()), Some(*m));
            let want = if *m == Method::DeviceBoot {
                DEVICE_BOOT_TIMEOUT
            } else {
                BROWSER_TIMEOUT
            };
            assert_eq!(m.timeout(), want, "{}", m.name());
        }
        assert!(DEVICE_BOOT_TIMEOUT > Duration::from_secs(120));
        assert_eq!(Namespace::Device.permission(), None);
        for n in ["device", "device.", "device.drive", "device.look.x"] {
            assert_eq!(Method::parse(n), None, "{n:?}");
        }
    }
}
