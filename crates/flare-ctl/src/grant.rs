//! Grants: who a connection is, and the pure rule that decides whether it may call a method.
//!
//! Six kinds. The **agent** grant is what a caller with no token gets (Claude Code through
//! `flare-mcp`): it can show content, drive its own tab's browser panel and put a badge or a progress
//! chip on its own tab, open a tab that shows a session on another machine (`open.remote`, rule 299) or a new Claude
//! in a folder here with a first message (`open.claude`, rule 1827: the command line's, no agent tool), and nothing
//! else (rule S3): it never types into a shell, that tab's included, reads a session or keeps a store.
//! A **mod** grant is exactly the permissions its manifest declared and the user accepted (S5), plus its own store.
//! The **ui** grant is the app's own code, called in-process; it is never issued over the pipe, so
//! no token can mean ui.
//! The **remote** grant is the other machine's Flare on a remote link (remote sessions, 2026-11-12): it is issued
//! only to a connection that came in on `flare --serve-remote`'s own stdio and said `remote.hello`, never on the
//! pipe, never from a token and never for "no token" (rule 276). It enters the `remote` namespace and nothing else.
//! The **bridge** grant (rule 284) and the **lister** grant (issue #61) are each issued for one secret of the running
//! Flare's own profile, never for "no token": the first relays a remote link, the second reads the list of the tabs.

use crate::method::{Method, Namespace};
use crate::proto::{CtlError, code};
use serde::{Deserialize, Serialize};

/// A manifest permission of a mod.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Panel,
    View,
    Browser,
    /// `browser.eval`, on top of `browser`. Off for the agent unless the user turns it on (S4).
    Eval,
    Convo,
    Tools,
    /// Badges and progress on a tab (`tabs.badge.*`, `tabs.progress.*`). The agent holds it for its own tab;
    /// a protocol 1 mod cannot ask for it (`flare_mods::manifest::ASKABLE_V1` leaves it out), a plugin can.
    Decorate,
    /// Every tab, not only the one that shows the plugin: see them all and act on any of them.
    Tabs,
    /// The plugin's own sections in the sidebar (`sidebar.*`).
    Sidebar,
    /// The plugin's buttons and menu items, and their click events (`actions.*`), and its short notices under the title
    /// bar (`notice.show`, the answer to a click).
    Actions,
    /// The plugin's strip under a tab's terminal (`bar.*`).
    Bar,
    /// Read the conversation of Claude sessions (`session.*`, and the `session` event).
    Sessions,
    /// Type into a tab's shell (`tabs.input`). Full control, and never the agent's (rules 2 and 188).
    Input,
    /// The plugin's pages may reach the internet. No method of its own: it changes the pages' policy.
    Network,
    /// Flare starts the plugin's helper program. Full control, and no method of its own.
    Process,
    /// How an agent's tab icon moves while it works (`agents.motion.*`): a motion from Flare's fixed list, never the
    /// agent's artwork or marks (owner decision 2026-10-26, amending design 13). Plugins only.
    #[serde(rename = "agent-looks")]
    AgentLooks,
    /// Fill a saved login into a tab's web page after the person approves each fill in Flare's own dialog
    /// (`browser.fill`, `browser.fill.page`), and ask the person for a secret in Flare's own masked field
    /// (`secret.ask`). Plugins only, never the agent's: the values go to the page, never to the agent.
    Fill,
    /// Flare's whole top bar in a colour from Flare's own list (`chrome.tint`, 2026-12-16): a name, never a hex.
    /// Plugins only.
    Chrome,
    /// Holds back the programs in Flare's tabs (`limits.set`, `limits.clear`, 2026-12-16): a CPU cap and low
    /// priorities, lifted when the plugin asks or is turned off. Plugins only.
    Limits,
}

impl Permission {
    /// Every permission, in documentation order.
    pub const ALL: [Permission; 19] = [
        Permission::Panel,
        Permission::View,
        Permission::Browser,
        Permission::Eval,
        Permission::Convo,
        Permission::Tools,
        Permission::Decorate,
        Permission::Tabs,
        Permission::Sidebar,
        Permission::Actions,
        Permission::Bar,
        Permission::Sessions,
        Permission::Input,
        Permission::Network,
        Permission::Process,
        Permission::AgentLooks,
        Permission::Fill,
        Permission::Chrome,
        Permission::Limits,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Permission::Panel => "panel",
            Permission::View => "view",
            Permission::Browser => "browser",
            Permission::Eval => "eval",
            Permission::Convo => "convo",
            Permission::Tools => "tools",
            Permission::Decorate => "decorate",
            Permission::Tabs => "tabs",
            Permission::Sidebar => "sidebar",
            Permission::Actions => "actions",
            Permission::Bar => "bar",
            Permission::Sessions => "sessions",
            Permission::Input => "input",
            Permission::Network => "network",
            Permission::Process => "process",
            Permission::AgentLooks => "agent-looks",
            Permission::Fill => "fill",
            Permission::Chrome => "chrome",
            Permission::Limits => "limits",
        }
    }

    pub fn parse(name: &str) -> Option<Permission> {
        Permission::ALL.into_iter().find(|p| p.name() == name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Grant {
    /// No token. `eval` is the user's switch for `browser.eval` (default off).
    Agent { eval: bool },
    /// A mod's token: exactly these permissions. `plugin` is true for a protocol 2 plugin, false for a protocol 1
    /// mod, which keeps exactly what it had (no store).
    Mod {
        id: String,
        permissions: Vec<Permission>,
        plugin: bool,
    },
    /// The app's own UI, in-process only.
    Ui,
    /// The other machine's Flare on a remote link: the serve stdio path only (rule 276). It holds no permission a
    /// mod could ask for, and reaches the `remote.*` methods only: no shell input, setting, mod, browser or eval.
    Remote,
    /// The host's own `flare --serve-remote` process on the pipe (remote sessions PR 2): the bridge that relays a remote
    /// link's `remote.*` calls to the running Flare. Issued only for the bridge key, a secret the running Flare writes
    /// into its own profile at start (owner-only, new every start), never for "no token" (rule 284). It reaches the
    /// `remote.*` methods but `remote.hello` (the link's greeting is the serve process's own) and nothing else.
    Bridge,
    /// The person's own `flare sessions` command (issue #61). Issued only for the list key, a secret the running Flare
    /// writes into its own profile at start (owner-only, new every start), never for "no token": that is the agent's way
    /// in, and the agent reads no other tab (S3). It reaches `hello` and `sessions.list` and nothing else.
    Lister,
}

impl Grant {
    /// The agent grant with the default switches.
    pub fn agent() -> Grant {
        Grant::Agent { eval: false }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Grant::Agent { .. } => "agent",
            Grant::Mod { .. } => "mod",
            Grant::Ui => "ui",
            Grant::Remote => "remote",
            Grant::Bridge => "bridge",
            Grant::Lister => "lister",
        }
    }

    /// The permission names this grant holds, for the `hello` answer.
    pub fn permission_names(&self) -> Vec<&'static str> {
        match self {
            Grant::Agent { eval } => {
                let mut v = vec!["panel", "view", "browser", "convo", "decorate"];
                if *eval {
                    v.push("eval");
                }
                v
            }
            Grant::Mod { permissions, .. } => permissions.iter().map(|p| p.name()).collect(),
            Grant::Ui => Permission::ALL
                .iter()
                .map(|p| p.name())
                .chain(["ui"])
                .collect(),
            // Not a manifest permission: a name for the `remote` namespace, which no mod can ask for.
            Grant::Remote | Grant::Bridge => vec!["remote"],
            // No manifest permission either: a name for the `sessions.list` namespace.
            Grant::Lister => vec!["session-list"],
        }
    }

    /// Whether this grant may name a tab other than its own in a call: the app, and a plugin that holds `tabs`.
    /// The agent and every other plugin act on the tab they sit in only (a plugin's background page, which sits in
    /// none, then acts on no tab). The app's dispatcher asks it for the decor methods, a plugin's own panel and the
    /// wide `tabs.list` (plugins phase 3).
    pub fn may_act_on_any_tab(&self) -> bool {
        match self {
            Grant::Ui => true,
            Grant::Agent { .. } | Grant::Remote | Grant::Bridge | Grant::Lister => false,
            Grant::Mod { permissions, .. } => permissions.contains(&Permission::Tabs),
        }
    }

    /// Whether the wide `tabs.list` may carry each tab's pending question (question bridge, phase 1): its words, its
    /// kind, the tool a permission prompt is about and a short preview of that tool's input. That is reading what the
    /// session shows, so it takes `sessions` on top of `tabs`. The agent never gets it (rule S3), and neither does a
    /// remote link or the bridge. The app's own interface may.
    pub fn may_read_questions(&self) -> bool {
        match self {
            Grant::Ui => true,
            Grant::Agent { .. } | Grant::Remote | Grant::Bridge | Grant::Lister => false,
            Grant::Mod { permissions, .. } => {
                permissions.contains(&Permission::Tabs)
                    && permissions.contains(&Permission::Sessions)
            }
        }
    }

    /// Whether this grant may answer a tab's question and send a message to a waiting Claude tab (`tabs.answer`,
    /// `tabs.send`, session bridge phase 3): a plugin that holds `input` (full control, typing into any tab it sees) and
    /// also `tabs` and `sessions`, since it answers what it read with those. No new permission: these are narrower than
    /// `tabs.input`, which the same plugin may already call. The agent never may (rule S3), nor a remote link or the
    /// bridge. The app's own interface may.
    pub fn may_answer(&self) -> bool {
        match self {
            Grant::Ui => true,
            Grant::Agent { .. } | Grant::Remote | Grant::Bridge | Grant::Lister => false,
            Grant::Mod { permissions, .. } => {
                [Permission::Input, Permission::Tabs, Permission::Sessions]
                    .iter()
                    .all(|p| permissions.contains(p))
            }
        }
    }

    /// Whether this grant may call `method`. The whole of rule S3 lives here.
    pub fn may_call(&self, method: Method) -> bool {
        let eval_ok = match self {
            Grant::Ui => true,
            Grant::Agent { eval } => *eval,
            Grant::Mod { permissions, .. } => permissions.contains(&Permission::Eval),
            Grant::Remote | Grant::Bridge | Grant::Lister => false,
        };
        // The bridge relays a link that already said `remote.hello` to its own serve process: it never greets.
        if *self == Grant::Bridge && method == Method::RemoteHello {
            return false;
        }
        // A question report is the agent's own hooks' only (question bridge, phase 2): a plugin that holds `convo`
        // cannot plant a question's options or tool on a tab, so `hello` does not offer it one either. The app's own
        // interface keeps its reach to every method but the device tools.
        let question_ok = matches!(self, Grant::Agent { .. } | Grant::Ui);
        self.may_enter(method.namespace())
            && (method != Method::BrowserEval || eval_ok)
            && (method != Method::ConvoQuestion || question_ok)
            && (!matches!(method, Method::TabsAnswer | Method::TabsSend) || self.may_answer())
    }

    /// Whether this grant reaches anything in the namespace (`browser.eval` asks for more, see [`Grant::may_call`]).
    /// A namespace with no method yet is decided here all the same, so the rule is set before its methods come.
    pub fn may_enter(&self, ns: Namespace) -> bool {
        use Namespace as N;
        match self {
            // The device tools act on the caller's own tab's panel (rule 1322): the agent's only, never the app's own
            // interface (the person drives the panel directly).
            Grant::Ui => ns != N::Device,
            // A remote link reaches its own namespace and nothing else: not even `hello` or `tabs.list`, so nothing the
            // pipe offers rides on it (rule 276).
            Grant::Remote => ns == N::Remote,
            // The bridge says `hello` on the pipe (with its key) and then relays `remote.*`: nothing else (rule 284).
            Grant::Bridge => matches!(ns, N::Hello | N::Remote),
            // `flare sessions` says `hello` with its key and reads the list: nothing else, not even `tabs.list`.
            Grant::Lister => matches!(ns, N::Hello | N::SessionList),
            // `hello` and `tabs.list` are open to every connection; the rest depends on the grant.
            _ if matches!(ns, N::Hello | N::Tabs) => true,
            // Nothing in the Ui namespace (shell input, settings, mod management) is reachable
            // over the pipe by anyone, whatever they hold.
            _ if ns == N::Ui => false,
            // A remote link's methods are the remote grant's and the bridge's only, whatever another pipe caller holds.
            _ if ns == N::Remote => false,
            // The list of every tab is the lister's only, whatever another pipe caller holds (S3, issue #61).
            _ if ns == N::SessionList => false,
            Grant::Agent { .. } => match ns {
                // Decorating is for the caller's own tab only: the dispatcher holds it to that.
                N::Panel | N::View | N::Convo | N::Decor | N::Browser => true,
                // Answering a tool call is a mod's job, not the agent's.
                N::Tools => false,
                // Listing and calling the mods' tools is the agent's job.
                N::AgentTools => true,
                // Opening a tab that shows a session on another machine: the agent may, with no prompt (owner
                // decision, remote sessions PR 5). The tab it opens takes no typing from it: `remote.*`, `shell.input`
                // and `tabs.input` stay closed to it (rule 299).
                N::Open => true,
                // The device panel's tools (issue #248 PR 5): the agent's own, on its own tab's panel only (rule
                // 1322). No permission maps to it, so no mod reaches it.
                N::Device => true,
                // Installing the staged build once every agent is idle, as the person's click on "Build ready" does
                // (rule 1326): the agent may ask for it. It never cuts off a session: the install waits for idle.
                N::Install => true,
                // The status line feed of the sidebar quick view (rule 1401): the agent's tab reports its own numbers.
                // No permission maps to it, so no plugin writes what the card shows.
                N::Usage => true,
                // "/login" typed in the tab's Claude (rule 1604): it only opens a sign-in the person does themselves.
                N::Accounts => true,
                // The plugin surfaces and a plugin's store are a plugin's; reading a session is not the agent's, and
                // typing into a shell is never the agent's (rules 2 and 188).
                // How agent icons move is a plugin's choice (`agent-looks`), never the agent's own. Filling a login
                // and asking for a secret are a plugin's (`fill`): what the agent reads leaves the PC.
                N::Sidebar
                | N::Actions
                | N::Bar
                | N::Session
                | N::Input
                | N::Storage
                | N::Agents
                | N::Fill
                // A notice on the person's screen is a plugin's answer to its own button, never the agent's.
                | N::Notice
                // Flare's top bar and the limits on the tabs' programs are a plugin's, never the agent's.
                | N::Chrome
                | N::Limits => false,
                N::Hello | N::Tabs | N::Ui | N::Remote | N::SessionList => {
                    unreachable!("handled above")
                }
            },
            Grant::Mod {
                permissions,
                plugin,
                ..
            } => match ns {
                // A mod cannot call another mod's tools, or its own: only the agent calls tools.
                N::AgentTools => false,
                // A plugin's own store needs no permission: it holds only what the plugin put there. A protocol 1
                // mod has none (the dispatcher checks that again, and keeps a plugin to its own store).
                N::Storage => *plugin,
                // Every other namespace is exactly its one permission.
                _ => ns.permission().is_some_and(|p| permissions.contains(&p)),
            },
        }
    }

    /// `Ok` when allowed, else the `forbidden` error the server sends.
    pub fn check(&self, method: Method) -> Result<(), CtlError> {
        if self.may_call(method) {
            return Ok(());
        }
        let why = match (self, method) {
            (Grant::Agent { .. }, Method::BrowserEval) => {
                "browser.eval is off; the user turns it on in Settings".to_string()
            }
            (_, m) if m.namespace() == Namespace::Ui => {
                format!("{} is for Flare's own interface only", m.name())
            }
            (g, m) => format!("the {} grant does not allow {}", g.kind(), m.name()),
        };
        Err(CtlError::new(code::FORBIDDEN, why))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Permission as P;

    fn mod_with(perms: &[Permission]) -> Grant {
        Grant::Mod {
            id: "demo".into(),
            permissions: perms.to_vec(),
            plugin: true,
        }
    }

    /// Rule 1440 (question bridge, phase 1): only a plugin that holds both `tabs` and `sessions` reads the pending
    /// questions in the wide `tabs.list`. The agent never does, whatever its switches (rule S3).
    #[test]
    fn only_tabs_and_sessions_together_read_the_pending_questions() {
        assert!(mod_with(&[P::Tabs, P::Sessions]).may_read_questions());
        assert!(!mod_with(&[P::Tabs]).may_read_questions());
        assert!(!mod_with(&[P::Sessions]).may_read_questions());
        assert!(!mod_with(&[P::Tabs, P::Input, P::Convo]).may_read_questions());
        assert!(!Grant::agent().may_read_questions());
        assert!(!Grant::Agent { eval: true }.may_read_questions());
        assert!(!Grant::Remote.may_read_questions());
        assert!(!Grant::Bridge.may_read_questions());
        assert!(Grant::Ui.may_read_questions());
    }

    /// Question bridge, phase 2: the agent may report its own tab's question (`convo.question`), and that is all it is:
    /// it still reads no session and types nothing (rule S3).
    #[test]
    fn the_agent_may_report_its_question_but_still_reads_no_session() {
        let g = Grant::agent();
        assert!(g.may_call(Method::ConvoQuestion));
        assert!(!g.may_call(Method::SessionRead) && !g.may_call(Method::TabsInput));
        // No plugin may call it, `convo` or not, so `hello` never offers it one (the dispatcher refuses it again).
        assert!(!mod_with(&[P::Tabs, P::Sessions]).may_call(Method::ConvoQuestion));
        assert!(!mod_with(&[P::Convo]).may_call(Method::ConvoQuestion));
        assert!(!mod_with(&Permission::ALL).may_call(Method::ConvoQuestion));
        assert!(!v1_mod_with(&Permission::ALL).may_call(Method::ConvoQuestion));
        assert!(!Grant::Remote.may_call(Method::ConvoQuestion));
    }

    /// Rule 1444 (session bridge, phase 3): answering a question and sending a message take `input`, `tabs` and
    /// `sessions` together; `tabs.input` alone still takes only `input`. The agent never gets either (rule S3).
    #[test]
    fn answering_and_sending_take_input_tabs_and_sessions_and_never_the_agent() {
        for m in [Method::TabsAnswer, Method::TabsSend] {
            assert!(mod_with(&[P::Input, P::Tabs, P::Sessions]).may_call(m));
            assert!(!mod_with(&[P::Input]).may_call(m));
            assert!(!mod_with(&[P::Input, P::Tabs]).may_call(m));
            assert!(!mod_with(&[P::Input, P::Sessions]).may_call(m));
            assert!(!mod_with(&[P::Tabs, P::Sessions]).may_call(m));
            assert!(!Grant::agent().may_call(m));
            assert!(!Grant::Agent { eval: true }.may_call(m));
            assert!(!Grant::Remote.may_call(m) && !Grant::Bridge.may_call(m));
            assert!(Grant::Ui.may_call(m));
        }
        assert!(mod_with(&[P::Input]).may_call(Method::TabsInput));
        assert!(!Grant::agent().may_answer());
    }

    fn v1_mod_with(perms: &[Permission]) -> Grant {
        Grant::Mod {
            id: "demo".into(),
            permissions: perms.to_vec(),
            plugin: false,
        }
    }

    #[test]
    fn agent_can_show_and_drive_but_not_eval() {
        let g = Grant::agent();
        for m in [
            Method::Hello,
            Method::TabsList,
            Method::PanelOpen,
            Method::PanelClose,
            Method::PanelState,
            Method::ViewImage,
            Method::ViewFile,
            Method::ViewText,
            Method::ViewHtml,
            Method::ViewDiagram,
            Method::BrowserOpen,
            Method::BrowserNavigate,
            Method::BrowserLook,
            Method::BrowserClick,
            Method::BrowserType,
            Method::BrowserPress,
            Method::BrowserScroll,
            Method::BrowserWait,
            Method::BrowserPoint,
            Method::ConvoState,
            Method::ModsTools,
            Method::ModsCall,
            Method::TabsBadgeSet,
            Method::TabsBadgeClear,
            Method::TabsProgressSet,
            Method::TabsProgressClear,
            Method::ViewAudio,
            Method::ViewModel,
            Method::OpenRemoteSession,
            Method::OpenClaudeHere,
        ] {
            assert!(g.may_call(m), "agent should call {}", m.name());
        }
        // A bar is a plugin's (plugins phase 6).
        assert!(!g.may_call(Method::BarShow) && !g.may_call(Method::BarHide));
        assert!(!g.may_call(Method::BrowserEval));
        assert!(Grant::Agent { eval: true }.may_call(Method::BrowserEval));
    }

    /// Rules 2 and 188: the agent never types into a shell, by the app's own `shell.input` or by a plugin's
    /// `tabs.input`; it changes no setting, turns on no mod, reads no session and keeps no plugin store.
    #[test]
    fn rule_s3_the_agent_cannot_type_into_shells_change_settings_or_enable_mods() {
        for g in [Grant::agent(), Grant::Agent { eval: true }] {
            for m in [
                Method::ShellInput,
                Method::TabsInput,
                Method::SettingsSet,
                Method::ModsEnable,
                Method::ToolsRespond,
                Method::SessionRead,
                Method::StorageGet,
                Method::StorageSet,
                Method::BrowserFill,
                Method::BrowserFillPage,
                Method::SecretAsk,
                Method::SecretResult,
                Method::NoticeShow,
            ] {
                let err = g.check(m).unwrap_err();
                assert_eq!(err.code, code::FORBIDDEN, "{}", m.name());
            }
        }
    }

    #[test]
    fn nothing_over_the_pipe_reaches_the_ui_namespace() {
        let all = Permission::ALL;
        for g in [
            Grant::agent(),
            Grant::Agent { eval: true },
            mod_with(&all),
            Grant::Remote,
        ] {
            for m in Method::ALL {
                if m.namespace() == Namespace::Ui {
                    assert!(!g.may_call(m), "{} {}", g.kind(), m.name());
                }
            }
        }
        for m in Method::ALL {
            assert_eq!(
                Grant::Ui.may_call(m),
                m.namespace() != Namespace::Device,
                "{}",
                m.name()
            );
        }
    }

    #[test]
    fn a_mod_gets_exactly_its_permissions() {
        let g = mod_with(&[P::View]);
        assert!(g.may_call(Method::ViewImage));
        assert!(g.may_call(Method::ViewText));
        assert!(g.may_call(Method::Hello));
        assert!(g.may_call(Method::TabsList));
        for m in [
            Method::PanelOpen,
            Method::PanelClose,
            Method::BrowserOpen,
            Method::BrowserLook,
            Method::ConvoState,
            Method::ToolsRespond,
            Method::ShellInput,
        ] {
            assert!(!g.may_call(m), "{}", m.name());
        }
    }

    #[test]
    fn an_empty_mod_can_only_hello_list_and_keep_its_own_store() {
        let g = mod_with(&[]);
        for m in Method::ALL {
            let open = matches!(
                m,
                Method::Hello | Method::TabsList | Method::StorageGet | Method::StorageSet
            );
            assert_eq!(g.may_call(m), open, "{}", m.name());
        }
    }

    /// A protocol 1 mod keeps exactly what it had: the same methods as a plugin with the same permissions, less the
    /// store, so its `hello` lists no `storage.*` method it would only be refused.
    #[test]
    fn a_protocol_1_mod_has_no_store_and_otherwise_what_a_plugin_has() {
        let all = Permission::ALL;
        for perms in [&[][..], &[P::View, P::Tools][..], &all[..]] {
            let v1 = v1_mod_with(perms);
            let v2 = mod_with(perms);
            assert!(!v1.may_enter(Namespace::Storage));
            for m in Method::ALL {
                let want = v2.may_call(m) && m.namespace() != Namespace::Storage;
                assert_eq!(v1.may_call(m), want, "{}", m.name());
            }
            for m in [Method::StorageGet, Method::StorageSet] {
                assert_eq!(v1.check(m).unwrap_err().code, code::FORBIDDEN);
            }
        }
        let empty: Vec<Method> = Method::ALL
            .into_iter()
            .filter(|m| v1_mod_with(&[]).may_call(*m))
            .collect();
        assert_eq!(empty, [Method::Hello, Method::TabsList]);
    }

    /// The rule plugins keep: a caller with no permission reaches `hello`, its own-tab `tabs.list` and its own
    /// store (which holds only what it put there), and no method of any other namespace, the decor, session and
    /// input ones included.
    #[test]
    fn a_grant_with_no_permission_may_call_only_hello_tabs_list_and_its_own_store() {
        let g = mod_with(&[]);
        let open: Vec<Method> = Method::ALL.into_iter().filter(|m| g.may_call(*m)).collect();
        assert_eq!(
            open,
            [
                Method::Hello,
                Method::TabsList,
                Method::StorageGet,
                Method::StorageSet
            ]
        );
        for m in [Method::SessionRead, Method::TabsInput] {
            assert_eq!(
                g.check(m).unwrap_err().code,
                code::FORBIDDEN,
                "{}",
                m.name()
            );
        }
        for m in Method::ALL {
            if m.namespace() == Namespace::Decor {
                assert_eq!(
                    g.check(m).unwrap_err().code,
                    code::FORBIDDEN,
                    "{}",
                    m.name()
                );
            }
        }
    }

    #[test]
    fn decorate_unlocks_the_decor_methods_and_nothing_else() {
        let g = mod_with(&[P::Decorate]);
        for m in Method::ALL {
            let want = matches!(
                m.namespace(),
                Namespace::Hello | Namespace::Tabs | Namespace::Decor | Namespace::Storage
            );
            assert_eq!(g.may_call(m), want, "{}", m.name());
        }
        // The decor methods never ride on another permission.
        let others = mod_with(&[P::Panel, P::View, P::Browser, P::Eval, P::Convo, P::Tools]);
        assert!(!others.may_call(Method::TabsBadgeSet));
        assert!(!others.may_call(Method::TabsProgressSet));
    }

    /// Plugins phase 6: `bar` opens bar.show and bar.hide and nothing else; `view` opens the audio player; `network`
    /// opens no method (it changes the pages' policy).
    #[test]
    fn bar_opens_only_the_bar_and_view_opens_the_audio_player() {
        let g = mod_with(&[P::Bar]);
        for m in Method::ALL {
            let want = matches!(
                m.namespace(),
                Namespace::Hello | Namespace::Tabs | Namespace::Bar | Namespace::Storage
            );
            assert_eq!(g.may_call(m), want, "{}", m.name());
        }
        assert!(mod_with(&[P::View]).may_call(Method::ViewAudio));
        assert!(!mod_with(&[P::Network, P::Panel]).may_call(Method::ViewAudio));
        assert!(mod_with(&[P::View]).may_call(Method::ViewModel));
        assert!(!mod_with(&[P::Network, P::Panel]).may_call(Method::ViewModel));
        assert!(!mod_with(&[P::Network, P::Panel, P::Sessions]).may_call(Method::BarShow));
    }

    #[test]
    fn browser_eval_needs_both_browser_and_eval() {
        assert!(!mod_with(&[P::Browser]).may_call(Method::BrowserEval));
        assert!(!mod_with(&[P::Eval]).may_call(Method::BrowserEval));
        assert!(!mod_with(&[P::Eval]).may_call(Method::BrowserLook));
        assert!(mod_with(&[P::Browser, P::Eval]).may_call(Method::BrowserEval));
        assert!(mod_with(&[P::Browser]).may_call(Method::BrowserClick));
    }

    #[test]
    fn tools_permission_unlocks_only_tools_respond() {
        let g = mod_with(&[P::Tools]);
        assert!(g.may_call(Method::ToolsRespond));
        assert!(!g.may_call(Method::ViewImage));
        // Not even the mods' own tools: only the agent calls a tool.
        assert!(!g.may_call(Method::ModsCall));
        assert!(!g.may_call(Method::ModsTools));
    }

    #[test]
    fn a_mod_without_browser_is_refused_every_browser_method_with_forbidden() {
        let g = mod_with(&[P::Panel, P::Tools]);
        for m in Method::ALL {
            if m.namespace() == Namespace::Browser {
                let e = g.check(m).unwrap_err();
                assert_eq!(e.code, code::FORBIDDEN, "{}", m.name());
            }
        }
    }

    #[test]
    fn forbidden_messages_say_why() {
        let e = Grant::agent().check(Method::BrowserEval).unwrap_err();
        assert!(e.message.contains("Settings"), "{}", e.message);
        let e = Grant::agent().check(Method::ShellInput).unwrap_err();
        assert!(e.message.contains("own interface"), "{}", e.message);
        let e = mod_with(&[]).check(Method::ViewFile).unwrap_err();
        assert!(e.message.contains("view.file"), "{}", e.message);
        assert!(Grant::agent().check(Method::ViewFile).is_ok());
    }

    #[test]
    fn permission_names_round_trip() {
        for p in Permission::ALL {
            assert_eq!(Permission::parse(p.name()), Some(p));
        }
        assert_eq!(Permission::parse("root"), None);
        // The remote grant's name is no manifest permission: a mod.json cannot ask for it.
        assert_eq!(Permission::parse("remote"), None);
        // Nor is the lister's.
        assert_eq!(Permission::parse("session-list"), None);
        assert_eq!(Permission::ALL.len(), 19);
        assert_eq!(Permission::parse("fill"), Some(P::Fill));
        assert_eq!(Permission::parse("agent-looks"), Some(P::AgentLooks));
        let mut names: Vec<&str> = Permission::ALL.iter().map(|p| p.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Permission::ALL.len(), "names are unique");
        assert_eq!(
            Grant::agent().permission_names(),
            ["panel", "view", "browser", "convo", "decorate"]
        );
        assert_eq!(
            Grant::Agent { eval: true }.permission_names(),
            ["panel", "view", "browser", "convo", "decorate", "eval"]
        );
    }

    /// What a grant says it holds must match what it can call (the `hello` answer shows both).
    #[test]
    fn permission_names_agree_with_what_each_grant_can_call() {
        let all = Permission::ALL;
        let grants = [
            Grant::agent(),
            Grant::Agent { eval: true },
            mod_with(&[]),
            mod_with(&[P::View, P::Convo]),
            mod_with(&[P::Decorate]),
            mod_with(&all),
            v1_mod_with(&[]),
            v1_mod_with(&all),
            Grant::Ui,
            Grant::Remote,
        ];
        for g in grants {
            let names = g.permission_names();
            for m in Method::ALL {
                let need = match m.namespace() {
                    // Open to every pipe grant; the remote grant never says either.
                    Namespace::Hello | Namespace::Tabs => {
                        assert_eq!(
                            g.may_call(m),
                            g != Grant::Remote,
                            "{} {}",
                            g.kind(),
                            m.name()
                        );
                        continue;
                    }
                    Namespace::Panel => "panel",
                    Namespace::View => "view",
                    Namespace::Browser if m == Method::BrowserEval => "eval",
                    Namespace::Browser => "browser",
                    // The agent's own hooks report its question (and the app reaches it); no plugin does, `convo` or
                    // not.
                    Namespace::Convo if m == Method::ConvoQuestion => {
                        assert_eq!(
                            g.may_call(m),
                            matches!(g, Grant::Agent { .. } | Grant::Ui),
                            "{} {}",
                            g.kind(),
                            m.name()
                        );
                        continue;
                    }
                    Namespace::Convo => "convo",
                    Namespace::Tools => "tools",
                    Namespace::Decor => "decorate",
                    Namespace::Sidebar => "sidebar",
                    Namespace::Actions | Namespace::Notice => "actions",
                    Namespace::Bar => "bar",
                    Namespace::Agents => "agent-looks",
                    Namespace::Fill => "fill",
                    Namespace::Chrome => "chrome",
                    Namespace::Limits => "limits",
                    Namespace::Session => "sessions",
                    Namespace::Input => "input",
                    // Every plugin keeps its own store and the app reaches it; a protocol 1 mod and the agent never do.
                    Namespace::Storage => {
                        assert_eq!(
                            g.may_call(m),
                            matches!(g, Grant::Mod { plugin: true, .. } | Grant::Ui),
                            "{} {}",
                            g.kind(),
                            m.name()
                        );
                        continue;
                    }
                    // The agent and the app call mod tools; no permission name stands for it.
                    Namespace::AgentTools => {
                        assert_eq!(
                            g.may_call(m),
                            matches!(g, Grant::Agent { .. } | Grant::Ui),
                            "{} {}",
                            g.kind(),
                            m.name()
                        );
                        continue;
                    }
                    Namespace::Ui => "ui",
                    // The agent and the app open a remote session, install the staged build (rule 1326) and report
                    // the status line's numbers (rule 1401); no permission name stands for any of them.
                    Namespace::Open
                    | Namespace::Install
                    | Namespace::Usage
                    | Namespace::Accounts => {
                        assert_eq!(
                            g.may_call(m),
                            matches!(g, Grant::Agent { .. } | Grant::Ui),
                            "{} {}",
                            g.kind(),
                            m.name()
                        );
                        continue;
                    }
                    // The agent's only; no permission name stands for it (rule 1322).
                    Namespace::Device => {
                        assert_eq!(
                            g.may_call(m),
                            matches!(g, Grant::Agent { .. }),
                            "{} {}",
                            g.kind(),
                            m.name()
                        );
                        continue;
                    }
                    // The app reaches it by its general rule; of the grants here nobody else does (issue #61).
                    Namespace::SessionList => {
                        assert_eq!(g.may_call(m), g == Grant::Ui, "{} {}", g.kind(), m.name());
                        assert!(!names.contains(&"session-list"), "{}", g.kind());
                        continue;
                    }
                    // The remote link and the app reach it; no manifest permission stands for it.
                    Namespace::Remote => {
                        assert_eq!(
                            g.may_call(m),
                            matches!(g, Grant::Remote | Grant::Ui),
                            "{} {}",
                            g.kind(),
                            m.name()
                        );
                        assert_eq!(
                            names.contains(&"remote"),
                            g == Grant::Remote,
                            "{}",
                            g.kind()
                        );
                        continue;
                    }
                };
                assert_eq!(
                    g.may_call(m),
                    names.contains(&need),
                    "{} {} needs {need}",
                    g.kind(),
                    m.name()
                );
            }
        }
    }

    /// The plugin permissions: each namespace a plugin may enter is opened by exactly one permission, the open
    /// `Tabs` namespace by none, and no permission opens the agent's tools or the app's own.
    #[test]
    fn each_namespace_is_opened_by_exactly_its_own_permission() {
        for ns in Namespace::ALL {
            for p in Permission::ALL {
                let g = mod_with(&[p]);
                let want = match ns {
                    Namespace::Hello | Namespace::Tabs | Namespace::Storage => true,
                    Namespace::AgentTools
                    | Namespace::Ui
                    | Namespace::Remote
                    | Namespace::Open
                    | Namespace::Device => false,
                    Namespace::Install
                    | Namespace::Usage
                    | Namespace::Accounts
                    | Namespace::SessionList => false,
                    _ => ns.permission() == Some(p),
                };
                assert_eq!(g.may_enter(ns), want, "{ns:?} with {}", p.name());
            }
            // Holding every permission but the namespace's own never opens it.
            if let Some(own) = ns.permission() {
                let rest: Vec<Permission> =
                    Permission::ALL.into_iter().filter(|p| *p != own).collect();
                assert!(!mod_with(&rest).may_enter(ns), "{ns:?}");
                assert!(mod_with(&[own]).may_enter(ns), "{ns:?}");
            }
        }
        assert_eq!(Namespace::Tabs.permission(), None);
        assert_eq!(Namespace::Storage.permission(), None);
        assert_eq!(Namespace::Input.permission(), Some(P::Input));
        assert_eq!(Namespace::Session.permission(), Some(P::Sessions));
        assert_eq!(Namespace::Sidebar.permission(), Some(P::Sidebar));
        assert_eq!(Namespace::Actions.permission(), Some(P::Actions));
        assert_eq!(Namespace::Bar.permission(), Some(P::Bar));
        assert_eq!(Namespace::Decor.permission(), Some(P::Decorate));
        assert_eq!(Namespace::Agents.permission(), Some(P::AgentLooks));
        assert_eq!(Namespace::Fill.permission(), Some(P::Fill));
    }

    /// Three permissions open no namespace: `network` changes a page's policy, `process` starts the helper, and
    /// `tabs` is to widen the tab a call may name (a later phase). None of them is a key to a method of its own.
    #[test]
    fn network_process_and_tabs_open_no_namespace() {
        for p in [P::Network, P::Process, P::Tabs] {
            let g = mod_with(&[p]);
            for m in Method::ALL {
                assert_eq!(
                    g.may_call(m),
                    matches!(
                        m,
                        Method::Hello | Method::TabsList | Method::StorageGet | Method::StorageSet
                    ),
                    "{} with {}",
                    m.name(),
                    p.name()
                );
            }
            assert!(Namespace::ALL.iter().all(|ns| ns.permission() != Some(p)));
        }
    }

    /// With every permission a plugin can hold, nothing of the app's own or of the agent's tools opens; with none,
    /// a plugin reaches only `hello`, `tabs.list` and its own store in every namespace there is.
    #[test]
    fn the_widest_plugin_still_cannot_reach_the_ui_or_the_agents_tools() {
        let all = mod_with(&Permission::ALL);
        for ns in [
            Namespace::Ui,
            Namespace::AgentTools,
            Namespace::Remote,
            Namespace::Open,
            Namespace::Device,
            Namespace::Install,
            Namespace::Usage,
            Namespace::Accounts,
            Namespace::SessionList,
        ] {
            assert!(!all.may_enter(ns), "{ns:?}");
        }
        let none = mod_with(&[]);
        for ns in Namespace::ALL {
            assert_eq!(
                none.may_enter(ns),
                matches!(ns, Namespace::Hello | Namespace::Tabs | Namespace::Storage),
                "{ns:?}"
            );
        }
    }

    /// The agent never gets a plugin surface or a plugin's store, never reads a session and never types into a
    /// shell (rules 2 and 188).
    #[test]
    fn the_agent_enters_no_plugin_namespace() {
        for g in [Grant::agent(), Grant::Agent { eval: true }] {
            for ns in [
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
                Namespace::SessionList,
            ] {
                assert!(!g.may_enter(ns), "{ns:?}");
            }
        }
        for ns in Namespace::ALL {
            assert_eq!(Grant::Ui.may_enter(ns), ns != Namespace::Device, "{ns:?}");
        }
    }

    /// `agent-looks` opens the agents' motions and nothing else, and nothing else opens them (owner 2026-10-26).
    #[test]
    fn agent_looks_opens_only_the_agents_motions() {
        let g = mod_with(&[P::AgentLooks]);
        for m in Method::ALL {
            let want = matches!(
                m.namespace(),
                Namespace::Hello | Namespace::Tabs | Namespace::Storage | Namespace::Agents
            );
            assert_eq!(g.may_call(m), want, "{}", m.name());
        }
        let rest: Vec<Permission> = Permission::ALL
            .into_iter()
            .filter(|p| *p != P::AgentLooks)
            .collect();
        for m in [Method::AgentsMotionSet, Method::AgentsMotionClear] {
            assert!(!mod_with(&rest).may_call(m), "{}", m.name());
            assert!(!Grant::agent().may_call(m), "{}", m.name());
            assert!(Grant::Ui.may_call(m));
        }
        assert_eq!(P::AgentLooks.name(), "agent-looks");
        assert_eq!(
            serde_json::to_string(&P::AgentLooks).unwrap(),
            "\"agent-looks\""
        );
    }

    /// `fill` opens `browser.fill`, `browser.fill.page` and `secret.ask` and nothing else; `browser` does not open
    /// them, and the agent never has them, with or without the user's eval switch.
    #[test]
    fn fill_opens_only_the_fill_methods_and_never_for_the_agent() {
        let g = mod_with(&[P::Fill]);
        for m in Method::ALL {
            let want = matches!(
                m.namespace(),
                Namespace::Hello | Namespace::Tabs | Namespace::Storage | Namespace::Fill
            );
            assert_eq!(g.may_call(m), want, "{}", m.name());
        }
        let rest: Vec<Permission> = Permission::ALL
            .into_iter()
            .filter(|p| *p != P::Fill)
            .collect();
        for m in [
            Method::BrowserFill,
            Method::BrowserFillPage,
            Method::SecretAsk,
            Method::SecretResult,
        ] {
            assert_eq!(m.namespace(), Namespace::Fill);
            assert!(!mod_with(&rest).may_call(m), "{}", m.name());
            assert!(!Grant::agent().may_call(m), "{}", m.name());
            assert!(!Grant::Agent { eval: true }.may_call(m), "{}", m.name());
            assert!(Grant::Ui.may_call(m));
        }
        assert!(!mod_with(&[P::Browser]).may_call(Method::BrowserFill));
        assert!(!Grant::agent().permission_names().contains(&"fill"));
    }

    /// Rule 1275: `actions` opens `notice.show` with `actions.set` and nothing else does; the agent never has it, with or
    /// without the user's eval switch, and neither does a remote link or the bridge.
    #[test]
    fn actions_opens_the_notice_and_the_agent_never_has_it() {
        let g = mod_with(&[P::Actions]);
        for m in Method::ALL {
            let want = matches!(
                m.namespace(),
                Namespace::Hello
                    | Namespace::Tabs
                    | Namespace::Storage
                    | Namespace::Actions
                    | Namespace::Notice
            );
            assert_eq!(g.may_call(m), want, "{}", m.name());
        }
        let rest: Vec<Permission> = Permission::ALL
            .into_iter()
            .filter(|p| *p != P::Actions)
            .collect();
        assert!(!mod_with(&rest).may_call(Method::NoticeShow));
        for other in [
            Grant::agent(),
            Grant::Agent { eval: true },
            Grant::Remote,
            Grant::Bridge,
        ] {
            assert_eq!(
                other.check(Method::NoticeShow).unwrap_err().code,
                code::FORBIDDEN,
                "{}",
                other.kind()
            );
        }
        assert!(Grant::Ui.may_call(Method::NoticeShow));
    }

    /// Rule 1680: `chrome` opens `chrome.tint` and `limits` opens `limits.*`, each alone; nothing else opens them, and
    /// the agent, a remote link and the bridge never have them.
    #[test]
    fn chrome_and_limits_each_open_their_own_methods_only() {
        for (perm, ns, methods) in [
            (P::Chrome, Namespace::Chrome, vec![Method::ChromeTint]),
            (
                P::Limits,
                Namespace::Limits,
                vec![Method::LimitsSet, Method::LimitsClear],
            ),
        ] {
            let g = mod_with(&[perm]);
            for m in Method::ALL {
                let want = matches!(
                    m.namespace(),
                    Namespace::Hello | Namespace::Tabs | Namespace::Storage
                ) || m.namespace() == ns;
                assert_eq!(g.may_call(m), want, "{}", m.name());
            }
            let rest: Vec<Permission> =
                Permission::ALL.into_iter().filter(|p| *p != perm).collect();
            for m in methods {
                assert_eq!(m.namespace(), ns);
                assert!(!mod_with(&rest).may_call(m), "{}", m.name());
                for other in [
                    Grant::agent(),
                    Grant::Agent { eval: true },
                    Grant::Remote,
                    Grant::Bridge,
                ] {
                    assert_eq!(
                        other.check(m).unwrap_err().code,
                        code::FORBIDDEN,
                        "{} {}",
                        other.kind(),
                        m.name()
                    );
                }
                assert!(Grant::Ui.may_call(m));
            }
        }
        assert_eq!(Permission::parse("chrome"), Some(P::Chrome));
        assert_eq!(Permission::parse("limits"), Some(P::Limits));
        assert_eq!(serde_json::to_string(&P::Chrome).unwrap(), "\"chrome\"");
        assert_eq!(serde_json::to_string(&P::Limits).unwrap(), "\"limits\"");
    }

    /// Rule 276: the remote grant reaches its own `remote.*` methods and nothing else. No shell input (neither
    /// `shell.input` nor a plugin's `tabs.input`), no setting, no mod, no browser, no eval, not even `hello` or
    /// `tabs.list`; it names no other tab and no pipe grant reaches its methods.
    #[test]
    fn remote_grant_cannot_reach_ui_or_browser() {
        let g = Grant::Remote;
        for m in Method::ALL {
            assert_eq!(
                g.may_call(m),
                m.namespace() == Namespace::Remote,
                "{}",
                m.name()
            );
        }
        for m in [
            Method::ShellInput,
            Method::TabsInput,
            Method::SettingsSet,
            Method::ModsEnable,
            Method::BrowserOpen,
            Method::BrowserEval,
            Method::BrowserFill,
            Method::SessionRead,
            Method::Hello,
            Method::TabsList,
        ] {
            assert_eq!(
                g.check(m).unwrap_err().code,
                code::FORBIDDEN,
                "{}",
                m.name()
            );
        }
        assert!(g.check(Method::RemoteHello).is_ok());
        assert!(!g.may_act_on_any_tab());
        assert_eq!(g.kind(), "remote");
        assert_eq!(g.permission_names(), ["remote"]);
        for other in [
            Grant::agent(),
            Grant::Agent { eval: true },
            mod_with(&Permission::ALL),
            v1_mod_with(&Permission::ALL),
        ] {
            assert!(!other.may_enter(Namespace::Remote), "{}", other.kind());
            assert!(!other.may_call(Method::RemoteHello), "{}", other.kind());
        }
        assert!(Grant::Ui.may_call(Method::RemoteHello));
    }

    /// Rule 284: the bridge (the host's own serve process, on the pipe with the bridge key) relays `remote.*` and
    /// reaches nothing else: not `remote.hello`, not `tabs.list`, no shell input, setting, mod, browser or eval.
    #[test]
    fn bridge_grant_reaches_the_remote_methods_but_the_greeting_and_nothing_else() {
        let g = Grant::Bridge;
        for m in Method::ALL {
            let want = m == Method::Hello
                || (m.namespace() == Namespace::Remote && m != Method::RemoteHello);
            assert_eq!(g.may_call(m), want, "{}", m.name());
        }
        for m in [
            Method::ShellInput,
            Method::TabsInput,
            Method::TabsList,
            Method::SettingsSet,
            Method::BrowserEval,
            Method::RemoteHello,
        ] {
            assert_eq!(
                g.check(m).unwrap_err().code,
                code::FORBIDDEN,
                "{}",
                m.name()
            );
        }
        assert!(!g.may_act_on_any_tab());
        assert_eq!(g.kind(), "bridge");
        assert_eq!(g.permission_names(), ["remote"]);
        // The remote link's own grant still never reaches `hello`.
        assert!(!Grant::Remote.may_call(Method::Hello));
    }

    /// The browser calls a host hands to its viewer: only the link and its bridge take and answer them. An agent or a
    /// plugin that could would read another tab's typed text, or answer in the person's name.
    #[test]
    fn only_a_link_and_its_bridge_take_and_answer_a_hidden_tabs_browser_calls() {
        for m in [
            Method::RemoteWebReady,
            Method::RemoteWebTake,
            Method::RemoteWebAnswer,
        ] {
            assert!(Grant::Remote.may_call(m) && Grant::Bridge.may_call(m));
            for g in [
                Grant::agent(),
                Grant::Agent { eval: true },
                Grant::Lister,
                mod_with(&Permission::ALL),
            ] {
                assert!(!g.may_call(m), "{} {}", g.kind(), m.name());
            }
        }
    }

    /// Issue #61: the list key's grant reads the list of the tabs and does nothing else, and nobody else on the pipe reads
    /// it: not the agent (S3), no plugin with every permission, no remote link and no bridge.
    #[test]
    fn only_the_list_key_s_grant_lists_the_sessions() {
        let g = Grant::Lister;
        for m in Method::ALL {
            let want = matches!(m, Method::Hello | Method::SessionsList);
            assert_eq!(g.may_call(m), want, "{}", m.name());
        }
        assert_eq!(g.check(Method::TabsList).unwrap_err().code, code::FORBIDDEN);
        assert!(!g.may_act_on_any_tab() && !g.may_read_questions() && !g.may_answer());
        assert_eq!(g.kind(), "lister");
        assert_eq!(g.permission_names(), ["session-list"]);
        for other in [
            Grant::agent(),
            Grant::Agent { eval: true },
            mod_with(&Permission::ALL),
            v1_mod_with(&Permission::ALL),
            Grant::Remote,
            Grant::Bridge,
        ] {
            let e = other.check(Method::SessionsList).unwrap_err();
            assert_eq!(e.code, code::FORBIDDEN, "{}", other.kind());
            assert!(e.message.contains("sessions.list"), "{}", e.message);
        }
    }

    /// Rule 299 (amends S3, rule 188): the agent may open a session on another machine, with no prompt, and may not
    /// type into it or any other tab: no `remote.*` (the input, the attach, the output), no `shell.input`, no
    /// `tabs.input`. No mod, remote link or bridge opens one.
    #[test]
    fn the_agent_may_open_a_remote_session_but_never_type_into_one() {
        for g in [Grant::agent(), Grant::Agent { eval: true }] {
            assert!(g.check(Method::OpenRemoteSession).is_ok());
            for m in [
                Method::RemoteInput,
                Method::RemoteAttach,
                Method::RemoteOutput,
                Method::RemoteOpen,
                Method::ShellInput,
                Method::TabsInput,
            ] {
                assert_eq!(
                    g.check(m).unwrap_err().code,
                    code::FORBIDDEN,
                    "{}",
                    m.name()
                );
            }
        }
        for g in [
            mod_with(&Permission::ALL),
            v1_mod_with(&Permission::ALL),
            Grant::Remote,
            Grant::Bridge,
        ] {
            assert!(!g.may_call(Method::OpenRemoteSession), "{}", g.kind());
        }
        assert!(Grant::Ui.may_call(Method::OpenRemoteSession));
    }

    /// Rule 1827: `flare open <folder> --claude` says hello with no token, so the agent grant opens a new Claude here. It
    /// still types into no tab afterwards, and no mod, plugin, remote machine or session bridge opens one, whatever it holds.
    #[test]
    fn a_new_claude_is_opened_by_the_command_and_the_app_only() {
        for g in [Grant::agent(), Grant::Agent { eval: true }] {
            assert!(g.check(Method::OpenClaudeHere).is_ok());
            for m in [Method::ShellInput, Method::TabsInput, Method::RemoteInput] {
                assert_eq!(g.check(m).unwrap_err().code, code::FORBIDDEN);
            }
        }
        assert!(Grant::Ui.may_call(Method::OpenClaudeHere));
        for g in [
            mod_with(&Permission::ALL),
            v1_mod_with(&Permission::ALL),
            Grant::Remote,
            Grant::Bridge,
        ] {
            let e = g.check(Method::OpenClaudeHere).unwrap_err();
            assert_eq!(e.code, code::FORBIDDEN, "{}", g.kind());
        }
    }

    /// Rule 1326: the agent may install the staged build (armed, it waits for every agent to be idle), as the person's
    /// click on "Build ready" does. No mod or plugin, whatever it holds, no remote link and no bridge may.
    #[test]
    fn only_the_agent_and_the_app_install_the_staged_build() {
        for g in [Grant::agent(), Grant::Agent { eval: true }, Grant::Ui] {
            assert!(g.check(Method::InstallStaged).is_ok(), "{}", g.kind());
        }
        for g in [
            mod_with(&Permission::ALL),
            v1_mod_with(&Permission::ALL),
            Grant::Remote,
            Grant::Bridge,
        ] {
            let e = g.check(Method::InstallStaged).unwrap_err();
            assert_eq!(e.code, code::FORBIDDEN, "{}", g.kind());
            assert!(e.message.contains("install.staged"), "{}", e.message);
        }
    }

    /// Rule 1401: only the agent's tab token (and the app) reports the status line's numbers. No plugin, whatever it
    /// holds (`decorate` included), no remote link and no bridge writes what the sidebar quick view shows.
    #[test]
    fn only_the_agent_and_the_app_report_usage() {
        for g in [Grant::agent(), Grant::Agent { eval: true }, Grant::Ui] {
            assert!(g.check(Method::UsageReport).is_ok(), "{}", g.kind());
        }
        for g in [
            mod_with(&Permission::ALL),
            mod_with(&[P::Decorate]),
            v1_mod_with(&Permission::ALL),
            Grant::Remote,
            Grant::Bridge,
        ] {
            let e = g.check(Method::UsageReport).unwrap_err();
            assert_eq!(e.code, code::FORBIDDEN, "{}", g.kind());
            assert!(e.message.contains("usage.report"), "{}", e.message);
        }
    }

    /// Rule 1604: only the agent's tab asks for a sign-in (the app has no tab, and the dispatcher refuses it); no
    /// plugin, no remote link and no bridge does.
    #[test]
    fn only_the_agents_tab_asks_for_a_sign_in() {
        assert!(Grant::agent().check(Method::AccountsLogin).is_ok());
        for g in [
            mod_with(&Permission::ALL),
            v1_mod_with(&Permission::ALL),
            Grant::Remote,
            Grant::Bridge,
        ] {
            let e = g.check(Method::AccountsLogin).unwrap_err();
            assert_eq!(e.code, code::FORBIDDEN, "{}", g.kind());
        }
    }

    /// Rule 1282 (amends S3): the folder browser's `remote.ls` is the viewer's own interface, over its link to the
    /// host; the agent never lists a folder on another machine, with or without the eval switch, and no plugin does
    /// either. Only the link (the remote grant and the host's bridge) and the app reach it. The past sessions and the
    /// places of a machine are behind the same gate.
    #[test]
    fn the_agent_never_lists_a_folder_on_another_machine() {
        for m in [Method::RemoteSessions, Method::RemotePlaces] {
            for g in [
                Grant::agent(),
                Grant::Agent { eval: true },
                mod_with(&Permission::ALL),
                v1_mod_with(&Permission::ALL),
            ] {
                let err = g.check(m).unwrap_err();
                assert_eq!(err.code, code::FORBIDDEN, "{} {}", g.kind(), m.name());
            }
            for g in [Grant::Remote, Grant::Bridge, Grant::Ui] {
                assert!(g.may_call(m), "{} {}", g.kind(), m.name());
            }
        }
        for g in [Grant::agent(), Grant::Agent { eval: true }] {
            let err = g.check(Method::RemoteLs).unwrap_err();
            assert_eq!(err.code, code::FORBIDDEN);
            assert!(err.message.contains("remote.ls"), "{}", err.message);
            assert!(!g.permission_names().contains(&"remote"));
        }
        for g in [mod_with(&Permission::ALL), v1_mod_with(&Permission::ALL)] {
            assert_eq!(
                g.check(Method::RemoteLs).unwrap_err().code,
                code::FORBIDDEN,
                "{}",
                g.kind()
            );
        }
        for g in [Grant::Remote, Grant::Bridge, Grant::Ui] {
            assert!(g.may_call(Method::RemoteLs), "{}", g.kind());
        }
    }

    #[test]
    fn only_tabs_lets_a_plugin_name_another_tab() {
        assert!(!Grant::agent().may_act_on_any_tab());
        assert!(!Grant::Agent { eval: true }.may_act_on_any_tab());
        assert!(Grant::Ui.may_act_on_any_tab());
        assert!(mod_with(&[P::Tabs]).may_act_on_any_tab());
        let rest: Vec<Permission> = Permission::ALL
            .into_iter()
            .filter(|p| *p != P::Tabs)
            .collect();
        assert!(!mod_with(&rest).may_act_on_any_tab());
    }

    /// Device panel PR 5 (rule 1322): only the agent grant enters `device`; the app's own interface drives the panel
    /// directly and never calls the agent's tools.
    #[test]
    fn only_the_agent_grant_enters_device() {
        for g in [Grant::agent(), Grant::Agent { eval: true }] {
            assert!(g.may_enter(Namespace::Device));
            for m in Method::ALL
                .into_iter()
                .filter(|m| m.namespace() == Namespace::Device)
            {
                assert!(g.may_call(m), "{}", m.name());
                assert!(g.check(m).is_ok());
            }
        }
        for g in [Grant::Ui, Grant::Remote, Grant::Bridge, mod_with(&[])] {
            assert!(!g.may_enter(Namespace::Device), "{}", g.kind());
        }
        // The agent's permission names stay as they were: no name stands for the device tools.
        assert_eq!(
            Grant::agent().permission_names(),
            vec!["panel", "view", "browser", "convo", "decorate"]
        );
    }

    /// No permission a plugin can hold, alone or all together, opens `device` (plugins have no device access, rule
    /// 1322 and decision 7).
    #[test]
    fn no_permission_opens_device_for_a_mod() {
        assert_eq!(Namespace::Device.permission(), None);
        for p in Permission::ALL {
            assert!(!mod_with(&[p]).may_enter(Namespace::Device), "{}", p.name());
            assert!(
                !v1_mod_with(&[p]).may_enter(Namespace::Device),
                "{}",
                p.name()
            );
        }
        let all = mod_with(&Permission::ALL);
        for m in Method::ALL
            .into_iter()
            .filter(|m| m.namespace() == Namespace::Device)
        {
            assert!(!all.may_call(m), "{}", m.name());
            assert_eq!(all.check(m).unwrap_err().code, code::FORBIDDEN);
        }
    }

    /// A remote link and the host bridge never reach the device tools: a device never boots for a session on
    /// another machine (rule 1323).
    #[test]
    fn remote_and_host_grants_never_enter_device() {
        for g in [Grant::Remote, Grant::Bridge] {
            for m in Method::ALL
                .into_iter()
                .filter(|m| m.namespace() == Namespace::Device)
            {
                assert!(!g.may_call(m), "{} {}", g.kind(), m.name());
            }
        }
    }
}
