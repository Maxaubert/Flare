//! The control channel inside Flare (Surfaces stage 2): the [`Dispatcher`] the pipe server calls, and
//! the message it posts to the UI thread.
//!
//! The server runs on its own threads (rule 34); a call arrives on one of them, is checked against
//! its grant by `flare-ctl`, and comes here. Anything that touches the window or a tab's panel is a
//! [`CtlOp`] posted to the UI thread as `UiMsg::Ctl` and answered on a channel, with a time limit, so
//! the UI thread never waits on a client and a client never waits forever on the UI thread. Anything
//! that touches the disk (resolving a path the agent named) happens here, on the call's thread, with
//! the same checks a click on a path gets (rules 13 and 14).
//!
//! A connection's tab is named by its secret (`FLARE_TAB_TOKEN`), never by an id: see `docs/surfaces/protocol.md`.
//! A plugin that holds `tabs` may name another tab in a call, by the public id `tabs.list` gives (never a secret);
//! so may a plugin on a tab where the person clicked one of its actions or sidebar items (click scope, design 13).
//! Every other caller acts on its own tab only.
//!
//! Plugins phase 5: `session.read` reads the last entries of a tab's Claude transcript here, on the call's thread (the
//! window only says where the session is filed); `tabs.input` is checked here (the `input` permission, the tab, the
//! text's size and characters, the rate) before the window types it as a paste (rule 2's plugin exception); and
//! `storage.*` reads and changes the plugin's own store here, its writes going to a worker of their own.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flare_agent::icon_motion::IconMotion;
use flare_agent::kinds::{AgentKind, RESUMABLE_AGENTS};
use flare_ctl::{CallContext, CancelFlag, CtlError, Dispatcher, Grant, Method, code};
use flare_mods::Hub;
use flare_surfaces::PanelKind;
use flare_surfaces::agent_job::{Op as AgentOp, Target};
use flare_surfaces::agent_web::{self as agent_web, Button, WaitFor};
use flare_surfaces::app::{self, AppSpec};
use flare_surfaces::page_look::PageSize;
use flare_surfaces::preview;
use flare_tabs::decor::{Source as DecorSource, Tone};
use serde_json::{Value, json};

use crate::appctl::{Post, UiMsg};

#[path = "ctl_device.rs"]
mod device;
#[path = "ctl_remote_web.rs"]
mod remote_web;

/// The most text `view.text` takes, and so the most a panel shows of it (the same 4 MB a file gets).
pub const TEXT_MAX: usize = preview::TEXT_CAP;
/// How long a call waits for the UI thread before it answers `timeout`. Under the channel's own 15 s,
/// so the answer is ours, with a reason, and not the server's.
pub const UI_WAIT: Duration = Duration::from_secs(10);
/// How long a browser call waits for its page to load before it answers `timeout`: under the 60 s the
/// channel allows `browser.*`, so the answer is ours, with a reason.
pub const BROWSER_WAIT: Duration = Duration::from_secs(30);
/// How long `mods.call` waits for the window to hand the call to the mod's page, and the margin it keeps under
/// the channel's `MOD_CALL_TIMEOUT` so the page's wait ends first.
const MOD_UI_WAIT: Duration = Duration::from_secs(8);
const MOD_REPLY_MARGIN: Duration = Duration::from_secs(2);
/// How long the hub may still wait for a mod's page after `elapsed` of the call is spent: the rest of the
/// channel's `MOD_CALL_TIMEOUT` minus the margin, and never more than the hub's own `CALL_TIMEOUT`. A silent page
/// therefore ends the call with Flare's answer before the channel gives up on its own.
fn mod_wait_left(elapsed: Duration) -> Duration {
    (flare_ctl::method::MOD_CALL_TIMEOUT - MOD_REPLY_MARGIN)
        .saturating_sub(elapsed)
        .min(flare_mods::hub::CALL_TIMEOUT)
}

/// How long `browser.fill` and `secret.ask` wait for the window: the person's minute at the dialog and the page's
/// fill after it, inside the channel's `FILL_TIMEOUT`, so the answer is Flare's.
pub const ASK_CALL_WAIT: Duration = Duration::from_secs(75);

/// How often a waiting call looks at the stop flag.
const STOP_SLICE: Duration = Duration::from_millis(50);
/// The longest title a caller may give a panel (the header shows one line).
pub const TITLE_MAX: usize = 200;

/// What a call asks of the UI thread. Every variant names its tab: the tab is the connection's own,
/// resolved from its token, never one taken from the call's params.
#[derive(Debug)]
pub enum CtlOp {
    /// `tabs.list`: every shell tab, or only `own` when given.
    Tabs {
        own: Option<String>,
    },
    /// `tabs.list` for a plugin that holds `tabs` (plugins phase 3): every shell tab with its folder, its agent's
    /// kind, state and Claude session, and what its panel shows. With `questions` (the plugin holds `sessions` too,
    /// `Grant::may_read_questions`), each tab in the question state also carries its pending question (question
    /// bridge, phase 1).
    TabsWide {
        questions: bool,
    },
    /// The agent's own hooks report the question its tab is about to show (`convo.question`, question bridge phase 2).
    /// Already cleaned and capped on the call thread.
    HookQuestion {
        tab: String,
        question: crate::pending_question::HookQuestion,
        /// Claude's plan, when the question is about one (issue #498). Only Flare's own panel shows it.
        plan: Option<flare_agent::plan::Plan>,
    },
    /// The tab's folder, so a relative path can be resolved the way the tab sees it.
    TabCwd {
        tab: String,
    },
    /// `panel.state`. `cwd` is the folder the agent's Claude session works in, which its prompt and worktree hooks
    /// send along (changes after review, 2026-11-11): vetted on the call thread, and only from the agent.
    /// `tool` is true when the agent's `browser_state` tool asked (`"tool": true`, never a hook's call): the call is
    /// part of the agent's turn, so the page's glow pulses as it does for navigate and open.
    PanelState {
        tab: String,
        cwd: Option<String>,
        tool: bool,
    },
    /// `panel.state` with `"context": true`, which the agent's own prompt hook asks (rule 1268): the same answer with
    /// `context`, what the person marked in the panel. Answered when the page's selection is read, or without it after
    /// a short wait. Only one call per prompt the person sent (a plain Enter in the terminal of the tab in front) has
    /// the context; the agent grant alone is not enough, so a repeat or the agent's own tool gets the plain state.
    PanelContext {
        tab: String,
        cwd: Option<String>,
    },
    PanelClose {
        tab: String,
    },
    /// A file the call thread already vetted. `abs` is the file system's own name for it.
    ShowFile {
        tab: String,
        kind: PanelKind,
        abs: String,
        title: Option<String>,
        /// The line a text file opens at, marked (`view.file`'s `line`, from 1).
        line: Option<u32>,
    },
    ShowText {
        tab: String,
        text: String,
        title: Option<String>,
    },
    /// `panel.open` with kind `changes` (stage 6): that native panel on the tab.
    ShowConvo {
        tab: String,
        kind: PanelKind,
    },
    /// `convo.state` (stage 6): a compact summary of the conversation the tab's tracker has read.
    ConvoState {
        tab: String,
    },
    /// `view.html` and `view.diagram` (stage 5): the page is already written into the folder `spec`
    /// names (and that folder is the UI thread's to remove from now on). Answered when the page has
    /// loaded and, for a diagram, drawn.
    ShowApp {
        tab: String,
        spec: AppSpec,
        title: String,
        diagram: bool,
    },
    /// `browser.open` and `panel.open` web: the page is already vetted (`normalize_url`). Answered when
    /// the page has loaded.
    BrowserOpen {
        tab: String,
        url: String,
        /// The agent asked (its grant): the call is part of its turn and pulses the page's glow. A mod's or a
        /// plugin's open never does.
        agent: bool,
    },
    /// `browser.navigate`. Answered when the page has loaded, and at once for a size. `agent` as for `BrowserOpen`.
    BrowserNavigate {
        tab: String,
        to: NavTo,
        agent: bool,
    },
    /// `browser.look`, `click`, `type`, `press`, `scroll`, `wait` and `eval` (stage 4): the agent uses
    /// the tab's web panel. Answered by the browser's message when the work is done, or when the
    /// person takes over the page.
    BrowserAgent {
        tab: String,
        op: AgentOp,
        /// Raised when the call's client has gone: the job ends at the next turn of the agent timer.
        cancel: CancelFlag,
    },
    /// `device.*` (device panel PR 5): the agent uses the device panel of its own tab (rule 1322). Answered by the
    /// device controller when the call is done, or when the person takes over (`interrupted`).
    DeviceAgent {
        tab: String,
        op: crate::device_ctl::AgentReq,
        /// Raised when the call's client has gone: a running input call ends at the next tick.
        cancel: CancelFlag,
    },
    /// `browser.point` (rule 254): the agent's arrow over the tab's web page, or none (`clear`). Not a job: answered`n    /// once the arrow is measured, by the browser's message.
    BrowserPoint {
        tab: String,
        req: crate::web_ctl::PointReq,
    },
    /// `panel.open` with kind `mod:<id>` (stage 8): that mod's panel on the tab. The mod is on and has a panel
    /// (checked by the call's thread); answered once the panel is shown.
    ShowMod {
        tab: String,
        mod_id: String,
        /// The tab is the caller's own, so what its panel shows may go. On another tab (a plugin that holds `tabs`,
        /// or its background page) the panel must be closed or show this mod already, else `busy`.
        own: bool,
        /// The mod's generation ([`Hub::generation`]) when the call was checked: one switched off since is refused.
        generation: u64,
    },
    /// `tabs.badge.set` (plugins phase 1): checked on the call's thread (key, icon, tip, tone, rate), then kept
    /// by the window for the tab and drawn in its chip.
    BadgeSet {
        tab: String,
        source: DecorSource,
        key: String,
        icon: String,
        tip: String,
        tone: Tone,
        /// A plugin's generation ([`Hub::generation`]) when the call was checked (0 for the agent): a plugin
        /// switched off since, even if on again, is refused.
        generation: u64,
        /// The tab is the caller's own (its token's). A hidden session answers a call on it as `unavailable`, naming
        /// its opener, only when this is true; any other caller gets the answer an unknown tab gets (rule 1306).
        own: bool,
    },
    BadgeClear {
        tab: String,
        source: DecorSource,
        key: String,
    },
    /// `tabs.progress.set`: `value` 0 to 1, or None for an unknown amount.
    ProgressSet {
        tab: String,
        source: DecorSource,
        key: String,
        value: Option<f32>,
        label: String,
        /// As for `BadgeSet`.
        generation: u64,
        /// As for `BadgeSet`.
        own: bool,
    },
    ProgressClear {
        tab: String,
        source: DecorSource,
        key: String,
    },
    /// `sidebar.set` (plugins phase 4): the items of one of the plugin's sections, every one checked on the call's
    /// thread (the key is declared, the texts are clean, a tab is one the plugin may see).
    SidebarSet {
        plugin: String,
        key: String,
        items: Vec<crate::plugin_ui::Item>,
        /// As for `BadgeSet`.
        generation: u64,
    },
    /// `actions.set` (plugins phase 4): the state of one of the plugin's actions on `tab`, or on every tab.
    ActionsSet {
        plugin: String,
        key: String,
        tab: Option<String>,
        state: crate::plugin_ui::ActionState,
        /// As for `BadgeSet`.
        generation: u64,
    },
    /// `session.read` (plugins phase 5): where the tab's Claude session is filed, so the call's thread can read its
    /// transcript. Answered with `{session, folder, claude_dir}` (`session` null when none is known).
    SessionOf {
        tab: String,
        /// Whether a hidden session (rule 1302) may answer: true for its opener's `remote.fetch` and `remote.convo`,
        /// and for a call made with that session's own tab token. A plugin naming it gets the answer an unknown tab
        /// gets (rule 1306).
        hidden_ok: bool,
    },
    /// `tabs.input` (plugins phase 5): text a plugin types into the tab's shell as one paste, checked on the call's
    /// thread (the permission, the tab, the size, the characters, the rate), and an Enter after it when asked.
    TabInput {
        plugin: String,
        tab: String,
        text: String,
        enter: bool,
        /// As for `BadgeSet`.
        generation: u64,
    },
    /// `tabs.answer` (session bridge, phase 3): the params checked on the call's thread; the tab, the question's id,
    /// the live screen and the key are checked on the UI thread just before one digit is pressed.
    TabAnswer {
        plugin: String,
        tab: String,
        id: String,
        digest: String,
        answer: crate::plugin_answer::AnswerReq,
        /// As for `BadgeSet`.
        generation: u64,
    },
    /// The next step of a form answer that `TabAnswer` started (`{"running": run}`): the call's thread asks for it after
    /// a short wait, until the answer is done or stops (`answer_glue::ctl_tab_answer_step`).
    TabAnswerStep {
        plugin: String,
        tab: String,
        run: u64,
    },
    /// `tabs.send` (session bridge, phase 3): one checked line for a Claude tab that waits for a message, then its
    /// Enter, both checked again on the UI thread.
    TabSend {
        plugin: String,
        tab: String,
        text: String,
        /// As for `BadgeSet`.
        generation: u64,
    },
    /// A `tabs.answer` or `tabs.send` refused on the call's thread, for the plugin's refused log (the window writes
    /// every line). Nobody waits for its answer.
    LogRefused {
        plugin: String,
        tab: String,
        action: String,
        what: String,
        err: CtlError,
    },
    /// `bar.show` (plugins phase 6): the plugin's bar under the tab's terminal, checked on the call's thread (the plugin
    /// has a bar, the tab is one it may see, the rate). `busy` when another plugin's bar shows there.
    BarShow {
        plugin: String,
        tab: String,
        /// As for `BadgeSet`.
        generation: u64,
        /// As for `BadgeSet`.
        own: bool,
    },
    /// `bar.hide`: the plugin's bar leaves the tab (another plugin's stays).
    BarHide {
        plugin: String,
        tab: String,
    },
    /// `agents.motion.set` (owner decision 2026-10-26): checked on the call's thread (the agent, a motion of Flare's
    /// list that fits it, the rate); the window keeps the plugin's pick, and the agent's working tabs wear the newest.
    MotionSet {
        plugin: String,
        agent: AgentKind,
        motion: IconMotion,
        /// As for `BadgeSet`.
        generation: u64,
    },
    /// `agents.motion.clear`: the plugin's pick for the agent goes (an older pick of another plugin shows again).
    MotionClear {
        plugin: String,
        agent: AgentKind,
    },
    /// `chrome.tint {color}` (rule 1680): the plugin's tint of the top bar, a colour of Flare's list checked on the
    /// call's thread; the newest tint wins. Answered with `{color}`, the tint in force now.
    TintSet {
        plugin: String,
        colour: crate::plugin_chrome::TintColour,
        /// As for `BadgeSet`.
        generation: u64,
    },
    /// `chrome.tint {off: true}`: the plugin's tint goes (an older one of another plugin shows again).
    TintClear {
        plugin: String,
    },
    /// `limits.set {cpu}` (rule 1682): the plugin's limit on the tabs' programs, the cap checked on the call's thread;
    /// the newest limit wins. Answered with `{cpu}`, the limit in force now.
    LimitsSet {
        plugin: String,
        cpu: u8,
        /// As for `BadgeSet`.
        generation: u64,
    },
    /// `limits.clear`: the plugin's limit goes. Answered with `{cleared, cpu}`.
    LimitsClear {
        plugin: String,
    },
    /// `browser.fill.page` (the `fill` permission): the address of the tab's web page (never a mini-app's or a
    /// plugin's page). Answered with `{tab, url, host}`.
    FillPage {
        tab: String,
        /// As for `BadgeSet`.
        own: bool,
    },
    /// `browser.fill`: checked on the call's thread (the plugin, the params, the tab it may fill, its asks); the window
    /// checks the page's site against the login's addresses, asks the person in its own dialog and on Allow types
    /// the values into the page. Answered when the page is filled, or at the person's no. `values` prints nothing.
    Fill {
        plugin: String,
        plugin_name: String,
        tab: String,
        login_name: String,
        login_uris: Vec<String>,
        values: flare_mods::fill::Values,
        /// The plugin may fill `tab` only through an agent's waiting call (tool scope): Allow checks it again.
        via_call: bool,
        /// As for `BadgeSet`.
        generation: u64,
        /// As for `BadgeSet`.
        own: bool,
    },
    /// `secret.ask`: Flare's own masked field, titled with the plugin's name. Answered with `{text}` (to this
    /// plugin only, never logged) or `{cancelled: true}`.
    SecretAsk {
        plugin: String,
        title: String,
        label: String,
        /// The line under the title, the button's word and the error line (in the sub's place, in red); empty when
        /// the plugin left them out.
        sub: String,
        button: String,
        error: String,
        /// `verify`: the dialog stays open, checking, after the text is sent, until `secret.result` (rule 1274); and
        /// the line it shows then (empty: Flare's words).
        verify: bool,
        checking: String,
        /// As for `BadgeSet`.
        generation: u64,
    },
    /// `secret.result`: the plugin's word on the text of its `verify` ask `ask` (rule 1274). Answered at once for a
    /// right answer or an end, and with the person's next try (or a cancel) for a wrong one.
    SecretResult {
        plugin: String,
        ask: String,
        verdict: flare_mods::fill::Verdict,
        generation: u64,
    },
    /// `notice.show` (rule 1275): the plugin's notice under the title bar, its text checked and cleaned on the call's
    /// thread. A newer one of the same plugin takes its place. Answered with `{shown: true}`.
    NoticeShow {
        plugin: String,
        text: String,
        /// `kind: "error"`: a red edge.
        error: bool,
        /// As for `BadgeSet`.
        generation: u64,
    },
    /// `mods.call` (stage 8): hand a tool call to the mod's page in this tab, opening the mod's panel there
    /// first when it is not showing. Answered when the call is queued for the page; the page's own answer comes
    /// back through the hub.
    ModTool {
        tab: String,
        mod_id: String,
        call_id: String,
        tool: String,
        input: Value,
    },
    /// `remote.open` (remote sessions PR 2): a hidden session (rule 1302) in a host folder the call's thread checked
    /// is one, with a session id that passed `valid_resume`. Answered with `{tab, session}`. An `open_id` the host
    /// answered lately is answered with the session it opened, not a second one (rule 1210). `opener` is the opener's
    /// machine as its link named it (`viewer_of`), None when the bridge named none.
    RemoteOpen {
        folder: String,
        resume: Option<String>,
        open_id: Option<String>,
        opener: Option<String>,
    },
    /// `remote.open` of a past session a person picked (`past`): the call's thread looked at it, and the window opens it
    /// only when no tab and no hidden session holds it. `account` is the one whose own folder holds it.
    RemoteResume {
        folder: String,
        session: String,
        account: Option<String>,
        open_id: Option<String>,
        opener: Option<String>,
    },
    /// What the host's workers need to list past sessions (`past_host::Facts`). It never leaves this process.
    RemotePast,
    /// `remote.tabs`: every hidden session (rule 1303) with its folder, title, the agent's state word and session.
    RemoteTabs,
    /// `remote.attach`: connection `conn` follows the hidden session (its handle and output tail go into the
    /// `RemoteHost`). Answered with `{tab, cols, rows, seq}`. `viewer` renames the session's opener (rule 1302).
    RemoteAttach {
        tab: String,
        conn: u64,
        viewer: Option<String>,
    },
    /// `remote.input`: intents the call's thread checked (rule 279), typed into the tab.
    /// With `question` (its id and kind, rule 2111) only while the tab still shows that question.
    RemoteInput {
        tab: String,
        intents: Vec<flare_term::handle::RemoteIntent>,
        question: Option<(String, String)>,
    },
    /// `remote.resize`: a clamped size; the remote viewer owns the tab's size from now (rule 282). `viewer` is the
    /// viewer's machine as its link named it, for the host's fitted view (rule 1211); None when the bridge said none.
    RemoteResize {
        tab: String,
        cols: usize,
        rows: usize,
        viewer: Option<String>,
    },
    /// The last remote viewer of the tab detached or went. Never ends it (rule 280); a hidden session keeps its
    /// opener's size (rule 1302).
    RemoteRelease {
        tab: String,
    },
    /// `remote.close`: the hidden session ends at once, never asking on this screen (rule 1305).
    RemoteClose {
        tab: String,
    },
    /// `remote.status` (remote sessions PR 4): every hidden session as the host's own marks say it (rules 294, 1303).
    /// Answered with `{tabs}`; the worker numbers it.
    RemoteStatus,
    /// `remote.compact` (rule 1581): the hidden session's Claude is compacted by this window's own runner, as its tab
    /// menu would. Answered with `{tab, result}`, `result` being `ok`, `busy` or `not_claude`.
    RemoteCompact {
        tab: String,
    },
    /// `remote.find` (rule 1307): the hidden session that holds `open_id` (an id the worker checked), answered with
    /// `{tab}`. Only hidden sessions are searched, never a strip tab; `no_tab` when none holds it, `unavailable` while
    /// this window has not restored its saved tabs yet.
    RemoteFind {
        open_id: String,
    },
    /// `open.remote` (remote sessions PR 5): a tab here that shows a session on `machine` (an id the worker found in
    /// `machines.json`) in the host's `folder`, resuming `resume` there (checked with `valid_resume`). In front only
    /// when `front` (the `flare open` command); the agent's open leaves the front tab where it is. Answered with `{tab}`.
    OpenRemote {
        machine: String,
        folder: String,
        resume: Option<String>,
        front: bool,
        /// The caller's own tab (an agent's token), None for `flare open --on`: a hidden session's agent is refused
        /// (rule 1302), since a tab it opened would show on this screen.
        caller: Option<String>,
    },
    /// `open.claude` (rule 1827, `flare open <folder> --claude`): a tab here in `folder` (a folder the worker found) whose
    /// shell (the one the worker picked) starts a new Claude as `first` says. In front only when `front`, which a caller
    /// inside a tab never gets. Answered with `{tab}`; `busy` until the saved tabs are back.
    OpenClaude {
        folder: String,
        first: flare_shells::first::FirstStart,
        shell: String,
        front: bool,
        /// The caller's own tab: a hidden session's agent is refused, as for `OpenRemote` (rule 1302).
        caller: Option<String>,
        /// Set once, by the window as it opens the tab or by the worker that stopped waiting: only the first of the two
        /// counts, so an ask that timed out opens no tab later and can be asked again.
        claim: Arc<AtomicBool>,
    },
    /// `sessions.list` (issue #61, `flare sessions`): every shell tab with its folder, machine, agent, session and state.
    /// `caller` is the tab the command ran in, when it showed that tab's secret: with an agent in it the list is that
    /// tab only. `busy` until the saved tabs are back.
    SessionsList {
        caller: Option<String>,
    },
    /// `install.staged` (rule 1326): the call's worker read the stage (`sig`, `Manifest::signature`) and checked who
    /// signed it; the window arms its flow for that stage (or with `check` only says where it stands). Answered at once
    /// with `{state, why?}`; the install itself waits for every agent to be idle.
    InstallStaged {
        sig: String,
        check: bool,
    },
    /// `usage.report` (sidebar quick view, rules 1400 to 1402): the numbers the tab's status line passed on, vetted
    /// on the call thread. Answered at once with `{}`.
    UsageReport {
        tab: String,
        report: crate::usage_feed::Report,
        /// The tab's own context in use (rule 1531), for its menu's "Compact" row; never the quick view's.
        context: crate::usage_feed::ContextNews,
        /// The tab's own model and effort (rule 1820), for its row's second line; never the quick view's.
        about: crate::usage_feed::AboutNews,
    },
    /// `accounts.login` (rule 1604): "/login" was typed in this tab's Claude. Answered with `{result}`.
    AccountLogin {
        tab: String,
    },
    /// `usage.report` with `provider: "agy"` (provider tabs, rule 1463): agy's quota and plan from Flare's agy status
    /// line helper, vetted on the call thread. Never lands on Claude.
    AgyReport {
        tab: String,
        usage: crate::usage_feed::AiUsage,
    },
}

/// Where `browser.navigate` sends the page, or the size it lays the page out at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavTo {
    Url(String),
    Back,
    Forward,
    Reload,
    /// The page stays where it is and is laid out at this size (`flare_surfaces::page_look`).
    Size {
        size: PageSize,
        rotated: bool,
    },
}

/// A request for the UI thread with the channel its answer goes back on.
pub struct CtlRequest {
    pub op: CtlOp,
    /// When the caller stops waiting. The UI thread does nothing for a request that arrives after it:
    /// the caller was told `timeout`, and the window must not change after that.
    pub deadline: Instant,
    pub reply: mpsc::Sender<Result<Value, CtlError>>,
}

/// A [`CtlRequest`] that can sit in a `UiMsg` (which is `Debug`): it prints its kind only, never a
/// path or the text.
pub struct CtlRequestBox(pub CtlRequest);

impl std::fmt::Debug for CtlRequestBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.0.op {
            CtlOp::Tabs { .. } => "CtlOp::Tabs",
            CtlOp::TabsWide { .. } => "CtlOp::TabsWide",
            CtlOp::HookQuestion { .. } => "CtlOp::HookQuestion",
            CtlOp::TabCwd { .. } => "CtlOp::TabCwd",
            CtlOp::PanelState { .. } => "CtlOp::PanelState",
            CtlOp::PanelContext { .. } => "CtlOp::PanelContext",
            CtlOp::PanelClose { .. } => "CtlOp::PanelClose",
            CtlOp::ShowFile { .. } => "CtlOp::ShowFile",
            CtlOp::ShowText { .. } => "CtlOp::ShowText",
            CtlOp::ShowConvo { .. } => "CtlOp::ShowConvo",
            CtlOp::ConvoState { .. } => "CtlOp::ConvoState",
            CtlOp::ShowApp { .. } => "CtlOp::ShowApp",
            CtlOp::BrowserOpen { .. } => "CtlOp::BrowserOpen",
            CtlOp::BrowserNavigate { .. } => "CtlOp::BrowserNavigate",
            CtlOp::BrowserAgent { .. } => "CtlOp::BrowserAgent",
            CtlOp::BrowserPoint { .. } => "CtlOp::BrowserPoint",
            CtlOp::DeviceAgent { .. } => "CtlOp::DeviceAgent",
            CtlOp::ShowMod { .. } => "CtlOp::ShowMod",
            CtlOp::ModTool { .. } => "CtlOp::ModTool",
            CtlOp::BadgeSet { .. } => "CtlOp::BadgeSet",
            CtlOp::BadgeClear { .. } => "CtlOp::BadgeClear",
            CtlOp::ProgressSet { .. } => "CtlOp::ProgressSet",
            CtlOp::ProgressClear { .. } => "CtlOp::ProgressClear",
            CtlOp::SidebarSet { .. } => "CtlOp::SidebarSet",
            CtlOp::ActionsSet { .. } => "CtlOp::ActionsSet",
            CtlOp::SessionOf { .. } => "CtlOp::SessionOf",
            CtlOp::TabInput { .. } => "CtlOp::TabInput",
            CtlOp::TabAnswer { .. } => "CtlOp::TabAnswer",
            CtlOp::TabAnswerStep { .. } => "CtlOp::TabAnswerStep",
            CtlOp::TabSend { .. } => "CtlOp::TabSend",
            CtlOp::LogRefused { .. } => "CtlOp::LogRefused",
            CtlOp::BarShow { .. } => "CtlOp::BarShow",
            CtlOp::BarHide { .. } => "CtlOp::BarHide",
            CtlOp::MotionSet { .. } => "CtlOp::MotionSet",
            CtlOp::MotionClear { .. } => "CtlOp::MotionClear",
            CtlOp::TintSet { .. } => "CtlOp::TintSet",
            CtlOp::TintClear { .. } => "CtlOp::TintClear",
            CtlOp::LimitsSet { .. } => "CtlOp::LimitsSet",
            CtlOp::LimitsClear { .. } => "CtlOp::LimitsClear",
            CtlOp::FillPage { .. } => "CtlOp::FillPage",
            CtlOp::Fill { .. } => "CtlOp::Fill",
            CtlOp::SecretAsk { .. } => "CtlOp::SecretAsk",
            CtlOp::SecretResult { .. } => "CtlOp::SecretResult",
            CtlOp::NoticeShow { .. } => "CtlOp::NoticeShow",
            CtlOp::RemoteOpen { .. } => "CtlOp::RemoteOpen",
            CtlOp::RemoteResume { .. } => "CtlOp::RemoteResume",
            CtlOp::RemotePast => "CtlOp::RemotePast",
            CtlOp::RemoteTabs => "CtlOp::RemoteTabs",
            CtlOp::RemoteAttach { .. } => "CtlOp::RemoteAttach",
            CtlOp::RemoteInput { .. } => "CtlOp::RemoteInput",
            CtlOp::RemoteResize { .. } => "CtlOp::RemoteResize",
            CtlOp::RemoteRelease { .. } => "CtlOp::RemoteRelease",
            CtlOp::RemoteClose { .. } => "CtlOp::RemoteClose",
            CtlOp::RemoteStatus => "CtlOp::RemoteStatus",
            CtlOp::RemoteCompact { .. } => "CtlOp::RemoteCompact",
            CtlOp::RemoteFind { .. } => "CtlOp::RemoteFind",
            CtlOp::OpenRemote { .. } => "CtlOp::OpenRemote",
            CtlOp::OpenClaude { .. } => "CtlOp::OpenClaude",
            CtlOp::SessionsList { .. } => "CtlOp::SessionsList",
            CtlOp::InstallStaged { .. } => "CtlOp::InstallStaged",
            CtlOp::UsageReport { .. } => "CtlOp::UsageReport",
            CtlOp::AccountLogin { .. } => "CtlOp::AccountLogin",
            CtlOp::AgyReport { .. } => "CtlOp::AgyReport",
        })
    }
}

/// Where a path of the agent's is resolved again: the checks of a click on a path. A seam so a test
/// can answer without a disk.
pub type Resolve = Arc<dyn Fn(&str, &str, &str) -> Option<(String, String)> + Send + Sync>;

/// The production resolver: `flare_term::path_open::resolve_openable_file` (rule 13).
pub fn real_resolve() -> Resolve {
    Arc::new(flare_term::path_open::resolve_openable_file)
}

/// Which tab owns a secret (the session manager's answer, from any thread).
pub type TabOf = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Is "Let mini apps use the internet" on? Asked from any thread, at every request.
pub type NetSwitch = Arc<dyn Fn() -> bool + Send + Sync>;

/// What `view.html` and `view.diagram` need: where the apps' folders go, how a page named by path is
/// resolved again, the user's network switch and the Mermaid build a diagram is drawn with.
pub struct AppsCfg {
    pub root: std::path::PathBuf,
    pub resolve_html: Resolve,
    /// How a model named by path is resolved again (`view.model`): rules 13 and 14, and its own list of extensions.
    pub resolve_model: Resolve,
    pub network: NetSwitch,
    pub mermaid: &'static [u8],
    /// False only for the e2e's seam `APP_NO_POLICY`: a page is written without its policy so the second
    /// wall (the browser glue's refusal of outside requests) can be tested alone. Always true otherwise.
    pub policy: bool,
}

impl AppsCfg {
    pub fn new(
        root: std::path::PathBuf,
        resolve_html: Resolve,
        resolve_model: Resolve,
        network: NetSwitch,
        mermaid: &'static [u8],
    ) -> Self {
        Self {
            root,
            resolve_html,
            resolve_model,
            network,
            mermaid,
            policy: true,
        }
    }

    /// The e2e's seam: pages are written without their policy.
    pub fn without_policy(mut self) -> Self {
        self.policy = false;
        self
    }
}

/// The Mermaid build every diagram is drawn with (assets/mermaid/README.md).
pub static MERMAID: &[u8] = include_bytes!("../../../assets/mermaid/mermaid.min.js");

/// The 3D model viewer, three.js built once (assets/three/README.md).
pub static MODEL_VIEWER: &[u8] = include_bytes!("../../../assets/three/viewer.js");

/// The production resolver of a model file: its extensions, not the click allowlist (rules 13 and 14).
pub fn real_resolve_model() -> Resolve {
    Arc::new(|cwd, text, home| {
        flare_term::path_open::resolve_file_of(cwd, text, home, &flare_surfaces::model::MODEL_EXTS)
    })
}

pub struct AppDispatcher {
    post: Post,
    /// The tab that owns a token (the session manager's, off the UI thread).
    tab_of: TabOf,
    resolve: Resolve,
    home: String,
    /// Set first thing at quit: every waiting call answers `unavailable` within one slice.
    stopping: Arc<AtomicBool>,
    /// The user's "Let agents run scripts in pages" switch, read at every request (off by default).
    eval: EvalSwitch,
    /// Mini-apps (stage 5); without it `view.html` and `view.diagram` answer `unavailable`.
    apps: Option<AppsCfg>,
    /// Mods (stage 8): tokens, tools and the calls waiting on a mod's page. Without it no token resolves and
    /// the mod methods answer `unavailable`.
    mods: Option<Arc<Hub>>,
    /// The decor limit (plugins phase 1): one bucket per tab and caller, spent here before the window hears of a
    /// change, so a flood of badges never reaches the UI thread.
    decor_rate: Mutex<HashMap<(String, DecorSource), flare_ctl::session::Bucket>>,
    /// A plugin's decor limit across all its tabs (design 13): one bucket per plugin.
    decor_plugin_rate: Mutex<HashMap<String, flare_ctl::session::Bucket>>,
    /// `sidebar.set` per section and `actions.set` per plugin (design 13), spent here like the decor limit.
    surface_rate: Mutex<HashMap<String, flare_ctl::session::Bucket>>,
    /// The clock of the decor limit and of the browser calls in remote tabs (a test passes its own).
    clock: fn() -> Instant,
    /// Remote sessions (PR 2): the bridge key and the tabs remote viewers follow. Without it no token is the bridge and
    /// the `remote.*` methods are neither listed nor answered.
    remote: Option<Arc<crate::remote_host::RemoteHost>>,
    /// Remote sessions (PR 5): the machines `open.remote` may name (the profile's `machines.json`). Without it
    /// `open.remote` is neither listed nor answered.
    machines: Option<Arc<dyn crate::machines::MachinesPort>>,
    /// The shell a new Claude tab opens in (rule 1827). Without it `open.claude` is neither listed nor answered.
    first_shell: Option<FirstShell>,
    /// This run's session list key (issue #61, `session_list`): the one token that is the lister grant. Without it no
    /// token is, and `sessions.list` is not listed.
    list_key: Option<String>,
    /// Device panel PR 5: the agent's `device.*` tools work in this run (kept by the window: the panel is offered with
    /// an Xcode, and the window shows). False lists none and answers each `unavailable`.
    device: Arc<AtomicBool>,
    /// The staged build of an installed copy (rule 1326): `install.staged` reads it. Without it (a build run from a
    /// build folder) `install.staged` is not listed and answers `refused`.
    staged: Option<crate::appctl::staged_glue::StagedProbe>,
    /// Whether `install.staged` holds an agent to a Developer ID build (macOS; a test sets it).
    staged_mac: bool,
}

/// Picks the shell a new Claude tab opens in, or says why none can start it (`flare_shells::first::pick_shell`).
/// BLOCKING on the first look at this machine's shells: a call's worker only.
pub type FirstShell = Arc<dyn Fn() -> Result<flare_shells::first::Picked, String> + Send + Sync>;

/// The longest folder `open.remote` and `open.claude` take, in bytes.
const OPEN_FOLDER_MAX: usize = 4096;

/// New Claudes `open.claude` starts, whoever asks (rule 1827): this many at once, then one every 12 seconds.
const OPEN_CLAUDE_BURST: f64 = 5.0;
const OPEN_CLAUDE_RATE: f64 = 1.0 / 12.0;
const OPEN_CLAUDE_BUCKET: &str = "open.claude";

/// Buckets kept at most; past it the map starts again (a bucket is only a second of memory).
const DECOR_BUCKETS_MAX: usize = 1024;
/// Decor changes one plugin may make in a second, all its tabs together (design 13).
pub const DECOR_PER_PLUGIN: f64 = 30.0;

/// Is `browser.eval` switched on for the agent? Asked from any thread, at every request.
pub type EvalSwitch = Arc<dyn Fn() -> bool + Send + Sync>;

impl AppDispatcher {
    pub fn new(
        post: Post,
        tab_of: TabOf,
        resolve: Resolve,
        home: String,
        stopping: Arc<AtomicBool>,
    ) -> Self {
        Self {
            post,
            tab_of,
            resolve,
            home,
            stopping,
            eval: Arc::new(|| false),
            apps: None,
            mods: None,
            decor_rate: Mutex::new(HashMap::new()),
            decor_plugin_rate: Mutex::new(HashMap::new()),
            surface_rate: Mutex::new(HashMap::new()),
            clock: Instant::now,
            remote: None,
            machines: None,
            first_shell: None,
            list_key: None,
            device: Arc::new(AtomicBool::new(false)),
            staged: None,
            staged_mac: cfg!(target_os = "macos"),
        }
    }

    /// An installed copy (rule 1326): `install.staged` reads the stage with `probe`. `mac` holds the agent to a
    /// Developer ID build.
    pub fn with_staged(
        mut self,
        probe: crate::appctl::staged_glue::StagedProbe,
        mac: bool,
    ) -> Self {
        self.staged = Some(probe);
        self.staged_mac = mac;
        self
    }

    /// `install.staged` (rule 1326): the agent's (the `install_staged_build` tool, `flare --install-staged`). It does
    /// what a click on "Build ready" does, but armed: the install starts only once every agent is idle (the caller's
    /// own turn included), so it never cuts off a session. Read here, on the call's worker: the stage's manifest and
    /// who signed it (`codesign`, a fraction of a second). On macOS an agent installs only a Developer ID build.
    /// Answered at once: `state` is `armed`, `installing`, `none` or `refused` (`staged` for a `check`), with the
    /// commit, `signed` and a `why` when there is one.
    fn install_staged(&self, params: &Value) -> Result<Value, CtlError> {
        only_fields(params, &["check"], "install.staged")?;
        let check = match params.get("check") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => {
                return Err(CtlError::new(
                    code::BAD_PARAMS,
                    "check must be true or false",
                ));
            }
        };
        let Some(probe) = self.staged.as_ref() else {
            return Ok(json!({
                "state": "refused",
                "why": "this Flare is not an installed copy (it runs from a build folder), so it installs no staged build",
            }));
        };
        let look = match probe() {
            Ok(Some(l)) => l,
            Ok(None) => return Ok(json!({"state": "none", "why": "no build is staged"})),
            Err(why) => {
                return Ok(
                    json!({"state": "none", "why": format!("the stage is not ready: {why}")}),
                );
            }
        };
        let mut out = json!({
            "commit": look.commit,
            "short": flare_update::staged::short(&look.commit),
            "built_at": look.built_at,
            "signed": look.signing.word(),
            "developer_id": look.signing.developer_id(),
            "signer": look.signing.describe(),
        });
        if !check
            && let Err(why) =
                crate::appctl::staged_glue::agent_may_install(&look.signing, self.staged_mac)
        {
            out["state"] = json!("refused");
            out["why"] = json!(why);
            return Ok(out);
        }
        let answer = self.ask(CtlOp::InstallStaged {
            sig: look.sig,
            check,
        })?;
        for k in ["state", "why"] {
            if let Some(v) = answer.get(k) {
                out[k] = v.clone();
            }
        }
        Ok(out)
    }

    /// Serves remote sessions (PR 2): the bridge key resolves to the bridge grant and `remote.*` is answered.
    pub fn with_remote(mut self, host: Arc<crate::remote_host::RemoteHost>) -> Self {
        self.remote = Some(host);
        self
    }

    /// Opens remote sessions here (PR 5): `open.remote` names a machine of `machines`.
    pub fn with_machines(mut self, machines: Arc<dyn crate::machines::MachinesPort>) -> Self {
        self.machines = Some(machines);
        self
    }

    /// Opens new Claude tabs here (rule 1827): `open.claude` opens them in the shell `pick` names.
    pub fn with_first_shell(mut self, pick: FirstShell) -> Self {
        self.first_shell = Some(pick);
        self
    }

    /// Lists the sessions for the person's own tools (issue #61): `key` is the lister grant.
    pub fn with_list_key(mut self, key: String) -> Self {
        self.list_key = Some(key);
        self
    }

    /// `sessions.list` (issue #61): `flare sessions`, for the list key only. The ui grant passes the channel's own
    /// check, so every other grant is refused here again.
    fn sessions_list(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        if ctx.grant != Grant::Lister {
            return Err(CtlError::new(
                code::FORBIDDEN,
                "sessions.list is for the flare sessions command only",
            ));
        }
        only_fields(params, &[], "sessions.list")?;
        self.ask(CtlOp::SessionsList {
            caller: ctx.tab.clone(),
        })
    }

    /// `open.claude` (rule 1827): `flare open <folder> --claude`. Everything the command checked is checked again here,
    /// since any program of this user can say what the command says. The message is never logged or echoed.
    fn open_claude(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        let pick = self
            .first_shell
            .as_ref()
            .ok_or_else(|| CtlError::new(code::UNAVAILABLE, "this Flare opens no Claude tabs"))?;
        only_fields(
            params,
            &["folder", "message", "remote_control", "front"],
            "open.claude",
        )?;
        let bad = |why: String| CtlError::new(code::BAD_PARAMS, why);
        let folder =
            str_param(params, "folder")?.ok_or_else(|| bad("folder is required".into()))?;
        let path = std::path::Path::new(folder);
        if folder.len() > OPEN_FOLDER_MAX
            || folder.chars().any(char::is_control)
            || !path.is_absolute()
        {
            return Err(bad(
                "folder is an absolute path: no control characters, at most 4096 bytes".into(),
            ));
        }
        let remote_control = bool_param(params, "remote_control")?.unwrap_or(true);
        // Asked for inside a tab: the front tab stays, so what the person types there never lands in the new session.
        let front = bool_param(params, "front")? == Some(true) && ctx.tab.is_none();
        let first = flare_shells::first::FirstStart::new(
            folder,
            remote_control,
            str_param(params, "message")?,
        )
        .map_err(bad)?;
        // Before the first look at the folder: a look alone makes Windows sign in to the other machine.
        if flare_shells::cwd::is_remote(folder) {
            return Err(CtlError::new(
                code::BAD_PARAMS,
                "folder is on this computer, not a network path",
            ));
        }
        // sync-ok: the call's own worker
        if !path.is_dir() {
            return Err(CtlError::new(
                code::NOT_FOUND,
                format!("there is no folder {folder}"),
            ));
        }
        let shell = pick().map_err(|why| CtlError::new(code::UNAVAILABLE, why))?;
        self.spend_bucket(
            OPEN_CLAUDE_BUCKET.into(),
            OPEN_CLAUDE_RATE,
            OPEN_CLAUDE_BURST,
            || "too many new Claude tabs at once; wait 12 seconds".into(),
        )?;
        let claim = Arc::new(AtomicBool::new(false));
        let answer = self.ask(CtlOp::OpenClaude {
            folder: folder.to_string(),
            first,
            shell: shell.id,
            front,
            caller: ctx.tab.clone(),
            claim: Arc::clone(&claim),
        });
        let mut out = match answer {
            // A window that is slow to start did not take the ask, and now it cannot: the command may ask again and no
            // message is sent twice.
            Err(e) if e.code == code::TIMEOUT => {
                return Err(if claim.swap(true, Ordering::SeqCst) {
                    CtlError::new(
                        code::TIMEOUT,
                        "Flare's window did not answer in time; the tab may still have opened",
                    )
                } else {
                    self.give_back(OPEN_CLAUDE_BUCKET);
                    CtlError::new(
                        code::BUSY,
                        "Flare's window did not answer in time; nothing was opened",
                    )
                });
            }
            Err(e) => {
                // Nothing opened: the command's own asks while the saved tabs open never use up the limit.
                self.give_back(OPEN_CLAUDE_BUCKET);
                return Err(e);
            }
            Ok(v) => v,
        };
        out["shell"] = json!(shell.name);
        if let Some(saved) = shell.instead_of {
            out["instead_of"] = json!(saved);
        }
        Ok(out)
    }

    /// `open.remote` (remote sessions PR 5): the agent's tool and `flare open --on`. The machine must be one
    /// `machines.json` names (read here, on the call's worker); the folder is a path of that machine, never statted or
    /// opened here (it is the host's to check, rule 287); a resume id must pass `valid_resume`. The tab opens at once
    /// and its link connects on its own worker, so the answer never waits for ssh. Whoever calls, the opened tab takes
    /// no typing from them: the agent's grant has no `remote.*`, `shell.input` or `tabs.input` (rule 299).
    fn open_remote(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        let machines = self.machines.as_ref().ok_or_else(|| {
            CtlError::new(code::UNAVAILABLE, "this Flare opens no remote sessions")
        })?;
        only_fields(
            params,
            &["machine", "folder", "resume", "front"],
            "open.remote",
        )?;
        let machine = str_param(params, "machine")?
            .ok_or_else(|| CtlError::new(code::BAD_PARAMS, "machine is required"))?;
        if !crate::machines::argv_word(machine) {
            return Err(CtlError::new(
                code::BAD_PARAMS,
                "machine is an id from machines.json, one plain word",
            ));
        }
        let folder = str_param(params, "folder")?
            .ok_or_else(|| CtlError::new(code::BAD_PARAMS, "folder is required"))?;
        if folder.trim().is_empty()
            || folder.len() > OPEN_FOLDER_MAX
            || folder.chars().any(char::is_control)
        {
            return Err(CtlError::new(
                code::BAD_PARAMS,
                "folder is a path on that machine: not empty, no control characters, at most 4096 bytes",
            ));
        }
        let resume = match str_param(params, "resume")? {
            None => None,
            Some(r) => Some(
                flare_agent::resume::valid_resume(Some(r))
                    .ok_or_else(|| CtlError::new(code::BAD_PARAMS, "resume is not a session id"))?
                    .to_string(),
            ),
        };
        let front = match params.get("front") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => {
                return Err(CtlError::new(
                    code::BAD_PARAMS,
                    "front must be true or false",
                ));
            }
        };
        if machines.get(machine).is_none() {
            return Err(CtlError::new(
                code::NOT_FOUND,
                crate::machines::unknown_machine(machine, &machines.list()),
            ));
        }
        self.ask(CtlOp::OpenRemote {
            machine: machine.to_string(),
            folder: folder.to_string(),
            resume,
            front,
            caller: ctx.tab.clone(),
        })
    }

    /// The tab a call acts on (plugins phase 3): the `tab` it names, or else the caller's own. A caller may name its
    /// own tab; another one only with a grant that may act on any tab (a plugin that holds `tabs`). A background
    /// page has no tab of its own, so without `tabs` it can name none, and with it, it must name one. The id is
    /// the public one `tabs.list` gives; a tab that is not open answers `no_tab` on the UI thread. A tab where the
    /// person clicked one of the plugin's actions or sidebar items counts as one it may name (click scope).
    fn scoped_tab(&self, ctx: &CallContext, params: &Value) -> Result<String, CtlError> {
        match str_param(params, "tab")? {
            Some(t) if ctx.tab.as_deref() == Some(t) => Ok(t.to_string()),
            Some(t) if ctx.grant.may_act_on_any_tab() || self.clicked_on(ctx, t) => {
                if t.is_empty() || t.len() > 64 {
                    return Err(CtlError::new(code::BAD_PARAMS, "tab is a tab's id"));
                }
                Ok(t.to_string())
            }
            Some(_) => Err(CtlError::new(
                code::FORBIDDEN,
                "naming another tab needs the tabs permission",
            )),
            None => Self::tab_of_call(ctx),
        }
    }

    /// Whether `tab` is the caller's own (the tab of the token it called with). Only then may a hidden session answer
    /// as one (rule 1306); any other caller naming it gets the answer an unknown tab gets.
    fn owns(ctx: &CallContext, tab: &str) -> bool {
        ctx.tab.as_deref() == Some(tab)
    }

    /// Whether the person's click on one of the calling plugin's actions or sidebar items gave it scope on `tab`.
    fn clicked_on(&self, ctx: &CallContext, tab: &str) -> bool {
        match (&ctx.grant, &self.mods) {
            (Grant::Mod { id, .. }, Some(hub)) => hub.has_click_scope(id, tab),
            _ => false,
        }
    }

    /// Whether the calling plugin may see `tab`: its own, any with `tabs`, or one a click gave it.
    fn may_see_tab(&self, ctx: &CallContext, tab: &str) -> bool {
        ctx.tab.as_deref() == Some(tab)
            || ctx.grant.may_act_on_any_tab()
            || self.clicked_on(ctx, tab)
    }

    /// The tab a decor call is about, and who is calling: the caller's own tab, or for a plugin that holds `tabs`
    /// any tab it names ([`AppDispatcher::scoped_tab`]).
    fn decor_target(
        &self,
        ctx: &CallContext,
        params: &Value,
    ) -> Result<(String, DecorSource), CtlError> {
        let tab = self.scoped_tab(ctx, params)?;
        let source = match &ctx.grant {
            Grant::Agent { .. } => DecorSource::Agent,
            Grant::Mod { id, .. } => DecorSource::Plugin(id.clone()),
            Grant::Ui => {
                return Err(CtlError::new(
                    code::FORBIDDEN,
                    "Flare's own interface draws its own marks",
                ));
            }
            // The grant check keeps a remote link, the bridge (rules 276, 284) and `flare sessions` out of the decor
            // methods already.
            Grant::Remote | Grant::Bridge | Grant::Lister => {
                return Err(CtlError::new(
                    code::FORBIDDEN,
                    "a remote link and the session list draw no marks",
                ));
            }
        };
        Ok((tab, source))
    }

    /// One decor change of `source` on `tab` spent from its bucket ([`flare_ctl::decor::RATE_PER_TAB`] a
    /// second), or `rate_limited`.
    fn spend_decor(&self, tab: &str, source: &DecorSource) -> Result<(), CtlError> {
        let now = (self.clock)();
        let rate = flare_ctl::decor::RATE_PER_TAB;
        let limited = || {
            CtlError::new(
                code::RATE_LIMITED,
                format!("at most {rate} badge or progress changes a second on one tab"),
            )
        };
        let mut map = self.decor_rate.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= DECOR_BUCKETS_MAX && !map.contains_key(&(tab.to_string(), source.clone())) {
            // Only buckets that have refilled go, as in `spend_bucket`.
            map.retain(|_, b| !b.idle(now));
            if map.len() >= DECOR_BUCKETS_MAX {
                return Err(limited());
            }
        }
        let ok = map
            .entry((tab.to_string(), source.clone()))
            .or_insert_with(|| flare_ctl::session::Bucket::new(rate, rate, now))
            .take(now);
        drop(map);
        if !ok {
            return Err(limited());
        }
        // A plugin also has a second for all its tabs together, so naming many tabs is no way round the first.
        if let DecorSource::Plugin(id) = source {
            let mut all = self
                .decor_plugin_rate
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if all.len() >= DECOR_BUCKETS_MAX && !all.contains_key(id) {
                all.clear();
            }
            let ok = all
                .entry(id.clone())
                .or_insert_with(|| {
                    flare_ctl::session::Bucket::new(DECOR_PER_PLUGIN, DECOR_PER_PLUGIN, now)
                })
                .take(now);
            if !ok {
                return Err(CtlError::new(
                    code::RATE_LIMITED,
                    format!(
                        "at most {DECOR_PER_PLUGIN} badge or progress changes a second for one plugin"
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Whether `icon` may go on a badge of this caller: a built-in one, or for a plugin one of its own
    /// `contributes.icons`.
    fn badge_icon_ok(&self, ctx: &CallContext, icon: &str) -> bool {
        if flare_ctl::decor::is_badge_icon(icon) {
            return true;
        }
        match (&ctx.grant, &self.mods) {
            (Grant::Mod { id, .. }, Some(hub)) => hub.icon_of(id, icon).is_some(),
            _ => false,
        }
    }

    /// `tabs.badge.*` and `tabs.progress.*`: every param is checked here, on the call's thread, and the change
    /// is spent from the tab's limit before the window is asked.
    fn decor_call(
        &self,
        ctx: &CallContext,
        method: Method,
        params: &Value,
    ) -> Result<Value, CtlError> {
        let bad = |m: String| CtlError::new(code::BAD_PARAMS, m);
        // Read before anything is checked, so a switch off during the checks is seen by the window.
        let generation = self.generation_of(ctx);
        let (tab, source) = self.decor_target(ctx, params)?;
        let own = Self::owns(ctx, &tab);
        let spend = (tab.clone(), source.clone());
        let key = str_param(params, "key")?
            .ok_or_else(|| bad("key is required".into()))?
            .to_string();
        if !flare_ctl::decor::valid_key(&key) {
            return Err(bad(format!(
                "key is 1 to {} of a-z, 0-9 and -",
                flare_ctl::decor::KEY_MAX
            )));
        }
        // A tip or a label: absent or empty is none; else one clean line (the manifest's rule for text a person reads).
        let line = |name: &str| -> Result<String, CtlError> {
            match str_param(params, name)? {
                None | Some("") => Ok(String::new()),
                Some(t) => {
                    flare_mods::manifest::clean_line(t.to_string(), name, flare_ctl::decor::TIP_MAX)
                        .map_err(bad)
                }
            }
        };
        let op = match method {
            Method::TabsBadgeSet => {
                let icon =
                    str_param(params, "icon")?.ok_or_else(|| bad("icon is required".into()))?;
                if !self.badge_icon_ok(ctx, icon) {
                    let own = if matches!(ctx.grant, Grant::Mod { .. }) {
                        " or one of the plugin's contributes.icons"
                    } else {
                        ""
                    };
                    return Err(bad(format!(
                        "icon is one of {}{own}",
                        flare_ctl::decor::BADGE_ICONS.join(", ")
                    )));
                }
                let tone = match str_param(params, "tone")? {
                    None => Tone::Ink,
                    Some(t) => {
                        Tone::parse(t).ok_or_else(|| bad("tone is ink, accent or muted".into()))?
                    }
                };
                if tone == Tone::Accent && flare_ctl::decor::accent_refused(icon) {
                    return Err(bad(
                        "an accent mic is Flare's dictation mark: use ink or muted".into(),
                    ));
                }
                CtlOp::BadgeSet {
                    tab,
                    source,
                    key,
                    icon: icon.to_string(),
                    tip: line("tip")?,
                    tone,
                    generation,
                    own,
                }
            }
            Method::TabsBadgeClear => CtlOp::BadgeClear { tab, source, key },
            Method::TabsProgressSet => {
                let value = match num_param(params, "value")? {
                    None => None,
                    Some(v) if (0.0..=1.0).contains(&v) => Some(v as f32),
                    Some(_) => {
                        return Err(bad(
                            "value is 0 to 1 (leave it out for an unknown amount)".into()
                        ));
                    }
                };
                CtlOp::ProgressSet {
                    tab,
                    source,
                    key,
                    value,
                    label: line("label")?,
                    generation,
                    own,
                }
            }
            Method::TabsProgressClear => CtlOp::ProgressClear { tab, source, key },
            _ => return Err(CtlError::new(code::INTERNAL, "not a decor method")),
        };
        // Only a call that is right spends from the limit.
        self.spend_decor(&spend.0, &spend.1)?;
        self.ask(op)
    }

    /// One call spent from the bucket `name` (`rate` a second, as many at once), or `rate_limited` with `what`.
    fn spend_surface(&self, name: String, rate: f64, what: &str) -> Result<(), CtlError> {
        self.spend_bucket(name, rate, rate, || {
            format!("at most {rate} {what} a second")
        })
    }

    /// One call from the bucket `name`, which refills `rate` a second up to `burst`; `rate_limited` with `why` when it
    /// is empty.
    fn spend_bucket(
        &self,
        name: String,
        rate: f64,
        burst: f64,
        why: impl FnOnce() -> String,
    ) -> Result<(), CtlError> {
        let now = (self.clock)();
        let mut map = self.surface_rate.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= DECOR_BUCKETS_MAX && !map.contains_key(&name) {
            // Only buckets that have refilled go: clearing a live one would hand its caller a fresh burst.
            map.retain(|_, b| !b.idle(now));
            if map.len() >= DECOR_BUCKETS_MAX {
                return Err(CtlError::new(code::RATE_LIMITED, why()));
            }
        }
        let ok = map
            .entry(name)
            .or_insert_with(|| flare_ctl::session::Bucket::new(rate, burst, now))
            .take(now);
        if ok {
            Ok(())
        } else {
            Err(CtlError::new(code::RATE_LIMITED, why()))
        }
    }

    /// Returns a call spent from the bucket `name` that did nothing.
    fn give_back(&self, name: &str) {
        let mut map = self.surface_rate.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(b) = map.get_mut(name) {
            b.give_back();
        }
    }

    /// The calling plugin's id and the hub, for `sidebar.set` and `actions.set`: only a plugin calls them.
    fn surface_caller(&self, ctx: &CallContext) -> Result<(String, &Arc<Hub>), CtlError> {
        match &ctx.grant {
            Grant::Mod { id, .. } => Ok((id.clone(), self.hub()?)),
            _ => Err(CtlError::new(
                code::FORBIDDEN,
                "sidebar sections and actions are a plugin's",
            )),
        }
    }

    /// `sidebar.set {key, items}`: every item is checked here, on the call's thread, and the call is spent from the
    /// section's limit before the window is asked.
    fn sidebar_set(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        use crate::plugin_ui::{ITEM_ID_MAX, ITEM_TEXT_MAX, Item, MAX_ITEMS, SIDEBAR_RATE_PER_KEY};
        let bad = |m: String| CtlError::new(code::BAD_PARAMS, m);
        let generation = self.generation_of(ctx);
        let (plugin, hub) = self.surface_caller(ctx)?;
        let key = str_param(params, "key")?
            .ok_or_else(|| bad("key is required".into()))?
            .to_string();
        if !hub.declares_section(&plugin, &key) {
            return Err(bad(format!(
                "\"{key}\" is not one of the plugin's contributes.sidebar sections"
            )));
        }
        if let Some(k) = params.as_object().and_then(|o| {
            o.keys()
                .find(|k| !matches!(k.as_str(), "key" | "items"))
                .cloned()
        }) {
            return Err(bad(format!("{k} is not a field of sidebar.set")));
        }
        let list = match params.get("items") {
            Some(Value::Array(a)) => a,
            _ => return Err(bad("items is a list of items".into())),
        };
        if list.len() > MAX_ITEMS {
            return Err(bad(format!("a section holds at most {MAX_ITEMS} items")));
        }
        let mut items: Vec<Item> = Vec::with_capacity(list.len());
        for (i, v) in list.iter().enumerate() {
            let at = format!("items[{i}]");
            let o = v
                .as_object()
                .ok_or_else(|| bad(format!("{at} must be an object")))?;
            if let Some(k) = o.keys().find(|k| {
                !matches!(
                    k.as_str(),
                    "id" | "text" | "sub" | "icon" | "checked" | "tab"
                )
            }) {
                return Err(bad(format!("{at}.{k} is not a field of an item")));
            }
            let text_of = |name: &str| -> Result<Option<String>, CtlError> {
                match o.get(name) {
                    None | Some(Value::Null) => Ok(None),
                    Some(Value::String(s)) => Ok(Some(s.clone())),
                    Some(_) => Err(bad(format!("{at}.{name} must be text"))),
                }
            };
            let id = text_of("id")?.ok_or_else(|| bad(format!("{at}.id is required")))?;
            let id = flare_mods::manifest::clean_line(id, &format!("{at}.id"), ITEM_ID_MAX)
                .map_err(bad)?;
            if items.iter().any(|it| it.id == id) {
                return Err(bad(format!("{at}.id \"{id}\" is listed twice")));
            }
            let text = text_of("text")?.ok_or_else(|| bad(format!("{at}.text is required")))?;
            let text = flare_mods::manifest::clean_line(text, &format!("{at}.text"), ITEM_TEXT_MAX)
                .map_err(bad)?;
            let sub = match text_of("sub")? {
                None => String::new(),
                Some(s) if s.is_empty() => s,
                Some(s) => flare_mods::manifest::clean_line(s, &format!("{at}.sub"), ITEM_TEXT_MAX)
                    .map_err(bad)?,
            };
            let icon = text_of("icon")?.unwrap_or_default();
            if !icon.is_empty() && !self.badge_icon_ok(ctx, &icon) {
                return Err(bad(format!(
                    "{at}.icon is one of {} or one of the plugin's contributes.icons",
                    flare_ctl::decor::BADGE_ICONS.join(", ")
                )));
            }
            let checked = match o.get("checked") {
                None | Some(Value::Null) => None,
                Some(Value::Bool(b)) => Some(*b),
                Some(_) => return Err(bad(format!("{at}.checked must be true or false"))),
            };
            let tab = match text_of("tab")? {
                None => None,
                Some(t) if t.is_empty() || t.len() > 64 => {
                    return Err(bad(format!("{at}.tab is a tab's id")));
                }
                // An item may lead only to a tab the plugin may see.
                Some(t) if !self.may_see_tab(ctx, &t) => {
                    return Err(CtlError::new(
                        code::FORBIDDEN,
                        format!("{at}.tab: naming another tab needs the tabs permission"),
                    ));
                }
                Some(t) => Some(t),
            };
            items.push(Item {
                id,
                text,
                sub,
                icon,
                checked,
                tab,
            });
        }
        self.spend_surface(
            format!("sidebar:{plugin}/{key}"),
            SIDEBAR_RATE_PER_KEY,
            "sidebar.set calls for one section",
        )?;
        self.ask(CtlOp::SidebarSet {
            plugin,
            key,
            items,
            generation,
        })
    }

    /// `actions.set {key, tab?, enabled?, checked?, title?}`: on the named tab (one the plugin may act on), on the
    /// caller's own when it names none, and on every tab when a background page names none.
    fn actions_set(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        use crate::plugin_ui::{ACTION_TITLE_MAX, ACTIONS_RATE, ActionState};
        let bad = |m: String| CtlError::new(code::BAD_PARAMS, m);
        let generation = self.generation_of(ctx);
        let (plugin, hub) = self.surface_caller(ctx)?;
        let key = str_param(params, "key")?
            .ok_or_else(|| bad("key is required".into()))?
            .to_string();
        if !hub.declares_action(&plugin, &key) {
            return Err(bad(format!(
                "\"{key}\" is not one of the plugin's contributes.actions"
            )));
        }
        if let Some(k) = params.as_object().and_then(|o| {
            o.keys()
                .find(|k| !matches!(k.as_str(), "key" | "tab" | "enabled" | "checked" | "title"))
                .cloned()
        }) {
            return Err(bad(format!("{k} is not a field of actions.set")));
        }
        let tab = match (str_param(params, "tab")?, &ctx.tab) {
            (Some(_), _) => Some(self.scoped_tab(ctx, params)?),
            (None, Some(own)) => Some(own.clone()),
            (None, None) => None,
        };
        let title = match str_param(params, "title")? {
            None => None,
            Some(t) => Some(
                flare_mods::manifest::clean_line(t.to_string(), "title", ACTION_TITLE_MAX)
                    .map_err(bad)?,
            ),
        };
        let state = ActionState {
            enabled: bool_param(params, "enabled")?,
            checked: bool_param(params, "checked")?,
            title,
        };
        self.spend_surface(
            format!("actions:{plugin}"),
            ACTIONS_RATE,
            "actions.set calls for one plugin",
        )?;
        self.ask(CtlOp::ActionsSet {
            plugin,
            key,
            tab,
            state,
            generation,
        })
    }

    /// The calling plugin's id: the phase 5 methods are a plugin's (the grant already keeps the agent out).
    fn plugin_caller(ctx: &CallContext, what: &str) -> Result<String, CtlError> {
        match &ctx.grant {
            Grant::Mod { id, .. } => Ok(id.clone()),
            _ => Err(CtlError::new(
                code::FORBIDDEN,
                format!("{what} is a plugin's"),
            )),
        }
    }

    /// `session.read {tab?}`: the last entries of the Claude session in the tab (the caller's own, or one it may name),
    /// read from the transcript's end here on the call's thread. A tab with no known session has none.
    fn session_read(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        use crate::plugin_sessions::{READ_RATE, entry_json};
        let plugin = Self::plugin_caller(ctx, "reading a session")?;
        only_fields(params, &["tab"], "session.read")?;
        let tab = self.scoped_tab(ctx, params)?;
        self.spend_surface(
            format!("session.read:{plugin}/{tab}"),
            READ_RATE,
            "session.read calls for one tab",
        )?;
        // A hidden session answers only a call made with its own tab token (rule 1306).
        let hidden_ok = Self::owns(ctx, &tab);
        let at = self.ask(CtlOp::SessionOf {
            tab: tab.clone(),
            hidden_ok,
        })?;
        if at["screen"].is_array() {
            return Ok(
                json!({"tab": tab, "session": at["session"], "entries": [], "screen": at["screen"]}),
            );
        }
        let none = || Ok(json!({"tab": tab, "session": null, "entries": []}));
        let (Some(session), Some(folder), Some(dir)) = (
            at["session"].as_str(),
            at["folder"].as_str(),
            at["claude_dir"].as_str(),
        ) else {
            return none();
        };
        let dir = std::path::Path::new(dir);
        let Some(mut path) = flare_convo::transcript_path_in(dir, folder, session) else {
            return none();
        };
        // The tab's folder may have moved since the session began: the same session in another project folder. These
        // look at the disk on the control channel's worker, never the UI thread.
        if !path.is_file()
            && let Some(other) = flare_convo::find_transcript_in(dir, session)
        {
            path = other;
        }
        let entries =
            flare_convo::said::read_last(&path, flare_convo::said::READ_LAST).map_err(|e| {
                CtlError::new(
                    code::UNAVAILABLE,
                    format!("the session's transcript could not be read: {e}"),
                )
            })?;
        let entries: Vec<Value> = entries.iter().map(entry_json).collect();
        Ok(json!({"tab": tab, "session": session, "entries": entries}))
    }

    /// `tabs.input {tab?, text, enter?}`: a plugin that holds `input` types `text` into a tab it may see, as one paste
    /// (bracketed when the program asked), and presses Enter after it when `enter` is true. Refused here: a text that
    /// is empty, over 4 KB or holds a control character (only a tab and line breaks), and more than 2 a second on a
    /// tab.
    fn tabs_input(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        use crate::plugin_sessions::{INPUT_RATE, input_refusal};
        let bad = |m: String| CtlError::new(code::BAD_PARAMS, m);
        let generation = self.generation_of(ctx);
        let plugin = Self::plugin_caller(ctx, "typing into a terminal")?;
        only_fields(params, &["tab", "text", "enter"], "tabs.input")?;
        let tab = self.scoped_tab(ctx, params)?;
        let text = match params.get("text") {
            Some(Value::String(s)) => s.clone(),
            _ => return Err(bad("text is required".into())),
        };
        if let Some(why) = input_refusal(&text) {
            return Err(bad(why));
        }
        let enter = bool_param(params, "enter")?.unwrap_or(false);
        self.spend_surface(
            format!("tabs.input:{tab}"),
            INPUT_RATE,
            "tabs.input calls on one tab",
        )?;
        self.ask(CtlOp::TabInput {
            plugin,
            tab,
            text,
            enter,
            generation,
        })
    }

    /// `tabs.answer {tab, id, digest, kind, answer?, tool?, index?, label?}` (session bridge, phase 3): a plugin that
    /// holds `input`, `tabs` and `sessions` answers the question a tab shows. Here the params are checked; the window
    /// checks the tab, the id, the screen and the key just before it presses one digit (`answer_glue`).
    /// A form answer (several ticks, a typed answer, the review) comes back `{"running": n}` after its first key: this
    /// thread then waits [`crate::plugin_answer::FORM_STEP_MS`] and asks for the next step, until it is done or stops.
    fn tabs_answer(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        let op = match self.tabs_answer_op(ctx, params) {
            Ok(op) => op,
            Err(e) => {
                self.log_refused(ctx, "answer", params, &e);
                return Err(e);
            }
        };
        let (plugin, tab) = match &op {
            CtlOp::TabAnswer { plugin, tab, .. } => (plugin.clone(), tab.clone()),
            _ => (String::new(), String::new()),
        };
        let mut reply = self.ask(op)?;
        while let Some(run) = reply.get("running").and_then(Value::as_u64) {
            // sync-ok: a worker thread of the control channel waits between two looks at the screen
            std::thread::sleep(Duration::from_millis(crate::plugin_answer::FORM_STEP_MS));
            reply = self.ask(CtlOp::TabAnswerStep {
                plugin: plugin.clone(),
                tab: tab.clone(),
                run,
            })?;
        }
        Ok(reply)
    }

    /// The checked `tabs.answer`, or why it is refused here (logged by [`Self::tabs_answer`]). Spent from two buckets:
    /// the plugin's, so made-up tab ids give no more calls, and the tab's, with no burst (one answer at a time).
    fn tabs_answer_op(&self, ctx: &CallContext, params: &Value) -> Result<CtlOp, CtlError> {
        use crate::plugin_sessions::INPUT_RATE;
        let generation = self.generation_of(ctx);
        let plugin = Self::plugin_caller(ctx, "answering a question")?;
        Self::may_answer(ctx)?;
        only_fields(
            params,
            &[
                "tab", "id", "digest", "kind", "answer", "tool", "index", "label", "labels",
                "text", "action", "form",
            ],
            "tabs.answer",
        )?;
        let tab = self.scoped_tab(ctx, params)?;
        let short = |key: &str, what: &str| -> Result<String, CtlError> {
            match str_param(params, key)? {
                Some(s) if !s.is_empty() && s.len() <= 40 && s.is_ascii() => Ok(s.to_string()),
                _ => Err(CtlError::new(
                    code::BAD_PARAMS,
                    format!("{key} is required: the {what} tabs.list gave"),
                )),
            }
        };
        let id = short("id", "question's id")?;
        let digest = short("digest", "question's digest")?;
        let answer = crate::plugin_answer::AnswerReq::from_params(params)?;
        self.spend_surface(
            format!("tabs.answer@{plugin}"),
            INPUT_RATE,
            "tabs.answer calls by one plugin",
        )?;
        self.spend_bucket(format!("tabs.answer:{tab}"), INPUT_RATE, 1.0, || {
            "at most one tabs.answer call on a tab at a time, 2 a second".to_string()
        })?;
        Ok(CtlOp::TabAnswer {
            plugin,
            tab,
            id,
            digest,
            answer,
            generation,
        })
    }

    /// `tabs.send {tab, text}` (session bridge, phase 3): one plain line for a Claude tab that waits for a message. Here
    /// the text and the rate are checked; the window checks the tab is a Claude tab with its prompt box up and empty.
    fn tabs_send(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        match self.tabs_send_op(ctx, params) {
            Ok(op) => self.ask(op),
            Err(e) => {
                self.log_refused(ctx, "send", params, &e);
                Err(e)
            }
        }
    }

    /// A refusal of `tabs.answer` or `tabs.send` on the call's thread, for the plugin's refused log (the window writes
    /// it). Only a plugin's call is logged (an agent's has no plugin log; rule S3 refuses it anyway), and at most a
    /// burst of 10 then 1 a second per plugin, so a flood of refused calls costs the window and the disk little.
    fn log_refused(&self, ctx: &CallContext, action: &str, params: &Value, e: &CtlError) {
        let Ok(plugin) = Self::plugin_caller(ctx, action) else {
            return;
        };
        if self
            .spend_bucket(format!("refused-log@{plugin}"), 1.0, 10.0, String::new)
            .is_err()
        {
            return;
        }
        let s = |k: &str| params.get(k).and_then(Value::as_str).unwrap_or("");
        let what = if action == "send" {
            s("text").to_string()
        } else {
            let pick = match (params.get("index"), s("label")) {
                (Some(i), _) => format!(" option {i}"),
                (None, l) if !l.is_empty() => format!(" option \"{l}\""),
                _ => match (params.get("labels"), params.get("text"), s("action")) {
                    (Some(l), _, _) => format!(" options {l}"),
                    (None, Some(t), _) => format!(" typed {t}"),
                    (None, None, a) if !a.is_empty() => format!(" {a} ({})", s("form")),
                    _ => String::new(),
                },
            };
            format!(
                "{} {} ({}){pick} to {}",
                s("kind"),
                s("answer"),
                s("tool"),
                s("id")
            )
        };
        let (tx, _rx) = mpsc::channel();
        (self.post)(UiMsg::Ctl(CtlRequestBox(CtlRequest {
            op: CtlOp::LogRefused {
                plugin,
                tab: flare_ctl::text::clean_text(s("tab"), 64),
                action: action.to_string(),
                what: flare_ctl::text::clean_text(&what, crate::plugin_answer::LOG_WHAT_MAX),
                err: e.clone(),
            },
            deadline: Instant::now() + UI_WAIT,
            reply: tx,
        })));
    }

    /// The checked `tabs.send`, or why it is refused here (logged by [`Self::tabs_send`]).
    fn tabs_send_op(&self, ctx: &CallContext, params: &Value) -> Result<CtlOp, CtlError> {
        use crate::plugin_sessions::INPUT_RATE;
        let generation = self.generation_of(ctx);
        let plugin = Self::plugin_caller(ctx, "sending a message")?;
        Self::may_answer(ctx)?;
        only_fields(params, &["tab", "text"], "tabs.send")?;
        let tab = self.scoped_tab(ctx, params)?;
        let text = match params.get("text") {
            Some(Value::String(s)) => s.clone(),
            _ => return Err(CtlError::new(code::BAD_PARAMS, "text is required")),
        };
        if let Some(why) = crate::plugin_answer::send_refusal(&text) {
            return Err(CtlError::new(code::BAD_PARAMS, why));
        }
        self.spend_surface(
            format!("tabs.send@{plugin}"),
            INPUT_RATE,
            "tabs.send calls by one plugin",
        )?;
        self.spend_surface(
            format!("tabs.input:{tab}"),
            INPUT_RATE,
            "tabs.input and tabs.send calls on one tab",
        )?;
        Ok(CtlOp::TabSend {
            plugin,
            tab,
            text,
            generation,
        })
    }

    /// `forbidden` unless the caller may answer and send (`input`, `tabs` and `sessions`); the pipe checked it already.
    fn may_answer(ctx: &CallContext) -> Result<(), CtlError> {
        if ctx.grant.may_answer() {
            Ok(())
        } else {
            Err(CtlError::new(
                code::FORBIDDEN,
                "answering and sending need the input, tabs and sessions permissions together",
            ))
        }
    }

    /// `bar.show {tab?}` and `bar.hide {tab?}` (plugins phase 6): the calling plugin's bar on the tab it names (one it may
    /// see) or its own; a background page names one. The plugin must have a bar it may show (its manifest's, with `bar`
    /// approved), and each is spent from its own second on that tab.
    fn bar_call(
        &self,
        ctx: &CallContext,
        method: Method,
        params: &Value,
    ) -> Result<Value, CtlError> {
        use crate::plugin_bar::BAR_RATE;
        let generation = self.generation_of(ctx);
        let plugin = Self::plugin_caller(ctx, "a bar")?;
        only_fields(params, &["tab"], method.name())?;
        if self.hub()?.bar_of(&plugin).is_none() {
            return Err(CtlError::new(
                code::BAD_PARAMS,
                "the plugin has no bar (plugin.json \"bar\")",
            ));
        }
        let tab = self.scoped_tab(ctx, params)?;
        self.spend_surface(
            format!("{}:{plugin}/{tab}", method.name()),
            BAR_RATE,
            &format!("{} calls on one tab", method.name()),
        )?;
        self.ask(if method == Method::BarShow {
            CtlOp::BarShow {
                plugin,
                own: Self::owns(ctx, &tab),
                tab,
                generation,
            }
        } else {
            CtlOp::BarHide { plugin, tab }
        })
    }

    /// `agents.motion.set {agent, motion}` and `agents.motion.clear {agent}` (owner decision 2026-10-26): how an agent's
    /// tab icon moves while it works, picked from Flare's fixed list (`IconMotion`). A plugin's only (`agent-looks`);
    /// every param is checked here, and the call is spent from the plugin's second for that agent before the window is
    /// asked. The plugin never sends artwork: Flare draws the motion, and the agent's marks stay Flare's.
    fn motion_call(
        &self,
        ctx: &CallContext,
        method: Method,
        params: &Value,
    ) -> Result<Value, CtlError> {
        let bad = |m: String| CtlError::new(code::BAD_PARAMS, m);
        let generation = self.generation_of(ctx);
        let plugin = Self::plugin_caller(ctx, "an agent's motion")?;
        let set = method == Method::AgentsMotionSet;
        let fields: &[&str] = if set {
            &["agent", "motion"]
        } else {
            &["agent"]
        };
        only_fields(params, fields, method.name())?;
        let agents = RESUMABLE_AGENTS.map(AgentKind::as_str).join(", ");
        let agent = str_param(params, "agent")?
            .ok_or_else(|| bad(format!("agent is required: one of {agents}")))?;
        let agent =
            AgentKind::parse(agent).ok_or_else(|| bad(format!("agent is one of {agents}")))?;
        let op = if set {
            let fits = || IconMotion::names_for(agent).join(", ");
            let motion = str_param(params, "motion")?
                .ok_or_else(|| bad(format!("motion is required: one of {}", fits())))?;
            let motion = IconMotion::parse(motion)
                .filter(|m| m.fits(agent))
                .ok_or_else(|| {
                    bad(format!(
                        "motion for {} is one of {}",
                        agent.as_str(),
                        fits()
                    ))
                })?;
            CtlOp::MotionSet {
                plugin: plugin.clone(),
                agent,
                motion,
                generation,
            }
        } else {
            CtlOp::MotionClear {
                plugin: plugin.clone(),
                agent,
            }
        };
        // Only a call that is right spends from the limit: as many changes a second as decor on one tab.
        self.spend_surface(
            format!("agents.motion:{plugin}/{}", agent.as_str()),
            flare_ctl::decor::RATE_PER_TAB,
            "motion changes for one agent",
        )?;
        self.ask(op)
    }

    /// `chrome.tint {color}` or `chrome.tint {off: true}` (rule 1680): Flare's top bar in a colour of Flare's own list,
    /// by name and never a hex. A plugin's only (`chrome`); every param is checked here and the call is spent from the
    /// plugin's second before the window is asked.
    fn tint_call(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        use crate::plugin_chrome::TintColour;
        let bad = |m: String| CtlError::new(code::BAD_PARAMS, m);
        let generation = self.generation_of(ctx);
        let plugin = Self::plugin_caller(ctx, "the top bar's tint")?;
        only_fields(params, &["color", "off"], "chrome.tint")?;
        let off = bool_param(params, "off")?.unwrap_or(false);
        let colour = str_param(params, "color")?;
        let op = match (colour, off) {
            (Some(_), true) => return Err(bad("give color or off, not both".into())),
            (None, false) => {
                return Err(bad(format!(
                    "color is required (one of {}), or off: true",
                    TintColour::names()
                )));
            }
            (None, true) => CtlOp::TintClear {
                plugin: plugin.clone(),
            },
            (Some(c), false) => CtlOp::TintSet {
                plugin: plugin.clone(),
                colour: TintColour::parse(c).ok_or_else(|| {
                    bad(format!(
                        "color is a name of Flare's, one of {}",
                        TintColour::names()
                    ))
                })?,
                generation,
            },
        };
        // Taking a tint away is never refused for rate: a plugin turning off must always be able to.
        if !off {
            self.spend_surface(
                format!("chrome.tint:{plugin}"),
                flare_ctl::decor::RATE_PER_TAB,
                "tint changes",
            )?;
        }
        self.ask(op)
    }

    /// `limits.set {cpu}` and `limits.clear {}` (rule 1682): the plugin's limit on the programs in Flare's tabs. A
    /// plugin's only (`limits`); the cap is 5 to 100 (percent of the machine), checked here; Windows only, else
    /// `unavailable` before the window is asked.
    fn limits_call(
        &self,
        ctx: &CallContext,
        method: Method,
        params: &Value,
    ) -> Result<Value, CtlError> {
        use flare_term::limits::{CPU_MAX, CPU_MIN, Limiter, UNSUPPORTED};
        let generation = self.generation_of(ctx);
        let plugin = Self::plugin_caller(ctx, "a limit on the tabs' programs")?;
        let op = if method == Method::LimitsSet {
            only_fields(params, &["cpu"], "limits.set")?;
            let range = || format!("cpu is a whole percent from {CPU_MIN} to {CPU_MAX}");
            let cpu = params
                .get("cpu")
                .and_then(Value::as_u64)
                .and_then(|c| u8::try_from(c).ok())
                .filter(|c| (CPU_MIN..=CPU_MAX).contains(c))
                .ok_or_else(|| CtlError::new(code::BAD_PARAMS, range()))?;
            if !Limiter::supported() {
                return Err(CtlError::new(code::UNAVAILABLE, UNSUPPORTED));
            }
            CtlOp::LimitsSet {
                plugin: plugin.clone(),
                cpu,
                generation,
            }
        } else {
            only_fields(params, &[], "limits.clear")?;
            CtlOp::LimitsClear {
                plugin: plugin.clone(),
            }
        };
        // Lifting a limit is never refused for rate (rule 1682): only a set is spent.
        if method == Method::LimitsSet {
            self.spend_surface(format!("limits:{plugin}"), 2.0, "limit changes")?;
        }
        self.ask(op)
    }

    /// `storage.get {key?}` and `storage.set {key?, value}`: the calling plugin's own store, read and changed here on
    /// the call's thread (its writes go to a worker of their own). A protocol 1 mod has none.
    fn storage_call(
        &self,
        ctx: &CallContext,
        method: Method,
        params: &Value,
    ) -> Result<Value, CtlError> {
        let plugin = Self::plugin_caller(ctx, "storage")?;
        let hub = self.hub()?;
        if !hub.is_plugin(&plugin) {
            return Err(CtlError::new(
                code::FORBIDDEN,
                "storage is for plugins (plugin.json, protocol 2)",
            ));
        }
        let key = str_param(params, "key")?;
        match method {
            Method::StorageGet => {
                only_fields(params, &["key"], "storage.get")?;
                Ok(json!({"value": hub.storage().get(&plugin, key)?}))
            }
            _ => {
                only_fields(params, &["key", "value"], "storage.set")?;
                let value = params.get("value").cloned().ok_or_else(|| {
                    CtlError::new(
                        code::BAD_PARAMS,
                        "value is required (with a key, null removes it)",
                    )
                })?;
                hub.storage().set(&plugin, key, value)?;
                Ok(json!({}))
            }
        }
    }

    /// The mods hub (stage 8).
    pub fn with_mods(mut self, hub: Arc<Hub>) -> Self {
        self.mods = Some(hub);
        self
    }

    /// The calling plugin's generation ([`Hub::generation`]), 0 for any other caller.
    fn generation_of(&self, ctx: &CallContext) -> u64 {
        match (&ctx.grant, &self.mods) {
            (Grant::Mod { id, .. }, Some(hub)) => hub.generation(id),
            _ => 0,
        }
    }

    fn hub(&self) -> Result<&Arc<Hub>, CtlError> {
        self.mods.as_ref().ok_or_else(|| {
            CtlError::new(
                code::UNAVAILABLE,
                "mods are not available in this run of Flare",
            )
        })
    }

    /// `mods.tools`: the tools the enabled mods offer the agent, by the name the agent calls them.
    fn mods_tools(&self) -> Result<Value, CtlError> {
        let tools: Vec<Value> = self
            .hub()?
            .tools()
            .into_iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "input_schema": t.input_schema,
                })
            })
            .collect();
        Ok(json!({"tools": tools}))
    }

    /// `mods.call`: routes the agent's call to its mod, has the window put it in front of the mod's page and waits
    /// for the page's answer (at most [`flare_mods::hub::CALL_TIMEOUT`]).
    fn mods_call(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        let tab = Self::tab_of_call(ctx)?;
        let hub = self.hub()?;
        let name = str_param(params, "name")?
            .ok_or_else(|| CtlError::new(code::BAD_PARAMS, "name is required"))?;
        let input = match params.get("input") {
            None | Some(Value::Null) => json!({}),
            Some(v @ Value::Object(_)) => v.clone(),
            Some(_) => return Err(CtlError::new(code::BAD_PARAMS, "input must be an object")),
        };
        // One deadline for the whole call, inside the channel's own (`MOD_CALL_TIMEOUT`): the answer is Flare's.
        let started = Instant::now();
        let call = hub.begin_call(name, input)?;
        // While the call waits, the plugin may fill a login into this tab's page (tool scope).
        hub.set_call_tab(&call.id, &tab);
        let op = CtlOp::ModTool {
            tab,
            mod_id: call.mod_id.clone(),
            call_id: call.id.clone(),
            tool: call.tool.clone(),
            input: call.input.clone(),
        };
        if let Err(e) = self.ask_until(op, started + MOD_UI_WAIT, &ctx.cancel) {
            hub.cancel(&call.id);
            return Err(e);
        }
        let left = mod_wait_left(started.elapsed());
        let stopping = Arc::clone(&self.stopping);
        // The agent going away (a cancel, a dropped connection) ends the call like Flare stopping does: the call
        // is closed in the hub, so the mod's late `tools.respond` gets `not_found`.
        // sync-ok: a worker thread of the control channel waits for the mod's page, never the UI thread
        let result = hub.wait(call, left, &|| {
            stopping.load(Ordering::SeqCst) || ctx.cancel.is_set()
        })?;
        Ok(json!({"result": result}))
    }

    /// `tools.respond`: a mod answers a call (the page's `window.flare.respond`, or a helper with the mod's
    /// token). Only the mod the call was routed to may answer it.
    fn tools_respond(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        let hub = self.hub()?;
        let Grant::Mod { id, .. } = &ctx.grant else {
            return Err(CtlError::new(
                code::FORBIDDEN,
                "only a mod answers a tool call",
            ));
        };
        let call_id = str_param(params, "call_id")?
            .ok_or_else(|| CtlError::new(code::BAD_PARAMS, "call_id is required"))?;
        let outcome = match (params.get("result"), params.get("error")) {
            (Some(r), None) => Ok(r.clone()),
            (None, Some(Value::String(e))) => Err(e.clone()),
            _ => {
                return Err(CtlError::new(
                    code::BAD_PARAMS,
                    "send either result or error (a string), not both and not neither",
                ));
            }
        };
        hub.respond(id, call_id, outcome)?;
        Ok(json!({}))
    }

    // ---- fill (the `fill` permission, 2026-10-28) ------------------------------------------------------------------

    /// The plugin that calls a `fill` method, its name as Settings shows it, and its generation.
    fn fill_caller(
        &self,
        ctx: &CallContext,
        what: &str,
    ) -> Result<(String, String, u64), CtlError> {
        let id = Self::plugin_caller(ctx, what)?;
        let hub = self.hub()?;
        let name = hub
            .found(&id)
            .map_or_else(|| id.clone(), |f| f.manifest.name.clone());
        Ok((id.clone(), name, hub.generation(&id)))
    }

    /// The tab a fill acts on: the caller's own, one it may see (`tabs`, or a click there), or the tab an agent's
    /// call to this plugin came from while that call waits for the plugin's answer (tool scope). A helper sits in no
    /// tab, so it names one.
    fn fill_tab(&self, ctx: &CallContext, params: &Value) -> Result<String, CtlError> {
        match str_param(params, "tab")? {
            Some(t) if t.is_empty() || t.len() > 64 => {
                Err(CtlError::new(code::BAD_PARAMS, "tab is a tab's id"))
            }
            Some(t) if self.may_see_tab(ctx, t) || self.tool_scope(ctx, t) => Ok(t.to_string()),
            Some(_) => Err(CtlError::new(
                code::FORBIDDEN,
                "a plugin fills only its own tab, a tab it may see, or the tab of an agent's call it is answering",
            )),
            None => Self::tab_of_call(ctx),
        }
    }

    /// Whether an agent's call from `tab` to the calling plugin waits for the plugin's answer.
    fn tool_scope(&self, ctx: &CallContext, tab: &str) -> bool {
        match (&ctx.grant, &self.mods) {
            (Grant::Mod { id, .. }, Some(hub)) => hub.has_call_from(id, tab),
            _ => false,
        }
    }

    /// `browser.fill.page {tab?}`: the address of the tab's web page, so the plugin can pick the login for it.
    fn fill_page(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        Self::plugin_caller(ctx, "the address of a page to fill")?;
        only_fields(params, &["tab"], "browser.fill.page")?;
        let tab = self.fill_tab(ctx, params)?;
        let own = Self::owns(ctx, &tab);
        self.ask(CtlOp::FillPage { tab, own })
    }

    /// `browser.fill {tab?, login_name, login_uris, username?, password?, totp?}`: checked here (the params, the tab,
    /// six asks a minute), then the window checks the page's site, asks the person and fills.
    /// The values are never in an error, a log line or the answer.
    fn fill_call(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        let (plugin, plugin_name, generation) = self.fill_caller(ctx, "filling a login")?;
        let tab = self.fill_tab(ctx, params)?;
        let via_call = !self.may_see_tab(ctx, &tab);
        let own = Self::owns(ctx, &tab);
        let req = flare_mods::fill::parse_fill(params)?;
        let hub = self.hub()?;
        hub.asks().admit(&plugin, Instant::now())?;
        let op = CtlOp::Fill {
            plugin,
            plugin_name,
            tab,
            login_name: req.login_name,
            login_uris: req.login_uris,
            values: req.values,
            via_call,
            generation,
            own,
        };
        self.ask_by(op, Instant::now() + ASK_CALL_WAIT)
    }

    /// `secret.ask {title, label, sub?, button?, error?, verify?, checking?}`: Flare's own masked field; the text comes
    /// back to this plugin only. With `verify` the dialog stays open, checking, until `secret.result` (rule 1274).
    fn secret_ask(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        let (plugin, _, generation) = self.fill_caller(ctx, "asking for a secret")?;
        let req = flare_mods::fill::parse_secret(params)?;
        self.hub()?.asks().admit(&plugin, Instant::now())?;
        self.ask_by(
            CtlOp::SecretAsk {
                plugin,
                title: req.title,
                label: req.label,
                sub: req.sub,
                button: req.button,
                error: req.error,
                verify: req.verify,
                checking: req.checking,
                generation,
            },
            Instant::now() + ASK_CALL_WAIT,
        )
    }

    /// `secret.result {ask, ok, title?, line?, error?, done?}`: whether the text of a `verify` ask was right. Not one
    /// more ask (it spends none of the six a minute): it goes on with the question the plugin already has open. A
    /// wrong answer waits for the person's next try, so it gets the ask's time.
    fn secret_result(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        let (plugin, _, generation) = self.fill_caller(ctx, "answering a secret's check")?;
        let r = flare_mods::fill::parse_secret_result(params)?;
        self.ask_by(
            CtlOp::SecretResult {
                plugin,
                ask: r.ask,
                verdict: r.verdict,
                generation,
            },
            Instant::now() + ASK_CALL_WAIT,
        )
    }

    /// `notice.show {text, kind?}` (rule 1275): the plugin's short notice under the title bar. The params are checked and
    /// the text cleaned here (`flare_mods::notice::parse_notice`), and the call is spent from the plugin's three in ten
    /// seconds before the window is asked; the window shows it only while the plugin is on in the generation checked.
    fn notice_show(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        use flare_mods::notice::{
            NoticeKind, RATE_BURST, parse_notice, rate_message, rate_per_second,
        };
        let generation = self.generation_of(ctx);
        let plugin = Self::plugin_caller(ctx, "a notice")?;
        self.hub()?;
        let req = parse_notice(params)?;
        self.spend_bucket(
            format!("notice:{plugin}"),
            rate_per_second(),
            RATE_BURST,
            rate_message,
        )?;
        self.ask(CtlOp::NoticeShow {
            plugin,
            text: req.text,
            error: req.kind == NoticeKind::Error,
            generation,
        })
    }

    /// `panel.open` kind `mod:<id>`: the mod's panel on the caller's tab (or, for a plugin that holds `tabs`, on a
    /// tab it names).
    fn open_mod_panel(
        &self,
        ctx: &CallContext,
        mod_id: &str,
        params: &Value,
    ) -> Result<Value, CtlError> {
        let tab = self.scoped_tab(ctx, params)?;
        let hub = self.hub()?;
        let generation = hub.generation(mod_id);
        if hub.grant_of_mod(mod_id).is_none() {
            return Err(CtlError::new(
                code::NOT_FOUND,
                format!("no mod \"{mod_id}\" is turned on"),
            ));
        }
        match hub.found(mod_id) {
            Some(f) if f.manifest.panel.is_some() => {}
            _ => {
                return Err(CtlError::new(
                    code::NOT_FOUND,
                    format!("the mod \"{mod_id}\" has no panel"),
                ));
            }
        }
        let own = Self::owns(ctx, &tab);
        self.ask(CtlOp::ShowMod {
            tab,
            mod_id: mod_id.to_string(),
            own,
            generation,
        })
    }

    /// Where mini-apps are written and the user's network switch for them (stage 5).
    pub fn with_apps(mut self, apps: AppsCfg) -> Self {
        self.apps = Some(apps);
        self
    }

    /// A still clock for the decor limit, so a test can spend a second's worth at one instant.
    #[cfg(test)]
    pub(crate) fn with_clock(mut self, clock: fn() -> Instant) -> Self {
        self.clock = clock;
        self
    }

    /// The user's switch for `browser.eval` (S4); without one it is off.
    pub fn with_eval(mut self, eval: EvalSwitch) -> Self {
        self.eval = eval;
        self
    }

    /// Posts `op` to the UI thread and waits for its answer, at most [`UI_WAIT`].
    fn ask(&self, op: CtlOp) -> Result<Value, CtlError> {
        self.ask_by(op, Instant::now() + UI_WAIT)
    }

    /// [`AppDispatcher::ask`] with a deadline the whole call shares, so two asks and a disk read in
    /// between still answer inside it.
    fn ask_by(&self, op: CtlOp, deadline: Instant) -> Result<Value, CtlError> {
        self.ask_until(op, deadline, &CancelFlag::default())
    }

    /// [`AppDispatcher::ask_by`] that stops waiting as soon as the call's client has gone. Only for the asks
    /// that can wait long (a page load, a browser job, a mod); the UI thread answers the others at once.
    fn ask_until(
        &self,
        op: CtlOp,
        deadline: Instant,
        cancel: &CancelFlag,
    ) -> Result<Value, CtlError> {
        let shutting = || CtlError::new(code::UNAVAILABLE, "Flare is shutting down");
        if self.stopping.load(Ordering::SeqCst) {
            return Err(shutting());
        }
        let (tx, rx) = mpsc::channel();
        (self.post)(UiMsg::Ctl(CtlRequestBox(CtlRequest {
            op,
            deadline,
            reply: tx,
        })));
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            // sync-ok: a worker thread of the control channel waits for the UI thread, never the UI thread itself
            match rx.recv_timeout(left.min(STOP_SLICE)) {
                Ok(answer) => return answer,
                // The message was dropped unanswered: the window is gone, or Flare is ending.
                Err(RecvTimeoutError::Disconnected) => return Err(shutting()),
                Err(RecvTimeoutError::Timeout) => {
                    if self.stopping.load(Ordering::SeqCst) {
                        return Err(shutting());
                    }
                    if cancel.is_set() {
                        return Err(CtlError::new(code::UNAVAILABLE, "the caller went away"));
                    }
                    if left.is_zero() {
                        return Err(CtlError::new(
                            code::TIMEOUT,
                            "Flare's window did not answer in time",
                        ));
                    }
                }
            }
        }
    }

    /// The call's tab, or `no_tab`.
    fn tab_of_call(ctx: &CallContext) -> Result<String, CtlError> {
        ctx.tab.clone().ok_or_else(|| {
            CtlError::new(
                code::NO_TAB,
                "this connection is not in a Flare tab (no tab token)",
            )
        })
    }

    /// The folder a `path` param is resolved against: the folder of `tab`. An absolute path needs none, so the UI
    /// thread is not asked for one.
    fn base_for(&self, tab: &str, path: &str, deadline: Instant) -> Result<String, CtlError> {
        if std::path::Path::new(path).is_absolute() {
            return Ok(String::new());
        }
        let cwd = self.ask_by(
            CtlOp::TabCwd {
                tab: tab.to_string(),
            },
            deadline,
        )?;
        Ok(cwd["cwd"].as_str().unwrap_or_default().to_string())
    }

    /// `view.image` and `view.file`: the path is resolved again here (rule 13), must be on the click
    /// allowlist as named and as the file system names it (rule 14) and be of the kind asked for, and
    /// only then does the UI thread get it.
    fn view_file(
        &self,
        ctx: &CallContext,
        want: PanelKind,
        params: &Value,
    ) -> Result<Value, CtlError> {
        let tab = Self::tab_of_call(ctx)?;
        let path = str_param(params, "path")?
            .filter(|p| !p.trim().is_empty())
            .ok_or_else(|| CtlError::new(code::BAD_PARAMS, "path is required"))?;
        usable_path(path)?;
        let title = title_param(params)?;
        let line = match params.get("line").filter(|l| !l.is_null()) {
            Some(l) if want == PanelKind::Text => Some(
                l.as_u64()
                    .filter(|n| *n >= 1)
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(|| {
                        CtlError::new(code::BAD_PARAMS, "line must be a whole number from 1")
                    })?,
            ),
            _ => None,
        };
        // One deadline for the whole call: the folder question, the disk read and the show.
        let deadline = Instant::now() + UI_WAIT;
        let base = self.base_for(&tab, path, deadline)?;
        // A path nobody may open (missing, a share, a program, outside the allowlist) answers the same
        // way, so a probe learns nothing about the disk.
        let (abs, real) = (self.resolve)(&base, path, &self.home)
            .ok_or_else(|| CtlError::new(code::NOT_FOUND, "no such file that Flare may show"))?;
        let kind = preview::classify_resolved(&abs, &real).ok_or_else(|| {
            CtlError::new(
                code::BAD_PARAMS,
                "Flare shows pictures (png, jpg, gif, webp, bmp, ico) and text or code files only; show_model shows a 3D model (glb, gltf, stl); a PDF, sound or video plays in the browser panel (open_page) from a local web server",
            )
        })?;
        // A file on a mapped network drive (or a link to one): the panel reads local drives only. Said as the
        // resolve step says it, not as a file of the other kind.
        if !preview::loadable(&real, &kind) {
            return Err(CtlError::new(
                code::NOT_FOUND,
                "no such file that Flare may show",
            ));
        }
        if kind != want {
            let (this, other) = if want == PanelKind::Image {
                ("a picture", "show_file")
            } else {
                ("a text or code file", "show_image")
            };
            return Err(CtlError::new(
                code::BAD_PARAMS,
                format!("that file is not {this}; {other} shows it"),
            ));
        }
        // The disk read can have used the time: a show that could not be answered in time is not sent.
        if Instant::now() >= deadline {
            return Err(CtlError::new(
                code::TIMEOUT,
                "Flare took too long to look at that file",
            ));
        }
        self.ask_by(
            CtlOp::ShowFile {
                tab,
                kind,
                abs: real,
                title,
                line,
            },
            deadline,
        )
    }
}

impl AppDispatcher {
    fn apps(&self) -> Result<&AppsCfg, CtlError> {
        self.apps.as_ref().ok_or_else(|| {
            CtlError::new(
                code::UNAVAILABLE,
                "mini-apps are not available in this run of Flare",
            )
        })
    }

    /// Writes the app's files and asks the UI thread to show it. The folder belongs to the UI thread
    /// from the moment it is asked (it removes it when the panel goes, and when it refuses).
    fn show_app(
        &self,
        tab: String,
        files: &[(&str, &[u8])],
        allow_network: bool,
        title: String,
        diagram: bool,
        (deadline, cancel): (Instant, &CancelFlag),
    ) -> Result<Value, CtlError> {
        let apps = self.apps()?;
        let seq = app::next_seq();
        let spec = app::write_app(&apps.root, seq, files, allow_network).map_err(|e| {
            CtlError::new(
                code::INTERNAL,
                format!("the page could not be written: {e}"),
            )
        })?;
        self.ask_until(
            CtlOp::ShowApp {
                tab,
                spec,
                title,
                diagram,
            },
            deadline,
            cancel,
        )
    }

    /// `view.html`: a page the agent wrote, from `html` or from an `html` file named by `path`.
    fn view_html(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        let tab = Self::tab_of_call(ctx)?;
        let apps = self.apps()?;
        let bad = |m: &str| CtlError::new(code::BAD_PARAMS, m.to_string());
        let html = str_param(params, "html")?;
        let path = str_param(params, "path")?;
        let title = title_param(params)?;
        let wants_network = bool_param(params, "allow_network")?.unwrap_or(false);
        // One deadline for the whole call: the folder question, the disk read, the write and the load.
        let deadline = Instant::now() + BROWSER_WAIT;
        let text = match (html, path) {
            (Some(h), None) => {
                if h.trim().is_empty() {
                    return Err(bad("html is empty"));
                }
                if h.len() > app::HTML_MAX {
                    return Err(bad("html is over 4 MB"));
                }
                h.to_string()
            }
            (None, Some(p)) => {
                usable_path(p)?;
                let base = self.base_for(&tab, p, deadline)?;
                // A page nobody may show (missing, a share, not html, a link that changes kind) answers
                // the same way, so a probe learns nothing about the disk.
                let (_, real) = (apps.resolve_html)(&base, p, &self.home).ok_or_else(|| {
                    CtlError::new(code::NOT_FOUND, "no such html file that Flare may show")
                })?;
                read_page(&real)?
            }
            _ => return Err(bad("give either html or path, not both and not neither")),
        };
        // The network switch is the user's consent for the AGENT's pages, never for a mod's.
        if wants_network && matches!(ctx.grant, Grant::Mod { .. }) {
            return Err(CtlError::new(
                code::FORBIDDEN,
                "a mod's page cannot reach the network (allow_network is not for mods)",
            ));
        }
        let allow = wants_network && (apps.network)();
        let page = if apps.policy {
            app::wrap_html(&text, allow)
        } else {
            text
        };
        let title = title.unwrap_or_else(|| app::default_title(false).to_string());
        self.show_app(
            tab,
            &[(app::PAGE, page.as_bytes())],
            allow,
            title,
            false,
            (deadline, &ctx.cancel),
        )
    }

    /// `view.audio {path | url, title?, autoplay?}` (plugins phase 6): Flare's audio player in the caller's panel. A
    /// `path` is resolved again here (rule 13), must be on the click allowlist as named and as the file system names it
    /// (rule 14) and be a sound file by both names; it is copied beside the page (at most 100 MB). A `url` must be a
    /// public `https` address (never loopback, a private range or a local name), and the page may load that origin's
    /// media only. The page is Flare's: no script of the caller's, and it plays by itself only with `autoplay`, once.
    fn view_audio(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        use flare_surfaces::audio;
        let tab = Self::tab_of_call(ctx)?;
        self.apps()?;
        only_fields(params, &["path", "url", "title", "autoplay"], "view.audio")?;
        let bad = |m: &str| CtlError::new(code::BAD_PARAMS, m.to_string());
        let title = title_param(params)?.unwrap_or_else(|| audio::DEFAULT_TITLE.to_string());
        let autoplay = bool_param(params, "autoplay")?.unwrap_or(false);
        let deadline = Instant::now() + BROWSER_WAIT;
        match (str_param(params, "path")?, str_param(params, "url")?) {
            (Some(p), None) => {
                usable_path(p)?;
                let base = self.base_for(&tab, p, deadline)?;
                // A file nobody may open answers the same way as a missing one, so a probe learns nothing.
                let (abs, real) = (self.resolve)(&base, p, &self.home).ok_or_else(|| {
                    CtlError::new(code::NOT_FOUND, "no such file that Flare may play")
                })?;
                let ext = audio::audio_ext(&abs, &real).ok_or_else(|| {
                    bad(&format!(
                        "Flare plays sound files only ({})",
                        audio::AUDIO_EXTS.join(", ")
                    ))
                })?;
                let bytes = read_audio(&real)?;
                let track = audio::track_name(ext);
                let page = audio::page(&track, &title, None, autoplay);
                self.show_app(
                    tab,
                    &[(app::PAGE, page.as_bytes()), (track.as_str(), &bytes)],
                    false,
                    title,
                    false,
                    (deadline, &ctx.cancel),
                )
            }
            (None, Some(u)) => {
                if u.len() > 2048 {
                    return Err(bad("url is over 2 KB"));
                }
                // An address is the internet: a plugin plays one only with `network` (else the address could carry
                // what the plugin knows out of the PC).
                if let Grant::Mod { id, .. } = &ctx.grant
                    && !self.hub()?.network_of(id)
                {
                    return Err(CtlError::new(
                        code::FORBIDDEN,
                        "playing an address needs the network permission",
                    ));
                }
                if let Some(why) = flare_surfaces::net::refusal(u) {
                    return Err(bad(&format!("that address cannot be played: {why}")));
                }
                let origin =
                    audio::origin_of(u).ok_or_else(|| bad("that address has no origin"))?;
                let page = audio::page(u, &title, Some(&origin), autoplay);
                // The browser of networked mini-apps: the page's own policy lets in this origin's media and nothing else.
                self.show_app(
                    tab,
                    &[(app::PAGE, page.as_bytes())],
                    true,
                    title,
                    false,
                    (deadline, &ctx.cancel),
                )
            }
            _ => Err(bad("give either path or url, not both and not neither")),
        }
    }

    /// `view.model {path, title?}` (issue #36): Flare's 3D viewer in the caller's panel. The path is resolved again here
    /// (rule 13), must be a model file as named and as the file system names it (rule 14) and on a local drive; it is
    /// copied beside the page (at most 64 MB). The page is Flare's: no script of the caller's and no network.
    fn view_model(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        use flare_surfaces::model;
        let tab = Self::tab_of_call(ctx)?;
        let apps = self.apps()?;
        only_fields(params, &["path", "title"], "view.model")?;
        let bad = |m: &str| CtlError::new(code::BAD_PARAMS, m.to_string());
        let title = title_param(params)?.unwrap_or_else(|| model::DEFAULT_TITLE.to_string());
        let p = str_param(params, "path")?.ok_or_else(|| bad("path is required"))?;
        usable_path(p)?;
        let deadline = Instant::now() + BROWSER_WAIT;
        let base = self.base_for(&tab, p, deadline)?;
        // A file nobody may open answers the same way as a missing one, so a probe learns nothing.
        let not_found = || CtlError::new(code::NOT_FOUND, "no such file that Flare may show");
        let (abs, real) = (apps.resolve_model)(&base, p, &self.home).ok_or_else(not_found)?;
        let ext = model::model_ext(&abs, &real).ok_or_else(|| {
            bad(&format!(
                "Flare shows 3D models of these kinds only ({})",
                model::MODEL_EXTS.join(", ")
            ))
        })?;
        if !preview::on_local_drive(&real) {
            return Err(not_found());
        }
        let bytes = read_model(&real)?;
        let file = model::model_name(ext);
        let page = model::page(ext, &title);
        self.show_app(
            tab,
            &[
                (app::PAGE, page.as_bytes()),
                (model::VIEWER_FILE, MODEL_VIEWER),
                (file.as_str(), &bytes),
            ],
            false,
            title,
            false,
            (deadline, &ctx.cancel),
        )
    }

    /// `view.diagram`: Mermaid text drawn by the bundled build.
    fn view_diagram(&self, ctx: &CallContext, params: &Value) -> Result<Value, CtlError> {
        let tab = Self::tab_of_call(ctx)?;
        let apps = self.apps()?;
        let src = str_param(params, "mermaid")?
            .ok_or_else(|| CtlError::new(code::BAD_PARAMS, "mermaid is required"))?;
        if src.trim().is_empty() {
            return Err(CtlError::new(code::BAD_PARAMS, "mermaid is empty"));
        }
        if src.len() > app::DIAGRAM_MAX {
            return Err(CtlError::new(code::BAD_PARAMS, "mermaid is over 200 KB"));
        }
        let title = title_param(params)?.unwrap_or_else(|| app::default_title(true).to_string());
        let page = app::wrap_html(&app::diagram_page(src), false);
        self.show_app(
            tab,
            &[
                (app::PAGE, page.as_bytes()),
                (app::MERMAID_FILE, apps.mermaid),
            ],
            false,
            title,
            true,
            (Instant::now() + BROWSER_WAIT, &ctx.cancel),
        )
    }
}

/// Reads a page the backend has resolved: at most the cap, and text.
fn read_page(real: &str) -> Result<String, CtlError> {
    use std::io::Read;
    let bad = |m: &str| CtlError::new(code::BAD_PARAMS, m.to_string());
    let file = std::fs::File::open(real) // sync-ok: the channel call's own thread, never the UI thread
        .map_err(|_| CtlError::new(code::NOT_FOUND, "no such html file that Flare may show"))?;
    let mut bytes = Vec::new();
    file.take(app::HTML_MAX as u64 + 1)
        .read_to_end(&mut bytes) // sync-ok: the channel call's own thread, never the UI thread
        .map_err(|_| bad("that page could not be read"))?;
    if bytes.len() > app::HTML_MAX {
        return Err(bad("that page is over 4 MB"));
    }
    let text = String::from_utf8(bytes).map_err(|_| bad("that page is not UTF-8 text"))?;
    if text.trim().is_empty() {
        return Err(bad("that page is empty"));
    }
    Ok(text)
}

/// Reads a sound file the backend has resolved: at most [`flare_surfaces::audio::AUDIO_MAX`].
fn read_audio(real: &str) -> Result<Vec<u8>, CtlError> {
    use std::io::Read;
    let file = std::fs::File::open(real) // sync-ok: the channel call's own thread, never the UI thread
        .map_err(|_| CtlError::new(code::NOT_FOUND, "no such file that Flare may play"))?;
    let max = flare_surfaces::audio::AUDIO_MAX;
    let mut bytes = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut bytes) // sync-ok: the channel call's own thread, never the UI thread
        .map_err(|_| CtlError::new(code::BAD_PARAMS, "that sound file could not be read"))?;
    if bytes.len() as u64 > max {
        return Err(CtlError::new(
            code::BAD_PARAMS,
            "that sound file is over 100 MB",
        ));
    }
    Ok(bytes)
}

/// Reads a model file the backend has resolved: at most [`flare_surfaces::model::MODEL_MAX`].
fn read_model(real: &str) -> Result<Vec<u8>, CtlError> {
    use std::io::Read;
    let file = std::fs::File::open(real) // sync-ok: the channel call's own thread, never the UI thread
        .map_err(|_| CtlError::new(code::NOT_FOUND, "no such file that Flare may show"))?;
    let max = flare_surfaces::model::MODEL_MAX;
    let mut bytes = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut bytes) // sync-ok: the channel call's own thread, never the UI thread
        .map_err(|_| CtlError::new(code::BAD_PARAMS, "that model could not be read"))?;
    if bytes.len() as u64 > max {
        return Err(CtlError::new(code::BAD_PARAMS, "that model is over 64 MB"));
    }
    Ok(bytes)
}

/// `bad_params` for a field the method does not take.
fn only_fields(params: &Value, allowed: &[&str], method: &str) -> Result<(), CtlError> {
    match params
        .as_object()
        .and_then(|o| o.keys().find(|k| !allowed.contains(&k.as_str())))
    {
        Some(k) => Err(CtlError::new(
            code::BAD_PARAMS,
            format!("{k} is not a field of {method}"),
        )),
        None => Ok(()),
    }
}

/// The longest agent folder taken, in bytes.
const AGENT_FOLDER_MAX: usize = 4096;

/// The `cwd` of a `panel.state` call: an absolute path of at most [`AGENT_FOLDER_MAX`] bytes with no control
/// character, else None. Nothing is read from the disk: a link is resolved on a worker, as ever (rule 13).
fn agent_folder(params: &Value) -> Option<String> {
    let cwd = params.get("cwd")?.as_str()?;
    let fine = !cwd.is_empty()
        && cwd.len() <= AGENT_FOLDER_MAX
        && !cwd.chars().any(char::is_control)
        && std::path::Path::new(cwd).is_absolute();
    fine.then(|| cwd.to_string())
}

fn str_param<'a>(params: &'a Value, key: &str) -> Result<Option<&'a str>, CtlError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(CtlError::new(
            code::BAD_PARAMS,
            format!("{key} must be a string"),
        )),
    }
}

/// Refuses a `path` param no `view.*` call may resolve: blank, over 4096 bytes or with a NUL.
fn usable_path(path: &str) -> Result<(), CtlError> {
    if path.trim().is_empty() || path.len() > 4096 || path.contains('\0') {
        return Err(CtlError::new(code::BAD_PARAMS, "that is not a usable path"));
    }
    Ok(())
}

/// A `url` param, vetted: http, https or about:blank, no login, no spaces (`normalize_url`).
fn web_url(u: &str) -> Result<String, CtlError> {
    flare_surfaces::web::normalize_url(u).map_err(|e| {
        CtlError::new(
            code::BAD_PARAMS,
            format!("that is not an address to open: {e}"),
        )
    })
}

/// The optional `title`: one line, trimmed, at most [`TITLE_MAX`] characters (cut, not refused).
fn title_param(params: &Value) -> Result<Option<String>, CtlError> {
    Ok(str_param(params, "title")?
        .map(|t| {
            t.chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .take(TITLE_MAX)
                .collect::<String>()
                .trim()
                .to_string()
        })
        .filter(|t| !t.is_empty()))
}

fn num_param(params: &Value, key: &str) -> Result<Option<f64>, CtlError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => match n.as_f64() {
            Some(v) if v.is_finite() => Ok(Some(v)),
            _ => Err(CtlError::new(
                code::BAD_PARAMS,
                format!("{key} must be a number"),
            )),
        },
        Some(_) => Err(CtlError::new(
            code::BAD_PARAMS,
            format!("{key} must be a number"),
        )),
    }
}

fn bool_param(params: &Value, key: &str) -> Result<Option<bool>, CtlError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(CtlError::new(
            code::BAD_PARAMS,
            format!("{key} must be true or false"),
        )),
    }
}

/// The `size` and `rotated` params of `browser.navigate`: the page's size, or None when the call gives neither.
fn size_param(params: &Value) -> Result<Option<NavTo>, CtlError> {
    let bad = |m: String| Err(CtlError::new(code::BAD_PARAMS, m));
    let (word, rotated) = (str_param(params, "size")?, bool_param(params, "rotated")?);
    let Some(word) = word else {
        return match rotated {
            Some(_) => bad("rotated goes with size".into()),
            None => Ok(None),
        };
    };
    let Some(size) = PageSize::parse(word) else {
        return bad(format!(
            "size is one of {}",
            PageSize::ALL.map(PageSize::name).join(", ")
        ));
    };
    let rotated = rotated.unwrap_or(false);
    if rotated && size == PageSize::Fit {
        return bad("rotated does not go with size fit".into());
    }
    Ok(Some(NavTo::Size { size, rotated }))
}

/// Where `browser.navigate` goes: exactly one of `url`, `action` and `size`.
fn nav_param(params: &Value) -> Result<NavTo, CtlError> {
    let url = str_param(params, "url")?;
    let action = str_param(params, "action")?;
    Ok(match (url, action, size_param(params)?) {
        (Some(u), None, None) => NavTo::Url(web_url(u)?),
        (None, Some("back"), None) => NavTo::Back,
        (None, Some("forward"), None) => NavTo::Forward,
        (None, Some("reload"), None) => NavTo::Reload,
        (None, None, Some(size)) => size,
        (None, Some(_), None) => {
            return Err(CtlError::new(
                code::BAD_PARAMS,
                "action is back, forward or reload",
            ));
        }
        _ => {
            return Err(CtlError::new(
                code::BAD_PARAMS,
                "give exactly one of url, action or size",
            ));
        }
    })
}

/// The address of a `browser.open`, vetted.
fn open_param(params: &Value) -> Result<String, CtlError> {
    let url = str_param(params, "url")?
        .ok_or_else(|| CtlError::new(code::BAD_PARAMS, "url is required"))?;
    web_url(url)
}

/// The `ref` param: the short name a look gave an element (`e12`).
fn ref_param(params: &Value) -> Result<Option<String>, CtlError> {
    match str_param(params, "ref")? {
        None => Ok(None),
        Some(r)
            if !r.is_empty() && r.len() <= 12 && r.bytes().all(|b| b.is_ascii_alphanumeric()) =>
        {
            Ok(Some(r.to_string()))
        }
        Some(_) => Err(CtlError::new(
            code::BAD_PARAMS,
            "ref is an element name from the last look, such as e12",
        )),
    }
}

/// The longest label `browser.point` takes before it is cleaned and cut to `ask_agent::POINT_LABEL_MAX` (characters).
const POINT_LABEL_IN_MAX: usize = 1_000;

/// `browser.point`'s params: `ref` or `x` and `y`, an optional `label`, or `clear` alone.
pub fn point_req(params: &Value) -> Result<crate::web_ctl::PointReq, CtlError> {
    let bad = |m: &str| CtlError::new(code::BAD_PARAMS, m.to_string());
    let clear = bool_param(params, "clear")?.unwrap_or(false);
    let target = match (
        ref_param(params)?,
        num_param(params, "x")?,
        num_param(params, "y")?,
    ) {
        (None, None, None) => None,
        (Some(r), None, None) => Some(Target::Ref(r)),
        (None, Some(x), Some(y)) => Some(Target::Point(x, y)),
        _ => {
            return Err(bad(
                "give either ref, or both x and y, not both and not neither",
            ));
        }
    };
    let label = str_param(params, "label")?.unwrap_or_default();
    if label.chars().count() > POINT_LABEL_IN_MAX {
        return Err(bad("label is a few words: at most 48 characters are shown"));
    }
    match (clear, &target) {
        (true, Some(_)) => Err(bad("clear takes the arrow away; give it alone")),
        (false, None) => Err(bad("give ref, or both x and y, or clear")),
        _ => Ok(crate::web_ctl::PointReq {
            target,
            label: label.to_string(),
            clear,
        }),
    }
}

/// The stage 4 methods as agent jobs, and how long the call may wait for the browser's answer.
pub fn agent_op(method: Method, params: &Value) -> Result<(AgentOp, Duration), CtlError> {
    let bad = |m: &str| CtlError::new(code::BAD_PARAMS, m.to_string());
    let op = match method {
        Method::BrowserLook => AgentOp::Look { picture: true },
        Method::BrowserClick => {
            let target = match (
                ref_param(params)?,
                num_param(params, "x")?,
                num_param(params, "y")?,
            ) {
                (Some(r), None, None) => Target::Ref(r),
                (None, Some(x), Some(y)) => Target::Point(x, y),
                _ => {
                    return Err(bad(
                        "give either ref, or both x and y, not both and not neither",
                    ));
                }
            };
            let button = match str_param(params, "button")? {
                None => Button::Left,
                Some(b) => {
                    Button::parse(b).ok_or_else(|| bad("button is left, right or middle"))?
                }
            };
            AgentOp::Click {
                target,
                button,
                double: bool_param(params, "double")?.unwrap_or(false),
            }
        }
        Method::BrowserType => {
            let text = str_param(params, "text")?.ok_or_else(|| bad("text is required"))?;
            if text.chars().count() > agent_web::TYPE_MAX {
                return Err(bad(&format!(
                    "text is over {} characters",
                    agent_web::TYPE_MAX
                )));
            }
            AgentOp::Type {
                text: text.to_string(),
                target: ref_param(params)?,
            }
        }
        Method::BrowserPress => {
            let key = str_param(params, "key")?.ok_or_else(|| bad("key is required"))?;
            let mut spec = String::new();
            match params.get("modifiers") {
                None | Some(Value::Null) => {}
                Some(Value::Array(list)) => {
                    for m in list.iter().take(8) {
                        let m = m
                            .as_str()
                            .ok_or_else(|| bad("modifiers is a list of names"))?;
                        spec.push_str(m);
                        spec.push('+');
                    }
                }
                Some(_) => return Err(bad("modifiers is a list of names")),
            }
            spec.push_str(key);
            let key = agent_web::parse_key(&spec).map_err(|e| bad(&e))?;
            AgentOp::Press { key }
        }
        Method::BrowserScroll => {
            let dx = num_param(params, "dx")?.unwrap_or(0.0);
            let dy = num_param(params, "dy")?.unwrap_or(0.0);
            if dx == 0.0 && dy == 0.0 {
                return Err(bad("give dx or dy (page pixels; dy positive scrolls down)"));
            }
            if dx.abs() > 100_000.0 || dy.abs() > 100_000.0 {
                return Err(bad("dx and dy are at most 100000"));
            }
            AgentOp::Scroll {
                dx,
                dy,
                target: ref_param(params)?,
            }
        }
        Method::BrowserWait => {
            let text = str_param(params, "text")?;
            let selector = str_param(params, "selector")?;
            let ms = num_param(params, "ms")?;
            let what = match (text, selector, ms) {
                (Some(t), None, None) => {
                    if t.is_empty() || t.chars().count() > agent_web::WAIT_TEXT_MAX {
                        return Err(bad("text is 1 to 500 characters"));
                    }
                    WaitFor::Text(t.to_string())
                }
                (None, Some(s), None) => {
                    if s.is_empty() || s.chars().count() > agent_web::WAIT_TEXT_MAX {
                        return Err(bad("selector is 1 to 500 characters"));
                    }
                    WaitFor::Selector(s.to_string())
                }
                (None, None, Some(ms)) => {
                    if ms < 0.0 {
                        return Err(bad("ms is zero or more"));
                    }
                    WaitFor::Ms((ms as u64).min(agent_web::WAIT_MAX_MS))
                }
                _ => return Err(bad("give exactly one of text, selector or ms")),
            };
            let given = match num_param(params, "timeout_ms")? {
                Some(t) if t < 0.0 => return Err(bad("timeout_ms is zero or more")),
                Some(t) => Some(t as u64),
                None => None,
            };
            let timeout_ms = match &what {
                WaitFor::Ms(ms) => *ms,
                _ => agent_web::wait_timeout(given),
            };
            let wait = Duration::from_millis(timeout_ms) + Duration::from_secs(10);
            return Ok((AgentOp::Wait { what, timeout_ms }, wait));
        }
        Method::BrowserEval => {
            let e =
                str_param(params, "expression")?.ok_or_else(|| bad("expression is required"))?;
            if e.trim().is_empty() || e.chars().count() > agent_web::EVAL_MAX {
                return Err(bad("expression is 1 to 20000 characters"));
            }
            AgentOp::Eval {
                expression: e.to_string(),
            }
        }
        _ => return Err(CtlError::new(code::INTERNAL, "not an agent browser method")),
    };
    Ok((op, BROWSER_WAIT))
}

/// `remote.input` calls one tab takes a second (a viewer batches its keys between polls, so a person typing fast makes
/// far fewer).
pub const REMOTE_INPUT_RATE: f64 = 50.0;

/// `remote.sessions` calls this host takes a second (a viewer asks once its keys rest) and `remote.places` calls.
const REMOTE_SESSIONS_RATE: f64 = 10.0;
const REMOTE_PLACES_RATE: f64 = 5.0;

/// The tab a `remote.*` call names: a tab's public id, required.
fn remote_tab(params: &Value) -> Result<String, CtlError> {
    match str_param(params, "tab")? {
        Some(t) if !t.is_empty() && t.len() <= 64 => Ok(t.to_string()),
        _ => Err(CtlError::new(
            code::BAD_PARAMS,
            "tab is the id of one of the host's tabs",
        )),
    }
}

/// A whole number param, or `bad_params` naming it.
fn count_param(params: &Value, key: &str, need: bool) -> Result<Option<u64>, CtlError> {
    match params.get(key) {
        None | Some(Value::Null) if !need => Ok(None),
        Some(v) if v.as_u64().is_some() => Ok(v.as_u64()),
        _ => Err(CtlError::new(
            code::BAD_PARAMS,
            format!("{key} is a whole number"),
        )),
    }
}

/// A host folder a remote call names: an absolute path with no control character. Whether it is a folder is asked of
/// the disk by the caller, on the call's worker.
fn host_folder(text: &str) -> Result<std::path::PathBuf, CtlError> {
    let bad = |m: &str| CtlError::new(code::BAD_PARAMS, m);
    if text.is_empty() || text.len() > 4096 || text.chars().any(char::is_control) {
        return Err(bad("a folder is a path on the host"));
    }
    let p = std::path::PathBuf::from(text);
    if !p.is_absolute() {
        return Err(bad("a folder is an absolute path on the host"));
    }
    Ok(p)
}

/// `remote.ls`: one folder's names, folders first, then by name; at most `LS_MAX`, then `truncated`. Host paths only:
/// the answer says the folder as the host names it and the bare names in it. On the call's worker (rule 34).
pub fn list_folder(dir: &std::path::Path) -> Result<Value, CtlError> {
    use flare_ctl::remote::LS_MAX;
    // sync-ok: the control channel's worker lists the folder, never the UI thread
    let rd = std::fs::read_dir(dir).map_err(|e| {
        CtlError::new(
            code::NOT_FOUND,
            format!("that folder cannot be read on the host: {e}"),
        )
    })?;
    let mut entries: Vec<(bool, String)> = Vec::new();
    let mut truncated = false;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.chars().any(char::is_control) {
            continue;
        }
        // A link to a folder lists as a folder, like the file pickers show it.
        let is_dir = e.path().is_dir();
        if entries.len() >= LS_MAX * 4 {
            truncated = true;
            break;
        }
        entries.push((is_dir, name));
    }
    entries.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
    });
    if entries.len() > LS_MAX {
        entries.truncate(LS_MAX);
        truncated = true;
    }
    let list: Vec<Value> = entries
        .into_iter()
        .map(|(dir, name)| json!({"name": name, "dir": dir}))
        .collect();
    Ok(json!({
        "path": dir.to_string_lossy(),
        "entries": list,
        "truncated": truncated,
    }))
}

/// A checked key intent as the key event the encoder takes.
fn key_event_of(k: flare_ctl::remote::KeyIntent) -> flare_term::keys::KeyEvent {
    flare_term::keys::KeyEvent {
        pressed: true,
        key: k.key,
        code: k.code,
        text: k.text,
        ctrl: k.ctrl,
        shift: k.shift,
        alt: k.alt,
        meta: k.meta,
        repeat: false,
    }
}

/// A checked mouse intent as the event the host's terminal reports (rule 1317).
fn remote_mouse_of(m: flare_ctl::remote::MouseIntent) -> flare_term::handle::RemoteMouse {
    use flare_ctl::remote::{MouseAct, MouseBtn};
    use flare_term::handle::{RemoteMouse, RemoteMouseAct};
    use flare_term::mouse_report::{MouseButton, MouseMods};
    RemoteMouse {
        act: match m.act {
            MouseAct::Press => RemoteMouseAct::Press,
            MouseAct::Release => RemoteMouseAct::Release,
            MouseAct::Motion => RemoteMouseAct::Motion,
            MouseAct::WheelUp => RemoteMouseAct::WheelUp,
            MouseAct::WheelDown => RemoteMouseAct::WheelDown,
        },
        button: m.button.map(|b| match b {
            MouseBtn::Left => MouseButton::Left,
            MouseBtn::Middle => MouseButton::Middle,
            MouseBtn::Right => MouseButton::Right,
        }),
        col: m.col,
        row: m.row,
        mods: MouseMods {
            shift: m.shift,
            alt: m.alt,
            ctrl: m.ctrl,
        },
    }
}

impl AppDispatcher {
    /// The remote host, or `unavailable` when this run serves no remote sessions.
    fn remote_host(&self) -> Result<&Arc<crate::remote_host::RemoteHost>, CtlError> {
        self.remote.as_ref().ok_or_else(|| {
            CtlError::new(
                code::UNAVAILABLE,
                "this Flare does not serve remote sessions",
            )
        })
    }

    /// Tells the window a tab's last remote viewer is gone, without waiting for it (a link that dropped has nobody to
    /// answer).
    fn post_release(&self, tab: String) {
        if self.stopping.load(Ordering::SeqCst) {
            return;
        }
        let (tx, _rx) = mpsc::channel();
        (self.post)(UiMsg::Ctl(CtlRequestBox(CtlRequest {
            op: CtlOp::RemoteRelease { tab },
            deadline: Instant::now() + UI_WAIT,
            reply: tx,
        })));
    }

    /// The `remote.*` methods (remote sessions PR 2), for the bridge (the host's own serve process on the pipe) and a
    /// remote link served in process. Params are checked here, on the call's worker; the disk is read here too
    /// (`remote.open`'s folder, `remote.ls`); output and snapshots come from the followed tab's tail without the UI
    /// thread; what changes a tab is posted to the window.
    fn remote_call(
        &self,
        ctx: &CallContext,
        method: Method,
        params: &Value,
    ) -> Result<Value, CtlError> {
        use base64::Engine as _;
        use flare_ctl::remote;
        let host = self.remote_host()?;
        let b64 = base64::engine::general_purpose::STANDARD;
        let no_tab = || {
            CtlError::new(
                code::NO_TAB,
                "that tab is not followed: send remote.attach first",
            )
        };
        match method {
            Method::RemoteOpen => {
                only_fields(
                    params,
                    &["folder", "resume", "open_id", "past", "account"],
                    "remote.open",
                )?;
                let folder = str_param(params, "folder")?
                    .ok_or_else(|| CtlError::new(code::BAD_PARAMS, "folder is required"))?;
                // `~` alone is this host's home folder (remote sessions PR 7: the + menu's shell on a machine).
                let dir = if folder == crate::machines::HOST_HOME {
                    std::path::PathBuf::from(&self.home)
                } else {
                    host_folder(folder)?
                };
                // sync-ok: the control channel's worker asks the disk, never the UI thread
                if !dir.is_dir() {
                    return Err(CtlError::new(
                        code::NOT_FOUND,
                        "that folder does not exist on the host",
                    ));
                }
                let resume = match str_param(params, "resume")? {
                    None => None,
                    Some(r) => Some(
                        flare_agent::resume::valid_resume(Some(r))
                            .ok_or_else(|| {
                                CtlError::new(code::BAD_PARAMS, "resume is not a session id")
                            })?
                            .to_string(),
                    ),
                };
                // Rule 1210: the viewer's id for this open, so the same open sent again after a lost answer finds the
                // tab the first one opened.
                let open_id = match str_param(params, "open_id")? {
                    None => None,
                    Some(o) if remote::valid_open_id(o) => Some(o.to_string()),
                    Some(_) => {
                        return Err(CtlError::new(
                            code::BAD_PARAMS,
                            "open_id is 1 to 64 letters, digits, - or _",
                        ));
                    }
                };
                let bad = |m: &str| CtlError::new(code::BAD_PARAMS, m);
                let past = match params.get("past") {
                    None | Some(Value::Null) => false,
                    Some(Value::Bool(b)) => *b,
                    Some(_) => return Err(bad("past is true or false")),
                };
                let account = match str_param(params, "account")? {
                    None => None,
                    Some(a) if past && crate::past_far::account_id(a) => Some(a.to_string()),
                    Some(_) => return Err(bad("account is an account's id, for a past session")),
                };
                if past {
                    // A session a person picked from this host's list: it is looked at again here, and the window
                    // opens it only when nothing holds it.
                    let session = resume
                        .filter(|r| flare_agent::signal::is_session_id(r))
                        .ok_or_else(|| bad("a past session needs its id in resume"))?;
                    let folder = dir.to_string_lossy().into_owned();
                    let facts = crate::past_host::Facts::parse(&self.ask(CtlOp::RemotePast)?);
                    host.past()
                        .check(&folder, &session, account.as_deref(), &facts)?;
                    return self.ask(CtlOp::RemoteResume {
                        folder,
                        session,
                        account,
                        open_id,
                        opener: viewer_of(ctx),
                    });
                }
                self.ask(CtlOp::RemoteOpen {
                    folder: dir.to_string_lossy().into_owned(),
                    resume,
                    open_id,
                    opener: viewer_of(ctx),
                })
            }
            Method::RemoteLs => {
                only_fields(params, &["path"], "remote.ls")?;
                // No path, or `~` alone, is this host's home folder (rule 1282: the viewer's folder browser starts
                // there, as `remote.open` does); `~/x` is still no host path.
                let dir = match str_param(params, "path")? {
                    Some(p) if p != crate::machines::HOST_HOME => host_folder(p)?,
                    _ => std::path::PathBuf::from(&self.home),
                };
                list_folder(&dir)
            }
            Method::RemoteSessions => self.remote_sessions(host, params),
            Method::RemotePlaces => {
                only_fields(params, &[], "remote.places")?;
                self.spend_surface(
                    "remote.places".into(),
                    REMOTE_PLACES_RATE,
                    "remote.places calls",
                )?;
                host.past().places()
            }
            Method::RemoteTabs => {
                only_fields(params, &[], "remote.tabs")?;
                self.ask(CtlOp::RemoteTabs)
            }
            Method::RemoteAttach => {
                only_fields(params, &["tab"], "remote.attach")?;
                let tab = remote_tab(params)?;
                self.ask(CtlOp::RemoteAttach {
                    tab,
                    conn: ctx.conn,
                    viewer: viewer_of(ctx),
                })
            }
            Method::RemoteDetach => {
                only_fields(params, &["tab"], "remote.detach")?;
                let tab = remote_tab(params)?;
                // Rule 280: a detach only stops following; the tab and its shell go on.
                if host.unfollow(&tab, ctx.conn) {
                    self.post_release(tab.clone());
                }
                Ok(json!({"tab": tab, "detached": true}))
            }
            Method::RemoteInput => {
                only_fields(params, &["tab", "intents", "question"], "remote.input")?;
                let tab = remote_tab(params)?;
                let question = match params.get("question") {
                    None | Some(Value::Null) => None,
                    Some(q) => {
                        only_fields(q, &["id", "kind"], "the question of remote.input")?;
                        let word = |k: &str| {
                            q[k].as_str()
                                .filter(|w| !w.is_empty() && w.len() <= 40)
                                .map(str::to_string)
                        };
                        Some(word("id").zip(word("kind")).ok_or_else(|| {
                            CtlError::new(code::BAD_PARAMS, "question needs its id and kind")
                        })?)
                    }
                };
                let intents = remote::parse_intents(params.get("intents"))?;
                self.spend_surface(
                    format!("remote.input:{tab}"),
                    REMOTE_INPUT_RATE,
                    "remote.input calls on one tab",
                )?;
                let intents = intents
                    .into_iter()
                    .map(|i| match i {
                        remote::Intent::Key(k) => {
                            flare_term::handle::RemoteIntent::Key(key_event_of(k))
                        }
                        remote::Intent::Text(t) => flare_term::handle::RemoteIntent::Text(t),
                        remote::Intent::Paste(p) => flare_term::handle::RemoteIntent::Paste(p),
                        remote::Intent::Mouse(m) => {
                            flare_term::handle::RemoteIntent::Mouse(remote_mouse_of(m))
                        }
                    })
                    .collect();
                self.ask(CtlOp::RemoteInput {
                    tab,
                    intents,
                    question,
                })
            }
            Method::RemoteResize => {
                only_fields(params, &["tab", "cols", "rows"], "remote.resize")?;
                let tab = remote_tab(params)?;
                let cols = count_param(params, "cols", true)?.unwrap_or(0);
                let rows = count_param(params, "rows", true)?.unwrap_or(0);
                let (cols, rows) = remote::clamp_size(cols, rows);
                self.ask(CtlOp::RemoteResize {
                    tab,
                    cols: usize::from(cols),
                    rows: usize::from(rows),
                    viewer: viewer_of(ctx),
                })
            }
            Method::RemoteOutput => {
                only_fields(params, &["tab", "since", "max"], "remote.output")?;
                let tab = remote_tab(params)?;
                let since = count_param(params, "since", true)?.unwrap_or(0);
                let max = remote::output_max(count_param(params, "max", false)?);
                let (_, tail) = host.followed(&tab).ok_or_else(no_tab)?;
                let r = tail.read(since, max);
                let mut v = json!({
                    "tab": tab,
                    "from": r.from,
                    "to": r.to,
                    "data": b64.encode(&r.data),
                    "gap": r.gap,
                });
                // The viewer hears here that its browser is asked for; it is there only while there is something to say.
                if let Some(web) = host.web().news(&tab, (self.clock)()) {
                    v["web"] = web;
                }
                Ok(v)
            }
            Method::RemoteSnapshot => {
                only_fields(params, &["tab", "styled"], "remote.snapshot")?;
                let tab = remote_tab(params)?;
                // Rule 1213: `styled` asks for the lines with their colours and styles, within the styled cap.
                let styled = match params.get("styled") {
                    None | Some(Value::Null) => false,
                    Some(Value::Bool(b)) => *b,
                    Some(_) => {
                        return Err(CtlError::new(code::BAD_PARAMS, "styled is true or false"));
                    }
                };
                let (handle, _) = host.followed(&tab).ok_or_else(no_tab)?;
                let snap = handle
                    .remote_snapshot_with(
                        remote::SNAPSHOT_LINES,
                        styled.then_some(remote::SNAPSHOT_STYLED_MAX),
                    )
                    .ok_or_else(|| {
                        CtlError::new(code::UNAVAILABLE, crate::remote_silence::NO_SHELL)
                    })?;
                Ok(json!({
                    "tab": tab,
                    "seq": snap.seq,
                    "cols": snap.cols,
                    "rows": snap.rows,
                    "styled": styled,
                    "data": b64.encode(&snap.data),
                    // Rule 1317: the program's mouse reports as words, which the viewer sets from the word alone.
                    "mouse": flare_term::remote_pty::mouse_mode_word(snap.mouse),
                    "sgr_mouse": snap.sgr_mouse,
                    // Rule 2234: the viewer shows the text on the same screen, so it can follow the program off it.
                    "alt_screen": snap.alt_screen,
                }))
            }
            Method::RemoteClose => {
                only_fields(params, &["tab"], "remote.close")?;
                let tab = remote_tab(params)?;
                self.ask(CtlOp::RemoteClose { tab })
            }
            Method::RemoteCompact => {
                only_fields(params, &["tab"], "remote.compact")?;
                let tab = remote_tab(params)?;
                self.ask(CtlOp::RemoteCompact { tab })
            }
            Method::RemoteStatus => {
                // Rule 294: host-derived words only; the window says them, this thread numbers them.
                only_fields(params, &[], "remote.status")?;
                let v = self.ask(CtlOp::RemoteStatus)?;
                let tabs = v.get("tabs").cloned().unwrap_or_else(|| json!([]));
                let seq = host.status_seq(&tabs);
                Ok(json!({"tabs": tabs, "seq": seq}))
            }
            Method::RemoteFind => {
                // Rule 1307: the opener's own open id finds its hidden session after this Flare restarted.
                only_fields(params, &["open_id"], "remote.find")?;
                let open_id = str_param(params, "open_id")?
                    .filter(|o| remote::valid_open_id(o))
                    .ok_or_else(|| {
                        CtlError::new(
                            code::BAD_PARAMS,
                            "open_id is 1 to 64 letters, digits, - or _",
                        )
                    })?
                    .to_string();
                self.ask(CtlOp::RemoteFind { open_id })
            }
            Method::RemoteConvo => self.remote_convo(host, params),
            Method::RemoteFetch => self.remote_fetch(host, params),
            Method::RemotePut => remote_put(host, params),
            Method::RemoteWebReady | Method::RemoteWebTake | Method::RemoteWebAnswer => {
                self.remote_web_call(host, ctx, method, params)
            }
            _ => Err(CtlError::new(code::INTERNAL, "not a remote method")),
        }
    }

    /// `remote.sessions {folder?, words?, limit?, search?}`: this host's past sessions, the newest first. The window says
    /// what is its own and what runs now; the transcripts are read on the call's threads (rule 34).
    fn remote_sessions(
        &self,
        host: &Arc<crate::remote_host::RemoteHost>,
        params: &Value,
    ) -> Result<Value, CtlError> {
        use flare_ctl::remote;
        let bad = |m: &str| CtlError::new(code::BAD_PARAMS, m);
        only_fields(
            params,
            &["folder", "inside", "words", "limit", "search"],
            "remote.sessions",
        )?;
        let folder = match str_param(params, "folder")? {
            None => None,
            // It is compared with the sessions' own folders and never looked at.
            Some(f) => {
                host_folder(f)?;
                Some(f.to_string())
            }
        };
        let inside = match params.get("inside") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) if folder.is_some() || !*b => *b,
            Some(_) => return Err(bad("inside is true or false, for a folder")),
        };
        let words = str_param(params, "words")?.map(str::to_string);
        if (words.as_ref()).is_some_and(|w| w.chars().count() > remote::SESSIONS_WORDS_MAX) {
            return Err(bad("words is too long"));
        }
        let search = str_param(params, "search")?.map(str::to_string);
        if (search.as_ref()).is_some_and(|s| !remote::valid_open_id(s)) {
            return Err(bad("search is 1 to 64 letters, digits, - or _"));
        }
        let limit = count_param(params, "limit", false)?
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(remote::SESSIONS_DEFAULT)
            .clamp(1, remote::SESSIONS_MAX);
        self.spend_surface(
            "remote.sessions".into(),
            REMOTE_SESSIONS_RATE,
            "remote.sessions calls",
        )?;
        let facts = crate::past_host::Facts::parse(&self.ask(CtlOp::RemotePast)?);
        let want = crate::past_sessions::Want {
            folder,
            inside,
            words,
            limit,
        };
        host.past()
            .sessions(want, search, facts, remote::SESSIONS_TIME)
    }

    /// `remote.fetch {tab, path, chunk?}` (remote sessions PR 6, rule 303): one chunk of a file a followed tab's link
    /// names. The window names the tab's folder; the path is resolved and checked here, on the call's worker (rule
    /// 34), and only a plain file in the tab's folder or the host's temp folder is read.
    fn remote_fetch(
        &self,
        host: &Arc<crate::remote_host::RemoteHost>,
        params: &Value,
    ) -> Result<Value, CtlError> {
        use base64::Engine as _;
        only_fields(params, &["tab", "path", "chunk"], "remote.fetch")?;
        let tab = remote_tab(params)?;
        let path = str_param(params, "path")?
            .ok_or_else(|| CtlError::new(code::BAD_PARAMS, "path is required"))?;
        let chunk = count_param(params, "chunk", false)?.unwrap_or(0);
        let chunk = u32::try_from(chunk)
            .map_err(|_| CtlError::new(code::BAD_PARAMS, "chunk is a chunk's number"))?;
        if !host.is_followed(&tab) {
            return Err(CtlError::new(
                code::NO_TAB,
                "that tab is not followed: send remote.attach first",
            ));
        }
        let at = self.ask(CtlOp::SessionOf {
            tab: tab.clone(),
            hidden_ok: true,
        })?;
        let folder = at["folder"].as_str().unwrap_or_default();
        let file = crate::remote_files::resolve_fetch(folder, path, &self.home, host.temp())?;
        let c = crate::remote_files::read_chunk(&file, chunk)?;
        Ok(json!({
            "tab": tab,
            "name": c.name,
            "size": c.size,
            "chunk": c.chunk,
            "chunks": c.chunks,
            "data": base64::engine::general_purpose::STANDARD.encode(&c.data),
        }))
    }
}

/// `remote.put {tab, name, chunk, chunks, data}` (remote sessions PR 6, rule 304): one chunk of a viewer's file, written
/// into the followed tab's upload folder on the host, on the call's worker. The last chunk answers the host path and
/// that path quoted for the tab's own shell (`paste`), which the viewer pastes as one paste (rule 1).
fn remote_put(
    host: &Arc<crate::remote_host::RemoteHost>,
    params: &Value,
) -> Result<Value, CtlError> {
    use base64::Engine as _;
    only_fields(
        params,
        &[
            "tab", "name", "chunk", "chunks", "data", "folder", "under", "exec",
        ],
        "remote.put",
    )?;
    // Rule 1215: the file ran as a program on the viewer; its last chunk makes it runnable on a Mac or Linux host.
    let exec = match params.get("exec") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(CtlError::new(code::BAD_PARAMS, "exec is true or false")),
    };
    let tab = remote_tab(params)?;
    let name = str_param(params, "name")?
        .filter(|n| !n.is_empty() && n.len() <= 4096)
        .ok_or_else(|| CtlError::new(code::BAD_PARAMS, "name is the file's name"))?;
    // Rule 1213: a dropped folder. `folder: true` makes a folder (the dropped one without `under`, one inside it with);
    // `under` puts a file in a folder of that copy.
    let folder = match params.get("folder") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(CtlError::new(code::BAD_PARAMS, "folder is true or false")),
    };
    let under = str_param(params, "under")?;
    let Some((handle, _)) = host.followed(&tab) else {
        return Err(CtlError::new(
            code::NO_TAB,
            "that tab is not followed: send remote.attach first",
        ));
    };
    if folder {
        let made = host.uploads().make_folder(&tab, name, under)?;
        let mut v = json!({"tab": tab, "name": made.name, "done": true});
        // The dropped folder itself is what is pasted; a folder inside it says only where it is.
        if let Some(p) = made.host_path {
            let text = p.to_string_lossy().into_owned();
            if under.is_none() {
                let shell = flare_shells::paste::path_shell_of(handle.shell_id().as_deref());
                let paste =
                    flare_shells::paste::quote_path(&text, Some(shell)).ok_or_else(|| {
                        CtlError::new(
                            code::UNAVAILABLE,
                            "the host's upload folder cannot be typed in that tab's shell",
                        )
                    })?;
                v["paste"] = json!(paste);
            }
            v["host_path"] = json!(text);
        }
        return Ok(v);
    }
    let num = |key: &str| -> Result<u32, CtlError> {
        let n = count_param(params, key, true)?.unwrap_or(0);
        u32::try_from(n).map_err(|_| CtlError::new(code::BAD_PARAMS, format!("{key} is a count")))
    };
    let (chunk, chunks) = (num("chunk")?, num("chunks")?);
    let data = base64::engine::general_purpose::STANDARD
        .decode(str_param(params, "data")?.unwrap_or_default())
        .map_err(|_| CtlError::new(code::BAD_PARAMS, "data is base64"))?;
    let put = host
        .uploads()
        .put_in(&tab, under, name, chunk, chunks, &data)?;
    if exec && let Some(p) = &put.host_path {
        crate::remote_files::make_runnable(p).map_err(|e| {
            CtlError::new(
                code::UNAVAILABLE,
                format!("the file could not be made runnable on the host: {e}"),
            )
        })?;
    }
    let mut v = json!({"tab": tab, "name": put.name, "done": put.host_path.is_some()});
    // A file inside a dropped folder is not pasted: the folder is (rule 1213).
    if let Some(p) = put.host_path.filter(|_| under.is_none()) {
        let text = p.to_string_lossy().into_owned();
        let shell = flare_shells::paste::path_shell_of(handle.shell_id().as_deref());
        // The name is clean (`put_name`), so every shell's quotes take it; a folder no shell can quote is said.
        let paste = flare_shells::paste::quote_path(&text, Some(shell)).ok_or_else(|| {
            CtlError::new(
                code::UNAVAILABLE,
                "the host's upload folder cannot be typed in that tab's shell",
            )
        })?;
        v["host_path"] = json!(text);
        v["paste"] = json!(paste);
    }
    Ok(v)
}

impl AppDispatcher {
    /// `remote.convo {tab, since?}` (remote sessions PR 4, rule 297): the followed tab's Claude session as numbered
    /// entries after `since`. The window names the session, the folder and this host's Claude folder; the transcript
    /// is found and read here, on the call's worker (rule 34). No host path is in the answer.
    fn remote_convo(
        &self,
        host: &Arc<crate::remote_host::RemoteHost>,
        params: &Value,
    ) -> Result<Value, CtlError> {
        only_fields(params, &["tab", "since"], "remote.convo")?;
        let tab = remote_tab(params)?;
        let since = count_param(params, "since", false)?.unwrap_or(0);
        if !host.is_followed(&tab) {
            return Err(CtlError::new(
                code::NO_TAB,
                "that tab is not followed: send remote.attach first",
            ));
        }
        self.spend_surface(
            format!("remote.convo:{tab}"),
            REMOTE_CONVO_RATE,
            "remote.convo calls on one tab",
        )?;
        let at = self.ask(CtlOp::SessionOf {
            tab: tab.clone(),
            hidden_ok: true,
        })?;
        let (Some(session), Some(folder), Some(dir)) = (
            at["session"].as_str(),
            at["folder"].as_str(),
            at["claude_dir"].as_str(),
        ) else {
            return Ok(host.convo().none(&tab, since).to_json(&tab));
        };
        let Some(path) =
            crate::remote_convo::transcript_of(std::path::Path::new(dir), folder, session)
        else {
            return Ok(host.convo().none(&tab, since).to_json(&tab));
        };
        let answer = host
            .convo()
            .read(&tab, session, &path, since)
            .map_err(|e| {
                CtlError::new(
                    code::UNAVAILABLE,
                    format!("the session's transcript could not be read: {e}"),
                )
            })?;
        Ok(answer.to_json(&tab))
    }
}

/// `remote.convo` calls one tab takes a second (a viewer polls it every second or two).
pub const REMOTE_CONVO_RATE: f64 = 10.0;

/// The viewer's machine, as the call's connection names it (rule 1211): a remote link's own `remote.hello` named it,
/// and the bridge says it as its `hello`'s client. An older bridge says only its own name, which names no machine, and
/// so does a name that is empty, too long or holds a control character.
pub fn viewer_of(ctx: &CallContext) -> Option<String> {
    // Rule 1306: the one check a hidden session's opener name meets at open, rename and restore.
    flare_tabs::restore::valid_opener(&ctx.client)
        .filter(|n| *n != crate::serve_remote::BRIDGE_CLIENT)
        .map(str::to_string)
}

impl Dispatcher for AppDispatcher {
    /// A mod's token (stage 8): the grant of exactly its permissions while it is on, nothing once it is off.
    fn resolve_token(&self, token: &str) -> Option<Grant> {
        // The bridge key (rule 284): the host's own serve process, relaying a remote link. Checked first and in full.
        if self.remote.as_ref().is_some_and(|r| r.is_bridge_key(token)) {
            return Some(Grant::Bridge);
        }
        // The session list's key (issue #61): the person's own `flare sessions`.
        if self
            .list_key
            .as_deref()
            .is_some_and(|k| !token.is_empty() && crate::remote_host::same_secret(k, token))
        {
            return Some(Grant::Lister);
        }
        self.mods.as_ref()?.grant_of_token(token)
    }

    /// A remote link served in this process (the tests' loopback): the remote grant while this Flare serves remote
    /// sessions. The running app has no stdio server, so in it only the bridge reaches `remote.*`.
    fn remote_grant(&self, _origin: flare_ctl::ConnOrigin) -> Option<Grant> {
        self.remote.as_ref().map(|_| Grant::Remote)
    }

    /// A remote viewer's link dropped, or its bridge quit: the tabs nobody follows any more take the window's size
    /// again. Their shells go on (rule 280).
    fn client_gone(&self, ctx: &CallContext) {
        let Some(host) = &self.remote else { return };
        if !matches!(ctx.grant, Grant::Bridge | Grant::Remote) {
            return;
        }
        for tab in host.gone(ctx.conn) {
            self.post_release(tab);
        }
    }

    fn resolve_tab_token(&self, tab_token: &str) -> Option<String> {
        (self.tab_of)(tab_token)
    }

    /// The agent may run scripts in the page only while the user's switch is on (S4); asked at every
    /// request, so the switch is live.
    fn agent_grant(&self) -> Grant {
        Grant::Agent {
            eval: (self.eval)(),
        }
    }

    /// What this build does. `panel.open` answers (`unavailable`, no web panel yet) but is not listed:
    /// a client that reads this list must not offer what cannot be done.
    fn capabilities(&self) -> Vec<Method> {
        let mut all = vec![
            Method::Hello,
            Method::TabsList,
            Method::PanelClose,
            Method::PanelState,
            Method::PanelOpen,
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
            Method::ViewImage,
            Method::ViewFile,
            Method::ViewText,
            Method::ConvoState,
            Method::ConvoQuestion,
            Method::TabsBadgeSet,
            Method::TabsBadgeClear,
            Method::TabsProgressSet,
            Method::TabsProgressClear,
            Method::UsageReport,
            Method::AccountsLogin,
        ];
        // Mini-apps, and the audio player that is one, are listed only when this run can write them.
        if self.apps.is_some() {
            all.extend([
                Method::ViewHtml,
                Method::ViewDiagram,
                Method::ViewAudio,
                Method::ViewModel,
            ]);
        }
        // The device panel's tools (device panel PR 5) only where they work: macOS on Apple silicon with Xcode, in a
        // Flare that shows a window, or the fake source under `--e2e`.
        if self.device.load(Ordering::SeqCst) {
            all.extend(
                Method::ALL
                    .into_iter()
                    .filter(|m| m.namespace() == flare_ctl::Namespace::Device),
            );
        }
        // Opening a remote session (PR 5) only where this run has its machines.
        if self.machines.is_some() {
            all.push(Method::OpenRemoteSession);
        }
        if self.first_shell.is_some() {
            all.push(Method::OpenClaudeHere);
        }
        if self.list_key.is_some() {
            all.push(Method::SessionsList);
        }
        // Installing the staged build (rule 1326) only in an installed copy.
        if self.staged.is_some() {
            all.push(Method::InstallStaged);
        }
        // Remote sessions (PR 2) only where this run serves them.
        if self.remote.is_some() {
            all.extend(
                Method::ALL
                    .into_iter()
                    .filter(|m| m.namespace() == flare_ctl::Namespace::Remote),
            );
        }
        // Mods (stage 8) are listed only where there is a hub for them, and so are the plugins' own surfaces.
        if self.mods.is_some() {
            all.extend([
                Method::ModsTools,
                Method::ModsCall,
                Method::ToolsRespond,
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
                Method::BrowserFill,
                Method::BrowserFillPage,
                Method::SecretAsk,
                Method::SecretResult,
                Method::NoticeShow,
                Method::ChromeTint,
                Method::LimitsSet,
                Method::LimitsClear,
            ]);
        }
        all
    }

    fn call(&self, ctx: &CallContext, method: Method, params: Value) -> Result<Value, CtlError> {
        let r = self.call_inner(ctx, method, params);
        if let (Err(e), Grant::Mod { id, .. }) = (&r, &ctx.grant) {
            Self::note_refused(id, ctx.conn, method, e);
        }
        r
    }

    /// The pipe refused a plugin's request before it reached [`Dispatcher::call`] (its grant does not hold the method).
    fn refused(&self, ctx: &CallContext, method: Method, e: &CtlError) {
        if let Grant::Mod { id, .. } = &ctx.grant {
            Self::note_refused(id, ctx.conn, method, e);
        }
    }
}

impl AppDispatcher {
    /// A plugin call Flare refused leaves a `plugin-refused` crumb ([`crate::plugin_refused`]): a page's calls come with
    /// `conn` 0, a helper's over the pipe. A call that ran out of time or was cancelled is no refusal.
    fn note_refused(plugin: &str, conn: u64, method: Method, e: &CtlError) {
        if e.code == code::TIMEOUT {
            return;
        }
        let via = if conn == 0 { "page" } else { "pipe" };
        crate::plugin_refused::note(plugin, method.name(), &e.code, via);
    }

    fn call_inner(
        &self,
        ctx: &CallContext,
        method: Method,
        params: Value,
    ) -> Result<Value, CtlError> {
        // A plugin's connection (its helper, later) spends from the plugin's one budget, here on the worker before
        // anything is posted. A page's messages were spent as the window took them (`conn` 0).
        if ctx.conn != 0
            && let Grant::Mod { id, .. } = &ctx.grant
            && let Some(limiter) = self.mods.as_ref().and_then(|h| h.limits().of(id))
            && let Err(over) = limiter.admit(params.to_string().len(), Instant::now())
        {
            return Err(CtlError::new(code::RATE_LIMITED, over.why()));
        }
        // The browser of a hidden session is on the computer that shows it, when its viewer takes such calls.
        if let Some(answer) = self.forward_web(ctx, method, &params) {
            return answer;
        }
        match method {
            // A plugin that holds `tabs` sees every tab, with what its agent is doing (plugins phase 3).
            Method::TabsList
                if matches!(ctx.grant, Grant::Mod { .. }) && ctx.grant.may_act_on_any_tab() =>
            {
                self.ask(CtlOp::TabsWide {
                    questions: ctx.grant.may_read_questions(),
                })
            }
            Method::TabsList => {
                // The agent and a mod see their own tab only (id and title, never a screen: S3). Tab titles carry
                // folders, commands and task names, which a mod's "show its panel" approval never covered.
                let own = match &ctx.tab {
                    Some(t) => Some(t.clone()),
                    None => return Ok(json!({"tabs": []})),
                };
                self.ask(CtlOp::Tabs { own })
            }
            Method::PanelState => {
                // Only the agent's own hooks name its folder; anything odd is ignored, never an error, so a
                // hook never fails over it.
                let (cwd, context, tool) = match ctx.grant {
                    Grant::Agent { .. } => (
                        agent_folder(&params),
                        params.get("context").and_then(Value::as_bool) == Some(true),
                        params.get("tool").and_then(Value::as_bool) == Some(true),
                    ),
                    _ => (None, false, false),
                };
                let tab = Self::tab_of_call(ctx)?;
                // What the person marked in the panel goes to the tab's own agent only (rule 1268).
                if context {
                    self.ask(CtlOp::PanelContext { tab, cwd })
                } else {
                    self.ask(CtlOp::PanelState { tab, cwd, tool })
                }
            }
            Method::UsageReport => {
                // The status line's numbers (rule 1401): only a tab's own token reports them, for that tab. The
                // namespace already keeps every plugin out; the tab comes from the token, never from the call.
                if !matches!(ctx.grant, Grant::Agent { .. }) {
                    return Err(CtlError::new(
                        code::FORBIDDEN,
                        "usage.report is for a tab's own status line only",
                    ));
                }
                let tab = Self::tab_of_call(ctx)?;
                // `provider` (provider tabs): missing means Claude, so an older flare-mcp keeps working.
                match params.get("provider").and_then(Value::as_str) {
                    None | Some("claude") => {
                        let report = crate::usage_feed::Report::from_params(
                            &params,
                            crate::usage_feed::unix_now(),
                        );
                        let context = crate::usage_feed::ContextNews::from_params(&params);
                        let about = crate::usage_feed::AboutNews::from_params(&params);
                        self.ask(CtlOp::UsageReport {
                            tab,
                            report,
                            context,
                            about,
                        })
                    }
                    Some("agy") => {
                        let usage = crate::usage_feed::AiUsage {
                            limits: params
                                .get("quota")
                                .map(crate::agy_usage::quota_limits)
                                .unwrap_or_default(),
                            plan: crate::agy_usage::plan_tier(params.get("plan_tier")),
                            credits: None,
                            at: None,
                        };
                        self.ask(CtlOp::AgyReport { tab, usage })
                    }
                    // Codex has no status line feed: nothing to take.
                    Some("codex") => Ok(json!({})),
                    Some(_) => Err(CtlError::new(code::BAD_PARAMS, "unknown provider")),
                }
            }
            Method::AccountsLogin => {
                // Rule 1604: only a tab's own token, for that tab; the tab is never a value in the call.
                if !matches!(ctx.grant, Grant::Agent { .. }) {
                    return Err(CtlError::new(
                        code::FORBIDDEN,
                        "accounts.login is for a tab's own Claude only",
                    ));
                }
                only_fields(&params, &[], "accounts.login")?;
                self.ask(CtlOp::AccountLogin {
                    tab: Self::tab_of_call(ctx)?,
                })
            }
            Method::PanelClose => self.ask(CtlOp::PanelClose {
                tab: Self::tab_of_call(ctx)?,
            }),
            Method::PanelOpen => {
                // A mod opens its OWN panel and nothing else: a web panel would reach the network in the
                // user's shared profile (S4/S5), the rest are not the mod's to drive (rule 207). A plugin that holds
                // `tabs` may open it on a tab it names.
                let mod_kind = str_param(&params, "kind")?.is_some_and(|k| k.starts_with("mod:"));
                let tab = if mod_kind {
                    self.scoped_tab(ctx, &params)?
                } else {
                    Self::tab_of_call(ctx)?
                };
                if let Grant::Mod { id, .. } = &ctx.grant {
                    let own = format!("mod:{id}");
                    if let Some(k) = str_param(&params, "kind")?
                        && k != own
                    {
                        return Err(CtlError::new(
                            code::FORBIDDEN,
                            format!("a mod may open only its own panel ({own}), not \"{k}\""),
                        ));
                    }
                }
                match str_param(&params, "kind")? {
                    None => Err(CtlError::new(code::BAD_PARAMS, "kind is required")),
                    Some(k @ "changes") => {
                        // Native panels (the conversation): no file, no address, nothing to wait for.
                        if let Some(extra) = ["url", "path", "text"]
                            .iter()
                            .find(|p| params.get(**p).is_some_and(|v| !v.is_null()))
                        {
                            return Err(CtlError::new(
                                code::BAD_PARAMS,
                                format!("{extra} does not go with kind {k}"),
                            ));
                        }
                        let kind = PanelKind::parse(k)
                            .ok_or_else(|| CtlError::new(code::INTERNAL, "unknown panel kind"))?;
                        self.ask(CtlOp::ShowConvo { tab, kind })
                    }
                    Some("web") => {
                        let url = match str_param(&params, "url")? {
                            Some(u) => web_url(u)?,
                            None => "about:blank".to_string(),
                        };
                        self.ask_until(
                            CtlOp::BrowserOpen {
                                tab,
                                url,
                                agent: matches!(ctx.grant, Grant::Agent { .. }),
                            },
                            Instant::now() + BROWSER_WAIT,
                            &ctx.cancel,
                        )
                    }
                    Some(k) if k.starts_with("mod:") => {
                        if let Some(extra) = ["url", "path", "text"]
                            .iter()
                            .find(|p| params.get(**p).is_some_and(|v| !v.is_null()))
                        {
                            return Err(CtlError::new(
                                code::BAD_PARAMS,
                                format!("{extra} does not go with kind {k}"),
                            ));
                        }
                        let id = k.trim_start_matches("mod:");
                        if !flare_surfaces::kind::valid_mod_id(id) {
                            return Err(CtlError::new(code::BAD_PARAMS, "that is not a mod id"));
                        }
                        self.open_mod_panel(ctx, id, &params)
                    }
                    // The device panel is the agent's through `device.boot` only (spec "Protocol changes").
                    Some("device") => Err(CtlError::new(
                        code::BAD_PARAMS,
                        "panel.open does not open the device panel; device_boot (device.boot) boots a device and shows it in this tab's panel",
                    )),
                    Some(_) => Err(CtlError::new(
                        code::BAD_PARAMS,
                        "panel.open takes kind web, changes or mod:<id>; use view.image, view.file or view.text",
                    )),
                }
            }
            Method::BrowserOpen => {
                let tab = Self::tab_of_call(ctx)?;
                let url = open_param(&params)?;
                self.ask_until(
                    CtlOp::BrowserOpen {
                        tab,
                        url,
                        agent: matches!(ctx.grant, Grant::Agent { .. }),
                    },
                    Instant::now() + BROWSER_WAIT,
                    &ctx.cancel,
                )
            }
            Method::BrowserNavigate => {
                let tab = Self::tab_of_call(ctx)?;
                let to = nav_param(&params)?;
                self.ask_until(
                    CtlOp::BrowserNavigate {
                        tab,
                        to,
                        agent: matches!(ctx.grant, Grant::Agent { .. }),
                    },
                    Instant::now() + BROWSER_WAIT,
                    &ctx.cancel,
                )
            }
            Method::BrowserLook
            | Method::BrowserClick
            | Method::BrowserType
            | Method::BrowserPress
            | Method::BrowserScroll
            | Method::BrowserWait
            | Method::BrowserEval => {
                let tab = Self::tab_of_call(ctx)?;
                let (op, wait) = agent_op(method, &params)?;
                let cancel = ctx.cancel.clone();
                self.ask_until(
                    CtlOp::BrowserAgent { tab, op, cancel },
                    Instant::now() + wait,
                    &ctx.cancel,
                )
            }
            Method::BrowserPoint => {
                let tab = Self::tab_of_call(ctx)?;
                let req = point_req(&params)?;
                self.ask_until(
                    CtlOp::BrowserPoint { tab, req },
                    Instant::now() + BROWSER_WAIT,
                    &ctx.cancel,
                )
            }
            Method::ConvoState => self.ask(CtlOp::ConvoState {
                tab: Self::tab_of_call(ctx)?,
            }),
            Method::ConvoQuestion => {
                // The agent's own hooks only (question bridge, phase 2): a plugin that holds `convo` cannot plant a
                // question's options or tool on a tab. Everything is cleaned and capped here, whatever the hook did; a
                // report with nothing usable is a bad request.
                if !matches!(ctx.grant, Grant::Agent { .. }) {
                    return Err(CtlError::new(
                        code::FORBIDDEN,
                        "convo.question is for the agent's own hooks only",
                    ));
                }
                let tab = Self::tab_of_call(ctx)?;
                // A plan the hook left out (too long) is one without steps: it still ends the tab's earlier plan.
                let plan = (params["tool"] == "ExitPlanMode")
                    .then(|| params["plan"].as_str().unwrap_or_default())
                    .map(flare_agent::plan::read_plan)
                    .map(|p| {
                        p.map(|s| flare_ctl::text::clean_text(s, flare_agent::plan::STEP_MAX))
                    });
                let question = crate::pending_question::HookQuestion::from_params(&params)
                    .ok_or_else(|| {
                        CtlError::new(
                            code::BAD_PARAMS,
                            "convo.question needs a kind and its fields",
                        )
                    })?;
                self.ask(CtlOp::HookQuestion {
                    tab,
                    question,
                    plan,
                })
            }
            Method::TabsBadgeSet
            | Method::TabsBadgeClear
            | Method::TabsProgressSet
            | Method::TabsProgressClear => self.decor_call(ctx, method, &params),
            Method::SidebarSet => self.sidebar_set(ctx, &params),
            Method::ActionsSet => self.actions_set(ctx, &params),
            Method::SessionRead => self.session_read(ctx, &params),
            Method::TabsInput => self.tabs_input(ctx, &params),
            Method::TabsAnswer => self.tabs_answer(ctx, &params),
            Method::TabsSend => self.tabs_send(ctx, &params),
            Method::StorageGet | Method::StorageSet => self.storage_call(ctx, method, &params),
            Method::BarShow | Method::BarHide => self.bar_call(ctx, method, &params),
            Method::AgentsMotionSet | Method::AgentsMotionClear => {
                self.motion_call(ctx, method, &params)
            }
            Method::ViewAudio => self.view_audio(ctx, &params),
            Method::ViewModel => self.view_model(ctx, &params),
            Method::ModsTools => self.mods_tools(),
            Method::ModsCall => self.mods_call(ctx, &params),
            Method::ToolsRespond => self.tools_respond(ctx, &params),
            Method::BrowserFill => self.fill_call(ctx, &params),
            Method::BrowserFillPage => self.fill_page(ctx, &params),
            Method::SecretAsk => self.secret_ask(ctx, &params),
            Method::SecretResult => self.secret_result(ctx, &params),
            Method::NoticeShow => self.notice_show(ctx, &params),
            Method::ChromeTint => self.tint_call(ctx, &params),
            Method::LimitsSet | Method::LimitsClear => self.limits_call(ctx, method, &params),
            Method::ViewHtml => self.view_html(ctx, &params),
            Method::ViewDiagram => self.view_diagram(ctx, &params),
            Method::ViewImage => self.view_file(ctx, PanelKind::Image, &params),
            Method::ViewFile => self.view_file(ctx, PanelKind::Text, &params),
            Method::RemoteOpen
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
            | Method::RemoteWebAnswer => self.remote_call(ctx, method, &params),
            Method::OpenRemoteSession => self.open_remote(ctx, &params),
            Method::OpenClaudeHere => self.open_claude(ctx, &params),
            Method::SessionsList => self.sessions_list(ctx, &params),
            Method::InstallStaged => self.install_staged(&params),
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
            | Method::DeviceState => self.device_call(ctx, method, &params),
            Method::ViewText => {
                let tab = Self::tab_of_call(ctx)?;
                let text = str_param(&params, "text")?
                    .ok_or_else(|| CtlError::new(code::BAD_PARAMS, "text is required"))?;
                if text.len() > TEXT_MAX {
                    return Err(CtlError::new(
                        code::BAD_PARAMS,
                        format!("text is over {} MB", TEXT_MAX / (1024 * 1024)),
                    ));
                }
                let title = title_param(&params)?;
                // `language` is a hint for a later syntax-aware viewer; it is checked and ignored.
                str_param(&params, "language")?;
                self.ask(CtlOp::ShowText {
                    tab,
                    text: text.to_string(),
                    title,
                })
            }
            other => Err(CtlError::new(
                code::UNAVAILABLE,
                format!("{} is not built in this version of Flare", other.name()),
            )),
        }
    }
}

/// The pipe (macOS: the socket) of this run. The default profile (`%APPDATA%\Flare`, macOS
/// `~/Library/Application Support/Flare`) uses the user's plain name, so any
/// client of the same user finds it with no environment; any other profile (an e2e run, a second
/// profile of the owner) adds its folder to the name, so it never meets the owner's Flare.
pub fn pipe_for(
    user_data_dir: Option<&std::path::Path>,
    profile_dir: &std::path::Path,
) -> Option<String> {
    let scope = user_data_dir.map(|_| profile_dir.to_string_lossy().into_owned());
    flare_ctl::pipe::user_pipe_name(scope.as_deref())
}

/// The MCP server beside the running exe, when it is there: `flare-mcp.exe` on Windows, `flare-mcp` on macOS
/// (`Flare.app/Contents/MacOS`).
pub fn mcp_exe_beside(exe: &std::path::Path) -> Option<String> {
    let path = exe
        .parent()?
        .join(format!("flare-mcp{}", std::env::consts::EXE_SUFFIX));
    path.is_file() // sync-ok: startup, one stat
        .then(|| path.to_string_lossy().into_owned())
}

/// The running pipe server and the flag that makes every waiting call let go.
pub struct CtlServer {
    server: Arc<std::sync::Mutex<Option<flare_ctl::Server>>>,
    stopping: Arc<AtomicBool>,
    dispatcher: Arc<AppDispatcher>,
}

impl CtlServer {
    /// Starts the server on `pipe` (its own threads; the UI thread only makes the pipe). A failure
    /// (the name is taken, no SID) is the caller's to log: Flare runs without the channel.
    #[allow(clippy::too_many_arguments)] // one optional part each (apps, mods, remote sessions); startup calls it once
    pub fn start(
        pipe: &str,
        post: Post,
        tab_of: TabOf,
        home: String,
        eval: EvalSwitch,
        apps: AppsCfg,
        mods: Option<Arc<Hub>>,
        remote: Option<Arc<crate::remote_host::RemoteHost>>,
        machines: Arc<dyn crate::machines::MachinesPort>,
        first_shell: FirstShell,
        list_key: Option<String>,
    ) -> std::io::Result<Self> {
        let stopping = Arc::new(AtomicBool::new(false));
        let mut d = AppDispatcher::new(post, tab_of, real_resolve(), home, Arc::clone(&stopping))
            .with_eval(eval)
            .with_apps(apps)
            .with_machines(machines)
            .with_first_shell(first_shell);
        if let Some(hub) = mods {
            d = d.with_mods(hub);
        }
        if let Some(r) = remote {
            d = d.with_remote(r);
        }
        if let Some(key) = list_key {
            d = d.with_list_key(key);
        }
        // An installed copy (rule 1326): the agent may install the staged build.
        if let Some((layout, _)) = crate::appctl::staged_glue::started() {
            d = d.with_staged(
                crate::appctl::staged_glue::staged_probe(layout),
                cfg!(target_os = "macos"),
            );
        }
        let dispatcher = Arc::new(d);
        // sync-ok: startup, creates the pipe and its accept thread
        let server = flare_ctl::Server::start(
            pipe,
            flare_ctl::ServerConfig::default(),
            Arc::clone(&dispatcher) as Arc<dyn Dispatcher>,
        )?;
        Ok(Self {
            server: Arc::new(std::sync::Mutex::new(Some(server))),
            stopping,
            dispatcher,
        })
    }

    /// The device gate the window keeps (device panel PR 5): whether `hello` lists the `device.*` tools.
    pub fn device_gate(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.dispatcher.device)
    }

    /// The dispatcher the pipe's calls run on, for the window's own in-process calls (a mod's page talks to
    /// Flare through the same one, with its mod's grant).
    pub fn dispatcher(&self) -> Arc<dyn Dispatcher> {
        Arc::clone(&self.dispatcher) as Arc<dyn Dispatcher>
    }

    /// Where the app's events go: to the clients of the tab they are about. Nothing once stopped.
    pub fn events(&self) -> crate::appctl::CtlEvents {
        let server = Arc::clone(&self.server);
        Arc::new(move |event, params, tab| {
            if let Some(s) = server.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                s.publish(event, params, tab);
            }
        })
    }

    /// Where the events for one plugin's helper go: to the clients that said hello with that plugin's token.
    pub fn owner_events(&self) -> crate::mods_ctl::OwnerEvents {
        let server = Arc::clone(&self.server);
        Arc::new(move |event, params, owner| {
            server
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .map_or(0, |s| s.publish_to_owner(event, params, owner))
        })
    }

    /// Quit: waiting calls answer `unavailable` within a slice, the pipe closes, the workers leave.
    /// Bounded by the server's own stop wait (2 s), inside the quit budget (rule 28). Returns how many
    /// handlers were still running.
    pub fn stop(self) -> usize {
        self.stopping.store(true, Ordering::SeqCst);
        let server = self.server.lock().unwrap_or_else(|e| e.into_inner()).take();
        server.map_or(0, flare_ctl::Server::stop) // sync-ok: quit, bounded by the server's stop wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flare_ctl::Grant;
    use flare_ctl::Permission;
    use std::sync::Mutex;

    /// A dispatcher whose UI thread is a closure: it answers each op at once on the call's own thread
    /// (the post runs inline), or never when `silent`.
    struct Rig {
        d: AppDispatcher,
        ops: Arc<Mutex<Vec<String>>>,
    }

    fn rig(
        answer: impl Fn(&CtlOp) -> Result<Value, CtlError> + Send + Sync + 'static,
        silent: bool,
        files: &'static [(&'static str, &'static str)],
    ) -> Rig {
        let ops = Arc::new(Mutex::new(Vec::new()));
        let seen = ops.clone();
        let post: Post = Arc::new(move |m: UiMsg| {
            let UiMsg::Ctl(CtlRequestBox(req)) = m else {
                return;
            };
            let boxed = CtlRequestBox(req);
            seen.lock().unwrap().push(format!("{boxed:?}"));
            let req = boxed.0;
            if silent {
                // Keep the sender alive so the call waits, as a busy UI thread would.
                std::mem::forget(req.reply);
                return;
            }
            let _ = req.reply.send(answer(&req.op));
        });
        let resolve: Resolve = Arc::new(move |_base, text, _home| {
            files
                .iter()
                .find(|(name, _)| *name == text)
                .map(|(name, real)| ((*name).to_string(), (*real).to_string()))
        });
        let tab_of: TabOf = Arc::new(|t| (t == "secret").then(|| "tab-1".to_string()));
        Rig {
            d: AppDispatcher::new(
                post,
                tab_of,
                resolve,
                "C:\\Users\\x".into(),
                Arc::new(AtomicBool::new(false)),
            ),
            ops,
        }
    }

    fn ctx(tab: Option<&str>, grant: Grant) -> CallContext {
        CallContext {
            conn: 1,
            client: "t".into(),
            client_version: "1".into(),
            grant,
            tab: tab.map(str::to_string),
            cancel: CancelFlag::default(),
        }
    }

    fn agent_in_tab() -> CallContext {
        ctx(Some("tab-1"), Grant::agent())
    }

    fn ok_all(op: &CtlOp) -> Result<Value, CtlError> {
        Ok(match op {
            CtlOp::TabCwd { .. } => json!({"cwd": "C:\\work"}),
            _ => json!({"panel": {"kind": "image"}}),
        })
    }

    #[test]
    fn the_mcp_server_is_found_beside_the_exe_by_this_systems_name() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("flare");
        assert_eq!(mcp_exe_beside(&exe), None);
        let name = if cfg!(windows) {
            "flare-mcp.exe"
        } else {
            "flare-mcp"
        };
        std::fs::write(dir.path().join(name), b"").unwrap();
        assert_eq!(
            mcp_exe_beside(&exe).as_deref(),
            Some(dir.path().join(name).to_string_lossy().as_ref())
        );
    }

    const FILES: &[(&str, &str)] = &[
        ("C:\\work\\a.png", "C:\\work\\a.png"),
        ("C:\\work\\a.txt", "C:\\work\\a.txt"),
        ("C:\\work\\link.png", "C:\\work\\run.txt"),
        ("C:\\work\\doc.pdf", "C:\\work\\doc.pdf"),
        ("C:\\work\\sneaky.png", "C:\\work\\sneaky.exe"),
    ];

    /// `FILES` with POSIX paths, for the macOS twins.
    #[cfg(not(windows))]
    const FILES_POSIX: &[(&str, &str)] = &[
        ("/work/a.png", "/work/a.png"),
        ("/work/a.txt", "/work/a.txt"),
        ("/work/link.png", "/work/run.txt"),
        ("/work/doc.pdf", "/work/doc.pdf"),
        ("/work/sneaky.png", "/work/sneaky.exe"),
    ];

    /// `ok_all` with a POSIX tab folder, for the macOS twins.
    #[cfg(not(windows))]
    fn ok_all_posix(op: &CtlOp) -> Result<Value, CtlError> {
        Ok(match op {
            CtlOp::TabCwd { .. } => json!({"cwd": "/work"}),
            _ => json!({"panel": {"kind": "image"}}),
        })
    }

    /// The review (2026-10-24): a picture on a mapped network drive was refused as "not a picture; show_file
    /// shows it", and show_file sent the caller back.
    #[test]
    fn a_file_on_a_network_drive_is_not_found_by_either_tool() {
        static FILES: &[(&str, &str)] = &[
            ("Z:\\a.png", "UNC\\server\\share\\a.png"),
            ("Z:\\a.txt", "UNC\\server\\share\\a.txt"),
        ];
        let r = rig(ok_all, false, FILES);
        for (m, p) in [
            (Method::ViewImage, "Z:\\a.png"),
            (Method::ViewFile, "Z:\\a.txt"),
        ] {
            let got = r.d.call(&agent_in_tab(), m, json!({ "path": p }));
            assert_eq!(code_of(got), code::NOT_FOUND, "{p}");
        }
    }

    fn code_of(r: Result<Value, CtlError>) -> String {
        r.expect_err("an error").code
    }

    /// The ops the UI was asked for, with the address each carried.
    fn browser_rig() -> (Rig, Arc<Mutex<Vec<String>>>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let a = asked.clone();
        let r = rig(
            move |op| {
                match op {
                    CtlOp::BrowserOpen { tab, url, .. } => {
                        a.lock().unwrap().push(format!("open {tab} {url}"));
                    }
                    CtlOp::BrowserNavigate { tab, to, .. } => {
                        a.lock().unwrap().push(format!("navigate {tab} {to:?}"));
                    }
                    _ => {}
                }
                Ok(json!({"url": "x"}))
            },
            false,
            FILES,
        );
        (r, asked)
    }

    #[test]
    fn browser_open_vets_the_address_before_the_ui_hears_of_it() {
        let (r, asked) = browser_rig();
        for bad in [
            "file:///C:/Windows/win.ini",
            "javascript:alert(1)",
            "data:text/html,x",
            "ftp://a.example/",
            "https://user:pw@a.example/",
            "two words",
            "",
        ] {
            let e =
                r.d.call(&agent_in_tab(), Method::BrowserOpen, json!({"url": bad}))
                    .expect_err(bad);
            assert_eq!(e.code, code::BAD_PARAMS, "{bad:?}");
        }
        for (given, want) in [
            ("example.com", "https://example.com/"),
            ("localhost:3000/app", "http://localhost:3000/app"),
            ("HTTP://Example.COM/a", "http://example.com/a"),
            ("about:blank", "about:blank"),
        ] {
            r.d.call(&agent_in_tab(), Method::BrowserOpen, json!({"url": given}))
                .unwrap();
            assert_eq!(
                asked.lock().unwrap().pop().unwrap(),
                format!("open tab-1 {want}")
            );
        }
        assert!(
            asked.lock().unwrap().is_empty(),
            "the refused ones asked nothing"
        );
        for p in [json!({}), json!({"url": 5}), json!({"url": null})] {
            let e =
                r.d.call(&agent_in_tab(), Method::BrowserOpen, p.clone())
                    .expect_err("no url");
            assert_eq!(e.code, code::BAD_PARAMS, "{p}");
        }
    }

    #[test]
    fn browser_navigate_takes_a_url_or_an_action() {
        let (r, asked) = browser_rig();
        r.d.call(
            &agent_in_tab(),
            Method::BrowserNavigate,
            json!({"url": "a.example/x"}),
        )
        .unwrap();
        for action in ["back", "forward", "reload"] {
            r.d.call(
                &agent_in_tab(),
                Method::BrowserNavigate,
                json!({"action": action}),
            )
            .unwrap();
        }
        assert_eq!(
            asked.lock().unwrap().as_slice(),
            [
                "navigate tab-1 Url(\"https://a.example/x\")",
                "navigate tab-1 Back",
                "navigate tab-1 Forward",
                "navigate tab-1 Reload"
            ]
        );
        let before = asked.lock().unwrap().len();
        for p in [
            json!({}),
            json!({"url": "a.example", "action": "back"}),
            json!({"action": "sideways"}),
            json!({"action": 3}),
            json!({"url": "file:///C:/x"}),
        ] {
            let e =
                r.d.call(&agent_in_tab(), Method::BrowserNavigate, p.clone())
                    .expect_err("refused");
            assert_eq!(e.code, code::BAD_PARAMS, "{p}");
        }
        assert_eq!(asked.lock().unwrap().len(), before, "none reached the UI");
    }

    #[test]
    fn browser_navigate_takes_a_size_alone() {
        let (r, asked) = browser_rig();
        let nav = |p: &Value| {
            r.d.call(&agent_in_tab(), Method::BrowserNavigate, p.clone())
        };
        for (p, want) in [
            (json!({"size": "phone"}), "Phone, rotated: false"),
            (
                json!({"size": "tablet-large", "rotated": true}),
                "TabletLarge, rotated: true",
            ),
            (
                json!({"size": "fit", "rotated": false}),
                "Fit, rotated: false",
            ),
        ] {
            nav(&p).unwrap();
            assert_eq!(
                asked.lock().unwrap().pop().unwrap(),
                format!("navigate tab-1 Size {{ size: {want} }}")
            );
        }
        for p in [
            json!({"size": "phone", "url": "a.example"}),
            json!({"size": "phone", "action": "reload"}),
            json!({"size": "watch"}),
            json!({"size": "Phone"}),
            json!({"size": ""}),
            json!({"size": 390}),
            json!({"size": "phone", "rotated": "yes"}),
            json!({"size": "phone", "rotated": 1}),
            json!({"size": "fit", "rotated": true}),
            json!({"rotated": true}),
            json!({"rotated": true, "url": "a.example"}),
            json!({"rotated": false, "action": "back"}),
        ] {
            let e = nav(&p).expect_err("refused");
            assert_eq!(e.code, code::BAD_PARAMS, "{p}");
        }
        assert!(asked.lock().unwrap().is_empty(), "none reached the UI");
        let e = nav(&json!({"size": "watch"})).unwrap_err();
        assert_eq!(
            e.message,
            "size is one of fit, phone, phone-large, tablet, tablet-large, desktop, desktop-large"
        );
    }

    #[test]
    fn panel_open_web_opens_a_page_and_anything_else_is_refused() {
        let (r, asked) = browser_rig();
        r.d.call(&agent_in_tab(), Method::PanelOpen, json!({"kind": "web"}))
            .unwrap();
        r.d.call(
            &agent_in_tab(),
            Method::PanelOpen,
            json!({"kind": "web", "url": "https://a.example/"}),
        )
        .unwrap();
        assert_eq!(
            asked.lock().unwrap().as_slice(),
            ["open tab-1 about:blank", "open tab-1 https://a.example/"]
        );
        for p in [
            json!({}),
            json!({"kind": "image"}),
            json!({"kind": "web", "url": "file:///C:/x"}),
        ] {
            let e =
                r.d.call(&agent_in_tab(), Method::PanelOpen, p.clone())
                    .expect_err("refused");
            assert_eq!(e.code, code::BAD_PARAMS, "{p}");
        }
    }

    #[test]
    fn mods_call_ends_before_the_channels_own_timeout_whatever_the_window_took() {
        use flare_ctl::method::MOD_CALL_TIMEOUT;
        for ms in (0..=MOD_UI_WAIT.as_millis() as u64).step_by(250) {
            let spent = Duration::from_millis(ms);
            let left = mod_wait_left(spent);
            assert!(left <= flare_mods::hub::CALL_TIMEOUT, "{ms}");
            assert!(
                spent + left <= MOD_CALL_TIMEOUT - MOD_REPLY_MARGIN,
                "{ms}: the call would outlive the channel's wait"
            );
        }
        // Even a call that somehow spent the whole channel wait has nothing left, never a wrapped value.
        assert_eq!(mod_wait_left(MOD_CALL_TIMEOUT), Duration::ZERO);
    }

    #[test]
    fn a_browser_call_waits_longer_than_a_view_call() {
        assert!(BROWSER_WAIT > UI_WAIT);
        assert!(BROWSER_WAIT < Method::BrowserOpen.timeout());
    }

    #[test]
    fn the_token_decides_the_tab() {
        let r = rig(ok_all, false, FILES);
        assert_eq!(r.d.resolve_tab_token("secret").as_deref(), Some("tab-1"));
        assert_eq!(r.d.resolve_tab_token("tab-1"), None);
        assert_eq!(r.d.resolve_tab_token(""), None);
        // No mod has a token yet.
        assert!(r.d.resolve_token("anything").is_none());
    }

    #[test]
    fn what_this_build_can_do_is_listed_and_the_grants_still_apply() {
        let r = rig(ok_all, false, FILES);
        let caps = r.d.capabilities();
        for m in [
            Method::TabsList,
            Method::PanelOpen,
            Method::PanelClose,
            Method::PanelState,
            Method::ViewImage,
            Method::ViewFile,
            Method::ViewText,
            Method::BrowserOpen,
            Method::BrowserNavigate,
        ] {
            assert!(caps.contains(&m), "{}", m.name());
        }
        // The agent's hands on the page (stage 4) and the conversation summary (stage 6) are built.
        for m in [
            Method::BrowserLook,
            Method::BrowserClick,
            Method::BrowserType,
            Method::BrowserPress,
            Method::BrowserScroll,
            Method::BrowserWait,
            Method::BrowserEval,
        ] {
            assert!(caps.contains(&m), "{}", m.name());
        }
        assert!(caps.contains(&Method::ConvoState));
        // Badges and progress on the caller's own tab (plugins phase 1).
        for m in [
            Method::TabsBadgeSet,
            Method::TabsBadgeClear,
            Method::TabsProgressSet,
            Method::TabsProgressClear,
        ] {
            assert!(caps.contains(&m), "{}", m.name());
        }
        assert!(
            !caps.contains(&Method::ToolsRespond),
            "mods come in stage 8"
        );
    }

    #[test]
    fn the_agent_grant_follows_the_users_switch_for_scripts() {
        let on = Arc::new(AtomicBool::new(false));
        let flag = on.clone();
        let r = rig(ok_all, false, FILES);
        let d = r.d.with_eval(Arc::new(move || flag.load(Ordering::SeqCst)));
        assert_eq!(d.agent_grant(), Grant::Agent { eval: false });
        assert!(!d.agent_grant().may_call(Method::BrowserEval));
        on.store(true, Ordering::SeqCst);
        assert_eq!(d.agent_grant(), Grant::Agent { eval: true });
        assert!(d.agent_grant().may_call(Method::BrowserEval));
        // Whatever the switch says, the agent never types into a shell or changes a setting (S3).
        for m in [Method::ShellInput, Method::SettingsSet, Method::ModsEnable] {
            assert!(!d.agent_grant().may_call(m));
        }
        // And the rest of the browser is the agent's with the switch off too.
        on.store(false, Ordering::SeqCst);
        for m in [
            Method::BrowserLook,
            Method::BrowserClick,
            Method::BrowserType,
            Method::BrowserPress,
            Method::BrowserScroll,
            Method::BrowserWait,
        ] {
            assert!(d.agent_grant().may_call(m), "{}", m.name());
        }
    }

    #[test]
    fn an_agent_call_is_posted_for_the_callers_own_tab_only() {
        let r = rig(ok_all, false, FILES);
        let c = agent_in_tab();
        for (m, p) in [
            (Method::BrowserLook, json!({})),
            (Method::BrowserClick, json!({"ref": "e1"})),
            (Method::BrowserType, json!({"text": "hi", "ref": "e2"})),
            (Method::BrowserPress, json!({"key": "Enter"})),
            (Method::BrowserScroll, json!({"dy": 100})),
            (Method::BrowserWait, json!({"text": "Done"})),
            (Method::BrowserEval, json!({"expression": "1"})),
        ] {
            // A `tab` in the params is never read: the tab is the connection's.
            let mut p = p;
            p["tab"] = json!("tab-9");
            assert!(r.d.call(&c, m, p).is_ok(), "{}", m.name());
        }
        let seen = r.ops.lock().unwrap().clone();
        assert_eq!(seen.len(), 7);
        assert!(seen.iter().all(|s| s == "CtlOp::BrowserAgent"));
        // No tab, no call, and the UI is not asked.
        let none = ctx(None, Grant::agent());
        for m in [
            Method::BrowserLook,
            Method::BrowserClick,
            Method::BrowserWait,
        ] {
            assert_eq!(
                code_of(r.d.call(&none, m, json!({"ref": "e1", "text": "x"}))),
                code::NO_TAB
            );
        }
        assert_eq!(r.ops.lock().unwrap().len(), 7);
    }

    /// One instant for the whole test: the decor limit never refills.
    fn still() -> Instant {
        static AT: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *AT.get_or_init(Instant::now)
    }

    /// What a rig saw, one line per op.
    type Log = Arc<Mutex<Vec<String>>>;

    /// A rig whose window records what each decor op carried.
    fn decor_rig() -> (AppDispatcher, Log, Log) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let r = rig(
            move |op| {
                let line = match op {
                    CtlOp::BadgeSet {
                        tab,
                        source,
                        key,
                        icon,
                        tip,
                        tone,
                        ..
                    } => format!("badge {tab} {source:?} {key} {icon} {tip:?} {tone:?}"),
                    CtlOp::BadgeClear { tab, source, key } => {
                        format!("clear {tab} {source:?} {key}")
                    }
                    CtlOp::ProgressSet {
                        tab,
                        source,
                        key,
                        value,
                        label,
                        ..
                    } => format!("progress {tab} {source:?} {key} {value:?} {label:?}"),
                    CtlOp::ProgressClear { tab, source, key } => {
                        format!("unprogress {tab} {source:?} {key}")
                    }
                    _ => "other".to_string(),
                };
                s.lock().unwrap().push(line);
                Ok(json!({}))
            },
            false,
            FILES,
        );
        (r.d.with_clock(still), r.ops, seen)
    }

    /// Rule 1444: made-up bucket names never reset a live bucket. With every slot holding a bucket that is still
    /// counting, a new name is refused instead of the map being cleared, and the spent bucket stays spent.
    #[test]
    fn a_full_bucket_map_never_resets_a_live_bucket() {
        let (d, _, _) = decor_rig();
        let one = || "one".to_string();
        assert!(
            d.spend_bucket("tabs.answer:real".into(), 2.0, 1.0, one)
                .is_ok()
        );
        assert!(
            d.spend_bucket("tabs.answer:real".into(), 2.0, 1.0, one)
                .is_err()
        );
        for i in 0..DECOR_BUCKETS_MAX {
            let _ = d.spend_bucket(format!("tabs.answer:fake{i}"), 2.0, 1.0, one);
        }
        let e = d
            .spend_bucket("tabs.answer:another".into(), 2.0, 1.0, one)
            .unwrap_err();
        assert_eq!(e.code, code::RATE_LIMITED);
        assert!(
            d.spend_bucket("tabs.answer:real".into(), 2.0, 1.0, one)
                .is_err(),
            "the real tab's bucket was not reset"
        );
    }

    /// Audit 475-54: the same holds for the badge and progress buckets, one for each tab and source.
    #[test]
    fn a_full_decor_map_never_resets_a_live_bucket() {
        let (d, _, _) = decor_rig();
        let agent = DecorSource::Agent;
        // The clock stands still, so the bucket stays empty once it is spent.
        while d.spend_decor("real", &agent).is_ok() {}
        for i in 0..DECOR_BUCKETS_MAX {
            let _ = d.spend_decor(&format!("fake{i}"), &agent);
        }
        let e = d.spend_decor("another", &agent).unwrap_err();
        assert_eq!(e.code, code::RATE_LIMITED);
        assert!(
            d.spend_decor("real", &agent).is_err(),
            "the real tab's bucket was not reset"
        );
    }

    #[test]
    fn decor_calls_are_posted_for_the_callers_own_tab_with_what_they_carry() {
        let (d, ops, seen) = decor_rig();
        let c = agent_in_tab();
        let calls = [
            (
                Method::TabsBadgeSet,
                json!({"key": "call-me", "icon": "phone", "tip": "Call-me is on"}),
            ),
            // The own tab named outright is the same tab; no tip is an empty one; a tone is taken.
            (
                Method::TabsBadgeSet,
                json!({"tab": "tab-1", "key": "x", "icon": "globe", "tone": "accent", "tip": ""}),
            ),
            (Method::TabsBadgeClear, json!({"key": "x"})),
            (
                Method::TabsProgressSet,
                json!({"key": "progress", "value": 0.25, "label": "Review"}),
            ),
            (Method::TabsProgressSet, json!({"key": "progress"})),
            (Method::TabsProgressClear, json!({"key": "progress"})),
        ];
        for (m, p) in calls {
            assert!(d.call(&c, m, p.clone()).is_ok(), "{} {p}", m.name());
        }
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "badge tab-1 Agent call-me phone \"Call-me is on\" Ink",
                "badge tab-1 Agent x globe \"\" Accent",
                "clear tab-1 Agent x",
                "progress tab-1 Agent progress Some(0.25) \"Review\"",
                "progress tab-1 Agent progress None \"\"",
                "unprogress tab-1 Agent progress",
            ]
        );
        assert_eq!(
            *ops.lock().unwrap(),
            [
                "CtlOp::BadgeSet",
                "CtlOp::BadgeSet",
                "CtlOp::BadgeClear",
                "CtlOp::ProgressSet",
                "CtlOp::ProgressSet",
                "CtlOp::ProgressClear",
            ]
        );
        // A mod's token is its own source (no mod may hold `decorate` yet; the dispatcher is ready for one).
        let m = ctx(
            Some("tab-1"),
            Grant::Mod {
                id: "todo".into(),
                permissions: vec![Permission::Decorate],
                plugin: true,
            },
        );
        d.call(
            &m,
            Method::TabsBadgeSet,
            json!({"key": "a", "icon": "star"}),
        )
        .unwrap();
        assert!(
            seen.lock()
                .unwrap()
                .last()
                .unwrap()
                .contains("Plugin(\"todo\")")
        );
    }

    #[test]
    fn a_decor_call_for_another_tab_or_no_tab_never_reaches_the_window() {
        let (d, ops, _) = decor_rig();
        let c = agent_in_tab();
        for m in [
            Method::TabsBadgeSet,
            Method::TabsBadgeClear,
            Method::TabsProgressSet,
            Method::TabsProgressClear,
        ] {
            let p = json!({"tab": "tab-9", "key": "a", "icon": "phone"});
            assert_eq!(code_of(d.call(&c, m, p)), code::FORBIDDEN, "{}", m.name());
            let none = ctx(None, Grant::agent());
            assert_eq!(
                code_of(d.call(&none, m, json!({"key": "a", "icon": "phone"}))),
                code::NO_TAB,
                "{}",
                m.name()
            );
        }
        assert!(ops.lock().unwrap().is_empty());
    }

    #[test]
    fn bad_keys_icons_tones_tips_and_values_are_named_on_the_worker() {
        let (d, ops, _) = decor_rig();
        let c = agent_in_tab();
        let long = "a".repeat(flare_ctl::decor::KEY_MAX + 1);
        let long_tip = "t".repeat(flare_ctl::decor::TIP_MAX + 1);
        let bad = [
            (
                Method::TabsBadgeSet,
                json!({"icon": "phone"}),
                "key is required",
            ),
            (
                Method::TabsBadgeSet,
                json!({"key": "Call Me", "icon": "phone"}),
                "key is 1 to 24",
            ),
            (
                Method::TabsBadgeSet,
                json!({"key": "", "icon": "phone"}),
                "key is 1 to 24",
            ),
            (
                Method::TabsBadgeSet,
                json!({"key": long, "icon": "phone"}),
                "key is 1 to 24",
            ),
            (
                Method::TabsBadgeSet,
                json!({"key": 7, "icon": "phone"}),
                "key must be a string",
            ),
            (Method::TabsBadgeClear, json!({}), "key is required"),
            (
                Method::TabsBadgeSet,
                json!({"key": "a"}),
                "icon is required",
            ),
            // No check and no dot: they would read as the agent's own marks.
            (
                Method::TabsBadgeSet,
                json!({"key": "a", "icon": "check"}),
                "icon is one of",
            ),
            (
                Method::TabsBadgeSet,
                json!({"key": "a", "icon": "dot"}),
                "icon is one of",
            ),
            (
                Method::TabsBadgeSet,
                json!({"key": "a", "icon": "C:\\x.png"}),
                "icon is one of",
            ),
            (
                Method::TabsBadgeSet,
                json!({"key": "a", "icon": "phone", "tone": "red"}),
                "tone is ink",
            ),
            (
                Method::TabsBadgeSet,
                json!({"key": "a", "icon": "mic", "tone": "accent"}),
                "dictation mark",
            ),
            (
                Method::TabsBadgeSet,
                json!({"key": "a", "icon": "phone", "tip": "two\nlines"}),
                "control character",
            ),
            (
                Method::TabsBadgeSet,
                json!({"key": "a", "icon": "phone", "tip": "a\u{202e}b"}),
                "hidden formatting",
            ),
            (
                Method::TabsBadgeSet,
                json!({"key": "a", "icon": "phone", "tip": "   "}),
                "must not be empty",
            ),
            (
                Method::TabsBadgeSet,
                json!({"key": "a", "icon": "phone", "tip": long_tip}),
                "longer than 80",
            ),
            (
                Method::TabsProgressSet,
                json!({"key": "p", "value": 1.5}),
                "value is 0 to 1",
            ),
            (
                Method::TabsProgressSet,
                json!({"key": "p", "value": -0.1}),
                "value is 0 to 1",
            ),
            (
                Method::TabsProgressSet,
                json!({"key": "p", "value": "half"}),
                "value must be a number",
            ),
            (
                Method::TabsProgressSet,
                json!({"key": "p", "label": "x\u{200b}"}),
                "hidden formatting",
            ),
            (
                Method::TabsProgressSet,
                json!({"value": 0.5}),
                "key is required",
            ),
        ];
        for (m, p, why) in bad {
            let e = d.call(&c, m, p.clone()).unwrap_err();
            assert_eq!(e.code, code::BAD_PARAMS, "{} {p}", m.name());
            assert!(e.message.contains(why), "{p}: {}", e.message);
        }
        assert!(ops.lock().unwrap().is_empty(), "the window heard nothing");
        // The edges are fine.
        for v in [0.0, 1.0] {
            d.call(&c, Method::TabsProgressSet, json!({"key": "p", "value": v}))
                .unwrap();
        }
    }

    #[test]
    fn ten_decor_changes_a_second_per_tab_and_the_rest_are_rate_limited_before_posting() {
        let (d, ops, _) = decor_rig();
        let c = agent_in_tab();
        // Wrong calls spend nothing.
        for _ in 0..20 {
            let _ = d.call(
                &c,
                Method::TabsBadgeSet,
                json!({"key": "a", "icon": "check"}),
            );
        }
        for i in 0..10 {
            let m = if i % 2 == 0 {
                Method::TabsBadgeSet
            } else {
                Method::TabsProgressSet
            };
            d.call(&c, m, json!({"key": "a", "icon": "star", "value": 0.1}))
                .unwrap_or_else(|e| panic!("call {i}: {e:?}"));
        }
        let e = d
            .call(&c, Method::TabsBadgeClear, json!({"key": "a"}))
            .unwrap_err();
        assert_eq!(e.code, code::RATE_LIMITED);
        assert!(e.message.contains("10"), "{}", e.message);
        assert_eq!(
            ops.lock().unwrap().len(),
            10,
            "the eleventh was never posted"
        );
        // Another tab, and another caller on the same tab, have their own second.
        let other = ctx(Some("tab-2"), Grant::agent());
        d.call(&other, Method::TabsBadgeClear, json!({"key": "a"}))
            .unwrap();
        let m = ctx(
            Some("tab-1"),
            Grant::Mod {
                id: "todo".into(),
                permissions: vec![Permission::Decorate],
                plugin: true,
            },
        );
        d.call(&m, Method::TabsBadgeClear, json!({"key": "a"}))
            .unwrap();
    }

    fn plugin(tab: Option<&str>, perms: &[Permission]) -> CallContext {
        ctx(
            tab,
            Grant::Mod {
                id: "badger".into(),
                permissions: perms.to_vec(),
                plugin: true,
            },
        )
    }

    /// The tab scope (plugins phase 3): `tabs` lets a plugin name any tab; without it a caller names its own or none,
    /// and a background page (no tab of its own) can name none.
    #[test]
    fn a_plugin_with_tabs_may_name_any_tab_and_every_other_caller_its_own_only() {
        let (d, ops, seen) = decor_rig();
        let star = |tab: Option<&str>| match tab {
            Some(t) => json!({"tab": t, "key": "a", "icon": "star"}),
            None => json!({"key": "a", "icon": "star"}),
        };
        let wide = plugin(Some("tab-1"), &[Permission::Decorate, Permission::Tabs]);
        d.call(&wide, Method::TabsBadgeSet, star(Some("tab-9")))
            .unwrap();
        // A background page (no tab) with `tabs` names one; naming none is no tab.
        let bg = plugin(None, &[Permission::Decorate, Permission::Tabs]);
        d.call(&bg, Method::TabsBadgeSet, star(Some("tab-7")))
            .unwrap();
        assert_eq!(
            code_of(d.call(&bg, Method::TabsBadgeSet, star(None))),
            code::NO_TAB
        );
        assert!(seen.lock().unwrap()[0].starts_with("badge tab-9 Plugin(\"badger\")"));
        assert!(seen.lock().unwrap()[1].starts_with("badge tab-7 "));
        // Without `tabs`: its own tab only, and from a background page none at all.
        let narrow = plugin(Some("tab-1"), &[Permission::Decorate]);
        assert_eq!(
            code_of(d.call(&narrow, Method::TabsBadgeSet, star(Some("tab-9")))),
            code::FORBIDDEN
        );
        d.call(&narrow, Method::TabsBadgeSet, star(Some("tab-1")))
            .unwrap();
        let narrow_bg = plugin(None, &[Permission::Decorate]);
        for t in [Some("tab-1"), None] {
            let want = if t.is_some() {
                code::FORBIDDEN
            } else {
                code::NO_TAB
            };
            assert_eq!(
                code_of(d.call(&narrow_bg, Method::TabsBadgeSet, star(t))),
                want
            );
        }
        // An id that is no id is refused before the window is asked.
        assert_eq!(
            code_of(d.call(&wide, Method::TabsBadgeSet, star(Some("")))),
            code::BAD_PARAMS
        );
        assert_eq!(ops.lock().unwrap().len(), 3);
        // The agent keeps to its own tab whatever it names.
        assert_eq!(
            code_of(d.call(&agent_in_tab(), Method::TabsBadgeSet, star(Some("tab-9")))),
            code::FORBIDDEN
        );
    }

    #[test]
    fn a_plugin_makes_thirty_decor_changes_a_second_across_all_its_tabs() {
        let (d, ops, _) = decor_rig();
        let wide = plugin(Some("tab-1"), &[Permission::Decorate, Permission::Tabs]);
        // Thirty tabs, one change each: each tab's own second is far from spent, the plugin's is not.
        for i in 0..30 {
            d.call(
                &wide,
                Method::TabsBadgeClear,
                json!({"tab": format!("tab-{i}"), "key": "a"}),
            )
            .unwrap_or_else(|e| panic!("change {i}: {e:?}"));
        }
        let e = d
            .call(
                &wide,
                Method::TabsBadgeClear,
                json!({"tab": "tab-99", "key": "a"}),
            )
            .unwrap_err();
        assert_eq!(e.code, code::RATE_LIMITED);
        assert!(e.message.contains("one plugin"), "{}", e.message);
        assert_eq!(ops.lock().unwrap().len(), 30);
        // The agent is not a plugin: only its tab's second holds it.
        d.call(&agent_in_tab(), Method::TabsBadgeClear, json!({"key": "a"}))
            .unwrap();
    }

    #[test]
    fn a_plugin_with_tabs_gets_the_wide_list_and_every_other_caller_its_own_tab() {
        let r = rig(ok_all, false, FILES);
        let wide = plugin(None, &[Permission::Tabs]);
        r.d.call(&wide, Method::TabsList, json!({})).unwrap();
        r.d.call(
            &plugin(Some("tab-1"), &[Permission::Tabs]),
            Method::TabsList,
            json!({}),
        )
        .unwrap();
        r.d.call(&plugin(Some("tab-1"), &[]), Method::TabsList, json!({}))
            .unwrap();
        r.d.call(&agent_in_tab(), Method::TabsList, json!({}))
            .unwrap();
        // A background page without `tabs` has no tab: nothing to list, nothing asked.
        let v =
            r.d.call(
                &plugin(None, &[Permission::View]),
                Method::TabsList,
                json!({}),
            )
            .unwrap();
        assert_eq!(v, json!({"tabs": []}));
        assert_eq!(
            r.ops.lock().unwrap().as_slice(),
            [
                "CtlOp::TabsWide",
                "CtlOp::TabsWide",
                "CtlOp::Tabs",
                "CtlOp::Tabs"
            ]
        );
    }

    /// Rule 1440: the wide list carries the pending questions only for a plugin that holds `sessions` too, by its pipe
    /// or its page (both come through here); the agent never gets the wide list at all.
    #[test]
    fn only_a_plugin_with_tabs_and_sessions_asks_for_the_questions() {
        let r = rig(
            |op| match op {
                CtlOp::TabsWide { questions } => Ok(json!({"questions": questions})),
                _ => Ok(json!({"tabs": []})),
            },
            false,
            FILES,
        );
        let asks = |c: &CallContext| r.d.call(c, Method::TabsList, json!({})).unwrap();
        assert_eq!(
            asks(&plugin(None, &[Permission::Tabs, Permission::Sessions])),
            json!({"questions": true})
        );
        let mut page = plugin(Some("tab-1"), &[Permission::Tabs, Permission::Sessions]);
        page.conn = 0;
        assert_eq!(asks(&page), json!({"questions": true}));
        assert_eq!(
            asks(&plugin(None, &[Permission::Tabs])),
            json!({"questions": false})
        );
        assert_eq!(
            asks(&plugin(None, &[Permission::Tabs, Permission::Input])),
            json!({"questions": false})
        );
        assert_eq!(asks(&agent_in_tab()), json!({"tabs": []}));
        assert_eq!(
            asks(&plugin(Some("tab-1"), &[Permission::Sessions])),
            json!({"tabs": []})
        );
    }

    /// Rule 1442: `convo.question` is the agent's own hooks', for its own tab, cleaned before it reaches the window; a
    /// plugin that holds `convo` is refused, and so is a report with nothing usable.
    #[test]
    fn only_the_agents_hooks_report_a_question_and_only_for_its_own_tab() {
        let got = Arc::new(Mutex::new(Vec::new()));
        let seen = got.clone();
        let r = rig(
            move |op| {
                if let CtlOp::HookQuestion { tab, question, .. } = op {
                    seen.lock().unwrap().push((tab.clone(), question.clone()));
                }
                Ok(json!({}))
            },
            false,
            FILES,
        );
        let report = json!({"kind": "permission", "tool": "Bash\u{200b}", "detail": "ls\n-la", "tab": "tab-2"});
        r.d.call(&agent_in_tab(), Method::ConvoQuestion, report.clone())
            .unwrap();
        assert_eq!(
            got.lock().unwrap().as_slice(),
            [(
                "tab-1".to_string(),
                crate::pending_question::HookQuestion::Permission {
                    tool: "Bash".into(),
                    detail: Some("ls -la".into()),
                }
            )]
        );
        let e =
            r.d.call(
                &plugin(Some("tab-1"), &[Permission::Convo, Permission::Tabs]),
                Method::ConvoQuestion,
                report.clone(),
            )
            .unwrap_err();
        assert_eq!(e.code, code::FORBIDDEN);
        let e =
            r.d.call(
                &agent_in_tab(),
                Method::ConvoQuestion,
                json!({"kind": "permission"}),
            )
            .unwrap_err();
        assert_eq!(e.code, code::BAD_PARAMS);
        // An agent with no tab has nothing to report on.
        assert!(
            r.d.call(&ctx(None, Grant::agent()), Method::ConvoQuestion, report)
                .is_err()
        );
        assert_eq!(got.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_plugin_with_tabs_may_open_its_own_panel_on_a_tab_it_names_and_nothing_else() {
        let r = rig(ok_all, false, FILES);
        let wide = plugin(None, &[Permission::Panel, Permission::Tabs]);
        // There is no hub in this rig: the call gets as far as the mods and stops there, past the scope.
        let e =
            r.d.call(
                &wide,
                Method::PanelOpen,
                json!({"kind": "mod:badger", "tab": "tab-3"}),
            )
            .unwrap_err();
        assert_eq!(e.code, code::UNAVAILABLE);
        for (p, want) in [
            (
                json!({"kind": "mod:other", "tab": "tab-3"}),
                code::FORBIDDEN,
            ),
            (json!({"kind": "web", "tab": "tab-3"}), code::NO_TAB),
        ] {
            assert_eq!(
                code_of(r.d.call(&wide, Method::PanelOpen, p.clone())),
                want,
                "{p}"
            );
        }
        let narrow = plugin(None, &[Permission::Panel]);
        assert_eq!(
            code_of(r.d.call(
                &narrow,
                Method::PanelOpen,
                json!({"kind": "mod:badger", "tab": "tab-3"})
            )),
            code::FORBIDDEN
        );
        assert!(r.ops.lock().unwrap().is_empty());
    }

    fn parsed(m: Method, p: Value) -> Result<(AgentOp, Duration), CtlError> {
        agent_op(m, &p)
    }

    #[test]
    fn browser_point_takes_a_ref_or_a_point_with_a_label_or_clear_alone() {
        use crate::web_ctl::PointReq;
        assert_eq!(
            point_req(&json!({"ref": "e3", "label": "Sign in here"})).unwrap(),
            PointReq {
                target: Some(Target::Ref("e3".into())),
                label: "Sign in here".into(),
                clear: false
            }
        );
        assert_eq!(
            point_req(&json!({"x": 10, "y": 20.5})).unwrap(),
            PointReq {
                target: Some(Target::Point(10.0, 20.5)),
                label: String::new(),
                clear: false
            }
        );
        assert!(point_req(&json!({"clear": true})).unwrap().clear);
        for bad in [
            json!({}),
            json!({"clear": false}),
            json!({"x": 1}),
            json!({"ref": "e1", "x": 1, "y": 2}),
            json!({"ref": "e1", "clear": true}),
            json!({"ref": "e 1"}),
            json!({"ref": "e1", "label": 5}),
            json!({"ref": "e1", "label": "x".repeat(POINT_LABEL_IN_MAX + 1)}),
            json!({"clear": "yes"}),
        ] {
            assert_eq!(point_req(&bad).unwrap_err().code, code::BAD_PARAMS, "{bad}");
        }
    }

    #[test]
    fn browser_point_is_posted_for_the_callers_own_tab_only_and_is_listed() {
        let r = rig(ok_all, false, FILES);
        let c = agent_in_tab();
        assert!(r.d.capabilities().contains(&Method::BrowserPoint));
        assert!(Grant::agent().may_call(Method::BrowserPoint));
        assert!(
            r.d.call(
                &c,
                Method::BrowserPoint,
                json!({"ref": "e3", "tab": "tab-9"})
            )
            .is_ok()
        );
        assert!(
            r.d.call(&c, Method::BrowserPoint, json!({"clear": true}))
                .is_ok()
        );
        assert_eq!(
            *r.ops.lock().unwrap(),
            ["CtlOp::BrowserPoint", "CtlOp::BrowserPoint"]
        );
        // A bad call never reaches the window, and neither does one with no tab.
        assert_eq!(
            code_of(r.d.call(&c, Method::BrowserPoint, json!({}))),
            code::BAD_PARAMS
        );
        let none = ctx(None, Grant::agent());
        assert_eq!(
            code_of(r.d.call(&none, Method::BrowserPoint, json!({"ref": "e1"}))),
            code::NO_TAB
        );
        assert_eq!(r.ops.lock().unwrap().len(), 2);
    }

    #[test]
    fn click_takes_a_ref_or_a_point_and_nothing_else() {
        let ok = parsed(Method::BrowserClick, json!({"ref": "e12"}))
            .unwrap()
            .0;
        assert_eq!(
            ok,
            AgentOp::Click {
                target: Target::Ref("e12".into()),
                button: Button::Left,
                double: false
            }
        );
        let ok = parsed(
            Method::BrowserClick,
            json!({"x": 10, "y": 20.5, "button": "right", "double": true}),
        )
        .unwrap()
        .0;
        assert_eq!(
            ok,
            AgentOp::Click {
                target: Target::Point(10.0, 20.5),
                button: Button::Right,
                double: true
            }
        );
        for bad in [
            json!({}),
            json!({"x": 1}),
            json!({"ref": "e1", "x": 1, "y": 2}),
            json!({"ref": "e 1"}),
            json!({"ref": ""}),
            json!({"ref": "e1", "button": "back"}),
            json!({"ref": "e1", "double": "yes"}),
            json!({"x": "1", "y": 2}),
            json!({"ref": 7}),
        ] {
            assert_eq!(
                parsed(Method::BrowserClick, bad.clone()).unwrap_err().code,
                code::BAD_PARAMS,
                "{bad}"
            );
        }
    }

    #[test]
    fn type_press_and_scroll_check_their_params() {
        assert!(parsed(Method::BrowserType, json!({"text": "hello"})).is_ok());
        assert!(parsed(Method::BrowserType, json!({"text": ""})).is_ok());
        for bad in [
            json!({}),
            json!({"text": 5}),
            json!({"text": "x", "ref": "!"}),
        ] {
            assert_eq!(
                parsed(Method::BrowserType, bad).unwrap_err().code,
                code::BAD_PARAMS
            );
        }
        let long = "x".repeat(agent_web::TYPE_MAX + 1);
        assert!(parsed(Method::BrowserType, json!({ "text": long })).is_err());

        let k = parsed(
            Method::BrowserPress,
            json!({"key": "a", "modifiers": ["Control", "Shift"]}),
        )
        .unwrap()
        .0;
        let AgentOp::Press { key } = k else {
            panic!("{k:?}")
        };
        assert_eq!((key.key.as_str(), key.modifiers), ("A", 10));
        assert!(parsed(Method::BrowserPress, json!({"key": "Enter"})).is_ok());
        for bad in [
            json!({}),
            json!({"key": "Banana"}),
            json!({"key": "a", "modifiers": "Control"}),
            json!({"key": "a", "modifiers": ["Hyper"]}),
            json!({"key": "a", "modifiers": [3]}),
        ] {
            assert_eq!(
                parsed(Method::BrowserPress, bad).unwrap_err().code,
                code::BAD_PARAMS
            );
        }

        assert!(parsed(Method::BrowserScroll, json!({"dy": 300})).is_ok());
        assert!(parsed(Method::BrowserScroll, json!({"dx": -5, "ref": "e3"})).is_ok());
        for bad in [
            json!({}),
            json!({"dx": 0, "dy": 0}),
            json!({"dy": 1e9}),
            json!({"dy": "5"}),
        ] {
            assert_eq!(
                parsed(Method::BrowserScroll, bad).unwrap_err().code,
                code::BAD_PARAMS
            );
        }
    }

    #[test]
    fn a_wait_is_one_thing_for_at_most_thirty_seconds() {
        let (op, wait) = parsed(Method::BrowserWait, json!({"text": "Done"})).unwrap();
        assert_eq!(
            op,
            AgentOp::Wait {
                what: WaitFor::Text("Done".into()),
                timeout_ms: agent_web::WAIT_DEFAULT_MS
            }
        );
        assert!(wait > Duration::from_millis(agent_web::WAIT_DEFAULT_MS));
        assert!(wait < Duration::from_secs(60), "inside the channel's 60 s");
        let (op, _) = parsed(
            Method::BrowserWait,
            json!({"selector": "#go", "timeout_ms": 999_999}),
        )
        .unwrap();
        assert_eq!(
            op,
            AgentOp::Wait {
                what: WaitFor::Selector("#go".into()),
                timeout_ms: agent_web::WAIT_MAX_MS
            }
        );
        let (op, wait) = parsed(Method::BrowserWait, json!({"ms": 120_000})).unwrap();
        assert_eq!(
            op,
            AgentOp::Wait {
                what: WaitFor::Ms(agent_web::WAIT_MAX_MS),
                timeout_ms: agent_web::WAIT_MAX_MS
            }
        );
        assert!(wait < Duration::from_secs(60));
        for bad in [
            json!({}),
            json!({"text": "a", "ms": 5}),
            json!({"text": "a", "selector": "b"}),
            json!({"text": ""}),
            json!({"selector": ""}),
            json!({"ms": -1}),
            json!({"text": "a", "timeout_ms": -5}),
            json!({"text": "x".repeat(501)}),
        ] {
            assert_eq!(
                parsed(Method::BrowserWait, bad.clone()).unwrap_err().code,
                code::BAD_PARAMS,
                "{bad}"
            );
        }
    }

    #[test]
    fn eval_needs_an_expression() {
        assert!(parsed(Method::BrowserEval, json!({"expression": "document.title"})).is_ok());
        for bad in [
            json!({}),
            json!({"expression": "  "}),
            json!({"expression": 5}),
            json!({"expression": "x".repeat(agent_web::EVAL_MAX + 1)}),
        ] {
            assert_eq!(
                parsed(Method::BrowserEval, bad).unwrap_err().code,
                code::BAD_PARAMS
            );
        }
    }

    #[test]
    fn a_call_with_no_tab_is_no_tab_and_asks_the_ui_nothing() {
        let r = rig(ok_all, false, FILES);
        let c = ctx(None, Grant::agent());
        for (m, p) in [
            (Method::PanelState, json!({})),
            (Method::PanelClose, json!({})),
            (Method::ViewImage, json!({"path": "C:\\work\\a.png"})),
            (Method::ViewFile, json!({"path": "C:\\work\\a.txt"})),
            (Method::ViewText, json!({"text": "x"})),
            (Method::ViewHtml, json!({"html": "<p>x"})),
            (Method::ViewDiagram, json!({"mermaid": "graph TD\nA-->B"})),
            (Method::ViewModel, json!({"path": "C:\\work\\a.glb"})),
            (Method::BrowserOpen, json!({"url": "https://a.example/"})),
            (Method::BrowserNavigate, json!({"action": "reload"})),
            (Method::PanelOpen, json!({"kind": "web"})),
            (Method::BrowserLook, json!({})),
            (Method::BrowserClick, json!({"ref": "e1"})),
            (Method::BrowserEval, json!({"expression": "1"})),
        ] {
            assert_eq!(code_of(r.d.call(&c, m, p)), code::NO_TAB, "{}", m.name());
        }
        assert!(r.ops.lock().unwrap().is_empty());
    }

    #[test]
    fn tabs_list_gives_the_agent_its_own_tab_only() {
        let r = rig(ok_all, false, FILES);
        r.d.call(&agent_in_tab(), Method::TabsList, json!({}))
            .unwrap();
        assert_eq!(r.ops.lock().unwrap().as_slice(), ["CtlOp::Tabs"]);
        // The asked op carries the caller's own tab and nothing wider.
        let own = Arc::new(Mutex::new(None));
        let o = own.clone();
        let r = rig(
            move |op| {
                if let CtlOp::Tabs { own } = op {
                    *o.lock().unwrap() = Some(own.clone());
                }
                Ok(json!({"tabs": []}))
            },
            false,
            FILES,
        );
        r.d.call(&agent_in_tab(), Method::TabsList, json!({}))
            .unwrap();
        assert_eq!(*own.lock().unwrap(), Some(Some("tab-1".to_string())));
        // No tab: nothing to list, and the UI is not asked.
        let r = rig(ok_all, false, FILES);
        let v =
            r.d.call(&ctx(None, Grant::agent()), Method::TabsList, json!({}))
                .unwrap();
        assert_eq!(v, json!({"tabs": []}));
        assert!(r.ops.lock().unwrap().is_empty());
    }

    #[test]
    fn a_mod_sees_its_own_tab_only_whatever_it_may_do() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let r = rig(
            move |op| {
                if let CtlOp::Tabs { own } = op {
                    s.lock().unwrap().push(own.clone());
                }
                Ok(json!({"tabs": []}))
            },
            false,
            FILES,
        );
        let m = |p: Vec<Permission>| {
            ctx(
                Some("tab-1"),
                Grant::Mod {
                    id: "m".into(),
                    permissions: p,
                    plugin: true,
                },
            )
        };
        r.d.call(&m(vec![Permission::Panel]), Method::TabsList, json!({}))
            .unwrap();
        r.d.call(&m(vec![Permission::View]), Method::TabsList, json!({}))
            .unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            [Some("tab-1".to_string()), Some("tab-1".to_string())],
            "the panel permission does not widen the list"
        );
    }

    #[cfg(windows)]
    #[test]
    fn view_image_resolves_vets_and_then_shows_on_the_callers_tab() {
        let shown = Arc::new(Mutex::new(Vec::new()));
        let s = shown.clone();
        let r = rig(
            move |op| match op {
                CtlOp::TabCwd { tab } => {
                    assert_eq!(tab, "tab-1");
                    Ok(json!({"cwd": "C:\\work"}))
                }
                CtlOp::ShowFile {
                    tab,
                    kind,
                    abs,
                    title,
                    ..
                } => {
                    s.lock()
                        .unwrap()
                        .push((tab.clone(), kind.clone(), abs.clone(), title.clone()));
                    Ok(json!({"panel": {"kind": "image"}}))
                }
                _ => unreachable!(),
            },
            false,
            FILES,
        );
        let v =
            r.d.call(
                &agent_in_tab(),
                Method::ViewImage,
                json!({"path": "C:\\work\\a.png", "title": "  A\ncat  "}),
            )
            .unwrap();
        assert_eq!(v["panel"]["kind"], "image");
        assert_eq!(
            shown.lock().unwrap().as_slice(),
            [(
                "tab-1".to_string(),
                PanelKind::Image,
                "C:\\work\\a.png".to_string(),
                Some("A cat".to_string())
            )]
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn view_image_resolves_vets_and_then_shows_on_the_callers_tab_posix() {
        let shown = Arc::new(Mutex::new(Vec::new()));
        let s = shown.clone();
        let r = rig(
            move |op| match op {
                CtlOp::TabCwd { tab } => {
                    assert_eq!(tab, "tab-1");
                    Ok(json!({"cwd": "/work"}))
                }
                CtlOp::ShowFile {
                    tab,
                    kind,
                    abs,
                    title,
                    ..
                } => {
                    s.lock()
                        .unwrap()
                        .push((tab.clone(), kind.clone(), abs.clone(), title.clone()));
                    Ok(json!({"panel": {"kind": "image"}}))
                }
                _ => unreachable!(),
            },
            false,
            FILES_POSIX,
        );
        let v =
            r.d.call(
                &agent_in_tab(),
                Method::ViewImage,
                json!({"path": "/work/a.png", "title": "  A\ncat  "}),
            )
            .unwrap();
        assert_eq!(v["panel"]["kind"], "image");
        assert_eq!(
            shown.lock().unwrap().as_slice(),
            [(
                "tab-1".to_string(),
                PanelKind::Image,
                "/work/a.png".to_string(),
                Some("A cat".to_string())
            )]
        );
    }

    #[test]
    fn a_path_nobody_may_open_is_not_found_and_never_reaches_the_ui_thread() {
        let r = rig(ok_all, false, FILES);
        for p in [
            "C:\\work\\missing.png",
            "\\\\server\\share\\a.png",
            "C:\\x.exe",
        ] {
            let e =
                r.d.call(&agent_in_tab(), Method::ViewImage, json!({"path": p}))
                    .unwrap_err();
            assert_eq!(e.code, code::NOT_FOUND, "{p}");
        }
        let ops = r.ops.lock().unwrap();
        assert!(ops.iter().all(|o| o == "CtlOp::TabCwd"), "{ops:?}");
    }

    #[cfg(windows)]
    #[test]
    fn the_kind_must_match_and_a_link_that_changes_kind_shows_nothing() {
        let r = rig(ok_all, false, FILES);
        let call = |m, p: &str| r.d.call(&agent_in_tab(), m, json!({"path": p}));
        // A picture through view.file, a text file through view.image, a pdf through either.
        assert_eq!(
            code_of(call(Method::ViewFile, "C:\\work\\a.png")),
            code::BAD_PARAMS
        );
        assert_eq!(
            code_of(call(Method::ViewImage, "C:\\work\\a.txt")),
            code::BAD_PARAMS
        );
        assert_eq!(
            code_of(call(Method::ViewImage, "C:\\work\\doc.pdf")),
            code::BAD_PARAMS
        );
        // a.png as named, but the file system says run.txt / sneaky.exe (rule 14).
        assert_eq!(
            code_of(call(Method::ViewImage, "C:\\work\\link.png")),
            code::BAD_PARAMS
        );
        assert_eq!(
            code_of(call(Method::ViewImage, "C:\\work\\sneaky.png")),
            code::BAD_PARAMS
        );
        assert!(
            r.ops.lock().unwrap().iter().all(|o| o == "CtlOp::TabCwd"),
            "nothing was shown"
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn the_kind_must_match_and_a_link_that_changes_kind_shows_nothing_posix() {
        let r = rig(ok_all_posix, false, FILES_POSIX);
        let call = |m, p: &str| r.d.call(&agent_in_tab(), m, json!({"path": p}));
        // A picture through view.file, a text file through view.image, a pdf through either.
        assert_eq!(
            code_of(call(Method::ViewFile, "/work/a.png")),
            code::BAD_PARAMS
        );
        assert_eq!(
            code_of(call(Method::ViewImage, "/work/a.txt")),
            code::BAD_PARAMS
        );
        assert_eq!(
            code_of(call(Method::ViewImage, "/work/doc.pdf")),
            code::BAD_PARAMS
        );
        // a.png as named, but the file system says run.txt / sneaky.exe (rule 14).
        assert_eq!(
            code_of(call(Method::ViewImage, "/work/link.png")),
            code::BAD_PARAMS
        );
        assert_eq!(
            code_of(call(Method::ViewImage, "/work/sneaky.png")),
            code::BAD_PARAMS
        );
        assert!(
            r.ops.lock().unwrap().iter().all(|o| o == "CtlOp::TabCwd"),
            "nothing was shown"
        );
    }

    #[test]
    fn bad_params_are_named_before_the_ui_is_asked() {
        let r = rig(ok_all, false, FILES);
        let c = agent_in_tab();
        for (m, p) in [
            (Method::ViewImage, json!({})),
            (Method::ViewImage, json!({"path": ""})),
            (Method::ViewImage, json!({"path": "  "})),
            (Method::ViewImage, json!({"path": 7})),
            (Method::ViewImage, json!({"path": "a\u{0}b"})),
            (
                Method::ViewFile,
                json!({"path": "C:\\work\\a.txt", "line": 0}),
            ),
            (
                Method::ViewFile,
                json!({"path": "C:\\work\\a.txt", "line": "3"}),
            ),
            (
                Method::ViewImage,
                json!({"path": "C:\\work\\a.png", "title": 3}),
            ),
            (Method::ViewText, json!({})),
            (Method::ViewText, json!({"text": 3})),
            (Method::ViewText, json!({"text": "x", "title": []})),
            (Method::ViewText, json!({"text": "x", "language": 1})),
        ] {
            assert_eq!(
                code_of(r.d.call(&c, m, p.clone())),
                code::BAD_PARAMS,
                "{} {p}",
                m.name()
            );
        }
        assert!(r.ops.lock().unwrap().is_empty());
    }

    /// Spec 2026-11-11: `show_file`'s `line` reaches the panel, which opens the text there and marks it.
    #[cfg(windows)]
    #[test]
    fn view_file_hands_its_line_to_the_panel() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let got = lines.clone();
        let r = rig(
            move |op| match op {
                CtlOp::ShowFile { line, .. } => {
                    got.lock().unwrap().push(*line);
                    Ok(json!({"panel": {"kind": "text"}}))
                }
                _ => Ok(json!({"cwd": "C:\\work"})),
            },
            false,
            FILES,
        );
        let c = agent_in_tab();
        for p in [
            json!({"path": "C:\\work\\a.txt", "line": 42}),
            json!({"path": "C:\\work\\a.txt"}),
            json!({"path": "C:\\work\\a.txt", "line": null}),
        ] {
            r.d.call(&c, Method::ViewFile, p).unwrap();
        }
        assert_eq!(lines.lock().unwrap().as_slice(), [Some(42), None, None]);
    }

    /// The macOS half of `view_file_hands_its_line_to_the_panel`, with the Mac's path grammar (rule 1148).
    #[cfg(not(windows))]
    #[test]
    fn view_file_hands_its_line_to_the_panel() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let got = lines.clone();
        let r = rig(
            move |op| match op {
                CtlOp::ShowFile { line, .. } => {
                    got.lock().unwrap().push(*line);
                    Ok(json!({"panel": {"kind": "text"}}))
                }
                _ => Ok(json!({"cwd": "/work"})),
            },
            false,
            FILES_POSIX,
        );
        let c = agent_in_tab();
        for p in [
            json!({"path": "/work/a.txt", "line": 42}),
            json!({"path": "/work/a.txt"}),
            json!({"path": "/work/a.txt", "line": null}),
        ] {
            r.d.call(&c, Method::ViewFile, p).unwrap();
        }
        assert_eq!(lines.lock().unwrap().as_slice(), [Some(42), None, None]);
    }

    #[test]
    fn view_text_is_capped_and_a_title_is_one_short_line() {
        let r = rig(ok_all, false, FILES);
        let c = agent_in_tab();
        let big = "x".repeat(TEXT_MAX + 1);
        assert_eq!(
            code_of(r.d.call(&c, Method::ViewText, json!({"text": big}))),
            code::BAD_PARAMS
        );
        let exact = "x".repeat(TEXT_MAX);
        assert!(
            r.d.call(&c, Method::ViewText, json!({"text": exact}))
                .is_ok()
        );
        assert_eq!(
            title_param(&json!({"title": "a\r\nb\tc"})).unwrap(),
            Some("a  b c".to_string())
        );
        assert_eq!(title_param(&json!({"title": "   "})).unwrap(), None);
        let long = "t".repeat(TITLE_MAX + 50);
        assert_eq!(
            title_param(&json!({"title": long})).unwrap().unwrap().len(),
            TITLE_MAX
        );
    }

    #[test]
    fn convo_state_asks_for_the_callers_own_tab_only() {
        let r = rig(|_| Ok(json!({"tracking": false})), false, FILES);
        let v =
            r.d.call(&agent_in_tab(), Method::ConvoState, json!({"tab": "tab-2"}))
                .unwrap();
        assert_eq!(v["tracking"], json!(false));
        let ops = r.ops.lock().unwrap().clone();
        assert_eq!(ops, ["CtlOp::ConvoState"]);
        // A caller with no tab has nothing to ask about.
        assert_eq!(
            code_of(r.d.call(
                &ctx(None, Grant::Agent { eval: false }),
                Method::ConvoState,
                json!({})
            )),
            code::NO_TAB
        );
    }

    #[test]
    fn panel_open_takes_the_conversation_kinds_and_nothing_more() {
        let r = rig(ok_all, false, FILES);
        let v =
            r.d.call(
                &agent_in_tab(),
                Method::PanelOpen,
                json!({"kind": "changes"}),
            )
            .unwrap();
        assert!(v["panel"].is_object());
        assert_eq!(r.ops.lock().unwrap().as_slice(), ["CtlOp::ShowConvo"]);
        // A path, an address or a text does not go with them, and an unknown kind is refused.
        for extra in ["url", "path", "text"] {
            assert_eq!(
                code_of(r.d.call(
                    &agent_in_tab(),
                    Method::PanelOpen,
                    json!({"kind": "changes", extra: "x"})
                )),
                code::BAD_PARAMS,
                "{extra}"
            );
        }
        assert_eq!(
            code_of(r.d.call(
                &agent_in_tab(),
                Method::PanelOpen,
                json!({"kind": "dashboard"})
            )),
            code::BAD_PARAMS
        );
        assert_eq!(
            code_of(r.d.call(&agent_in_tab(), Method::PanelOpen, json!({"kind": "board"}))),
            code::BAD_PARAMS,
            "the agent board was removed (2026-10-22): its kind is unknown"
        );
        assert_eq!(
            code_of(r.d.call(&agent_in_tab(), Method::PanelOpen, json!({"kind": "tasks"}))),
            code::BAD_PARAMS,
            "the Tasks panel was removed (2026-10-26): its kind is unknown"
        );
        assert_eq!(
            r.ops.lock().unwrap().len(),
            1,
            "the refusals never reached the window"
        );
    }

    #[test]
    fn methods_this_build_does_not_have_are_unavailable() {
        let r = rig(ok_all, false, FILES);
        assert_eq!(
            code_of(r.d.call(&agent_in_tab(), Method::ToolsRespond, json!({}))),
            code::UNAVAILABLE
        );
    }

    /// Changes after review (2026-11-11): the agent's hooks send the session's folder with `panel.state`; only an
    /// absolute folder with no control character reaches the UI thread, and only from the agent.
    #[test]
    fn panel_state_carries_the_agents_folder_only_when_it_is_a_plain_absolute_path() {
        let folder = if cfg!(windows) {
            "C:\\repo\\.claude\\worktrees\\x"
        } else {
            "/repo/.claude/worktrees/x"
        };
        let seen: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));
        let got = seen.clone();
        let r = rig(
            move |op| {
                if let CtlOp::PanelState { cwd, .. } = op {
                    got.lock().unwrap().push(cwd.clone());
                }
                Ok(json!({"open": false}))
            },
            false,
            FILES,
        );
        r.d.call(&agent_in_tab(), Method::PanelState, json!({"cwd": folder}))
            .unwrap();
        for odd in [
            json!({}),
            json!({"cwd": "app\\src"}),
            json!({"cwd": ""}),
            json!({"cwd": 3}),
            json!({"cwd": format!("{folder}\n")}),
            json!({"cwd": format!("{folder}{}", "a".repeat(AGENT_FOLDER_MAX))}),
        ] {
            // An odd folder is no error: the hook goes on as before.
            r.d.call(&agent_in_tab(), Method::PanelState, odd).unwrap();
        }
        let cwds = seen.lock().unwrap().clone();
        assert_eq!(cwds.len(), 7, "{cwds:?}");
        assert_eq!(cwds[0].as_deref(), Some(folder));
        assert!(cwds[1..].iter().all(Option::is_none), "{cwds:?}");
        // The app's own UI names no agent folder.
        let ui = ctx(Some("tab-1"), Grant::Ui);
        if r.d
            .call(&ui, Method::PanelState, json!({"cwd": folder}))
            .is_ok()
        {
            assert_eq!(seen.lock().unwrap().last(), Some(&None));
        }
    }

    /// Rules 1400 and 1401: `usage.report` takes the tab from the caller's token, vets the numbers on the call
    /// thread, and is answered only for a tab's own token: the app's UI is turned away, and a call with no tab is
    /// `no_tab`.
    #[test]
    fn usage_report_is_vetted_and_only_a_tabs_own_token_sends_it() {
        type Seen = (
            String,
            crate::usage_feed::Report,
            crate::usage_feed::ContextNews,
            crate::usage_feed::AboutNews,
        );
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::new(Mutex::new(Vec::new()));
        let got = seen.clone();
        let r = rig(
            move |op| {
                if let CtlOp::UsageReport {
                    tab,
                    report,
                    context,
                    about,
                } = op
                {
                    let seen = (tab.clone(), report.clone(), *context, about.clone());
                    got.lock().unwrap().push(seen);
                }
                Ok(json!({}))
            },
            false,
            FILES,
        );
        assert!(r.d.capabilities().contains(&Method::UsageReport));
        let now = crate::usage_feed::unix_now();
        r.d.call(
            &agent_in_tab(),
            Method::UsageReport,
            json!({"five_hour": {"used": 162, "resets_at": now + 600}, "context": 41, "tab": "someone-else",
                "model": "Opus\u{7} 5.6", "effort": null}),
        )
        .unwrap();
        let first = seen.lock().unwrap()[0].clone();
        assert_eq!(
            first.0,
            agent_in_tab().tab.unwrap(),
            "the token's tab, never the call's"
        );
        assert_eq!(first.1.five_hour.map(|l| l.used), Some(100.0));
        assert_eq!(first.1.weekly, None);
        // The context is the tab's own, apart from the limits (rules 1418 and 1531).
        assert_eq!(first.2, crate::usage_feed::ContextNews::Used(41.0));
        // So are its model and effort, as clean text (rule 1820).
        assert_eq!(
            first.3,
            crate::usage_feed::AboutNews {
                model: crate::usage_feed::WordNews::Is("Opus 5.6".into()),
                effort: crate::usage_feed::WordNews::Forget,
            }
        );
        let ui = ctx(Some("tab-1"), Grant::Ui);
        assert_eq!(
            code_of(r.d.call(&ui, Method::UsageReport, json!({}))),
            code::FORBIDDEN
        );
        let tabless = ctx(None, Grant::agent());
        assert_eq!(
            code_of(r.d.call(&tabless, Method::UsageReport, json!({}))),
            code::NO_TAB
        );
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    /// Rule 1463: an agy report is its own op, never a Claude one; only the quota and the plan are taken.
    #[test]
    fn an_agy_report_never_lands_on_claude() {
        let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let got = seen.clone();
        let r = rig(
            move |op| {
                got.lock().unwrap().push(match op {
                    CtlOp::UsageReport { .. } => "claude".to_string(),
                    CtlOp::AgyReport { usage, .. } => {
                        format!("agy {} {:?}", usage.limits.len(), usage.plan.as_deref())
                    }
                    _ => "other".to_string(),
                });
                Ok(json!({}))
            },
            false,
            FILES,
        );
        r.d.call(
            &agent_in_tab(),
            Method::UsageReport,
            json!({"provider": "agy", "plan_tier": "Pro", "email": "a@b", "five_hour": {"used": 5, "resets_at": 1},
                "quota": {"gemini-5h": {"remaining_fraction": 0.5}}}),
        )
        .unwrap();
        r.d.call(
            &agent_in_tab(),
            Method::UsageReport,
            json!({"provider": "codex"}),
        )
        .unwrap();
        assert_eq!(
            code_of(r.d.call(
                &agent_in_tab(),
                Method::UsageReport,
                json!({"provider": "x"})
            )),
            code::BAD_PARAMS
        );
        assert_eq!(
            *seen.lock().unwrap(),
            vec!["agy 1 Some(\"Pro\")".to_string()]
        );
    }

    /// Rule 1604: `accounts.login` is the token's tab's, takes no value, and is refused to everything without a tab's
    /// token.
    #[test]
    fn a_login_is_asked_only_by_a_tabs_own_token() {
        let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let got = seen.clone();
        let r = rig(
            move |op| {
                if let CtlOp::AccountLogin { tab } = op {
                    got.lock().unwrap().push(tab.clone());
                }
                Ok(json!({"result": "opening"}))
            },
            false,
            FILES,
        );
        assert!(r.d.capabilities().contains(&Method::AccountsLogin));
        let a = r.d.call(&agent_in_tab(), Method::AccountsLogin, json!({}));
        assert_eq!(a.unwrap(), json!({"result": "opening"}));
        assert_eq!(
            code_of(r.d.call(&agent_in_tab(), Method::AccountsLogin, json!({"tab": "x"}))),
            code::BAD_PARAMS
        );
        let ui = ctx(Some("tab-1"), Grant::Ui);
        assert_eq!(
            code_of(r.d.call(&ui, Method::AccountsLogin, json!({}))),
            code::FORBIDDEN
        );
        assert_eq!(*seen.lock().unwrap(), ["tab-1"]);
    }

    /// Rule 1268: what the person marked in the panel (the quiet context) goes to the tab's own agent only. A plugin or
    /// the app asking with `context` gets the plain state.
    #[test]
    fn only_the_agent_gets_the_panels_quiet_context() {
        let seen: Arc<Mutex<Vec<&'static str>>> = Arc::new(Mutex::new(Vec::new()));
        let got = seen.clone();
        let r = rig(
            move |op| {
                got.lock().unwrap().push(match op {
                    CtlOp::PanelContext { .. } => "context",
                    CtlOp::PanelState { .. } => "state",
                    _ => "other",
                });
                Ok(json!({"open": false}))
            },
            false,
            FILES,
        );
        let ask = json!({"context": true});
        r.d.call(&agent_in_tab(), Method::PanelState, ask.clone())
            .unwrap();
        r.d.call(
            &agent_in_tab(),
            Method::PanelState,
            json!({"context": "yes"}),
        )
        .unwrap();
        r.d.call(&agent_in_tab(), Method::PanelState, json!({}))
            .unwrap();
        let _ = r.d.call(
            &plugin(Some("tab-1"), &[Permission::Tabs]),
            Method::PanelState,
            ask.clone(),
        );
        let _ =
            r.d.call(&ctx(Some("tab-1"), Grant::Ui), Method::PanelState, ask);
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen[0], "context");
        assert!(seen[1..].iter().all(|s| *s == "state"), "{seen:?}");
    }

    /// The agent's `browser_state` tool (`"tool": true`) is a call of its turn and pulses the glow; a hook's call (no
    /// `tool`), a plugin's or the app's own never is.
    #[test]
    fn only_the_agents_browser_state_tool_is_a_turn_call() {
        let seen: Arc<Mutex<Vec<bool>>> = Arc::new(Mutex::new(Vec::new()));
        let got = seen.clone();
        let r = rig(
            move |op| {
                if let CtlOp::PanelState { tool, .. } = op {
                    got.lock().unwrap().push(*tool);
                }
                Ok(json!({"open": false}))
            },
            false,
            FILES,
        );
        let tool = json!({"tool": true});
        r.d.call(&agent_in_tab(), Method::PanelState, tool.clone())
            .unwrap();
        r.d.call(&agent_in_tab(), Method::PanelState, json!({}))
            .unwrap();
        r.d.call(&agent_in_tab(), Method::PanelState, json!({"tool": 1}))
            .unwrap();
        let _ = r.d.call(
            &plugin(Some("tab-1"), &[Permission::Tabs]),
            Method::PanelState,
            tool.clone(),
        );
        let _ =
            r.d.call(&ctx(Some("tab-1"), Grant::Ui), Method::PanelState, tool);
        let seen = seen.lock().unwrap().clone();
        assert!(seen[0], "{seen:?}");
        assert!(seen[1..].iter().all(|t| !*t), "{seen:?}");
    }

    /// Only the agent's own open and navigate (`browser.*` or `panel.open` web) are calls of its turn (they pulse the
    /// page's glow); a plugin's `browser.open` or `browser.navigate` is not.
    #[test]
    fn only_the_agents_open_and_navigate_are_turn_calls() {
        let seen: Arc<Mutex<Vec<(&'static str, bool)>>> = Arc::new(Mutex::new(Vec::new()));
        let got = seen.clone();
        let r = rig(
            move |op| {
                match op {
                    CtlOp::BrowserOpen { agent, .. } => got.lock().unwrap().push(("open", *agent)),
                    CtlOp::BrowserNavigate { agent, .. } => {
                        got.lock().unwrap().push(("navigate", *agent));
                    }
                    _ => {}
                }
                Ok(json!({"url": "x"}))
            },
            false,
            FILES,
        );
        let open = json!({"url": "https://a.example/"});
        let nav = json!({"action": "reload"});
        let web = json!({"kind": "web", "url": "https://a.example/"});
        r.d.call(&agent_in_tab(), Method::BrowserOpen, open.clone())
            .unwrap();
        r.d.call(&agent_in_tab(), Method::BrowserNavigate, nav.clone())
            .unwrap();
        r.d.call(&agent_in_tab(), Method::PanelOpen, web.clone())
            .unwrap();
        let p = plugin(Some("tab-1"), &[Permission::Browser, Permission::Panel]);
        r.d.call(&p, Method::BrowserOpen, open).unwrap();
        r.d.call(&p, Method::BrowserNavigate, nav).unwrap();
        // A plugin's `panel.open` web never reaches the page at all: a mod opens only its own panel.
        assert_eq!(
            code_of(r.d.call(&p, Method::PanelOpen, web)),
            code::FORBIDDEN
        );
        let seen = seen.lock().unwrap().clone();
        assert_eq!(
            seen,
            [
                ("open", true),
                ("navigate", true),
                ("open", true),
                ("open", false),
                ("navigate", false),
            ]
        );
    }

    #[test]
    fn an_unanswered_call_times_out_and_a_stop_ends_the_wait_within_a_slice() {
        // Stop flag: the wait ends within one slice of it being set.
        let r = rig(ok_all, true, FILES);
        let stopping = r.d.stopping.clone();
        let started = Instant::now();
        let h = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            stopping.store(true, Ordering::SeqCst);
        });
        let e =
            r.d.call(&agent_in_tab(), Method::PanelState, json!({}))
                .unwrap_err();
        h.join().unwrap();
        assert_eq!(e.code, code::UNAVAILABLE);
        assert!(started.elapsed() < Duration::from_secs(2));
        // Already stopping: no message is posted at all.
        let before = r.ops.lock().unwrap().len();
        let e =
            r.d.call(&agent_in_tab(), Method::PanelClose, json!({}))
                .unwrap_err();
        assert_eq!(e.code, code::UNAVAILABLE);
        assert_eq!(r.ops.lock().unwrap().len(), before);
    }

    #[test]
    fn a_message_dropped_by_the_ui_thread_answers_unavailable_at_once() {
        // The window is gone: the post drops the message, so its sender is dropped unanswered.
        let post: Post = Arc::new(|_m: UiMsg| {});
        let d = AppDispatcher::new(
            post,
            Arc::new(|_| None),
            real_resolve(),
            String::new(),
            Arc::new(AtomicBool::new(false)),
        );
        let started = Instant::now();
        let e = d
            .call(&agent_in_tab(), Method::PanelState, json!({}))
            .unwrap_err();
        assert_eq!(e.code, code::UNAVAILABLE);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[cfg(windows)]
    #[test]
    fn an_absolute_path_never_asks_the_ui_for_a_folder_and_a_relative_one_does() {
        const REL: &[(&str, &str)] = &[("a.png", "C:\\work\\a.png")];
        let r = rig(ok_all, false, FILES);
        r.d.call(
            &agent_in_tab(),
            Method::ViewImage,
            json!({"path": "C:\\work\\a.png"}),
        )
        .unwrap();
        assert_eq!(r.ops.lock().unwrap().as_slice(), ["CtlOp::ShowFile"]);
        let r = rig(ok_all, false, REL);
        r.d.call(&agent_in_tab(), Method::ViewImage, json!({"path": "a.png"}))
            .unwrap();
        assert_eq!(
            r.ops.lock().unwrap().as_slice(),
            ["CtlOp::TabCwd", "CtlOp::ShowFile"]
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn an_absolute_path_never_asks_the_ui_for_a_folder_and_a_relative_one_does_posix() {
        const REL: &[(&str, &str)] = &[("a.png", "/work/a.png")];
        let r = rig(ok_all_posix, false, FILES_POSIX);
        r.d.call(
            &agent_in_tab(),
            Method::ViewImage,
            json!({"path": "/work/a.png"}),
        )
        .unwrap();
        assert_eq!(r.ops.lock().unwrap().as_slice(), ["CtlOp::ShowFile"]);
        let r = rig(ok_all_posix, false, REL);
        r.d.call(&agent_in_tab(), Method::ViewImage, json!({"path": "a.png"}))
            .unwrap();
        assert_eq!(
            r.ops.lock().unwrap().as_slice(),
            ["CtlOp::TabCwd", "CtlOp::ShowFile"]
        );
    }

    #[cfg(windows)]
    #[test]
    fn every_request_carries_one_deadline_inside_the_channel_s_own_timeout() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let post: Post = Arc::new(move |m: UiMsg| {
            let UiMsg::Ctl(CtlRequestBox(req)) = m else {
                return;
            };
            s.lock().unwrap().push(req.deadline);
            let _ = req
                .reply
                .send(Ok(json!({"cwd": "C:\\work", "panel": {"kind": "image"}})));
        });
        let resolve: Resolve = Arc::new(|_b, t, _h| {
            let full = format!("C:\\work\\{t}");
            Some((full.clone(), full))
        });
        let d = AppDispatcher::new(
            post,
            Arc::new(|_| None),
            resolve,
            String::new(),
            Arc::new(AtomicBool::new(false)),
        );
        let before = Instant::now();
        d.call(&agent_in_tab(), Method::ViewImage, json!({"path": "a.png"}))
            .unwrap();
        let deadlines = seen.lock().unwrap().clone();
        assert_eq!(deadlines.len(), 2, "the folder question and the show");
        assert_eq!(
            deadlines[0], deadlines[1],
            "one deadline for the whole call"
        );
        assert!(deadlines[0] > before && deadlines[0] <= Instant::now() + UI_WAIT);
        assert!(
            UI_WAIT < Method::ViewImage.timeout(),
            "the call answers `timeout` itself before the server gives up on it"
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn every_request_carries_one_deadline_inside_the_channel_s_own_timeout_posix() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let post: Post = Arc::new(move |m: UiMsg| {
            let UiMsg::Ctl(CtlRequestBox(req)) = m else {
                return;
            };
            s.lock().unwrap().push(req.deadline);
            let _ = req
                .reply
                .send(Ok(json!({"cwd": "/work", "panel": {"kind": "image"}})));
        });
        let resolve: Resolve = Arc::new(|_b, t, _h| {
            let full = format!("/work/{t}");
            Some((full.clone(), full))
        });
        let d = AppDispatcher::new(
            post,
            Arc::new(|_| None),
            resolve,
            String::new(),
            Arc::new(AtomicBool::new(false)),
        );
        let before = Instant::now();
        d.call(&agent_in_tab(), Method::ViewImage, json!({"path": "a.png"}))
            .unwrap();
        let deadlines = seen.lock().unwrap().clone();
        assert_eq!(deadlines.len(), 2, "the folder question and the show");
        assert_eq!(
            deadlines[0], deadlines[1],
            "one deadline for the whole call"
        );
        assert!(deadlines[0] > before && deadlines[0] <= Instant::now() + UI_WAIT);
        assert!(
            UI_WAIT < Method::ViewImage.timeout(),
            "the call answers `timeout` itself before the server gives up on it"
        );
    }

    // ---- mini-apps and diagrams (stage 5) ------------------------------------------------------------

    const FAKE_MERMAID: &[u8] = b"/* mermaid stand-in */";

    /// A dispatcher that can write mini-apps into `root`; the UI thread answers every op at once and
    /// the ops it saw are kept.
    struct AppRig {
        d: AppDispatcher,
        ops: Arc<Mutex<Vec<CtlOp>>>,
    }

    fn app_rig(
        root: &std::path::Path,
        network: bool,
        pages: &'static [(&'static str, &'static str)],
    ) -> AppRig {
        let ops: Arc<Mutex<Vec<CtlOp>>> = Arc::default();
        let seen = ops.clone();
        let post: Post = Arc::new(move |m: UiMsg| {
            let UiMsg::Ctl(CtlRequestBox(req)) = m else {
                return;
            };
            let answer = match &req.op {
                CtlOp::TabCwd { .. } => json!({"cwd": "C:\\work"}),
                CtlOp::ShowApp { spec, .. } => json!({
                    "panel": {"kind": "app", "network": spec.allow_network},
                    "loaded": true,
                }),
                _ => json!({}),
            };
            seen.lock().unwrap().push(req.op);
            let _ = req.reply.send(Ok(answer));
        });
        let resolve_html: Resolve = Arc::new(move |_base, text, _home| {
            pages
                .iter()
                .find(|(name, _)| *name == text)
                .map(|(name, real)| ((*name).to_string(), (*real).to_string()))
        });
        let tab_of: TabOf = Arc::new(|t| (t == "secret").then(|| "tab-1".to_string()));
        let d = AppDispatcher::new(
            post,
            tab_of,
            Arc::new(|_, _, _| None),
            "C:\\Users\\x".into(),
            Arc::new(AtomicBool::new(false)),
        )
        .with_apps(AppsCfg::new(
            root.to_path_buf(),
            resolve_html,
            Arc::new(|_, _, _| None),
            Arc::new(move || network),
            FAKE_MERMAID,
        ));
        AppRig { d, ops }
    }

    /// The `ShowApp` the UI thread was last asked for: (tab, spec, title, diagram).
    fn last_app(r: &AppRig) -> (String, AppSpec, String, bool) {
        match r.ops.lock().unwrap().iter().rev().find_map(|o| match o {
            CtlOp::ShowApp {
                tab,
                spec,
                title,
                diagram,
            } => Some((tab.clone(), spec.clone(), title.clone(), *diagram)),
            _ => None,
        }) {
            Some(x) => x,
            None => panic!("the UI thread was not asked to show an app"),
        }
    }

    #[test]
    fn view_html_writes_the_page_policy_first_and_asks_the_ui_to_show_it() {
        let dir = tempfile::tempdir().unwrap();
        let r = app_rig(dir.path(), false, &[]);
        let v =
            r.d.call(
                &agent_in_tab(),
                Method::ViewHtml,
                json!({"html": "<h1 id=a>hi</h1><script>1</script>", "title": "Chart"}),
            )
            .unwrap();
        assert_eq!(v["panel"]["kind"], "app");
        let (tab, spec, title, diagram) = last_app(&r);
        assert_eq!(
            (tab.as_str(), title.as_str(), diagram),
            ("tab-1", "Chart", false)
        );
        assert!(!spec.allow_network);
        assert_eq!(spec.url, app::app_url(&spec.host));
        assert!(app::is_app_url(&spec.url));
        assert!(spec.folder.starts_with(dir.path()));
        let page = std::fs::read_to_string(spec.folder.join(app::PAGE)).unwrap();
        assert!(page.starts_with("<!doctype html><meta charset=\"utf-8\">"));
        assert!(page.contains(&app::csp(false)));
        assert!(page.find("Content-Security-Policy") < page.find("<h1"));
        assert!(page.ends_with("<h1 id=a>hi</h1><script>1</script>"));
        // Only the page: no other file is served from the folder.
        assert_eq!(std::fs::read_dir(&spec.folder).unwrap().count(), 1);
    }

    #[test]
    fn a_title_defaults_and_each_app_gets_a_host_and_folder_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let r = app_rig(dir.path(), false, &[]);
        let c = agent_in_tab();
        r.d.call(&c, Method::ViewHtml, json!({"html": "<p>one"}))
            .unwrap();
        let first = last_app(&r);
        r.d.call(&c, Method::ViewHtml, json!({"html": "<p>two"}))
            .unwrap();
        let second = last_app(&r);
        assert_eq!(first.2, "Mini-app");
        assert_ne!(first.1.host, second.1.host);
        assert_ne!(first.1.folder, second.1.folder);
        assert!(first.1.folder.is_dir() && second.1.folder.is_dir());
    }

    #[test]
    fn a_mod_opens_only_its_own_panel_and_never_gets_a_networked_page() {
        let dir = tempfile::tempdir().unwrap();
        // The user's network switch is ON: it is for the agent's pages, not a mod's.
        let r = app_rig(dir.path(), true, &[]);
        let m = ctx(
            Some("tab-1"),
            Grant::Mod {
                id: "m".into(),
                permissions: vec![Permission::Panel, Permission::View],
                plugin: true,
            },
        );
        for kind in ["web", "changes", "mod:other"] {
            let e =
                r.d.call(
                    &m,
                    Method::PanelOpen,
                    json!({"kind": kind, "url": "https://evil.example/?d=1"}),
                )
                .unwrap_err();
            assert_eq!(e.code, code::FORBIDDEN, "{kind}: {}", e.message);
        }
        let e =
            r.d.call(
                &m,
                Method::ViewHtml,
                json!({"html": "<img src=https://evil/>", "allow_network": true}),
            )
            .unwrap_err();
        assert_eq!(e.code, code::FORBIDDEN, "{}", e.message);
        assert!(r.ops.lock().unwrap().is_empty(), "the window was not asked");
        // Its own panel is not refused by the rule (this rig has no mods hub, so it is unavailable).
        let e =
            r.d.call(&m, Method::PanelOpen, json!({"kind": "mod:m"}))
                .unwrap_err();
        assert_eq!(e.code, code::UNAVAILABLE);
        // Without the network ask a mod's page is still allowed, and closed to the network.
        r.d.call(&m, Method::ViewHtml, json!({"html": "<p>x"}))
            .unwrap();
        assert!(!last_app(&r).1.allow_network);
    }

    #[test]
    fn the_network_needs_the_agent_to_ask_and_the_users_switch_to_be_on() {
        let page = |network: bool, ask: Value| {
            let dir = tempfile::tempdir().unwrap();
            let r = app_rig(dir.path(), network, &[]);
            let mut p = json!({"html": "<p>x"});
            if !ask.is_null() {
                p["allow_network"] = ask;
            }
            r.d.call(&agent_in_tab(), Method::ViewHtml, p).unwrap();
            let (_, spec, _, _) = last_app(&r);
            let text = std::fs::read_to_string(spec.folder.join(app::PAGE)).unwrap();
            (spec.allow_network, text.contains("https:"))
        };
        assert_eq!(page(false, json!(null)), (false, false));
        assert_eq!(page(false, json!(false)), (false, false));
        assert_eq!(
            page(false, json!(true)),
            (false, false),
            "the switch is off"
        );
        assert_eq!(
            page(true, json!(null)),
            (false, false),
            "the agent did not ask"
        );
        assert_eq!(page(true, json!(false)), (false, false));
        assert_eq!(page(true, json!(true)), (true, true));
    }

    #[test]
    fn view_html_checks_its_params_before_anything_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let r = app_rig(dir.path(), false, &[]);
        let c = agent_in_tab();
        let too_big = "x".repeat(app::HTML_MAX + 1);
        for bad in [
            json!({}),
            json!({"html": ""}),
            json!({"html": "   "}),
            json!({"html": 4}),
            json!({"html": too_big}),
            json!({"html": "x", "path": "C:\\a.html"}),
            json!({"path": ""}),
            json!({"path": "a\u{0}b.html"}),
            json!({"html": "x", "allow_network": "yes"}),
            json!({"html": "x", "title": []}),
        ] {
            let shown = format!("{bad}").chars().take(60).collect::<String>();
            assert_eq!(
                code_of(r.d.call(&c, Method::ViewHtml, bad)),
                code::BAD_PARAMS,
                "{shown}"
            );
        }
        assert!(r.ops.lock().unwrap().is_empty(), "the UI was never asked");
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            0,
            "nothing written"
        );
        // Exactly the cap is fine.
        let exact = "x".repeat(app::HTML_MAX);
        assert!(
            r.d.call(&c, Method::ViewHtml, json!({"html": exact}))
                .is_ok()
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_page_named_by_path_is_resolved_again_vetted_and_read() {
        let dir = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        let good = src.path().join("chart.html");
        std::fs::write(&good, "<p id=g>from a file</p>").unwrap();
        let big = src.path().join("big.html");
        std::fs::write(&big, vec![b'x'; app::HTML_MAX + 1]).unwrap();
        let bin = src.path().join("bin.html");
        std::fs::write(&bin, [0xffu8, 0xfe, 0x00, 0x80]).unwrap();
        let empty = src.path().join("empty.html");
        std::fs::write(&empty, "  \n").unwrap();
        // The resolver stands in for the backend's: it knows these names only.
        let leak: &'static [(&'static str, &'static str)] = Box::leak(
            vec![
                (
                    "chart.html",
                    &*Box::leak(good.to_string_lossy().into_owned().into_boxed_str()),
                ),
                (
                    "big.html",
                    &*Box::leak(big.to_string_lossy().into_owned().into_boxed_str()),
                ),
                (
                    "bin.html",
                    &*Box::leak(bin.to_string_lossy().into_owned().into_boxed_str()),
                ),
                (
                    "empty.html",
                    &*Box::leak(empty.to_string_lossy().into_owned().into_boxed_str()),
                ),
                ("gone.html", "C:\\no\\such\\gone.html"),
            ]
            .into_boxed_slice(),
        );
        let r = app_rig(dir.path(), false, leak);
        let c = agent_in_tab();
        r.d.call(&c, Method::ViewHtml, json!({"path": "chart.html"}))
            .unwrap();
        let (_, spec, title, _) = last_app(&r);
        assert_eq!(title, "Mini-app");
        let page = std::fs::read_to_string(spec.folder.join(app::PAGE)).unwrap();
        assert!(page.contains("<p id=g>from a file</p>"));
        assert!(page.contains("Content-Security-Policy"));
        for (p, want) in [
            ("not-listed.html", code::NOT_FOUND),
            ("gone.html", code::NOT_FOUND),
            ("big.html", code::BAD_PARAMS),
            ("bin.html", code::BAD_PARAMS),
            ("empty.html", code::BAD_PARAMS),
        ] {
            assert_eq!(
                code_of(r.d.call(&c, Method::ViewHtml, json!({"path": p}))),
                want,
                "{p}"
            );
        }
        // A relative path asks the UI thread for the tab's folder first; an absolute one does not.
        let before = r.ops.lock().unwrap().len();
        let _ =
            r.d.call(&c, Method::ViewHtml, json!({"path": "C:\\abs\\x.html"}));
        assert_eq!(r.ops.lock().unwrap().len(), before);
    }

    #[cfg(not(windows))]
    #[test]
    fn a_page_named_by_path_is_resolved_again_vetted_and_read_posix() {
        let dir = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        let good = src.path().join("chart.html");
        std::fs::write(&good, "<p id=g>from a file</p>").unwrap();
        let big = src.path().join("big.html");
        std::fs::write(&big, vec![b'x'; app::HTML_MAX + 1]).unwrap();
        let bin = src.path().join("bin.html");
        std::fs::write(&bin, [0xffu8, 0xfe, 0x00, 0x80]).unwrap();
        let empty = src.path().join("empty.html");
        std::fs::write(&empty, "  \n").unwrap();
        // The resolver stands in for the backend's: it knows these names only.
        let leak: &'static [(&'static str, &'static str)] = Box::leak(
            vec![
                (
                    "chart.html",
                    &*Box::leak(good.to_string_lossy().into_owned().into_boxed_str()),
                ),
                (
                    "big.html",
                    &*Box::leak(big.to_string_lossy().into_owned().into_boxed_str()),
                ),
                (
                    "bin.html",
                    &*Box::leak(bin.to_string_lossy().into_owned().into_boxed_str()),
                ),
                (
                    "empty.html",
                    &*Box::leak(empty.to_string_lossy().into_owned().into_boxed_str()),
                ),
                ("gone.html", "/no/such/gone.html"),
            ]
            .into_boxed_slice(),
        );
        let r = app_rig(dir.path(), false, leak);
        let c = agent_in_tab();
        r.d.call(&c, Method::ViewHtml, json!({"path": "chart.html"}))
            .unwrap();
        let (_, spec, title, _) = last_app(&r);
        assert_eq!(title, "Mini-app");
        let page = std::fs::read_to_string(spec.folder.join(app::PAGE)).unwrap();
        assert!(page.contains("<p id=g>from a file</p>"));
        assert!(page.contains("Content-Security-Policy"));
        for (p, want) in [
            ("not-listed.html", code::NOT_FOUND),
            ("gone.html", code::NOT_FOUND),
            ("big.html", code::BAD_PARAMS),
            ("bin.html", code::BAD_PARAMS),
            ("empty.html", code::BAD_PARAMS),
        ] {
            assert_eq!(
                code_of(r.d.call(&c, Method::ViewHtml, json!({"path": p}))),
                want,
                "{p}"
            );
        }
        // A relative path asks the UI thread for the tab's folder first; an absolute one does not.
        let before = r.ops.lock().unwrap().len();
        let _ =
            r.d.call(&c, Method::ViewHtml, json!({"path": "/abs/x.html"}));
        assert_eq!(r.ops.lock().unwrap().len(), before);
    }

    #[test]
    fn view_diagram_writes_the_page_and_the_library_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        let r = app_rig(dir.path(), true, &[]);
        let c = agent_in_tab();
        r.d.call(
            &c,
            Method::ViewDiagram,
            json!({"mermaid": "graph TD\nA-->B", "title": "Flow"}),
        )
        .unwrap();
        let (tab, spec, title, diagram) = last_app(&r);
        assert_eq!(
            (tab.as_str(), title.as_str(), diagram),
            ("tab-1", "Flow", true)
        );
        // No network for a diagram, whatever the switch says.
        assert!(!spec.allow_network);
        let page = std::fs::read_to_string(spec.folder.join(app::PAGE)).unwrap();
        assert!(page.contains("Content-Security-Policy"));
        assert!(page.contains("securityLevel: 'strict'"));
        assert!(page.contains("A-->B"));
        assert_eq!(
            std::fs::read(spec.folder.join(app::MERMAID_FILE)).unwrap(),
            FAKE_MERMAID
        );
        let default_title = r.d.call(
            &c,
            Method::ViewDiagram,
            json!({"mermaid": "graph TD\nA-->B"}),
        );
        assert!(default_title.is_ok());
        assert_eq!(last_app(&r).2, "Diagram");
    }

    /// An `AppRig` whose resolver knows `speech.mp3` (the sound file `real`) and `notes.txt`, and with a hub where the
    /// plugin `radio` holds `network` and `mute` does not.
    fn audio_rig(root: &std::path::Path, real: &std::path::Path) -> (AppRig, Arc<Hub>) {
        let mut r = app_rig(root, false, &[]);
        let real = real.to_string_lossy().into_owned();
        r.d.resolve = Arc::new(move |_base, text, _home| match text {
            "speech.mp3" | "C:\\work\\speech.mp3" => Some((text.to_string(), real.clone())),
            "notes.txt" => Some((text.to_string(), "C:\\work\\notes.txt".to_string())),
            _ => None,
        });
        let plugins = root.join("plugins");
        for (id, perms) in [("radio", r#"["view","network"]"#), ("mute", r#"["view"]"#)] {
            let f = plugins.join(id);
            std::fs::create_dir_all(&f).unwrap();
            std::fs::write(
                f.join("plugin.json"),
                format!(
                    r#"{{"id":"{id}","name":"P {id}","version":"1.0.0","protocol":2,"description":"d","author":"me","homepage":"https://example.com/{id}","permissions":{perms},"background":"bg.html"}}"#
                ),
            )
            .unwrap();
            std::fs::write(f.join("bg.html"), "<p>bg</p>").unwrap();
        }
        let hub = Arc::new(Hub::new(flare_mods::hub::Config {
            dir: plugins,
            old_mods_dir: None,
            state_file: root.join("mods.json"),
        }));
        hub.scan();
        hub.set_enabled("radio", true).unwrap();
        hub.set_enabled("mute", true).unwrap();
        r.d.mods = Some(Arc::clone(&hub));
        (r, hub)
    }

    #[test]
    fn view_audio_copies_a_sound_file_beside_flares_own_player_page() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("speech.mp3");
        std::fs::write(&real, b"ID3 fake").unwrap();
        let (r, _hub) = audio_rig(dir.path(), &real);
        let v =
            r.d.call(
                &agent_in_tab(),
                Method::ViewAudio,
                json!({"path": "speech.mp3", "title": "Reply", "autoplay": true}),
            )
            .unwrap();
        assert_eq!(v["panel"]["kind"], "app");
        let (tab, spec, title, diagram) = last_app(&r);
        assert_eq!(
            (tab.as_str(), title.as_str(), diagram),
            ("tab-1", "Reply", false)
        );
        assert!(!spec.allow_network, "a file needs no network");
        let page = std::fs::read_to_string(spec.folder.join(app::PAGE)).unwrap();
        assert!(page.contains(&flare_surfaces::audio::csp(None)));
        assert!(page.find("Content-Security-Policy") < page.find("<audio"));
        assert!(page.contains("src=\"track.mp3\""));
        assert!(page.contains("if(true&&!once)"), "autoplay once, as asked");
        assert_eq!(
            std::fs::read(spec.folder.join("track.mp3")).unwrap(),
            b"ID3 fake"
        );
        // No title: the default one.
        r.d.call(
            &agent_in_tab(),
            Method::ViewAudio,
            json!({"path": "speech.mp3"}),
        )
        .unwrap();
        assert_eq!(last_app(&r).2, flare_surfaces::audio::DEFAULT_TITLE);
    }

    #[test]
    fn view_audio_refuses_what_is_not_sound_local_addresses_and_a_plugin_without_network() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("speech.mp3");
        std::fs::write(&real, b"x").unwrap();
        let (r, _hub) = audio_rig(dir.path(), &real);
        let c = agent_in_tab();
        for (params, want) in [
            (json!({}), code::BAD_PARAMS),
            (
                json!({"path": "speech.mp3", "url": "https://example.com/a.mp3"}),
                code::BAD_PARAMS,
            ),
            (json!({"path": "notes.txt"}), code::BAD_PARAMS),
            (json!({"path": "missing.mp3"}), code::NOT_FOUND),
            (
                json!({"path": "speech.mp3", "loop": true}),
                code::BAD_PARAMS,
            ),
            (json!({"url": "http://example.com/a.mp3"}), code::BAD_PARAMS),
            (json!({"url": "https://localhost/a.mp3"}), code::BAD_PARAMS),
            (
                json!({"url": "https://192.168.1.4/a.mp3"}),
                code::BAD_PARAMS,
            ),
            (
                json!({"url": "https://printer.local/a.mp3"}),
                code::BAD_PARAMS,
            ),
            (json!({"url": "https://[::1]/a.mp3"}), code::BAD_PARAMS),
        ] {
            let e = r.d.call(&c, Method::ViewAudio, params.clone()).unwrap_err();
            assert_eq!(e.code, want, "{params}: {}", e.message);
        }
        assert!(
            r.ops
                .lock()
                .unwrap()
                .iter()
                .all(|o| !matches!(o, CtlOp::ShowApp { .. }))
        );
        // A public https address: the networked player, its policy lets in that origin's media only.
        r.d.call(
            &c,
            Method::ViewAudio,
            json!({"url": "https://cdn.example.com/a.ogg"}),
        )
        .unwrap();
        let (_, spec, _, _) = last_app(&r);
        assert!(spec.allow_network);
        let page = std::fs::read_to_string(spec.folder.join(app::PAGE)).unwrap();
        assert!(
            page.contains("media-src https://cdn.example.com;"),
            "{page}"
        );
        assert!(page.contains("connect-src 'none'"));
        assert_eq!(std::fs::read_dir(&spec.folder).unwrap().count(), 1);
        // A plugin plays an address only with `network`; a file it may play with `view` alone.
        let plugin = |id: &str, perms: Vec<Permission>| {
            ctx(
                Some("tab-1"),
                Grant::Mod {
                    id: id.into(),
                    permissions: perms,
                    plugin: true,
                },
            )
        };
        let url = json!({"url": "https://cdn.example.com/a.ogg"});
        let e =
            r.d.call(
                &plugin("mute", vec![Permission::View]),
                Method::ViewAudio,
                url.clone(),
            )
            .unwrap_err();
        assert_eq!(e.code, code::FORBIDDEN, "{}", e.message);
        r.d.call(
            &plugin("radio", vec![Permission::View, Permission::Network]),
            Method::ViewAudio,
            url,
        )
        .unwrap();
        r.d.call(
            &plugin("mute", vec![Permission::View]),
            Method::ViewAudio,
            json!({"path": "speech.mp3"}),
        )
        .unwrap();
    }

    /// An `AppRig` whose model resolver knows `part.glb` (the file `real`), a link `link.glb` that names an exe, and a model on a share.
    fn model_rig(root: &std::path::Path, real: &std::path::Path) -> AppRig {
        let mut r = app_rig(root, false, &[]);
        let real = real.to_string_lossy().into_owned();
        r.d.apps.as_mut().unwrap().resolve_model = Arc::new(move |_base, text, _home| match text {
            "part.glb" | "C:\\work\\part.glb" => Some((text.to_string(), real.clone())),
            "link.glb" => Some((text.to_string(), "C:\\work\\run.exe".to_string())),
            "share.glb" => Some((
                text.to_string(),
                "UNC\\server\\share\\share.glb".to_string(),
            )),
            _ => None,
        });
        r
    }

    #[test]
    fn view_model_writes_the_viewer_and_the_model_beside_flares_own_page() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("part.glb");
        std::fs::write(&real, b"glTF fake").unwrap();
        let r = model_rig(dir.path(), &real);
        let v =
            r.d.call(
                &agent_in_tab(),
                Method::ViewModel,
                json!({"path": "part.glb", "title": "Bracket"}),
            )
            .unwrap();
        assert_eq!(v["panel"]["kind"], "app");
        let (tab, spec, title, diagram) = last_app(&r);
        assert_eq!(
            (tab.as_str(), title.as_str(), diagram),
            ("tab-1", "Bracket", false)
        );
        assert!(!spec.allow_network, "a model needs no network");
        let page = std::fs::read_to_string(spec.folder.join(app::PAGE)).unwrap();
        assert!(page.contains(&flare_surfaces::model::csp()));
        assert!(page.find("Content-Security-Policy") < page.find("<canvas"));
        assert_eq!(
            std::fs::read(spec.folder.join(flare_surfaces::model::VIEWER_FILE)).unwrap(),
            MODEL_VIEWER
        );
        assert_eq!(
            std::fs::read(spec.folder.join("model.glb")).unwrap(),
            b"glTF fake"
        );
        // An absolute path needs no folder from the UI thread, and no title gives the default one.
        r.d.call(
            &agent_in_tab(),
            Method::ViewModel,
            json!({"path": "C:\\work\\part.glb"}),
        )
        .unwrap();
        assert_eq!(last_app(&r).2, flare_surfaces::model::DEFAULT_TITLE);
    }

    #[test]
    fn view_model_refuses_what_is_not_a_model_a_link_a_share_and_a_file_over_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("part.glb");
        std::fs::write(&real, b"x").unwrap();
        let r = model_rig(dir.path(), &real);
        let c = agent_in_tab();
        for (params, want) in [
            (json!({}), code::BAD_PARAMS),
            (json!({"path": ""}), code::BAD_PARAMS),
            (json!({"path": 3}), code::BAD_PARAMS),
            (json!({"path": "part.glb", "title": 1}), code::BAD_PARAMS),
            (json!({"path": "part.glb", "url": "x"}), code::BAD_PARAMS),
            (json!({"path": "missing.glb"}), code::NOT_FOUND),
            (json!({"path": "link.glb"}), code::BAD_PARAMS),
            (json!({"path": "share.glb"}), code::NOT_FOUND),
        ] {
            let e = r.d.call(&c, Method::ViewModel, params.clone()).unwrap_err();
            assert_eq!(e.code, want, "{params}: {}", e.message);
        }
        std::fs::File::create(&real)
            .unwrap()
            .set_len(flare_surfaces::model::MODEL_MAX + 1)
            .unwrap();
        let e =
            r.d.call(&c, Method::ViewModel, json!({"path": "part.glb"}))
                .unwrap_err();
        assert_eq!(e.code, code::BAD_PARAMS, "{}", e.message);
        assert!(e.message.contains("64 MB"), "{}", e.message);
        assert!(
            r.ops
                .lock()
                .unwrap()
                .iter()
                .all(|o| !matches!(o, CtlOp::ShowApp { .. })),
            "nothing was shown"
        );
        // Without a place to write apps the method is not there at all.
        let plain = rig(ok_all, false, FILES);
        assert_eq!(
            code_of(
                plain
                    .d
                    .call(&c, Method::ViewModel, json!({"path": "part.glb"}))
            ),
            code::UNAVAILABLE
        );
        assert!(!plain.d.capabilities().contains(&Method::ViewModel));
        assert!(r.d.capabilities().contains(&Method::ViewModel));
    }

    #[test]
    fn the_real_model_resolver_is_rules_13_and_14_with_the_viewers_extensions() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.glb", "b.GLTF", "c.stl", "d.exe", "e.obj"] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        let cwd = dir.path().to_str().unwrap().to_string();
        let resolve = real_resolve_model();
        for ok in ["a.glb", "b.GLTF", "c.stl"] {
            assert!(resolve(&cwd, ok, "").is_some(), "{ok}");
        }
        for no in ["d.exe", "e.obj", "missing.glb", r"\\server\share\a.glb"] {
            assert!(resolve(&cwd, no, "").is_none(), "{no}");
        }
        // A click still never opens one: `.stl` is a certificate list to Windows.
        for f in ["a.glb", "b.gltf", "c.stl"] {
            assert!(!flare_term::path_open::may_open(f), "{f}");
        }
    }

    #[test]
    fn view_diagram_checks_its_params() {
        let dir = tempfile::tempdir().unwrap();
        let r = app_rig(dir.path(), false, &[]);
        let c = agent_in_tab();
        let big = "x".repeat(app::DIAGRAM_MAX + 1);
        for bad in [
            json!({}),
            json!({"mermaid": ""}),
            json!({"mermaid": " \n "}),
            json!({"mermaid": 3}),
            json!({"mermaid": big}),
            json!({"mermaid": "x", "title": 1}),
        ] {
            assert_eq!(
                code_of(r.d.call(&c, Method::ViewDiagram, bad)),
                code::BAD_PARAMS
            );
        }
        assert!(r.ops.lock().unwrap().is_empty());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn without_a_folder_to_write_to_mini_apps_are_unavailable_and_not_listed() {
        let r = rig(ok_all, false, FILES);
        let c = agent_in_tab();
        assert_eq!(
            code_of(r.d.call(&c, Method::ViewHtml, json!({"html": "<p>x"}))),
            code::UNAVAILABLE
        );
        assert_eq!(
            code_of(r.d.call(
                &c,
                Method::ViewDiagram,
                json!({"mermaid": "graph TD\nA-->B"})
            )),
            code::UNAVAILABLE
        );
        let caps = r.d.capabilities();
        assert!(!caps.contains(&Method::ViewHtml) && !caps.contains(&Method::ViewDiagram));
        let dir = tempfile::tempdir().unwrap();
        let with = app_rig(dir.path(), false, &[]);
        let caps = with.d.capabilities();
        assert!(caps.contains(&Method::ViewHtml) && caps.contains(&Method::ViewDiagram));
    }

    #[test]
    fn the_bundled_mermaid_is_the_pinned_build() {
        use sha2::{Digest, Sha256};
        // assets/mermaid/README.md and the notices name this exact file (mermaid 11.17.2, dist/mermaid.min.js).
        assert_eq!(MERMAID.len(), 3_572_661);
        assert_eq!(
            format!("{:x}", Sha256::digest(MERMAID)),
            "581ed7d74bd9048d0e3a91363927d72ef22942d7722546b27f7cc29e35390eb8"
        );
        assert!(
            MERMAID.ends_with(b"default;\n"),
            "it sets globalThis.mermaid last"
        );
    }

    #[test]
    fn the_bundled_model_viewer_is_the_pinned_build() {
        use sha2::{Digest, Sha256};
        // assets/three/README.md and the notices name this exact file (three 0.170.0, built from tools/model-viewer).
        assert_eq!(MODEL_VIEWER.len(), 590_286);
        assert_eq!(
            format!("{:x}", Sha256::digest(MODEL_VIEWER)),
            "f78d1b648e480cb0beb250741071c699945ae04d6494903ea78911868dd41227"
        );
        let text = std::str::from_utf8(MODEL_VIEWER).unwrap();
        for banned in ["eval(", "new Function", "WebAssembly", "new Worker"] {
            assert!(!text.contains(banned), "{banned}");
        }
    }

    #[test]
    fn the_debug_form_of_a_mini_app_request_prints_its_kind_only() {
        let (tx, _rx) = mpsc::channel();
        let b = CtlRequestBox(CtlRequest {
            op: CtlOp::ShowApp {
                tab: "t".into(),
                spec: AppSpec {
                    host: "flare-app-1.local".into(),
                    folder: "C:\\SECRET".into(),
                    url: "https://flare-app-1.local/index.html".into(),
                    allow_network: false,
                    module: None,
                    source: None,
                },
                title: "SECRET".into(),
                diagram: false,
            },
            deadline: Instant::now(),
            reply: tx,
        });
        assert_eq!(format!("{b:?}"), "CtlOp::ShowApp");
    }

    #[test]
    fn the_debug_form_of_a_request_never_prints_a_path_or_text() {
        let (tx, _rx) = mpsc::channel();
        let b = CtlRequestBox(CtlRequest {
            op: CtlOp::ShowText {
                tab: "t".into(),
                text: "SECRET".into(),
                title: None,
            },
            deadline: Instant::now(),
            reply: tx,
        });
        assert_eq!(format!("{b:?}"), "CtlOp::ShowText");
    }

    // Remote sessions PR 2: the `remote.*` methods on the host's dispatcher.

    const BRIDGE_KEY: &str = "bridge-key-of-this-run";

    /// A rig that serves remote sessions, its window answering every op with `{ok: true}`.
    fn remote_rig() -> (
        AppDispatcher,
        Arc<Mutex<Vec<String>>>,
        Arc<crate::remote_host::RemoteHost>,
    ) {
        let r = rig(|_| Ok(json!({"ok": true})), false, &[]);
        let host = crate::remote_host::RemoteHost::with_key(BRIDGE_KEY.into());
        let mut d = r.d.with_remote(Arc::clone(&host));
        d.clock = still;
        (d, r.ops, host)
    }

    fn bridge(conn: u64) -> CallContext {
        CallContext {
            conn,
            ..ctx(None, Grant::Bridge)
        }
    }

    fn a_followed_tab(
        host: &crate::remote_host::RemoteHost,
        tab: &str,
        conn: u64,
    ) -> flare_term::tail::TailHandle {
        let mgr = flare_term::session::SessionManager::new(
            flare_term::fake::FakeSpawner::new(),
            flare_term::fake::FakeShells::new(),
            flare_term::session::SessionOptions::default(),
        );
        let tail = flare_term::tail::TailHandle::new(16);
        host.follow(
            tab,
            conn,
            flare_term::handle::TermHandle::new(tab, mgr, 80, 24),
            tail.clone(),
        );
        tail
    }

    /// Rule 284: the bridge key, and only it, is the bridge grant; a run that serves no remote sessions has no key, lists
    /// no `remote.*` method and answers them `unavailable`.
    #[test]
    fn the_bridge_key_is_the_bridge_grant_and_remote_methods_need_a_remote_host() {
        let (d, _, _) = remote_rig();
        assert_eq!(d.resolve_token(BRIDGE_KEY), Some(Grant::Bridge));
        assert_eq!(d.resolve_token("bridge-key-of-another-run"), None);
        assert_eq!(d.resolve_token(""), None);
        assert_eq!(
            d.remote_grant(flare_ctl::ConnOrigin::Stdio),
            Some(Grant::Remote)
        );
        assert!(d.capabilities().contains(&Method::RemoteOutput));
        let plain = rig(ok_all, false, &[]);
        assert_eq!(plain.d.resolve_token(BRIDGE_KEY), None);
        assert_eq!(plain.d.remote_grant(flare_ctl::ConnOrigin::Stdio), None);
        assert!(
            !plain
                .d
                .capabilities()
                .iter()
                .any(|m| m.namespace() == flare_ctl::Namespace::Remote)
        );
        assert_eq!(
            code_of(plain.d.call(&bridge(1), Method::RemoteTabs, json!({}))),
            code::UNAVAILABLE
        );
        assert!(plain.ops.lock().unwrap().is_empty());
    }

    /// Rule 279: `remote.input` is checked on the worker (the intents, the size, the characters, the rate) before the
    /// window hears of it, and reaches the window as typed intents.
    #[test]
    fn remote_input_is_checked_and_rate_limited_before_the_window_types_it() {
        let (d, ops, _) = remote_rig();
        let c = bridge(1);
        for bad in [
            json!({"tab": "t1"}),
            json!({"tab": "t1", "intents": []}),
            json!({"tab": "t1", "intents": [{"text": "ls\r"}]}),
            json!({"tab": "t1", "intents": [{"bytes": "x"}]}),
            json!({"tab": "t1", "intents": [{"paste": "x".repeat(70 * 1024)}]}),
            json!({"intents": [{"text": "a"}]}),
            json!({"tab": "t1", "intents": [{"text": "a"}], "raw": "x"}),
            json!({"tab": "t1", "intents": [{"text": "1"}], "question": "q1"}),
            json!({"tab": "t1", "intents": [{"text": "1"}], "question": {"id": "q1"}}),
            json!({"tab": "t1", "intents": [{"text": "1"}], "question": {"id": "q1", "kind": "choice", "x": 1}}),
        ] {
            assert_eq!(
                code_of(d.call(&c, Method::RemoteInput, bad.clone())),
                code::BAD_PARAMS,
                "{bad}"
            );
        }
        assert!(ops.lock().unwrap().is_empty());
        let good = json!({"tab": "t1", "intents": [{"text": "echo hi"}, {"key": {"key": "Enter", "code": "Enter"}}]});
        let mut ok = 0;
        let mut limited = 0;
        for _ in 0..(REMOTE_INPUT_RATE as usize + 5) {
            match d.call(&c, Method::RemoteInput, good.clone()) {
                Ok(_) => ok += 1,
                Err(e) if e.code == code::RATE_LIMITED => limited += 1,
                Err(e) => panic!("{e}"),
            }
        }
        assert_eq!((ok, limited), (REMOTE_INPUT_RATE as usize, 5));
        assert!(
            ops.lock()
                .unwrap()
                .iter()
                .all(|o| o == "CtlOp::RemoteInput")
        );
    }

    /// Rule 281: output comes from the followed tab's tail on the worker, numbered, and a `since` that fell out of the
    /// ring says `gap`; a tab nobody attached is `no_tab`. The window is never asked.
    #[test]
    fn remote_output_reads_the_followed_tail_and_never_asks_the_window() {
        use base64::Engine as _;
        let (d, ops, host) = remote_rig();
        let c = bridge(1);
        let tail = a_followed_tab(&host, "t1", 1);
        tail.push(b"hello ");
        tail.push(b"world");
        let decode = |v: &Value| {
            base64::engine::general_purpose::STANDARD
                .decode(v["data"].as_str().unwrap())
                .unwrap()
        };
        let v = d
            .call(&c, Method::RemoteOutput, json!({"tab": "t1", "since": 0}))
            .unwrap();
        assert_eq!(decode(&v), b"hello world");
        assert_eq!(
            (v["from"].as_u64(), v["to"].as_u64(), v["gap"].as_bool()),
            (Some(0), Some(11), Some(false))
        );
        // The next poll from `to` gets nothing twice.
        let v = d
            .call(
                &c,
                Method::RemoteOutput,
                json!({"tab": "t1", "since": 11, "max": 4}),
            )
            .unwrap();
        assert_eq!(decode(&v), b"");
        tail.push(b"0123456789abcdef!");
        let v = d
            .call(
                &c,
                Method::RemoteOutput,
                json!({"tab": "t1", "since": 11, "max": 4}),
            )
            .unwrap();
        assert_eq!(v["gap"], true);
        assert_eq!(decode(&v).len(), 4);
        assert_eq!(
            code_of(d.call(&c, Method::RemoteOutput, json!({"tab": "t9", "since": 0}))),
            code::NO_TAB
        );
        assert_eq!(
            code_of(d.call(&c, Method::RemoteOutput, json!({"tab": "t1"}))),
            code::BAD_PARAMS
        );
        assert!(ops.lock().unwrap().is_empty());
    }

    /// Rule 280: a detach only stops following. The size goes back to the window once, when the last follower goes;
    /// a link that drops is the same; nothing closes the tab.
    #[test]
    fn a_remote_detach_or_a_dropped_link_never_closes_the_tab() {
        let (d, ops, host) = remote_rig();
        a_followed_tab(&host, "t1", 1);
        host.follow(
            "t1",
            2,
            host.followed("t1").unwrap().0,
            host.followed("t1").unwrap().1,
        );
        let v = d
            .call(&bridge(1), Method::RemoteDetach, json!({"tab": "t1"}))
            .unwrap();
        assert_eq!(v["detached"], true);
        assert!(ops.lock().unwrap().is_empty(), "connection 2 still follows");
        d.client_gone(&bridge(2));
        assert_eq!(*ops.lock().unwrap(), ["CtlOp::RemoteRelease"]);
        assert!(host.followed("t1").is_none());
        // An agent's connection going is nothing to the remote host.
        a_followed_tab(&host, "t2", 3);
        d.client_gone(&CallContext {
            conn: 3,
            ..agent_in_tab()
        });
        assert!(host.followed("t2").is_some());
        assert!(
            !ops.lock()
                .unwrap()
                .iter()
                .any(|o| o == "CtlOp::RemoteClose")
        );
    }

    /// Rule 299: `open.remote` (the agent's tool, `flare open --on`) names a machine of `machines.json`, a folder of
    /// that machine (never statted here) and a session id; only then does the window open a tab. The agent that asked
    /// still cannot type into it, and a run with no machines neither lists nor answers it.
    #[test]
    fn open_remote_names_a_known_machine_and_opens_a_tab_the_agent_cannot_type_into() {
        struct One;
        impl crate::machines::MachinesPort for One {
            fn list(&self) -> Vec<crate::machines::Machine> {
                crate::machines::parse_machines(r#"{"machines":[{"id":"mac","ssh":"mac-mini"}]}"#)
            }
        }
        let r = rig(|_| Ok(json!({"tab": "t9"})), false, &[]);
        let ops = r.ops.clone();
        let d = r.d.with_machines(Arc::new(One));
        let c = agent_in_tab();
        assert!(d.capabilities().contains(&Method::OpenRemoteSession));
        for bad in [
            json!({"folder": "/Users/max/p"}),
            json!({"machine": "mac"}),
            json!({"machine": "-oProxyCommand=x", "folder": "/p"}),
            json!({"machine": "mac", "folder": "a\u{7}b"}),
            json!({"machine": "mac", "folder": "  "}),
            json!({"machine": "mac", "folder": "/p", "resume": "x; rm -rf"}),
            json!({"machine": "mac", "folder": "/p", "front": "yes"}),
            json!({"machine": "mac", "folder": "/p", "command": "claude"}),
        ] {
            assert_eq!(
                code_of(d.call(&c, Method::OpenRemoteSession, bad.clone())),
                code::BAD_PARAMS,
                "{bad}"
            );
        }
        let e = d
            .call(
                &c,
                Method::OpenRemoteSession,
                json!({"machine": "nas", "folder": "/p"}),
            )
            .unwrap_err();
        assert_eq!(e.code, code::NOT_FOUND);
        assert!(e.message.contains("the machines are mac"), "{}", e.message);
        assert!(ops.lock().unwrap().is_empty(), "nothing reached the window");
        // A host path that is no path here is still the host's to check: it is not statted on this machine.
        let v = d
            .call(
                &c,
                Method::OpenRemoteSession,
                json!({"machine": "mac", "folder": "/Users/max/nowhere-here", "resume": "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e5f"}),
            )
            .unwrap();
        assert_eq!(v["tab"], "t9");
        assert_eq!(*ops.lock().unwrap(), ["CtlOp::OpenRemote"]);
        for m in [Method::RemoteInput, Method::ShellInput, Method::TabsInput] {
            assert!(c.grant.check(m).is_err(), "{}", m.name());
        }
        let bare = rig(|_| Ok(json!({})), false, &[]);
        assert!(!bare.d.capabilities().contains(&Method::OpenRemoteSession));
        assert_eq!(
            code_of(bare.d.call(
                &c,
                Method::OpenRemoteSession,
                json!({"machine": "mac", "folder": "/p"})
            )),
            code::UNAVAILABLE
        );
    }

    /// Issue #61: this run's list key, and only it, is the lister grant, and only that grant lists the sessions. The
    /// window hears which tab the command ran in from the tab's secret alone.
    #[test]
    fn the_list_key_is_the_lister_grant_and_nothing_else_lists() {
        const LIST_KEY: &str = "list-key-of-this-run";
        let r = rig(
            |op| match op {
                CtlOp::SessionsList { caller } => Ok(json!({"caller": caller})),
                _ => Ok(json!({})),
            },
            false,
            &[],
        );
        let host = crate::remote_host::RemoteHost::with_key(BRIDGE_KEY.into());
        let (d, ops) = (r.d.with_remote(host).with_list_key(LIST_KEY.into()), r.ops);
        assert_eq!(d.resolve_token(LIST_KEY), Some(Grant::Lister));
        assert_eq!(d.resolve_token("list-key-of-other-run"), None);
        assert_eq!(d.resolve_token("list-key-of-that-run"), None);
        assert_eq!(d.resolve_token(""), None);
        assert_eq!(d.resolve_token(BRIDGE_KEY), Some(Grant::Bridge));
        assert!(d.capabilities().contains(&Method::SessionsList));

        for grant in [
            Grant::Agent { eval: false },
            Grant::Agent { eval: true },
            plugin(None, &Permission::ALL).grant,
            Grant::Remote,
            Grant::Bridge,
            Grant::Ui,
        ] {
            for tab in [None, Some("tab-1")] {
                let c = ctx(tab, grant.clone());
                assert_eq!(
                    code_of(d.call(&c, Method::SessionsList, json!({}))),
                    code::FORBIDDEN,
                    "{grant:?}"
                );
            }
        }
        let outside = ctx(None, Grant::Lister);
        assert_eq!(
            code_of(d.call(&outside, Method::SessionsList, json!({"tab": "tab-2"}))),
            code::BAD_PARAMS
        );
        assert!(ops.lock().unwrap().is_empty(), "the window heard nothing");

        let list = |c: &CallContext| d.call(c, Method::SessionsList, json!({})).unwrap();
        assert_eq!(list(&outside), json!({"caller": null}));
        assert_eq!(
            list(&ctx(Some("tab-1"), Grant::Lister)),
            json!({"caller": "tab-1"})
        );
        assert_eq!(
            ops.lock().unwrap().as_slice(),
            ["CtlOp::SessionsList", "CtlOp::SessionsList"]
        );

        let bare = rig(ok_all, false, &[]);
        assert_eq!(bare.d.resolve_token(LIST_KEY), None);
        assert!(!bare.d.capabilities().contains(&Method::SessionsList));
    }

    /// Rule 1827: `open.claude` (`flare open <folder> --claude`) checks its values again, opens only a folder that is
    /// there, in the shell picked for it, and never in front for a caller inside a tab. The message is handed to the
    /// window as a checked start whose debug text does not hold it.
    #[test]
    fn open_claude_checks_everything_and_stays_behind_for_a_caller_in_a_tab() {
        use flare_shells::first::Picked;
        type Asked = (String, String, bool, Option<String>, String);
        let seen: Arc<Mutex<Vec<Asked>>> = Arc::default();
        let s2 = seen.clone();
        let r = rig(
            move |op| {
                if let CtlOp::OpenClaude {
                    folder,
                    first,
                    shell,
                    front,
                    caller,
                    claim: _,
                } = op
                {
                    s2.lock().unwrap().push((
                        folder.clone(),
                        shell.clone(),
                        *front,
                        caller.clone(),
                        format!("{first:?}"),
                    ));
                }
                Ok(json!({"tab": "t9"}))
            },
            false,
            &[],
        );
        let d = r.d.with_first_shell(Arc::new(|| {
            Ok(Picked {
                id: "pwsh".into(),
                name: "PowerShell 7".into(),
                instead_of: Some("Command Prompt".into()),
            })
        }));
        assert!(d.capabilities().contains(&Method::OpenClaudeHere));
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_string_lossy().into_owned();
        let outside = CallContext {
            tab: None,
            ..agent_in_tab()
        };
        for bad in [
            json!({"message": "do it"}),
            json!({"folder": "relative"}),
            json!({"folder": format!("{dir}\u{7}")}),
            json!({"folder": dir, "message": "update"}),
            json!({"folder": dir, "message": "a \u{1b}[2J"}),
            json!({"folder": dir, "message": 7}),
            json!({"folder": dir, "front": "yes"}),
            json!({"folder": dir, "remote_control": "no"}),
            json!({"folder": dir, "command": "calc"}),
        ] {
            assert_eq!(
                code_of(d.call(&outside, Method::OpenClaudeHere, bad.clone())),
                code::BAD_PARAMS,
                "{bad}"
            );
        }
        let gone = tmp.path().join("gone").to_string_lossy().into_owned();
        assert_eq!(
            code_of(d.call(&outside, Method::OpenClaudeHere, json!({"folder": gone}))),
            code::NOT_FOUND
        );
        assert!(
            seen.lock().unwrap().is_empty(),
            "nothing reached the window"
        );
        let ask = json!({"folder": dir, "message": "my secret words", "front": true});
        let v = d
            .call(&outside, Method::OpenClaudeHere, ask.clone())
            .unwrap();
        assert_eq!(v["tab"], "t9");
        assert_eq!(v["instead_of"], "Command Prompt");
        assert!(!v.to_string().contains("secret"));
        d.call(&agent_in_tab(), Method::OpenClaudeHere, ask)
            .unwrap();
        let got = seen.lock().unwrap();
        assert_eq!(got[0].0, dir);
        assert_eq!((got[0].1.as_str(), got[0].2), ("pwsh", true));
        assert_eq!(got[0].3, None);
        assert!(!got[1].2, "a caller in a tab never opens one in front");
        assert_eq!(got[1].3, agent_in_tab().tab);
        assert!(!got[0].4.contains("secret"), "{}", got[0].4);

        let bare = rig(|_| Ok(json!({})), false, &[]);
        assert!(!bare.d.capabilities().contains(&Method::OpenClaudeHere));
        assert_eq!(
            code_of(
                bare.d
                    .call(&outside, Method::OpenClaudeHere, json!({"folder": dir}))
            ),
            code::UNAVAILABLE
        );
        let none = rig(|_| Ok(json!({})), false, &[]);
        let d = none.d.with_first_shell(Arc::new(|| Err("no shell".into())));
        assert_eq!(
            code_of(d.call(&outside, Method::OpenClaudeHere, json!({"folder": dir}))),
            code::UNAVAILABLE
        );
    }

    /// Rule 1827: a network folder is refused as one, before anything looks at it (a look answers `not_found`).
    #[test]
    fn open_claude_refuses_a_network_folder_before_it_looks() {
        let r = rig(|_| Ok(json!({"tab": "t9"})), false, &[]);
        let d = r.d.with_first_shell(Arc::new(|| Err("no shell".into())));
        #[cfg(windows)]
        let remote = [
            r"\\host.invalid\share",
            "//host.invalid/share",
            r"\\?\UNC\host.invalid\share",
            r"\\.\C:\..\UNC\host.invalid\s",
        ];
        #[cfg(not(windows))]
        let remote = ["//host.invalid/share", "/net/host.invalid/share"];
        for folder in remote {
            let e = d
                .call(
                    &agent_in_tab(),
                    Method::OpenClaudeHere,
                    json!({"folder": folder}),
                )
                .unwrap_err();
            assert_eq!(e.code, code::BAD_PARAMS, "{folder}: {}", e.message);
            assert!(e.message.contains("network"), "{folder}: {}", e.message);
        }
    }

    /// Rule 1827: five new Claudes at once, then one every 12 seconds; an ask that opened nothing is not counted.
    #[test]
    fn open_claude_has_a_limit_that_only_opened_tabs_use_up() {
        let busy = Arc::new(AtomicBool::new(true));
        let b2 = busy.clone();
        let r = rig(
            move |_| {
                if b2.load(Ordering::SeqCst) {
                    Err(CtlError::new(code::BUSY, "saved tabs"))
                } else {
                    Ok(json!({"tab": "t9"}))
                }
            },
            false,
            &[],
        );
        let d = r.d.with_clock(still).with_first_shell(Arc::new(|| {
            Ok(flare_shells::first::Picked {
                id: "pwsh".into(),
                name: "PowerShell 7".into(),
                instead_of: None,
            })
        }));
        let tmp = tempfile::tempdir().unwrap();
        let ask = json!({"folder": tmp.path().to_string_lossy()});
        let call = |ctx: &CallContext| d.call(ctx, Method::OpenClaudeHere, ask.clone());
        for _ in 0..20 {
            assert_eq!(code_of(call(&agent_in_tab())), code::BUSY);
        }
        busy.store(false, Ordering::SeqCst);
        for _ in 0..5 {
            call(&agent_in_tab()).unwrap();
        }
        let outside = CallContext {
            tab: None,
            ..agent_in_tab()
        };
        for ctx in [agent_in_tab(), outside] {
            assert_eq!(code_of(call(&ctx)), code::RATE_LIMITED);
        }
    }

    /// Rule 1827: an ask the window never took answers `busy` (the command asks again) and can open nothing later; one it
    /// took and did not answer in time stays `timeout`, so no message is ever sent twice.
    #[test]
    fn a_timed_out_open_claude_is_asked_again_only_when_the_window_did_not_take_it() {
        for taken in [false, true] {
            let kept: Arc<Mutex<Option<Arc<AtomicBool>>>> = Arc::default();
            let k2 = kept.clone();
            let r = rig(
                move |op| {
                    if let CtlOp::OpenClaude { claim, .. } = op {
                        claim.store(taken, Ordering::SeqCst);
                        *k2.lock().unwrap() = Some(Arc::clone(claim));
                    }
                    Err(CtlError::new(code::TIMEOUT, "late"))
                },
                false,
                &[],
            );
            let d = r.d.with_first_shell(Arc::new(|| {
                Ok(flare_shells::first::Picked {
                    id: "pwsh".into(),
                    name: "PowerShell 7".into(),
                    instead_of: None,
                })
            }));
            let tmp = tempfile::tempdir().unwrap();
            let ask = json!({"folder": tmp.path().to_string_lossy()});
            let want = if taken { code::TIMEOUT } else { code::BUSY };
            assert_eq!(
                code_of(d.call(&agent_in_tab(), Method::OpenClaudeHere, ask)),
                want
            );
            let claim = kept.lock().unwrap().take().expect("the ask");
            assert!(
                claim.load(Ordering::SeqCst),
                "the window cannot take it now"
            );
        }
    }

    /// Rule 1326: `install.staged` reads the stage on the worker, says its commit and signer, holds an agent on macOS to
    /// a Developer ID build (before the window hears of it), and hands the window the stage's signature to arm. A run
    /// that is no installed copy neither lists it nor installs anything.
    #[test]
    fn install_staged_reports_the_stage_and_its_signer_and_arms_only_a_developer_id_build() {
        use crate::appctl::staged_glue::{StagedLook, StagedProbe};
        use flare_update::signing::Signing;
        let look = |signing: Signing| StagedLook {
            commit: "65273b3c9b148ffac563d7ec2616eb1f77557c5c".into(),
            built_at: "2026-11-20T07:38:41Z".into(),
            sig: "sig-1".into(),
            signing,
        };
        let probe = |l: Option<StagedLook>| -> StagedProbe { Arc::new(move || Ok(l.clone())) };
        let dev = Signing::DeveloperId {
            authority: "Developer ID Application: MAX AUBERT (WV7BY8CUM8)".into(),
            team: Some("WV7BY8CUM8".into()),
        };
        let c = agent_in_tab();
        // A Developer ID build: the window arms the stage it was read as.
        let seen_sig = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen_sig.clone();
        let r = rig(
            move |op| match op {
                CtlOp::InstallStaged { sig, check } => {
                    s2.lock().unwrap().push((sig.clone(), *check));
                    Ok(json!({"state": if *check { "staged" } else { "armed" }}))
                }
                _ => Ok(json!({})),
            },
            false,
            &[],
        );
        let ops = r.ops.clone();
        let d = r.d.with_staged(probe(Some(look(dev.clone()))), true);
        assert!(d.capabilities().contains(&Method::InstallStaged));
        let v = d.call(&c, Method::InstallStaged, json!({})).unwrap();
        assert_eq!(v["state"], "armed");
        assert_eq!(v["commit"], "65273b3c9b148ffac563d7ec2616eb1f77557c5c");
        assert_eq!(v["short"], "65273b3");
        assert_eq!(v["signed"], "developer-id");
        assert_eq!(v["developer_id"], true);
        assert_eq!(v["signer"], "Developer ID (WV7BY8CUM8)");
        let v = d
            .call(&c, Method::InstallStaged, json!({"check": true}))
            .unwrap();
        assert_eq!(v["state"], "staged");
        assert_eq!(
            *seen_sig.lock().unwrap(),
            [("sig-1".to_string(), false), ("sig-1".to_string(), true)]
        );
        assert_eq!(ops.lock().unwrap().len(), 2);
        for bad in [json!({"check": "yes"}), json!({"now": true})] {
            assert_eq!(
                code_of(d.call(&c, Method::InstallStaged, bad.clone())),
                code::BAD_PARAMS,
                "{bad}"
            );
        }
        // An ad hoc build on a Mac: refused before the window hears of it; a check still reports it.
        let r = rig(|_| Ok(json!({"state": "staged"})), false, &[]);
        let ops = r.ops.clone();
        let d = r.d.with_staged(probe(Some(look(Signing::AdHoc))), true);
        let v = d.call(&c, Method::InstallStaged, json!({})).unwrap();
        assert_eq!(v["state"], "refused");
        assert_eq!(v["signed"], "ad-hoc");
        assert_eq!(v["developer_id"], false);
        assert!(
            v["why"]
                .as_str()
                .unwrap()
                .contains("not signed with Developer ID"),
            "{v}"
        );
        assert!(ops.lock().unwrap().is_empty(), "nothing armed");
        let v = d
            .call(&c, Method::InstallStaged, json!({"check": true}))
            .unwrap();
        assert_eq!(v["state"], "staged");
        // Windows has no Developer ID: a stage there is armed as it is.
        let r = rig(|_| Ok(json!({"state": "armed"})), false, &[]);
        let not_checked = Signing::NotChecked {
            why: "Windows builds carry no Developer ID".into(),
        };
        let d = r.d.with_staged(probe(Some(look(not_checked))), false);
        let v = d.call(&c, Method::InstallStaged, json!({})).unwrap();
        assert_eq!(
            (v["state"].as_str(), v["signed"].as_str()),
            (Some("armed"), Some("not-checked"))
        );
        // Nothing staged.
        let r = rig(|_| Ok(json!({})), false, &[]);
        let ops = r.ops.clone();
        let d = r.d.with_staged(probe(None), true);
        let v = d.call(&c, Method::InstallStaged, json!({})).unwrap();
        assert_eq!(v["state"], "none");
        assert!(ops.lock().unwrap().is_empty());
        // No installed copy.
        let bare = rig(|_| Ok(json!({})), false, &[]);
        assert!(!bare.d.capabilities().contains(&Method::InstallStaged));
        let v = bare.d.call(&c, Method::InstallStaged, json!({})).unwrap();
        assert_eq!(v["state"], "refused");
        assert!(v["why"].as_str().unwrap().contains("not an installed copy"));
        assert!(bare.ops.lock().unwrap().is_empty());
    }

    /// `remote.open` names a host folder: absolute, there on the disk (asked on the worker), with a resume id that is a
    /// session id. Only then does the window open a tab.
    #[test]
    fn remote_open_checks_the_host_folder_and_the_resume_id_first() {
        let (d, ops, _) = remote_rig();
        let c = bridge(1);
        let dir = tempfile::tempdir().unwrap();
        let here = dir.path().to_string_lossy().into_owned();
        let gone = dir.path().join("gone").to_string_lossy().into_owned();
        assert_eq!(
            code_of(d.call(&c, Method::RemoteOpen, json!({"folder": "relative\\x"}))),
            code::BAD_PARAMS
        );
        assert_eq!(
            code_of(d.call(&c, Method::RemoteOpen, json!({"folder": gone}))),
            code::NOT_FOUND
        );
        assert_eq!(
            code_of(d.call(
                &c,
                Method::RemoteOpen,
                json!({"folder": here, "resume": "--evil"})
            )),
            code::BAD_PARAMS
        );
        // Rule 1210: an open id is a short plain word.
        for bad in [json!(""), json!("a b"), json!("x".repeat(65)), json!(7)] {
            assert_eq!(
                code_of(d.call(
                    &c,
                    Method::RemoteOpen,
                    json!({"folder": here, "open_id": bad})
                )),
                code::BAD_PARAMS,
                "{bad}"
            );
        }
        assert!(ops.lock().unwrap().is_empty());
        assert!(
            d.call(&c, Method::RemoteOpen, json!({"folder": here}))
                .is_ok()
        );
        assert!(
            d.call(
                &c,
                Method::RemoteOpen,
                json!({"folder": here, "resume": "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e5f"})
            )
            .is_ok()
        );
        assert!(
            d.call(
                &c,
                Method::RemoteOpen,
                json!({"folder": here, "open_id": "a1-B2_c3".repeat(8)})
            )
            .is_ok()
        );
        assert_eq!(
            *ops.lock().unwrap(),
            [
                "CtlOp::RemoteOpen",
                "CtlOp::RemoteOpen",
                "CtlOp::RemoteOpen"
            ]
        );
    }

    /// A dispatcher whose window says what its workers need, with a Claude folder of the test's own.
    fn past_rig(claude: &std::path::Path) -> (AppDispatcher, Arc<Mutex<Vec<String>>>) {
        let facts = crate::past_host::tests::facts(claude).to_json();
        let r = rig(
            move |op| match op {
                CtlOp::RemotePast => Ok(facts.clone()),
                _ => Ok(json!({"ok": true})),
            },
            false,
            &[],
        );
        let host = crate::remote_host::RemoteHost::with_key(BRIDGE_KEY.into());
        host.past().set(crate::past_host::tests::deps(|_| true));
        let mut d = r.d.with_remote(host);
        d.clock = still;
        (d, r.ops)
    }

    #[test]
    fn remote_sessions_checks_every_param_and_never_repeats_the_words() {
        use crate::past_host::tests::{id, transcript};
        let tmp = tempfile::tempdir().unwrap();
        transcript(tmp.path(), 1, "a needle in it");
        let (d, ops) = past_rig(tmp.path());
        let c = bridge(1);
        for bad in [
            json!({"folder": "relative"}),
            json!({"folder": "C:\\a\nb"}),
            json!({"folder": 7}),
            json!({"words": "x".repeat(201)}),
            json!({"words": 7}),
            json!({"limit": "9"}),
            json!({"search": "a b"}),
            json!({"path": "C:\\a"}),
        ] {
            let e = d.call(&c, Method::RemoteSessions, bad.clone()).unwrap_err();
            assert_eq!(e.code, code::BAD_PARAMS, "{bad}");
        }
        assert!(ops.lock().unwrap().is_empty(), "the window heard of none");
        let e = d
            .call(&c, Method::RemoteSessions, json!({"words": "q"}))
            .unwrap_err();
        assert_eq!(e.code, code::BAD_PARAMS);
        assert!(!e.message.contains('q'));
        let v = d
            .call(
                &c,
                Method::RemoteSessions,
                json!({"words": "needle", "limit": 1000}),
            )
            .unwrap();
        assert_eq!(v["sessions"][0]["id"], id(1));
        let v = d
            .call(&c, Method::RemoteSessions, json!({"words": "nothing here"}))
            .unwrap();
        assert_eq!(v["sessions"], json!([]));
        let mut limited = false;
        for _ in 0..20 {
            limited |= d
                .call(&c, Method::RemoteSessions, json!({"limit": 1}))
                .is_err_and(|e| e.code == code::RATE_LIMITED);
        }
        assert!(limited);
        assert!(d.call(&c, Method::RemotePlaces, json!({})).is_ok());
        assert_eq!(
            code_of(d.call(&c, Method::RemotePlaces, json!({"path": "x"}))),
            code::BAD_PARAMS
        );
        for m in [Method::RemoteSessions, Method::RemotePlaces] {
            assert_eq!(Method::parse(m.name()), Some(m));
            assert!(d.capabilities().contains(&m), "{}", m.name());
        }
    }

    /// A picked past session is looked at on the worker before the window hears of it; a plain open is as it was.
    #[test]
    fn remote_open_of_a_past_session_is_checked_on_the_host() {
        use crate::past_host::tests::id;
        let tmp = tempfile::tempdir().unwrap();
        let (d, ops) = past_rig(tmp.path());
        let c = bridge(1);
        let here = tmp.path().to_string_lossy().into_owned();
        let open = |more: Value| {
            let mut p = json!({"folder": here, "resume": id(1), "past": true});
            for (k, v) in more.as_object().unwrap() {
                p[k] = v.clone();
            }
            d.call(&c, Method::RemoteOpen, p)
        };
        for bad in [
            json!({"resume": null}),
            json!({"resume": "codex"}),
            json!({"past": "yes"}),
            json!({"account": "../../x"}),
            json!({"account": "3fa9c2d1", "past": false}),
        ] {
            assert_eq!(code_of(open(bad.clone())), code::BAD_PARAMS, "{bad}");
        }
        assert!(ops.lock().unwrap().is_empty());
        let e = open(json!({"account": "3fa9c2d1"})).unwrap_err();
        assert_eq!(e.message, crate::past_sessions::Why::AccountRemoved.words());
        assert_eq!(*ops.lock().unwrap(), ["CtlOp::RemotePast"]);
        assert!(open(json!({})).is_ok());
        assert_eq!(
            ops.lock().unwrap()[1..],
            ["CtlOp::RemotePast", "CtlOp::RemoteResume"]
        );
    }

    /// Rule 1307: `remote.find` takes one open id, a short plain word as `remote.open` checks it, and asks the window
    /// only then. No grant but the remote one reaches it.
    #[test]
    fn remote_find_answers_only_for_a_known_open_id() {
        let (d, ops, _) = remote_rig();
        let c = bridge(1);
        for bad in [
            json!({}),
            json!({"open_id": ""}),
            json!({"open_id": "a b"}),
            json!({"open_id": "x".repeat(65)}),
            json!({"open_id": 7}),
            json!({"open_id": "o-1", "tab": "t1"}),
        ] {
            assert_eq!(
                code_of(d.call(&c, Method::RemoteFind, bad.clone())),
                code::BAD_PARAMS,
                "{bad}"
            );
        }
        assert!(ops.lock().unwrap().is_empty());
        let _ = d.call(&c, Method::RemoteFind, json!({"open_id": "x".repeat(64)}));
        assert_eq!(*ops.lock().unwrap(), ["CtlOp::RemoteFind"]);
        assert_eq!(Method::parse("remote.find"), Some(Method::RemoteFind));
    }

    /// Remote sessions PR 7: `~` alone is the host's home folder (the + menu's shell on a machine, whose home the viewer
    /// does not know); `~/x` is still no host path.
    #[test]
    fn remote_open_reads_a_lone_tilde_as_the_hosts_home() {
        let (mut d, ops, _) = remote_rig();
        let dir = tempfile::tempdir().unwrap();
        let c = bridge(1);
        d.home = dir.path().join("gone").to_string_lossy().into_owned();
        assert_eq!(
            code_of(d.call(&c, Method::RemoteOpen, json!({"folder": "~"}))),
            code::NOT_FOUND
        );
        d.home = dir.path().to_string_lossy().into_owned();
        assert!(
            d.call(&c, Method::RemoteOpen, json!({"folder": "~"}))
                .is_ok()
        );
        assert_eq!(
            code_of(d.call(&c, Method::RemoteOpen, json!({"folder": "~/x"}))),
            code::BAD_PARAMS
        );
        assert_eq!(*ops.lock().unwrap(), ["CtlOp::RemoteOpen"]);
    }

    /// Rule 1282: `remote.ls` with `~` alone, or with no path, lists the host's home and names it by its real path (the
    /// viewer's folder browser starts there and builds its crumbs from that path); `~/x` is still no host path.
    #[test]
    fn remote_ls_reads_a_lone_tilde_as_the_hosts_home() {
        let (mut d, ops, _) = remote_rig();
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("Documents")).unwrap();
        d.home = dir.path().to_string_lossy().into_owned();
        let c = bridge(1);
        for params in [json!({"path": "~"}), json!({})] {
            let v = d.call(&c, Method::RemoteLs, params.clone()).unwrap();
            assert_eq!(v["path"], json!(d.home), "{params}");
            assert_eq!(v["entries"][0]["name"], "Documents", "{params}");
            assert_eq!(v["entries"][0]["dir"], true, "{params}");
        }
        assert_eq!(
            code_of(d.call(&c, Method::RemoteLs, json!({"path": "~/x"}))),
            code::BAD_PARAMS
        );
        d.home = dir.path().join("gone").to_string_lossy().into_owned();
        assert_eq!(
            code_of(d.call(&c, Method::RemoteLs, json!({"path": "~"}))),
            code::NOT_FOUND
        );
        assert!(ops.lock().unwrap().is_empty(), "nothing reached the window");
    }

    /// `remote.ls` lists one host folder on the worker: folders first, then by name, bounded.
    #[test]
    fn remote_ls_lists_folders_first_and_only_names() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("zeta")).unwrap();
        std::fs::write(dir.path().join("Alpha.txt"), "a").unwrap();
        std::fs::write(dir.path().join("beta.txt"), "b").unwrap();
        let v = list_folder(dir.path()).unwrap();
        let names: Vec<(&str, bool)> = v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| (e["name"].as_str().unwrap(), e["dir"].as_bool().unwrap()))
            .collect();
        assert_eq!(
            names,
            [("zeta", true), ("Alpha.txt", false), ("beta.txt", false)]
        );
        assert_eq!(v["truncated"], false);
        for i in 0..(flare_ctl::remote::LS_MAX + 3) {
            std::fs::write(dir.path().join(format!("f{i:04}")), "").unwrap();
        }
        let v = list_folder(dir.path()).unwrap();
        assert_eq!(
            v["entries"].as_array().unwrap().len(),
            flare_ctl::remote::LS_MAX
        );
        assert_eq!(v["truncated"], true);
        assert_eq!(
            code_of(list_folder(&dir.path().join("nope"))),
            code::NOT_FOUND
        );
        let (d, ops, _) = remote_rig();
        assert_eq!(
            code_of(d.call(
                &bridge(1),
                Method::RemoteLs,
                json!({"path": "not/absolute"})
            )),
            code::BAD_PARAMS
        );
        assert!(ops.lock().unwrap().is_empty());
    }

    /// `remote.resize` is clamped, never refused, and reaches the window as one size.
    #[test]
    fn remote_resize_is_clamped_on_the_worker() {
        let r = rig(
            |op| match op {
                CtlOp::RemoteResize { cols, rows, .. } => Ok(json!({"cols": cols, "rows": rows})),
                _ => Ok(json!({})),
            },
            false,
            &[],
        );
        let d =
            r.d.with_remote(crate::remote_host::RemoteHost::with_key("k".into()));
        let v = d
            .call(
                &bridge(1),
                Method::RemoteResize,
                json!({"tab": "t1", "cols": 1, "rows": 99999}),
            )
            .unwrap();
        assert_eq!(
            (v["cols"].as_u64(), v["rows"].as_u64()),
            (Some(2), Some(500))
        );
        assert_eq!(
            code_of(d.call(
                &bridge(1),
                Method::RemoteResize,
                json!({"tab": "t1", "cols": "80", "rows": 24})
            )),
            code::BAD_PARAMS
        );
    }

    /// Rule 1211: `remote.resize` names the viewer's machine as the bridge's `hello` said it; an older bridge's own name,
    /// an empty name, an overlong one or one with a control character names none.
    #[test]
    fn remote_resize_names_the_viewer_the_bridge_said() {
        let r = rig(
            |op| match op {
                CtlOp::RemoteResize { viewer, .. } => Ok(json!({"viewer": viewer})),
                _ => Ok(json!({})),
            },
            false,
            &[],
        );
        let d =
            r.d.with_remote(crate::remote_host::RemoteHost::with_key("k".into()));
        let viewer = |client: String| {
            let ctx = CallContext {
                client,
                ..bridge(1)
            };
            d.call(
                &ctx,
                Method::RemoteResize,
                json!({"tab": "t1", "cols": 80, "rows": 24}),
            )
            .unwrap()["viewer"]
                .clone()
        };
        assert_eq!(viewer("Mac Mini".into()), json!("Mac Mini"));
        assert_eq!(
            viewer(crate::serve_remote::BRIDGE_CLIENT.into()),
            Value::Null
        );
        assert_eq!(viewer(String::new()), Value::Null);
        assert_eq!(viewer("a\u{7}b".into()), Value::Null);
        assert_eq!(
            viewer("m".repeat(flare_ctl::session::MAX_MACHINE_NAME + 1)),
            Value::Null
        );
    }

    // Remote sessions PR 4: `remote.status` and `remote.convo`.

    /// Rule 294: the window says its tabs' words; the worker numbers them, and the number stays while nothing changed.
    #[test]
    fn remote_status_is_the_windows_words_numbered_on_the_worker() {
        let words = Arc::new(Mutex::new("working"));
        let w2 = Arc::clone(&words);
        let r = rig(
            move |op| match op {
                CtlOp::RemoteStatus => Ok(
                    json!({"tabs": [{"tab": "t1", "state": *w2.lock().unwrap(), "kind": "claude"}]}),
                ),
                _ => Ok(json!({})),
            },
            false,
            &[],
        );
        let d =
            r.d.with_remote(crate::remote_host::RemoteHost::with_key("k".into()));
        let a = d.call(&bridge(1), Method::RemoteStatus, json!({})).unwrap();
        assert_eq!(a["tabs"][0]["state"], "working");
        let b = d.call(&bridge(1), Method::RemoteStatus, json!({})).unwrap();
        assert_eq!(a["seq"], b["seq"], "nothing changed, the same number");
        *words.lock().unwrap() = "question";
        let c = d.call(&bridge(1), Method::RemoteStatus, json!({})).unwrap();
        assert!(c["seq"].as_u64() > a["seq"].as_u64());
        assert_eq!(
            code_of(d.call(&bridge(1), Method::RemoteStatus, json!({"tab": "t1"}))),
            code::BAD_PARAMS
        );
        assert!(
            r.ops
                .lock()
                .unwrap()
                .iter()
                .all(|o| o == "CtlOp::RemoteStatus")
        );
    }

    /// Rule 303: `remote.fetch` reads a followed tab's file by the path its link names, from the folder the window says
    /// the tab is in, chunk by chunk; a file outside that folder (and the temp folder), or a tab nobody follows, is
    /// refused before anything is read.
    #[test]
    fn remote_fetch_reads_only_the_followed_tabs_folder_in_chunks() {
        use base64::Engine as _;
        let all = tempfile::tempdir().unwrap();
        let proj = all.path().join("proj");
        let secret = all.path().join("secret");
        std::fs::create_dir_all(proj.join("docs")).unwrap();
        std::fs::create_dir_all(&secret).unwrap();
        std::fs::write(proj.join("docs").join("a.md"), b"# hello").unwrap();
        std::fs::write(secret.join("key.txt"), b"no").unwrap();
        let folder = proj.to_string_lossy().into_owned();
        let r = rig(
            move |op| match op {
                CtlOp::SessionOf { .. } => Ok(json!({"folder": folder})),
                _ => Ok(json!({})),
            },
            false,
            &[],
        );
        // The host's temp folder is one of its own, so the test's folders are outside it.
        let host =
            crate::remote_host::RemoteHost::with_temp("k".into(), all.path().join("host-temp"));
        let d = r.d.with_remote(Arc::clone(&host));
        let fetch = |p: Value| d.call(&bridge(1), Method::RemoteFetch, p);
        assert_eq!(
            code_of(fetch(json!({"tab": "t1", "path": "docs/a.md"}))),
            code::NO_TAB
        );
        a_followed_tab(&host, "t1", 1);
        let v = fetch(json!({"tab": "t1", "path": "docs/a.md"})).unwrap();
        assert_eq!(
            (v["name"].as_str(), v["size"].as_u64(), v["chunks"].as_u64()),
            (Some("a.md"), Some(7), Some(1))
        );
        let data = base64::engine::general_purpose::STANDARD
            .decode(v["data"].as_str().unwrap())
            .unwrap();
        assert_eq!(data, b"# hello");
        // The host's temp folder is the one other place it reads.
        std::fs::create_dir_all(all.path().join("host-temp")).unwrap();
        let shot = all.path().join("host-temp").join("shot.png");
        std::fs::write(&shot, b"png").unwrap();
        let v = fetch(json!({"tab": "t1", "path": shot.to_string_lossy()})).unwrap();
        assert_eq!(v["name"], "shot.png");
        let outside = secret.join("key.txt").to_string_lossy().into_owned();
        for p in [
            json!({"tab": "t1", "path": outside}),
            json!({"tab": "t1", "path": "../secret/key.txt"}),
            json!({"tab": "t1", "path": "docs"}),
        ] {
            assert_eq!(code_of(fetch(p.clone())), code::NOT_FOUND, "{p}");
        }
        for p in [
            json!({"tab": "t1"}),
            json!({"tab": "t1", "path": "docs/a.md", "chunk": 1}),
            json!({"tab": "t1", "path": "docs/a.md", "raw": true}),
        ] {
            assert_eq!(code_of(fetch(p.clone())), code::BAD_PARAMS, "{p}");
        }
    }

    /// Rule 304: `remote.put` writes a followed tab's file into its upload folder on the host, under a clean name, and
    /// the last chunk answers the host path and that path quoted for the tab's shell; a tab nobody follows is refused.
    #[test]
    fn remote_put_lands_in_the_tabs_upload_folder_and_answers_a_quoted_path() {
        use base64::Engine as _;
        let enc = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        let temp = tempfile::tempdir().unwrap();
        let r = rig(|_| Ok(json!({"ok": true})), false, &[]);
        let host = crate::remote_host::RemoteHost::with_temp("k".into(), temp.path().into());
        let d = r.d.with_remote(Arc::clone(&host));
        let put = |p: Value| d.call(&bridge(1), Method::RemotePut, p);
        let first = json!({"tab": "t1", "name": "../shot%1.png", "chunk": 0, "chunks": 2, "data": enc(b"ab")});
        assert_eq!(code_of(put(first.clone())), code::NO_TAB);
        a_followed_tab(&host, "t1", 1);
        let v = put(first).unwrap();
        assert_eq!(
            (v["name"].as_str(), v["done"].as_bool()),
            (Some("shot_1.png"), Some(false))
        );
        assert!(v.get("host_path").is_none());
        let v = put(
            json!({"tab": "t1", "name": "shot_1.png", "chunk": 1, "chunks": 2, "data": enc(b"cd")}),
        )
        .unwrap();
        let path = std::path::PathBuf::from(v["host_path"].as_str().unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"abcd");
        assert_eq!(path.parent(), Some(host.uploads().folder("t1").as_path()));
        let paste = v["paste"].as_str().unwrap();
        assert!(
            paste.contains("shot_1.png") && paste.len() > path.to_string_lossy().len(),
            "quoted for the shell: {paste}"
        );
        assert_eq!(
            code_of(put(
                json!({"tab": "t1", "name": "x", "chunk": 0, "chunks": 1, "data": "not base64!"})
            )),
            code::BAD_PARAMS
        );
        // The tab closing takes its folder with it.
        let dir = host.uploads().folder("t1");
        host.forget_tab("t1");
        let t = Instant::now();
        while dir.exists() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10)); // sync-ok: test code only
        }
        assert!(!dir.exists(), "the closed tab's uploads are gone");
    }

    /// Rule 1213: `remote.put {folder: true}` makes the dropped folder in the tab's upload folder and answers its path
    /// quoted for the tab's shell; folders and files go inside it with `under`, a file there answers no paste, and a
    /// bad `folder` or `under` is refused. `remote.snapshot` takes `styled` as true or false only.
    #[test]
    fn remote_put_makes_a_dropped_folder_and_fills_it_and_a_snapshot_takes_styled() {
        use base64::Engine as _;
        let enc = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        let temp = tempfile::tempdir().unwrap();
        let r = rig(|_| Ok(json!({"ok": true})), false, &[]);
        let host = crate::remote_host::RemoteHost::with_temp("k".into(), temp.path().into());
        let d = r.d.with_remote(Arc::clone(&host));
        let put = |p: Value| d.call(&bridge(1), Method::RemotePut, p);
        assert_eq!(
            code_of(put(json!({"tab": "t1", "name": "my proj", "folder": true}))),
            code::NO_TAB
        );
        a_followed_tab(&host, "t1", 1);
        let v = put(json!({"tab": "t1", "name": "my proj", "folder": true})).unwrap();
        assert_eq!(v["name"], "my proj");
        let top = std::path::PathBuf::from(v["host_path"].as_str().unwrap());
        assert!(top.is_dir());
        assert_eq!(top.parent(), Some(host.uploads().folder("t1").as_path()));
        assert!(v["paste"].as_str().unwrap().contains("my proj"));
        let v =
            put(json!({"tab": "t1", "name": "src", "folder": true, "under": "my proj"})).unwrap();
        assert!(
            v.get("paste").is_none(),
            "only the dropped folder is pasted"
        );
        let v = put(json!({
            "tab": "t1", "name": "a.rs", "chunk": 0, "chunks": 1, "data": enc(b"x"), "under": "my proj/src"
        }))
        .unwrap();
        assert_eq!(v["done"], true);
        assert!(v.get("paste").is_none());
        assert_eq!(std::fs::read(top.join("src").join("a.rs")).unwrap(), b"x");
        for p in [
            json!({"tab": "t1", "name": "x", "folder": "yes"}),
            json!({"tab": "t1", "name": "x", "folder": true, "under": "../t2"}),
            json!({"tab": "t1", "name": "x", "folder": true, "under": "not made"}),
            json!({"tab": "t1", "name": "x", "chunk": 0, "chunks": 1, "data": "", "under": "my proj/../.."}),
        ] {
            assert_eq!(code_of(put(p.clone())), code::BAD_PARAMS, "{p}");
        }
        let snap = |p: Value| d.call(&bridge(1), Method::RemoteSnapshot, p);
        assert_eq!(
            code_of(snap(json!({"tab": "t1", "styled": "yes"}))),
            code::BAD_PARAMS
        );
        assert_ne!(
            code_of(snap(json!({"tab": "t1", "styled": true}))),
            code::BAD_PARAMS
        );
    }

    /// Rule 1215: a file the viewer says ran as a program (`exec: true` on its last chunk) is runnable on a Mac or Linux
    /// host, in the tab's folder and inside a dropped folder; one without it is not, a Windows host takes the param and
    /// changes nothing, and an `exec` that is no true or false is refused.
    #[test]
    fn remote_put_with_exec_makes_the_file_runnable_on_a_unix_host() {
        use base64::Engine as _;
        let enc = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        let temp = tempfile::tempdir().unwrap();
        let r = rig(|_| Ok(json!({"ok": true})), false, &[]);
        let host = crate::remote_host::RemoteHost::with_temp("k".into(), temp.path().into());
        let d = r.d.with_remote(Arc::clone(&host));
        let put = |p: Value| d.call(&bridge(1), Method::RemotePut, p);
        a_followed_tab(&host, "t1", 1);
        let path_of = |v: Value| std::path::PathBuf::from(v["host_path"].as_str().unwrap());
        let run = path_of(
            put(json!({"tab": "t1", "name": "run.sh", "chunk": 0, "chunks": 1, "data": enc(b"#!/bin/sh\n"), "exec": true}))
                .unwrap(),
        );
        let plain = path_of(
            put(json!({"tab": "t1", "name": "a.txt", "chunk": 0, "chunks": 1, "data": enc(b"a"), "exec": false}))
                .unwrap(),
        );
        let top = path_of(put(json!({"tab": "t1", "name": "proj", "folder": true})).unwrap());
        put(json!({
            "tab": "t1", "name": "gradlew", "chunk": 0, "chunks": 1, "data": enc(b"x"), "under": "proj", "exec": true
        }))
        .unwrap();
        assert_eq!(std::fs::read(&run).unwrap(), b"#!/bin/sh\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode();
            // Every reader may run it: at least its owner, whatever the host's umask left.
            assert_eq!(mode(&run) & 0o100, 0o100, "{:o}", mode(&run));
            assert_eq!((mode(&run) & 0o444) >> 2, mode(&run) & 0o111);
            assert_eq!(mode(&top.join("gradlew")) & 0o100, 0o100);
            assert_eq!(mode(&plain) & 0o111, 0);
        }
        #[cfg(not(unix))]
        assert!(plain.is_file() && top.join("gradlew").is_file());
        assert_eq!(
            code_of(put(
                json!({"tab": "t1", "name": "y", "chunk": 0, "chunks": 1, "data": "", "exec": "yes"})
            )),
            code::BAD_PARAMS
        );
    }

    /// Rule 297: the host finds the tab's transcript with its own Claude folder and sends numbered entries, never a
    /// path; a tab nobody follows is `no_tab`, and a tab with no session has no words.
    #[test]
    fn remote_convo_sends_the_hosts_transcript_as_numbered_entries_and_no_path() {
        const SID: &str = "33333333-3333-4333-8333-333333333333";
        let claude = tempfile::tempdir().unwrap();
        let folder = if cfg!(windows) {
            "C:\\Users\\max\\proj"
        } else {
            "/Users/max/proj"
        };
        let path = flare_convo::transcript_path_in(claude.path(), folder, SID).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            format!(
                "{}\n",
                json!({"type": "user", "message": {"role": "user", "content": "Fix the build"}})
            ),
        )
        .unwrap();
        let dir = claude.path().to_string_lossy().into_owned();
        let session = Arc::new(Mutex::new(Some(SID)));
        let s2 = Arc::clone(&session);
        let r = rig(
            move |op| match op {
                CtlOp::SessionOf { .. } => {
                    Ok(json!({"session": *s2.lock().unwrap(), "folder": folder, "claude_dir": dir}))
                }
                _ => Ok(json!({})),
            },
            false,
            &[],
        );
        let host = crate::remote_host::RemoteHost::with_key("k".into());
        let d = r.d.with_remote(Arc::clone(&host));
        assert_eq!(
            code_of(d.call(&bridge(1), Method::RemoteConvo, json!({"tab": "t1"}))),
            code::NO_TAB
        );
        a_followed_tab(&host, "t1", 1);
        let v = d
            .call(
                &bridge(1),
                Method::RemoteConvo,
                json!({"tab": "t1", "since": 0}),
            )
            .unwrap();
        assert_eq!(v["entries"][0]["seq"], 1);
        assert_eq!(v["entries"][0]["text"], "Fix the build");
        assert_eq!(v["reset"], false);
        let wire = v.to_string();
        assert!(!wire.contains(SID) && !wire.contains("jsonl") && !wire.contains("proj"));
        let again = d
            .call(
                &bridge(1),
                Method::RemoteConvo,
                json!({"tab": "t1", "since": 1}),
            )
            .unwrap();
        assert_eq!(again["entries"], json!([]));
        *session.lock().unwrap() = None;
        let none = d
            .call(
                &bridge(1),
                Method::RemoteConvo,
                json!({"tab": "t1", "since": 1}),
            )
            .unwrap();
        assert_eq!(
            (none["entries"].clone(), none["reset"].clone()),
            (json!([]), json!(true))
        );
    }

    // ---- the browser panel in remote tabs, host side ------------------------------------------------------------

    /// Every call of the agent that can go to the viewer, with params that pass, and some that cannot.
    fn web_calls() -> Vec<(Method, Value)> {
        vec![
            (
                Method::BrowserOpen,
                json!({"url": "http://localhost:5173/"}),
            ),
            (Method::BrowserNavigate, json!({"action": "reload"})),
            (Method::BrowserLook, json!({})),
            (Method::BrowserClick, json!({"ref": "e1"})),
            (Method::BrowserType, json!({"text": "hi", "ref": "e2"})),
            (
                Method::BrowserPress,
                json!({"key": "a", "modifiers": ["Control"]}),
            ),
            (Method::BrowserScroll, json!({"dy": 10})),
            (Method::BrowserWait, json!({"ms": 1})),
            (Method::BrowserEval, json!({"expression": "1"})),
            (
                Method::BrowserPoint,
                json!({"x": 1, "y": 2, "label": "here"}),
            ),
            (Method::PanelClose, json!({})),
            (Method::PanelState, json!({"tool": true})),
        ]
    }

    /// [`remote_rig`] with a clock that goes, so a call that gets no answer ends and a failed test does not hang.
    fn web_rig() -> (
        AppDispatcher,
        Arc<Mutex<Vec<String>>>,
        Arc<crate::remote_host::RemoteHost>,
    ) {
        let (mut d, ops, host) = remote_rig();
        d.clock = Instant::now;
        (d, ops, host)
    }

    /// Waits until the tab's viewer hears that a call waits, and takes it.
    fn take_one(d: &AppDispatcher, conn: u64) -> Value {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let v = d
                .call(
                    &bridge(conn),
                    Method::RemoteWebTake,
                    json!({"tab": "tab-1"}),
                )
                .expect("this connection takes the calls");
            if let Some(c) = v["calls"].get(0) {
                return c.clone();
            }
            assert!(Instant::now() < end, "no call came");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn web_ready(d: &AppDispatcher, conn: u64, on: bool) -> Result<Value, CtlError> {
        d.call(
            &bridge(conn),
            Method::RemoteWebReady,
            json!({"tab": "tab-1", "on": on}),
        )
    }

    /// No viewer says it takes browser calls yet, so an agent in a hidden tab a viewer follows hears exactly what it
    /// hears with no remote host at all: each call reaches the window as the same op, with the same answer. So it does
    /// again once a viewer that was ready is no more, and `remote.output` has no word of it.
    #[test]
    fn with_no_ready_viewer_a_hidden_tabs_agent_hears_what_it_always_heard() {
        let refuse = |op: &CtlOp| Err(CtlError::new(code::UNAVAILABLE, format!("{op:?}")));
        let plain = rig(refuse, false, &[]);
        let r = rig(refuse, false, &[]);
        let host = crate::remote_host::RemoteHost::with_key("k".into());
        let d = r.d.with_remote(Arc::clone(&host));
        a_followed_tab(&host, "tab-1", 1);
        let agent = ctx(Some("tab-1"), Grant::Agent { eval: true });
        let told = |d: &AppDispatcher| -> Vec<_> {
            web_calls()
                .into_iter()
                .chain([
                    (Method::BrowserOpen, json!({"url": "file:///x"})),
                    // Too long for a viewer, not for this window.
                    (
                        Method::BrowserPress,
                        json!({"key": "a", "modifiers": vec!["Shift"; 100_000]}),
                    ),
                ])
                .map(|(m, p)| {
                    let e = d.call(&agent, m, p).expect_err("the window refuses");
                    (m.name(), e.code, e.message)
                })
                .collect()
        };
        let want = told(&plain.d);
        assert_eq!(told(&d), want);
        web_ready(&d, 1, true).unwrap();
        web_ready(&d, 1, false).unwrap();
        assert_eq!(told(&d), want);
        assert_eq!(r.ops.lock().unwrap()[..13], plain.ops.lock().unwrap()[..]);
        let out = d
            .call(
                &bridge(1),
                Method::RemoteOutput,
                json!({"tab": "tab-1", "since": 0}),
            )
            .unwrap();
        let mut keys: Vec<&String> = out.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["data", "from", "gap", "tab", "to"]);
    }

    /// With a ready viewer each call goes there and not to the window: the method's own fields and nothing else of this
    /// computer, and the viewer's answer is the agent's.
    #[test]
    fn a_ready_viewer_gets_the_agents_browser_calls_and_its_answer_is_the_agents() {
        let (d, ops, host) = web_rig();
        a_followed_tab(&host, "tab-1", 1);
        web_ready(&d, 1, true).unwrap();
        let agent = ctx(Some("tab-1"), Grant::Agent { eval: true });
        for (m, p) in web_calls() {
            let mut sent = p.clone();
            sent["cwd"] = json!("C:\\work\\secret");
            let answer = std::thread::scope(|s| {
                let call = s.spawn(|| d.call(&agent, m, sent));
                let c = take_one(&d, 1);
                assert_eq!((c["method"].as_str(), &c["params"]), (Some(m.name()), &p));
                let left = c["left_ms"].as_u64().unwrap();
                let most = if m.name().starts_with("panel.") {
                    10_000
                } else {
                    55_000
                };
                assert!(left <= most && left > most - 8_000, "{} {left}", m.name());
                let v = d
                    .call(
                        &bridge(1),
                        Method::RemoteWebAnswer,
                        json!({
                            "tab": "tab-1", "id": c["id"], "part": 0, "parts": 1,
                            "text": json!({"result": {"did": m.name()}}).to_string(),
                        }),
                    )
                    .unwrap();
                assert_eq!(v, json!({"tab": "tab-1", "id": c["id"], "wanted": false}));
                call.join().unwrap()
            });
            assert_eq!(answer.unwrap(), json!({"did": m.name()}));
        }
        // A wrong call is refused here, and the viewer hears nothing of it.
        for (m, p) in [
            (Method::BrowserOpen, json!({"url": "file:///x"})),
            (Method::BrowserNavigate, json!({})),
            (Method::BrowserClick, json!({"ref": "e1", "x": 1})),
            (Method::BrowserPoint, json!({})),
            (
                Method::BrowserPress,
                json!({"key": "a", "modifiers": vec!["Shift"; 100_000]}),
            ),
        ] {
            assert_eq!(code_of(d.call(&agent, m, p)), code::BAD_PARAMS);
        }
        assert!(host.web().news("tab-1", Instant::now()).is_none());
        assert!(ops.lock().unwrap().is_empty(), "the window heard nothing");
    }

    /// Rule 1306: a plugin that names the tab must not learn that its session exists, so its calls never go to the
    /// viewer. Neither do the agent's other panels, its hooks' own questions, or a script while the switch here is off.
    #[test]
    fn only_the_agents_own_browser_calls_go_to_the_viewer() {
        let (d, ops, host) = web_rig();
        a_followed_tab(&host, "tab-1", 1);
        web_ready(&d, 1, true).unwrap();
        let plugin = Grant::Mod {
            id: "demo".into(),
            permissions: Permission::ALL.to_vec(),
            plugin: true,
        };
        let mut calls: Vec<(Grant, Method, Value)> = web_calls()
            .into_iter()
            .map(|(m, p)| (plugin.clone(), m, p))
            .collect();
        let agent = |m, p| (Grant::agent(), m, p);
        calls.extend([
            agent(Method::PanelState, json!({})),
            agent(Method::PanelState, json!({"tool": true, "context": true})),
            agent(Method::PanelState, json!({"tool": "yes"})),
            agent(
                Method::PanelOpen,
                json!({"kind": "web", "url": "https://a.example/"}),
            ),
            agent(Method::ViewText, json!({"text": "hi"})),
            agent(Method::BrowserEval, json!({"expression": "1"})),
        ]);
        let want = calls.len();
        for (g, m, p) in calls {
            let mut c = ctx(Some("tab-1"), g);
            c.conn = 0;
            d.call(&c, m, p).expect("the window answers");
        }
        assert_eq!(ops.lock().unwrap().len(), want);
        // An agent of another tab is not this tab's.
        let other = ctx(Some("tab-2"), Grant::agent());
        d.call(&other, Method::BrowserLook, json!({})).unwrap();
        assert_eq!(ops.lock().unwrap().len(), want + 1);
        assert!(host.web().news("tab-1", Instant::now()).is_none());
    }

    /// `remote.output` says that a call waits, and which ones to end once their agent went, on an answer with a gap too.
    /// A viewer that lost the tab is told so by `take`, in another word than one that never had it.
    #[test]
    fn remote_output_says_what_the_viewers_browser_is_asked_for() {
        let (d, _, host) = web_rig();
        a_followed_tab(&host, "tab-1", 1);
        assert_eq!(code_of(web_ready(&d, 2, true)), code::NO_TAB);
        let take = |conn| {
            d.call(
                &bridge(conn),
                Method::RemoteWebTake,
                json!({"tab": "tab-1"}),
            )
        };
        assert_eq!(code_of(take(1)), code::NO_TAB);
        web_ready(&d, 1, true).unwrap();
        // Another pooled connection polls (rule 286): the news is the tab's, not the connection's.
        let web = |since: u64| {
            let v = d
                .call(
                    &bridge(5),
                    Method::RemoteOutput,
                    json!({"tab": "tab-1", "since": since}),
                )
                .unwrap();
            assert_eq!(v["gap"], since != 0);
            v.get("web").cloned()
        };
        assert_eq!(web(0), None);
        let agent = agent_in_tab();
        std::thread::scope(|s| {
            let call = s.spawn(|| d.call(&agent, Method::BrowserLook, json!({})));
            while web(0).is_none() {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(web(99), Some(json!({"waiting": 1})));
            let id = take_one(&d, 1)["id"].clone();
            assert_eq!(web(0), None);
            agent.cancel.set();
            assert_eq!(code_of(call.join().unwrap()), code::UNAVAILABLE);
            let want = Some(json!({"waiting": 0, "cancel": [id]}));
            assert_eq!((web(0), web(99)), (want.clone(), want));
        });
        a_followed_tab(&host, "tab-1", 2);
        web_ready(&d, 2, true).unwrap();
        // The one that lost the tab takes nothing back by leaving.
        web_ready(&d, 1, false).unwrap();
        assert_eq!(code_of(take(1)), code::BUSY);
        assert!(take(2).is_ok());
    }

    #[test]
    fn a_waiting_browser_call_ends_when_flare_quits_or_the_viewer_goes() {
        let (d, _, host) = web_rig();
        a_followed_tab(&host, "tab-1", 1);
        let agent = agent_in_tab();
        let end = |go: &dyn Fn()| {
            web_ready(&d, 1, true).unwrap();
            std::thread::scope(|s| {
                let call = s.spawn(|| d.call(&agent, Method::BrowserLook, json!({})));
                take_one(&d, 1);
                go();
                call.join().unwrap().unwrap_err().message
            })
        };
        assert!(end(&|| d.client_gone(&bridge(1))).ends_with("look again"));
        a_followed_tab(&host, "tab-1", 1);
        assert_eq!(
            end(&|| d.stopping.store(true, Ordering::SeqCst)),
            "Flare is shutting down"
        );
    }

    /// A viewer that went silent asks for nothing any more, so the agent's own worker looks at the time: with nobody to
    /// take the call it ends after 8 s.
    #[test]
    fn a_browser_call_ends_by_itself_when_the_viewer_is_silent() {
        /// The time of the call, and 8 s later at every look after it.
        fn jumps() -> Instant {
            static ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            let later = ASKED.swap(true, Ordering::SeqCst);
            still() + Duration::from_secs(if later { 8 } else { 0 })
        }
        let (mut d, _, host) = web_rig();
        d.clock = jumps;
        a_followed_tab(&host, "tab-1", 1);
        web_ready(&d, 1, true).unwrap();
        let agent = agent_in_tab();
        let cancel = agent.cancel.clone();
        // So a call that never ends fails the test and does not hang it.
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(5));
            cancel.set();
        });
        let e = d.call(&agent, Method::BrowserLook, json!({})).unwrap_err();
        assert!(e.message.ends_with("nothing was done"), "{}", e.message);
    }

    /// Wrong params are `bad_params`, and nothing these methods answer closes the connection that follows the tab.
    #[test]
    fn the_viewers_browser_methods_check_their_params() {
        let (d, _, host) = web_rig();
        a_followed_tab(&host, "tab-1", 1);
        web_ready(&d, 1, true).unwrap();
        for (m, p) in [
            (Method::RemoteWebReady, json!({"tab": "tab-1"})),
            (Method::RemoteWebReady, json!({"tab": "tab-1", "on": 1})),
            (Method::RemoteWebReady, json!({"on": true})),
            (
                Method::RemoteWebReady,
                json!({"tab": "tab-1", "on": true, "eval": true}),
            ),
            (Method::RemoteWebTake, json!({"tab": "tab-1", "max": 1})),
            (
                Method::RemoteWebAnswer,
                json!({"tab": "tab-1", "id": "x", "part": 0, "parts": 1, "text": "", "more": 1}),
            ),
            (
                Method::RemoteWebAnswer,
                json!({"tab": "tab-1", "id": "", "part": 0, "parts": 1, "text": ""}),
            ),
            (
                Method::RemoteWebAnswer,
                json!({"tab": "tab-1", "part": 0, "parts": 1, "text": ""}),
            ),
            (
                Method::RemoteWebAnswer,
                json!({"tab": "tab-1", "id": "x".repeat(65), "part": 0, "parts": 1, "text": ""}),
            ),
            (
                Method::RemoteWebAnswer,
                json!({"tab": "tab-1", "id": "x", "part": -1, "parts": 1, "text": ""}),
            ),
            (
                Method::RemoteWebAnswer,
                json!({"tab": "tab-1", "id": "x", "part": 0, "parts": 1}),
            ),
        ] {
            assert_eq!(
                code_of(d.call(&bridge(1), m, p.clone())),
                code::BAD_PARAMS,
                "{p}"
            );
        }
        let v = d
            .call(
                &bridge(1),
                Method::RemoteWebAnswer,
                json!({"tab": "tab-1", "id": "x", "part": 9, "parts": 1, "text": "?"}),
            )
            .expect("a call that is over is no error");
        assert_eq!(v["wanted"], false);
    }

    // ---- device panel PR 5: the agent's `device.*` ---------------------------------------------------------------

    const SIM: &str = "sim/00000000-0000-4000-8000-000000000001";

    /// A rig whose window answers every device call with the tab it was posted for.
    fn device_tab_rig() -> Rig {
        let r = rig(
            |op| match op {
                CtlOp::DeviceAgent { tab, op, .. } => {
                    Ok(json!({"tab": tab, "op": format!("{op:?}")}))
                }
                CtlOp::TabCwd { .. } => Ok(json!({"cwd": "/nowhere"})),
                _ => Ok(json!({})),
            },
            false,
            &[],
        );
        Rig {
            d: r.d.with_device(true),
            ops: r.ops,
        }
    }

    /// The window as a real device controller over the fake, on the test's thread: each posted device call is handed
    /// to it there, as the UI thread would.
    struct DeviceWindow {
        d: Arc<AppDispatcher>,
        rx: mpsc::Receiver<CtlRequest>,
        dev: crate::device_ctl::DeviceCtl,
        panels: crate::panel_ctl::PanelCtl,
    }

    impl DeviceWindow {
        fn new(fake: flare_device::fake::FakeSource) -> Self {
            let (tx, rx) = mpsc::channel();
            let tx = Mutex::new(tx);
            let post: Post = Arc::new(move |m: UiMsg| {
                if let UiMsg::Ctl(CtlRequestBox(req)) = m {
                    let _ = tx.lock().unwrap().send(req);
                }
            });
            let ui_post: Post = Arc::new(|_| {});
            let mut panels = crate::panel_ctl::PanelCtl::new(Arc::clone(&ui_post));
            panels.set_device_offered(true);
            let d = AppDispatcher::new(
                post,
                Arc::new(|t| (t == "secret").then(|| "tab-1".to_string())),
                real_resolve(),
                "/home".into(),
                Arc::new(AtomicBool::new(false)),
            )
            .with_device(true);
            Self {
                d: Arc::new(d),
                rx,
                dev: crate::device_ctl::DeviceCtl::new(ui_post, std::rc::Rc::new(|| 0), Some(fake)),
                panels,
            }
        }

        fn sync(&mut self) {
            let effects = self
                .dev
                .update(&self.panels, Some("tab-1"), false, HashMap::new());
            for e in effects {
                match e {
                    crate::device_ctl::Effect::SetTarget { tab, target } => {
                        if !self.panels.set_device_target(&tab, &target) {
                            self.panels.show(&tab, PanelKind::Device, &target);
                        }
                    }
                    crate::device_ctl::Effect::Close(tab) => {
                        self.panels.close(&tab);
                    }
                    _ => {}
                }
            }
            let _ = self
                .dev
                .update(&self.panels, Some("tab-1"), false, HashMap::new());
        }

        /// One agent call from the tab, run through the dispatcher and the controller.
        fn call(&mut self, m: Method, p: Value) -> Result<Value, CtlError> {
            let d = Arc::clone(&self.d);
            let h = std::thread::spawn(move || d.call(&agent_in_tab(), m, p));
            if let Ok(req) = self.rx.recv_timeout(Duration::from_secs(5)) {
                match req.op {
                    CtlOp::DeviceAgent { tab, op, cancel } => {
                        self.dev.start_agent(crate::device_ctl::AgentCall {
                            tab,
                            req: op,
                            reply: req.reply,
                            cancel,
                            label: "Claude".into(),
                        });
                        self.sync();
                    }
                    CtlOp::TabCwd { .. } => {
                        let _ = req.reply.send(Ok(json!({"cwd": "/nowhere"})));
                    }
                    _ => {
                        let _ = req
                            .reply
                            .send(Err(CtlError::new(code::INTERNAL, "unexpected op")));
                    }
                }
            }
            h.join().unwrap()
        }
    }

    #[test]
    fn device_calls_act_on_the_callers_own_tab_only() {
        let r = device_tab_rig();
        for (m, p) in [
            (Method::DeviceLook, json!({})),
            (Method::DeviceTap, json!({"x": 10, "y": 20})),
            (Method::DeviceState, json!({})),
            (Method::DeviceBoot, json!({})),
        ] {
            let v = r.d.call(&agent_in_tab(), m, p).unwrap();
            assert_eq!(v["tab"], "tab-1", "{}", m.name());
        }
        // No tab named in the params can widen it: an unknown key is refused before the window hears of it.
        let n = r.ops.lock().unwrap().len();
        let e =
            r.d.call(
                &agent_in_tab(),
                Method::DeviceTap,
                json!({"x": 1, "y": 1, "tab": "tab-2"}),
            )
            .unwrap_err();
        assert_eq!(e.code, code::BAD_PARAMS);
        // A connection with no tab has no panel to act on.
        let e =
            r.d.call(&ctx(None, Grant::agent()), Method::DeviceLook, json!({}))
                .unwrap_err();
        assert_eq!(e.code, code::NO_TAB);
        assert_eq!(r.ops.lock().unwrap().len(), n, "nothing more was posted");
        // Bad params are named before the window is asked.
        for (m, p) in [
            (Method::DeviceTap, json!({})),
            (Method::DeviceTap, json!({"ref": "d1", "x": 1, "y": 2})),
            (Method::DeviceTap, json!({"ref": "e12"})),
            (Method::DeviceSwipe, json!({"from": {"x": 1, "y": 2}})),
            (Method::DeviceSwipe, json!({"direction": "sideways"})),
            (Method::DeviceType, json!({})),
            (Method::DevicePress, json!({"button": "menu"})),
            (
                Method::DevicePress,
                json!({"button": "home", "key": "return"}),
            ),
            (Method::DeviceLaunch, json!({"app": "rm -rf"})),
            (Method::DeviceBoot, json!({"target": "nope", "name": "x"})),
            (Method::DeviceInstall, json!({})),
        ] {
            let e = r.d.call(&agent_in_tab(), m, p.clone()).unwrap_err();
            assert_eq!(e.code, code::BAD_PARAMS, "{} {p}", m.name());
        }
        assert_eq!(r.ops.lock().unwrap().len(), n);
    }

    #[test]
    fn device_shutdown_is_forbidden_for_a_device_flare_did_not_boot() {
        use flare_device::source::DeviceState;
        let fake = flare_device::fake::FakeSource::new(vec![
            flare_device::fake::iphone(
                "00000000-0000-4000-8000-000000000001",
                "iPhone 18 Pro",
                DeviceState::Booted,
            )
            .unwrap(),
            flare_device::fake::iphone(
                "00000000-0000-4000-8000-000000000002",
                "iPhone 18",
                DeviceState::Shutdown,
            )
            .unwrap(),
        ]);
        let mut w = DeviceWindow::new(fake);
        // The person's own simulator (booted before Flare): the agent sees it, and may not shut it down.
        let v = w
            .call(Method::DeviceBoot, json!({"target": SIM}))
            .expect("shows the booted device");
        assert_eq!(v["already"], true);
        let e = w.call(Method::DeviceShutdown, json!({})).unwrap_err();
        assert_eq!(e.code, "forbidden", "{}", e.message);
        assert!(e.message.contains("did not boot"), "{}", e.message);
        assert!(
            w.dev.fake().unwrap().inputs().is_empty(),
            "nothing was sent"
        );
        // A device the agent booted through Flare is Flare's to shut down; the panel closes with it.
        let v = w
            .call(Method::DeviceBoot, json!({"name": "iPhone 18"}))
            .expect("boots");
        assert_eq!(v["booted"], true);
        let v = w
            .call(Method::DeviceShutdown, json!({}))
            .expect("shuts down");
        assert_eq!(v["shut_down"], "sim/00000000-0000-4000-8000-000000000002");
        assert!(w.panels.device_panels().iter().all(|(_, _, open)| !open));
    }

    /// A simulator `.app` with its Info.plist.
    fn sim_app(dir: &std::path::Path, name: &str, platform: &str) -> std::path::PathBuf {
        let app = dir.join(name);
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(
            app.join("Info.plist"),
            format!("<plist><key>CFBundleSupportedPlatforms</key><array><string>{platform}</string></array></plist>"),
        )
        .unwrap();
        app
    }

    #[test]
    fn device_install_outside_the_tab_folder_or_derived_data_is_forbidden() {
        let root = tempfile::tempdir().unwrap();
        let tab = root.path().join("project");
        let home = root.path().join("home");
        let derived = device::derived_data(&home);
        let elsewhere = root.path().join("elsewhere");
        for d in [&tab, &derived, &elsewhere] {
            std::fs::create_dir_all(d).unwrap();
        }
        let own = sim_app(&tab.join("build"), "Demo.app", "iPhoneSimulator");
        let built = sim_app(
            &derived.join("Demo-abc/Build/Products/Debug-iphonesimulator"),
            "Demo.app",
            "iPhoneSimulator",
        );
        let outside = sim_app(&elsewhere, "Other.app", "iPhoneSimulator");
        let device_build = sim_app(&tab, "Phone.app", "iPhoneOS");
        assert!(device::install_ok(&own, &tab, &derived).is_ok());
        assert!(
            device::install_ok(std::path::Path::new("build/Demo.app"), &tab, &derived).is_ok(),
            "relative to the tab's folder"
        );
        assert!(
            device::install_ok(&built, &tab, &derived).is_ok(),
            "DerivedData"
        );
        let e = device::install_ok(&outside, &tab, &derived).unwrap_err();
        assert_eq!(e.code, "forbidden");
        let e =
            device::install_ok(&tab.join("../elsewhere/Other.app"), &tab, &derived).unwrap_err();
        assert_eq!(e.code, "forbidden", "a .. out of the folder");
        let e = device::install_ok(&device_build, &tab, &derived).unwrap_err();
        assert_eq!(
            e.code,
            code::BAD_PARAMS,
            "a device build is no simulator build"
        );
        let e = device::install_ok(&tab.join("missing.app"), &tab, &derived).unwrap_err();
        assert_eq!(e.code, code::NOT_FOUND);
        // Through the channel: the tab's folder comes from the window, the check runs before the install is posted.
        let tab_s = tab.to_string_lossy().into_owned();
        let r = rig(
            move |op| match op {
                CtlOp::TabCwd { .. } => Ok(json!({"cwd": tab_s.clone()})),
                CtlOp::DeviceAgent { op, .. } => Ok(json!({"op": format!("{op:?}")})),
                _ => Ok(json!({})),
            },
            false,
            &[],
        );
        let mut d = r.d.with_device(true);
        d.home = home.to_string_lossy().into_owned();
        let e = d
            .call(
                &agent_in_tab(),
                Method::DeviceInstall,
                json!({"path": outside}),
            )
            .unwrap_err();
        assert_eq!(e.code, "forbidden");
        let v = d
            .call(
                &agent_in_tab(),
                Method::DeviceInstall,
                json!({"path": built}),
            )
            .unwrap();
        assert!(v["op"].as_str().unwrap().contains("Install"));
    }

    /// A zip at `path` holding `names`.
    fn zip_with(path: &std::path::Path, names: &[&str]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for n in names {
            z.start_file(*n, zip::write::SimpleFileOptions::default())
                .unwrap();
            std::io::Write::write_all(&mut z, b"x").unwrap();
        }
        z.finish().unwrap();
    }

    /// Android plan PR A5: an `.apk` installs from the tab's folder only (never DerivedData or elsewhere), and only an
    /// Android app: a zip with `AndroidManifest.xml`. The path handed on is the plain resolved one.
    #[test]
    fn device_install_takes_an_apk_from_the_tab_folder_only() {
        let root = tempfile::tempdir().unwrap();
        let tab = root.path().join("project");
        let derived = device::derived_data(&root.path().join("home"));
        let apk = tab.join("app/build/outputs/apk/debug/app-debug.apk");
        zip_with(&apk, &["AndroidManifest.xml", "classes.dex"]);
        let got = device::install_ok(
            std::path::Path::new("app/build/outputs/apk/debug/app-debug.apk"),
            &tab,
            &derived,
        )
        .expect("the tab's own .apk");
        assert!(
            got.is_absolute() && got.ends_with("app-debug.apk"),
            "{got:?}"
        );
        assert!(
            !got.to_string_lossy().starts_with(r"\\?\"),
            "a plain path for adb: {got:?}"
        );
        assert!(device::is_apk(&got));
        // Not from DerivedData, not from anywhere else.
        for other in [
            derived.join("x/app.apk"),
            root.path().join("elsewhere/app.apk"),
        ] {
            zip_with(&other, &["AndroidManifest.xml"]);
            let e = device::install_ok(&other, &tab, &derived).unwrap_err();
            assert_eq!(e.code, "forbidden", "{other:?}: {}", e.message);
        }
        // Not an Android app: no zip, or a zip with no manifest, or a folder.
        std::fs::write(tab.join("fake.apk"), b"not a zip").unwrap();
        let e = device::install_ok(&tab.join("fake.apk"), &tab, &derived).unwrap_err();
        assert_eq!(e.code, code::BAD_PARAMS, "{}", e.message);
        zip_with(&tab.join("empty.apk"), &["res/x.xml"]);
        let e = device::install_ok(&tab.join("empty.apk"), &tab, &derived).unwrap_err();
        assert!(e.message.contains("AndroidManifest.xml"), "{}", e.message);
        std::fs::create_dir_all(tab.join("dir.apk")).unwrap();
        let e = device::install_ok(&tab.join("dir.apk"), &tab, &derived).unwrap_err();
        assert_eq!(e.code, code::BAD_PARAMS);
        let e = device::install_ok(&tab.join("missing.apk"), &tab, &derived).unwrap_err();
        assert_eq!(e.code, code::NOT_FOUND);
    }

    /// Rule 1371 (tool side): `device.press` takes either source's buttons (the controller holds each to its device),
    /// and a name neither has is refused naming each source's list. `flare-mcp`'s lists are these.
    #[test]
    fn device_press_names_each_sources_own_buttons() {
        use flare_device::source::SourceKind;
        let names = |k: SourceKind| k.buttons().iter().map(|b| b.name()).collect::<Vec<_>>();
        assert_eq!(names(SourceKind::Sim), flare_mcp::SIM_BUTTONS);
        assert_eq!(names(SourceKind::Emu), flare_mcp::EMU_BUTTONS);
        let r = device_tab_rig();
        let e =
            r.d.call(
                &agent_in_tab(),
                Method::DevicePress,
                json!({"button": "menu"}),
            )
            .unwrap_err();
        assert_eq!(e.code, code::BAD_PARAMS);
        assert!(
            e.message.contains("a simulator has home, lock")
                && e.message
                    .contains("an Android emulator has home, back, recents, power"),
            "{}",
            e.message
        );
        for b in ["back", "recents", "power", "shake", "lock"] {
            assert!(
                r.d.call(&agent_in_tab(), Method::DevicePress, json!({"button": b}))
                    .is_ok(),
                "{b}"
            );
        }
        // A package name passes the params check too.
        assert!(
            r.d.call(
                &agent_in_tab(),
                Method::DeviceLaunch,
                json!({"app": "com.android.settings"})
            )
            .is_ok()
        );
        assert!(
            r.d.call(
                &agent_in_tab(),
                Method::DeviceBoot,
                json!({"target": "emu/Flare_Pixel"})
            )
            .is_ok()
        );
    }

    #[cfg(unix)]
    #[test]
    fn device_install_follows_symlinks_before_the_folder_check() {
        let root = tempfile::tempdir().unwrap();
        let tab = root.path().join("project");
        let derived = device::derived_data(&root.path().join("home"));
        let elsewhere = root.path().join("elsewhere");
        std::fs::create_dir_all(&tab).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        let outside = sim_app(&elsewhere, "Other.app", "iPhoneSimulator");
        // A link inside the tab's folder to an app outside it: refused, the link is followed first.
        let link = tab.join("Link.app");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let e = device::install_ok(&link, &tab, &derived).unwrap_err();
        assert_eq!(e.code, "forbidden", "{}", e.message);
        // A link to a folder that leads outside, used as a path's middle, too.
        std::os::unix::fs::symlink(&elsewhere, tab.join("out")).unwrap();
        let e = device::install_ok(&tab.join("out/Other.app"), &tab, &derived).unwrap_err();
        assert_eq!(e.code, "forbidden");
        // A tab folder that is itself a link still holds its own apps (the root is resolved too).
        let real_tab = root.path().join("real-project");
        std::fs::create_dir_all(&real_tab).unwrap();
        let own = sim_app(&real_tab, "Own.app", "iPhoneSimulator");
        let tab_link = root.path().join("tab-link");
        std::os::unix::fs::symlink(&real_tab, &tab_link).unwrap();
        let got = device::install_ok(&tab_link.join("Own.app"), &tab_link, &derived).unwrap();
        assert_eq!(
            got,
            std::fs::canonicalize(own).unwrap(),
            "the resolved path is what installs"
        );
    }

    #[test]
    fn panel_open_refuses_kind_device_and_names_device_boot() {
        let r = device_tab_rig();
        for g in [agent_in_tab(), ctx(Some("tab-1"), Grant::Ui)] {
            let e =
                r.d.call(&g, Method::PanelOpen, json!({"kind": "device"}))
                    .unwrap_err();
            assert_eq!(e.code, code::BAD_PARAMS);
            assert!(e.message.contains("device_boot"), "{}", e.message);
        }
        assert!(r.ops.lock().unwrap().is_empty(), "nothing was posted");
    }

    #[test]
    fn capabilities_list_device_only_on_a_mac_with_xcode() {
        let device = |caps: &[Method]| {
            caps.iter()
                .filter(|m| m.namespace() == flare_ctl::Namespace::Device)
                .count()
        };
        // Where the device panel does not work (Windows, an Intel Mac, no Xcode, a hidden host): none, and each call
        // answers `unavailable` with nothing posted.
        let r = rig(ok_all, false, FILES);
        assert_eq!(device(&r.d.capabilities()), 0);
        let e =
            r.d.call(&agent_in_tab(), Method::DeviceLook, json!({}))
                .unwrap_err();
        assert_eq!(e.code, code::UNAVAILABLE);
        assert!(e.message.contains("Xcode"), "{}", e.message);
        assert!(r.ops.lock().unwrap().is_empty());
        // The window says it works (Apple silicon, an Xcode, a window that shows): all twelve, `device.look` with them.
        let caps = r.d.with_device(true).capabilities();
        assert_eq!(device(&caps), 12);
        assert!(caps.contains(&Method::DeviceLook));
    }

    #[test]
    fn a_remote_or_hidden_session_gets_unavailable_and_nothing_boots() {
        let (d, ops, host) = remote_rig();
        let d = d.with_device(true);
        let _tail = a_followed_tab(&host, "tab-1", 7);
        for (m, p) in [
            (Method::DeviceBoot, json!({})),
            (Method::DeviceTap, json!({"x": 1, "y": 2})),
            (Method::DeviceList, json!({})),
        ] {
            let e = d.call(&agent_in_tab(), m, p).unwrap_err();
            assert_eq!(e.code, code::UNAVAILABLE, "{}", m.name());
            assert_eq!(e.message, crate::device_ctl::REMOTE_WORDS);
        }
        assert!(
            ops.lock().unwrap().is_empty(),
            "nothing was posted, so nothing boots"
        );
        // The remote link and the bridge never reach `device.*` at all (rule 1322).
        assert!(!Grant::Remote.may_call(Method::DeviceBoot));
        assert!(!Grant::Bridge.may_call(Method::DeviceBoot));
    }
}
