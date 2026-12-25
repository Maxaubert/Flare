//! The second shell of a tab: a plain shell in a drawer under the tab's terminal.
//!
//! It is no tab and is never kept where tabs are: it gets a session manager of its own, so nothing that types, reads
//! or reports for the agent can name it. This file holds what needs no window: the clean environment it starts with,
//! the drawer's height on a page, and which of the two terminals a typed key goes to.
#![allow(dead_code)] // the controller and the window call it once the drawer opens

use std::sync::Arc;

use flare_settings::drawer::DRAWER_HEIGHT;
use flare_shells::env::PluginEnv;
use flare_term::handle::TermHandle;
use flare_term::session::SessionOptions;

/// The drawer's height until it is dragged (css px).
pub const DRAWER_INITIAL: f32 = DRAWER_HEIGHT.initial as f32;
/// The least height a drag gives it.
pub const DRAWER_MIN: f32 = DRAWER_HEIGHT.min as f32;
/// What the main terminal keeps above it.
pub const MAIN_MIN: f32 = 160.0;

/// The options of the second shell's own session manager. `base_env` is the environment the tabs' manager starts from.
/// No control channel and no tab id, so nothing started in this shell can pass for the tab; no warm spares.
pub fn drawer_options(base_env: Vec<(String, String)>) -> SessionOptions {
    SessionOptions {
        base_env: Some(base_env),
        ctl: None,
        ctl_up: None,
        warm_max: 0,
        hide_tab_id: true,
        ..SessionOptions::default()
    }
}

/// The plugin environment of the second shell: Flare's Claude Code plugin off, and no account variable. `dir` is the
/// tabs' plugin folder: with it an inherited copy of the plugin is taken out of the shell's list too.
pub fn plain_plugin_env(dir: Option<String>) -> PluginEnv {
    PluginEnv {
        dir: dir.unwrap_or_default(),
        on: false,
        env: Vec::new(),
        account_switch: false,
    }
}

/// The height the drawer shows on a page `page_h` high (css px). On a page too low for both terminals the drawer gives
/// way first, down to nothing.
pub fn clamp_height(wanted: f32, page_h: f32) -> f32 {
    let room = (page_h - MAIN_MIN).max(0.0);
    wanted.max(DRAWER_MIN).min(room)
}

/// The terminal a typed key, an IME text or a paste goes to. With the drawer holding the keys that is the drawer's
/// shell or nothing; without, the main one or nothing. It never falls back from one to the other.
pub fn typing_target(
    main: Option<&Arc<TermHandle>>,
    drawer: Option<&Arc<TermHandle>>,
    drawer_keys: bool,
) -> Option<Arc<TermHandle>> {
    let target = if drawer_keys { drawer } else { main };
    target.cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flare_shells::env::{
        CTL_PID_VAR, CTL_PIPE_VAR, Env, MCP_EXE_VAR, PLUGIN_DIRS_VAR, TAB_ID_VAR, TAB_TOKEN_VAR,
        env_get, env_has,
    };
    use flare_term::fake::{FakeShells, FakeSpawner};
    use flare_term::session::{CtlInstance, IsOurs, SessionManager, SessionSink};

    struct NullSink;
    impl SessionSink for NullSink {
        fn data(&self, _: &str, _: Vec<u8>) {}
        fn exit(&self, _: &str, _: Option<u32>) {}
    }

    const OURS: &str = "flare-claude-plugin";

    /// The environment a shell gets from a manager with `opts`; `OURS` is the plugin folder that counts as Flare's.
    fn started(opts: SessionOptions, plugin: &PluginEnv) -> Env {
        let sp = FakeSpawner::new();
        let opts = SessionOptions {
            is_ours: IsOurs(Arc::new(|dir| dir == OURS)),
            ..opts
        };
        let mgr = SessionManager::new(sp.clone(), FakeShells::new(), opts);
        assert!(mgr.spawn(
            "t+shell",
            "C:\\x",
            Some("pwsh"),
            Arc::new(NullSink),
            None,
            Some(plugin)
        ));
        let env = sp.made()[0].spec().env;
        mgr.kill_all();
        env
    }

    /// Flare started from a shell of another Flare's tab, by a person with a Claude folder of their own.
    fn parent() -> Vec<(String, String)> {
        [
            ("PATH", "bin"),
            (TAB_ID_VAR, "outer"),
            (TAB_TOKEN_VAR, "outer"),
            (CTL_PIPE_VAR, "outer"),
            (CTL_PID_VAR, "1"),
            (MCP_EXE_VAR, "outer"),
            (PLUGIN_DIRS_VAR, OURS),
            (crate::accounts::CLAUDE_VAR, "my-claude"),
        ]
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .to_vec()
    }

    const FLARES: [&str; 6] = [
        TAB_ID_VAR,
        TAB_TOKEN_VAR,
        CTL_PIPE_VAR,
        CTL_PID_VAR,
        MCP_EXE_VAR,
        PLUGIN_DIRS_VAR,
    ];

    #[test]
    fn the_second_shell_gets_nothing_that_names_or_speaks_for_the_tab() {
        let env = started(
            drawer_options(parent()),
            &plain_plugin_env(Some(OURS.to_string())),
        );
        for var in FLARES {
            assert!(!env_has(&env, var), "{var}");
        }
        assert_eq!(env_get(&env, "PATH"), Some("bin"));
        // The person's own Claude folder is theirs (the start of Flare drops one inherited from a tab), and Flare adds
        // no account of its own.
        assert_eq!(
            env_get(&env, crate::accounts::CLAUDE_VAR),
            Some("my-claude")
        );
        assert!(!env_has(&env, crate::accounts::CODEX_VAR));
        // A clean parent gives a clean shell as well.
        let env = started(drawer_options(Vec::new()), &plain_plugin_env(None));
        for var in FLARES {
            assert!(!env_has(&env, var), "{var}");
        }

        // The same start with a tab's own options has every one of them: the test would see them.
        let tab = SessionOptions {
            base_env: Some(parent()),
            ctl: Some(CtlInstance {
                pipe: "pipe".to_string(),
                pid: 7,
                mcp_exe: Some("mcp".to_string()),
            }),
            ..SessionOptions::default()
        };
        let plugin = PluginEnv {
            dir: OURS.to_string(),
            on: true,
            ..PluginEnv::default()
        };
        let env = started(tab, &plugin);
        for var in FLARES {
            assert!(env_has(&env, var), "{var}");
        }
    }

    #[test]
    fn the_second_shell_keeps_no_spare_shells() {
        assert_eq!(drawer_options(Vec::new()).warm_max, 0);
    }

    #[test]
    fn the_height_leaves_room_for_the_main_terminal_and_the_drawer_gives_way_first() {
        // A normal page: as asked, inside both limits.
        assert_eq!(clamp_height(DRAWER_INITIAL, 800.0), 240.0);
        assert_eq!(clamp_height(10.0, 800.0), DRAWER_MIN);
        assert_eq!(clamp_height(5000.0, 800.0), 640.0);
        // A huge page takes any height.
        assert_eq!(clamp_height(3000.0, 4000.0), 3000.0);
        // Just room for both, then too low: the drawer goes under its own least height, down to nothing.
        assert_eq!(clamp_height(240.0, 256.0), 96.0);
        assert_eq!(clamp_height(240.0, 200.0), 40.0);
        for page in [160.0, 100.0, 0.0, -5.0] {
            assert_eq!(clamp_height(240.0, page), 0.0, "{page}");
        }
    }

    #[test]
    fn a_typed_key_never_falls_through_to_the_other_terminal() {
        let mgr = SessionManager::new(
            FakeSpawner::new(),
            FakeShells::new(),
            SessionOptions::default(),
        );
        let main = TermHandle::new("t", Arc::clone(&mgr), 80, 24);
        let drawer = TermHandle::new("t+shell", mgr, 80, 24);
        let id = |t: Option<Arc<TermHandle>>| t.map(|h| h.id().to_string());
        let (m, d) = (Some(&main), Some(&drawer));
        assert_eq!(id(typing_target(m, d, false)).as_deref(), Some("t"));
        assert_eq!(id(typing_target(m, d, true)).as_deref(), Some("t+shell"));
        assert_eq!(id(typing_target(m, None, true)), None, "never the agent's");
        assert_eq!(id(typing_target(None, d, false)), None, "never the shell's");
        assert_eq!(id(typing_target(m, None, false)).as_deref(), Some("t"));
        assert_eq!(id(typing_target(None, None, true)), None);
    }
}
