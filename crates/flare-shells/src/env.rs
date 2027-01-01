//! pty_env, plugin env, FLARE_TAB_ID and the control channel variables.

use crate::prompt::cmd_prompt;

/// Environment pairs in order; keys keep their spelling (Windows names are case-blind, see `env_get`).
pub type Env = Vec<(String, String)>;

/// The tab token every shell in a Flare tab sees.
pub const TAB_ID_VAR: &str = "FLARE_TAB_ID";
/// The secret of the tab (control channel `hello`). Unlike `FLARE_TAB_ID`, which names the tab in hook lines
/// and to Sonara, this one is never printed, logged or sent anywhere: a process that has it IS the tab.
pub const TAB_TOKEN_VAR: &str = "FLARE_TAB_TOKEN";
/// The control channel's pipe of the Flare instance that started the shell (per profile).
pub const CTL_PIPE_VAR: &str = "FLARE_CTL_PIPE";
/// The process id of the Flare that serves the pipe. A client takes the pipe's server to be this process
/// and no other, so a process that squatted the pipe name first is not trusted with the tab's secret.
pub const CTL_PID_VAR: &str = "FLARE_CTL_PID";
/// Where `flare-mcp.exe` is, for the bundled Claude Code plugin's `.mcp.json`.
pub const MCP_EXE_VAR: &str = "FLARE_MCP_EXE";
/// The Claude Code plugin folder list (`;`-separated on Windows, `:` on macOS: [`PLUGIN_DIRS_SEP`]).
pub const PLUGIN_DIRS_VAR: &str = "CLAUDE_CODE_PLUGIN_DIRS";
/// What separates the folders of [`PLUGIN_DIRS_VAR`]: Claude Code splits it on Node's `path.delimiter`,
/// `;` on Windows and `:` on macOS (read in Claude Code 2.1.319's `pluginDirsFromEnv`, 2026-11-08).
pub const PLUGIN_DIRS_SEP: &str = if cfg!(windows) { ";" } else { ":" };
/// agy's switch for its OSC 7501 status reports. agy asks the terminal first (`OSC 7501 ; ?`); Flare
/// sets the switch instead of answering, so every shell gets it `on` unless the user set it already.
pub const AGY_STATUS_VAR: &str = "AGY_CLI_OSC7501";
/// Claude Code's switch for its "This session belongs to another account" question (rule 2231): with `1` a session goes
/// on with the account that is signed in now (its changelog and program, 2.1.358).
pub const NO_ACCOUNT_DIALOG_VAR: &str = "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG";
/// Variables that name another session; a shell in a Flare tab never inherits them.
pub const SESSION_MARKERS: [&str; 13] = [
    "CLAUDECODE",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ID",
    // Set while that session is on Remote Control: a Flare started from it would read every tab as on (rule 1799).
    "CLAUDE_CODE_BRIDGE_SESSION_ID",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_PID",
    "CLAUDE_PLUGIN_DATA",
    "CLAUDE_EFFORT",
    "CODEX_COMPANION_SESSION_ID",
    "CODEX_COMPANION_TRANSCRIPT_PATH",
];
/// Variables that name the tmux, screen or Zellij pane Flare was started from. A tab is not in that pane, so
/// a shell never inherits them; one of these programs started inside a tab sets its own.
pub const MULTIPLEXER_MARKERS: [&str; 6] = [
    "TMUX",
    "TMUX_PANE",
    "STY",
    "ZELLIJ",
    "ZELLIJ_SESSION_NAME",
    "ZELLIJ_PANE_ID",
];

/// What a shell learns about the control channel (rule S1: the token is per tab and unguessable, the
/// pipe is per Flare instance). Variables the user already had under these names are replaced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CtlEnv {
    pub tab_token: String,
    pub pipe: String,
    /// The process id of the Flare that serves the pipe.
    pub pid: u32,
    /// The absolute path of `flare-mcp.exe`, when it was found beside `flare.exe`.
    pub mcp_exe: Option<String>,
}

/// Whether the Claude Code plugin folder is on for a tab, and where it is.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct PluginEnv {
    pub dir: String,
    pub on: bool,
    /// The account variables a new tab gets (rule 1535): `CLAUDE_CONFIG_DIR` and `CODEX_HOME` of an extra account in
    /// use, set over any inherited value whatever its case. Empty for the default accounts: no variable at all.
    pub env: Vec<(String, String)>,
    /// A Claude session's resume lets the account the tab runs under continue a session another account started
    /// (`--allow-account-switch`, rule 1543), and a session that stays open asks nothing after a switch
    /// ([`NO_ACCOUNT_DIALOG_VAR`], rule 2231): on while this PC has more than one Claude account.
    pub account_switch: bool,
}

/// Case-insensitive lookup (Windows names are case-blind).
pub fn env_get<'a>(env: &'a Env, key: &str) -> Option<&'a str> {
    env.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}

pub fn env_has(env: &Env, key: &str) -> bool {
    env_get(env, key).is_some()
}

/// "" for None; `"<1|0>|<dir>"` for Some. A warm shell is adopted only on an equal key.
pub fn plugin_key(p: Option<&PluginEnv>) -> String {
    match p {
        None => String::new(),
        // A warm spare is adopted only by a tab of the same accounts (rule 1535).
        Some(p) => {
            let mut k = format!("{}|{}", if p.on { 1 } else { 0 }, p.dir);
            for (name, v) in &p.env {
                k.push_str(&format!("|{name}={v}"));
            }
            // A spare from before the second account lacks the variable of rule 2231.
            if p.account_switch {
                k.push_str("|accounts");
            }
            k
        }
    }
}

/// The user's plugin folders (split on [`PLUGIN_DIRS_SEP`], blank entries and entries `is_ours` names dropped),
/// with `dir` appended when given and not already present (case-insensitive). Joined with the same separator.
pub fn with_plugin_dir(
    dirs: Option<&str>,
    dir: Option<&str>,
    is_ours: &dyn Fn(&str) -> bool,
) -> String {
    let mut out: Vec<String> = dirs
        .unwrap_or("")
        .split(PLUGIN_DIRS_SEP)
        .map(str::trim)
        .filter(|s| !s.is_empty() && !is_ours(s))
        .map(str::to_string)
        .collect();
    if let Some(d) = dir.map(str::trim)
        && !out.iter().any(|x| x.eq_ignore_ascii_case(d))
    {
        out.push(d.to_string());
    }
    out.join(PLUGIN_DIRS_SEP)
}

/// The environment a shell in a Flare tab sees (see the plan, Task 6).
pub fn pty_env(
    from: &[(String, String)],
    shell_id: Option<&str>,
    plugin: Option<&PluginEnv>,
    is_ours: Option<&dyn Fn(&str) -> bool>,
    tab_token: Option<&str>,
    ctl: Option<&CtlEnv>,
) -> Env {
    let mut prompt: Option<String> = None;
    let mut out: Env = Vec::with_capacity(from.len() + 4);
    for (k, v) in from {
        let up = k.to_ascii_uppercase();
        if up == "PROMPT" {
            prompt = Some(v.clone());
        }
        let silences_colour = up == "NO_COLOR"
            || (up == "FORCE_COLOR"
                && matches!(v.to_ascii_lowercase().as_str(), "0" | "false" | "none"));
        let is_session = SESSION_MARKERS
            .iter()
            .chain(&MULTIPLEXER_MARKERS)
            .any(|m| *m == up);
        // The variables Flare sets itself are never inherited: a Flare started from a Flare tab must not
        // hand its shells the outer tab's secret.
        let ours = up == TAB_ID_VAR
            || up == TAB_TOKEN_VAR
            || up == CTL_PIPE_VAR
            || up == CTL_PID_VAR
            || up == MCP_EXE_VAR
            || up == crate::first::NAME_ENV
            || up == crate::first::MESSAGE_ENV;
        if silences_colour || is_session || up == "TERM" || up == "COLORTERM" || ours {
            continue;
        }
        out.push((k.clone(), v.clone()));
    }
    out.push(("TERM".to_string(), "xterm-256color".to_string()));
    out.push(("COLORTERM".to_string(), "truecolor".to_string()));
    if !env_has(&out, AGY_STATUS_VAR) {
        out.push((AGY_STATUS_VAR.to_string(), "on".to_string()));
    }
    if let Some(token) = tab_token {
        out.push((TAB_ID_VAR.to_string(), token.to_string()));
    }
    if let Some(c) = ctl {
        out.push((TAB_TOKEN_VAR.to_string(), c.tab_token.clone()));
        out.push((CTL_PIPE_VAR.to_string(), c.pipe.clone()));
        out.push((CTL_PID_VAR.to_string(), c.pid.to_string()));
        if let Some(exe) = &c.mcp_exe {
            out.push((MCP_EXE_VAR.to_string(), exe.clone()));
        }
    }
    if shell_id == Some("cmd") {
        out.retain(|(k, _)| !k.eq_ignore_ascii_case("PROMPT"));
        out.push(("PROMPT".to_string(), cmd_prompt(prompt.as_deref())));
    }
    if let Some(p) = plugin {
        for (k, v) in &p.env {
            out.retain(|(o, _)| !o.eq_ignore_ascii_case(k));
            out.push((k.clone(), v.clone()));
        }
        // The person's own value stands, whatever it says.
        if p.account_switch && !env_has(&out, NO_ACCOUNT_DIALOG_VAR) {
            out.push((NO_ACCOUNT_DIALOG_VAR.to_string(), "1".to_string()));
        }
    }
    if let Some(p) = plugin.filter(|p| !p.dir.is_empty()) {
        let never = |_: &str| false;
        let ours: &dyn Fn(&str) -> bool = is_ours.unwrap_or(&never);
        let existing = out
            .iter()
            .position(|(k, _)| k.eq_ignore_ascii_case(PLUGIN_DIRS_VAR));
        let dirs = with_plugin_dir(
            existing.map(|i| out[i].1.as_str()),
            if p.on { Some(p.dir.as_str()) } else { None },
            ours,
        );
        match existing {
            Some(i) if dirs.is_empty() => {
                out.remove(i);
            }
            Some(i) => out[i].1 = dirs,
            None if !dirs.is_empty() => out.push((PLUGIN_DIRS_VAR.to_string(), dirs)),
            None => {}
        }
    }
    // macOS: TERM_PROGRAM, a UTF-8 locale and zsh's integration shim (`macos::env`).
    #[cfg(not(windows))]
    crate::macos::env::finish(
        &mut out,
        shell_id,
        crate::macos::integration::installed_dir().as_deref(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    const DIR: &str = "C:\\PT\\resources\\claude-plugin";
    #[cfg(not(windows))]
    const DIR: &str = "/PT/resources/claude-plugin";
    /// The user's own plugin folders and an inherited copy of Flare's, in the platform's spelling.
    #[cfg(windows)]
    const MINE: &str = "D:\\mine";
    #[cfg(not(windows))]
    const MINE: &str = "/Volumes/D/mine";
    #[cfg(windows)]
    const TOO: &str = "E:\\too";
    #[cfg(not(windows))]
    const TOO: &str = "/Volumes/E/too";
    #[cfg(windows)]
    const STABLE: &str = "C:\\stable\\claude-plugin";
    #[cfg(not(windows))]
    const STABLE: &str = "/stable/claude-plugin";

    /// Folders joined the way Claude Code reads the list on this platform.
    fn list(dirs: &[&str]) -> String {
        dirs.join(PLUGIN_DIRS_SEP)
    }

    fn e(p: &[(&str, &str)]) -> Env {
        p.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn get<'a>(env: &'a Env, k: &str) -> Option<&'a str> {
        env_get(env, k)
    }

    fn on() -> PluginEnv {
        PluginEnv {
            dir: DIR.to_string(),
            on: true,
            env: Vec::new(),
            account_switch: false,
        }
    }

    fn off() -> PluginEnv {
        PluginEnv {
            dir: DIR.to_string(),
            on: false,
            env: Vec::new(),
            account_switch: false,
        }
    }

    fn count_upper(env: &Env, key: &str) -> usize {
        env.iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(key))
            .count()
    }

    #[test]
    fn names_the_tab_and_never_keeps_an_inherited_one() {
        let r = pty_env(
            &e(&[("FLARE_TAB_ID", "old"), ("Flare_Tab_Id", "older")]),
            Some("pwsh"),
            None,
            None,
            Some("tok-1"),
            None,
        );
        assert_eq!(get(&r, TAB_ID_VAR), Some("tok-1"));
        assert_eq!(count_upper(&r, TAB_ID_VAR), 1);
        let r2 = pty_env(&e(&[("FLARE_TAB_ID", "old")]), None, None, None, None, None);
        assert!(!env_has(&r2, TAB_ID_VAR));
    }

    fn ctl() -> CtlEnv {
        CtlEnv {
            tab_token: "ab".repeat(32),
            pipe: "\\\\.\\pipe\\flare-ctl-1-2".to_string(),
            pid: 4242,
            mcp_exe: Some("C:\\Flare\\flare-mcp.exe".to_string()),
        }
    }

    #[test]
    fn the_control_channel_variables_reach_the_shell_and_replace_the_users_own() {
        let r = pty_env(
            &e(&[
                ("FLARE_TAB_TOKEN", "stolen"),
                ("Flare_Ctl_Pid", "1"),
                ("flare_ctl_pipe", "\\\\.\\pipe\\other"),
                ("Flare_Mcp_Exe", "C:\\evil.exe"),
                ("FLARE_FIRST_MESSAGE", "an outer tab's words"),
                ("Flare_First_Name", "outer"),
            ]),
            Some("pwsh"),
            None,
            None,
            Some("tab-id"),
            Some(&ctl()),
        );
        // Rule 1827: a first message is its own tab's only.
        assert_eq!(count_upper(&r, crate::first::MESSAGE_ENV), 0);
        assert_eq!(count_upper(&r, crate::first::NAME_ENV), 0);
        assert_eq!(get(&r, TAB_TOKEN_VAR), Some("ab".repeat(32).as_str()));
        assert_eq!(get(&r, CTL_PIPE_VAR), Some("\\\\.\\pipe\\flare-ctl-1-2"));
        assert_eq!(get(&r, MCP_EXE_VAR), Some("C:\\Flare\\flare-mcp.exe"));
        assert_eq!(get(&r, CTL_PID_VAR), Some("4242"));
        for k in [TAB_TOKEN_VAR, CTL_PIPE_VAR, CTL_PID_VAR, MCP_EXE_VAR] {
            assert_eq!(count_upper(&r, k), 1, "{k}");
        }
        // The secret and the tab's public id are different variables with different values.
        assert_ne!(get(&r, TAB_TOKEN_VAR), get(&r, TAB_ID_VAR));
    }

    #[test]
    fn without_a_channel_an_inherited_token_never_passes() {
        let r = pty_env(
            &e(&[
                ("FLARE_TAB_TOKEN", "outer"),
                ("FLARE_CTL_PIPE", "p"),
                ("FLARE_CTL_PID", "7"),
                ("FLARE_MCP_EXE", "x"),
            ]),
            Some("pwsh"),
            None,
            None,
            None,
            None,
        );
        for k in [TAB_TOKEN_VAR, CTL_PIPE_VAR, CTL_PID_VAR, MCP_EXE_VAR] {
            assert!(!env_has(&r, k), "{k}");
        }
    }

    #[test]
    fn no_exe_means_no_exe_variable() {
        let mut c = ctl();
        c.mcp_exe = None;
        let r = pty_env(&[], Some("pwsh"), None, None, None, Some(&c));
        assert!(env_has(&r, TAB_TOKEN_VAR) && env_has(&r, CTL_PIPE_VAR));
        assert!(!env_has(&r, MCP_EXE_VAR));
    }

    #[test]
    fn turns_agys_status_reports_on_unless_the_user_chose() {
        let r = pty_env(&[], Some("pwsh"), None, None, None, None);
        assert_eq!(get(&r, AGY_STATUS_VAR), Some("on"));
        let r = pty_env(
            &e(&[("agy_cli_osc7501", "off")]),
            Some("cmd"),
            None,
            None,
            None,
            None,
        );
        assert_eq!(get(&r, AGY_STATUS_VAR), Some("off"));
        assert_eq!(count_upper(&r, AGY_STATUS_VAR), 1);
    }

    #[test]
    fn answers_for_what_the_panel_can_display_not_for_its_launcher() {
        let r = pty_env(
            &e(&[("TERM", "dumb"), ("PATH", "C:\\bin")]),
            Some("pwsh"),
            None,
            None,
            None,
            None,
        );
        assert_eq!(get(&r, "TERM"), Some("xterm-256color"));
        assert_eq!(get(&r, "COLORTERM"), Some("truecolor"));
        assert_eq!(get(&r, "PATH"), Some("C:\\bin"));
    }

    #[test]
    fn drops_the_variables_that_would_silence_colour() {
        let r = pty_env(
            &e(&[("NO_COLOR", "1"), ("FORCE_COLOR", "0")]),
            Some("pwsh"),
            None,
            None,
            None,
            None,
        );
        assert!(!env_has(&r, "NO_COLOR"));
        assert!(!env_has(&r, "FORCE_COLOR"));
    }

    #[test]
    fn keeps_force_color_that_asks_for_more() {
        let r = pty_env(
            &e(&[("FORCE_COLOR", "3")]),
            Some("pwsh"),
            None,
            None,
            None,
            None,
        );
        assert_eq!(get(&r, "FORCE_COLOR"), Some("3"));
        for v in ["false", "none", "FALSE"] {
            let r = pty_env(
                &e(&[("FORCE_COLOR", v)]),
                Some("pwsh"),
                None,
                None,
                None,
                None,
            );
            assert!(!env_has(&r, "FORCE_COLOR"), "{v} must be dropped");
        }
    }

    #[test]
    fn never_passes_on_another_sessions_identity() {
        let r = pty_env(
            &e(&[
                ("CLAUDECODE", "1"),
                ("CLAUDE_CODE_CHILD_SESSION", "1"),
                (
                    "CLAUDE_CODE_SESSION_ID",
                    "9fa24458-8fe5-4386-81d3-58cd302bee2d",
                ),
                ("CLAUDE_CODE_BRIDGE_SESSION_ID", "cse_x"),
                ("CLAUDE_CODE_MESSAGING_SOCKET", "\\\\.\\pipe\\cc-msg-abc"),
                ("CLAUDE_CODE_MESSAGING_TOKEN", "secret"),
                ("CODEX_COMPANION_SESSION_ID", "x"),
                ("PATH", "C:\\bin"),
            ]),
            Some("pwsh"),
            None,
            None,
            None,
            None,
        );
        for k in [
            "CLAUDECODE",
            "CLAUDE_CODE_CHILD_SESSION",
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_CODE_BRIDGE_SESSION_ID",
            "CLAUDE_CODE_MESSAGING_SOCKET",
            "CLAUDE_CODE_MESSAGING_TOKEN",
            "CODEX_COMPANION_SESSION_ID",
        ] {
            assert!(!env_has(&r, k), "{k} must not pass");
        }
        assert_eq!(get(&r, "PATH"), Some("C:\\bin"));
    }

    #[test]
    fn never_passes_on_the_pane_flare_was_started_from() {
        let r = pty_env(
            &e(&[
                ("TMUX", "/tmp/tmux-501/default,4242,0"),
                ("TMUX_PANE", "%3"),
                ("STY", "4242.pts-0.host"),
                ("zellij", "0"),
                ("ZELLIJ_SESSION_NAME", "outer"),
                ("ZELLIJ_PANE_ID", "1"),
                ("PATH", "C:\\bin"),
            ]),
            Some("pwsh"),
            None,
            None,
            None,
            None,
        );
        for k in [
            "TMUX",
            "TMUX_PANE",
            "STY",
            "ZELLIJ",
            "ZELLIJ_SESSION_NAME",
            "ZELLIJ_PANE_ID",
        ] {
            assert!(!env_has(&r, k), "{k} must not pass");
        }
        assert_eq!(get(&r, "PATH"), Some("C:\\bin"));
    }

    #[test]
    fn keeps_the_users_own_multiplexer_settings() {
        let own = [
            ("TMUX_TMPDIR", "/tmp/mine"),
            ("ZELLIJ_CONFIG_DIR", "/home/me/zellij"),
            ("SCREENDIR", "/home/me/screen"),
            ("PORT", "3000"),
        ];
        let r = pty_env(&e(&own), Some("pwsh"), None, None, None, None);
        for (k, v) in own {
            assert_eq!(get(&r, k), Some(v), "{k}");
        }
    }

    #[test]
    fn keeps_the_claude_code_variables_that_are_real_configuration() {
        let r = pty_env(
            &e(&[
                ("CLAUDE_CODE_MAX_WEB_SEARCHES_PER_SESSION", "500"),
                ("CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS", "1"),
                ("ANTHROPIC_API_KEY", "k"),
            ]),
            Some("pwsh"),
            None,
            None,
            None,
            None,
        );
        assert_eq!(
            get(&r, "CLAUDE_CODE_MAX_WEB_SEARCHES_PER_SESSION"),
            Some("500")
        );
        assert_eq!(get(&r, "CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS"), Some("1"));
        assert_eq!(get(&r, "ANTHROPIC_API_KEY"), Some("k"));
    }

    #[test]
    fn never_forces_hyperlinks() {
        let r = pty_env(&[], Some("pwsh"), None, None, None, None);
        assert_eq!(count_upper(&r, "FORCE_HYPERLINK"), 0);
    }

    #[test]
    fn keeps_the_users_force_hyperlink() {
        let r = pty_env(
            &e(&[("FORCE_HYPERLINK", "0")]),
            Some("pwsh"),
            None,
            None,
            None,
            None,
        );
        assert_eq!(get(&r, "FORCE_HYPERLINK"), Some("0"));
    }

    #[test]
    fn force_hyperlink_has_one_spelling() {
        let r = pty_env(
            &e(&[("force_hyperlink", "0")]),
            Some("pwsh"),
            None,
            None,
            None,
            None,
        );
        assert_eq!(get(&r, "force_hyperlink"), Some("0"));
        assert_eq!(count_upper(&r, "FORCE_HYPERLINK"), 1);
        assert!(r.iter().any(|(k, _)| k == "force_hyperlink"));
    }

    #[test]
    fn passes_everything_else_through_untouched() {
        let r = pty_env(&e(&[("FOO", "bar")]), Some("pwsh"), None, None, None, None);
        assert_eq!(get(&r, "FOO"), Some("bar"));
        assert!(!env_has(&r, "GONE"));
    }

    #[test]
    fn plugin_dir_added_when_on() {
        let r = pty_env(&[], Some("pwsh"), Some(&on()), None, None, None);
        assert_eq!(get(&r, PLUGIN_DIRS_VAR), Some(DIR));
    }

    #[test]
    fn plugin_dir_appended_after_the_users() {
        let users = list(&[MINE, TOO]);
        let r = pty_env(
            &e(&[("CLAUDE_CODE_PLUGIN_DIRS", &users)]),
            Some("pwsh"),
            Some(&on()),
            None,
            None,
            None,
        );
        assert_eq!(
            get(&r, PLUGIN_DIRS_VAR),
            Some(list(&[MINE, TOO, DIR]).as_str())
        );
    }

    #[test]
    fn plugin_dir_keeps_the_existing_spelling() {
        let r = pty_env(
            &e(&[("Claude_Code_Plugin_Dirs", MINE)]),
            Some("pwsh"),
            Some(&on()),
            None,
            None,
            None,
        );
        assert_eq!(
            get(&r, "Claude_Code_Plugin_Dirs"),
            Some(list(&[MINE, DIR]).as_str())
        );
        assert!(!r.iter().any(|(k, _)| k == PLUGIN_DIRS_VAR));
    }

    #[test]
    fn plugin_dir_not_added_twice() {
        let lower = DIR.to_lowercase();
        let r = pty_env(
            &e(&[("CLAUDE_CODE_PLUGIN_DIRS", &lower)]),
            Some("pwsh"),
            Some(&on()),
            None,
            None,
            None,
        );
        assert_eq!(get(&r, PLUGIN_DIRS_VAR), Some(lower.as_str()));
    }

    #[test]
    fn plugin_dir_left_out_when_off_and_the_users_value_kept() {
        let r = pty_env(&[], Some("pwsh"), Some(&off()), None, None, None);
        assert!(!env_has(&r, PLUGIN_DIRS_VAR));
        let r = pty_env(
            &e(&[("CLAUDE_CODE_PLUGIN_DIRS", MINE)]),
            Some("pwsh"),
            Some(&off()),
            None,
            None,
            None,
        );
        assert_eq!(get(&r, PLUGIN_DIRS_VAR), Some(MINE));
    }

    #[test]
    fn inherited_copy_of_our_plugin_is_dropped() {
        let ours = |d: &str| d == STABLE;
        let both = list(&[MINE, STABLE]);
        let input = e(&[("CLAUDE_CODE_PLUGIN_DIRS", &both)]);
        let r = pty_env(&input, Some("pwsh"), Some(&on()), Some(&ours), None, None);
        assert_eq!(get(&r, PLUGIN_DIRS_VAR), Some(list(&[MINE, DIR]).as_str()));
        let r = pty_env(&input, Some("pwsh"), Some(&off()), Some(&ours), None, None);
        assert_eq!(get(&r, PLUGIN_DIRS_VAR), Some(MINE));
        let only = e(&[("CLAUDE_CODE_PLUGIN_DIRS", STABLE)]);
        let r = pty_env(&only, Some("pwsh"), Some(&off()), Some(&ours), None, None);
        assert!(!env_has(&r, PLUGIN_DIRS_VAR));
    }

    #[test]
    fn no_plugin_means_the_variable_is_untouched() {
        let ours = |_: &str| true;
        let odd = list(&[MINE, "", STABLE]);
        let from = e(&[("CLAUDE_CODE_PLUGIN_DIRS", &odd), ("FOO", "x")]);
        assert_eq!(
            pty_env(&from, Some("pwsh"), None, Some(&ours), None, None),
            pty_env(&from, Some("pwsh"), None, None, None, None)
        );
        let kept = pty_env(&from, Some("pwsh"), None, None, None, None);
        assert_eq!(get(&kept, PLUGIN_DIRS_VAR), Some(odd.as_str()));
        assert!(!env_has(
            &pty_env(&[], Some("pwsh"), None, Some(&ours), None, None),
            PLUGIN_DIRS_VAR
        ));
    }

    #[test]
    fn the_folder_list_is_split_the_way_claude_code_splits_it() {
        // Node's `path.delimiter`: `;` on Windows, `:` on macOS. A `;` inside a Mac folder name is a name
        // character, and a `:` in a Windows drive path is no separator.
        assert_eq!(PLUGIN_DIRS_SEP, if cfg!(windows) { ";" } else { ":" });
        let never = |_: &str| false;
        #[cfg(not(windows))]
        assert_eq!(
            with_plugin_dir(Some("/a;b:/c"), Some("/F/claude-plugin"), &never),
            "/a;b:/c:/F/claude-plugin"
        );
        #[cfg(windows)]
        assert_eq!(
            with_plugin_dir(Some("D:\\a;E:\\b"), Some("C:\\F\\claude-plugin"), &never),
            "D:\\a;E:\\b;C:\\F\\claude-plugin"
        );
    }

    /// Rule 2231: with more than one Claude account a tab's Claude asks nothing after a switch. With one account nothing
    /// is set, the person's own value stands, and a spare shell from before the second account is not taken.
    #[test]
    fn claude_asks_nothing_after_a_switch_only_with_several_accounts() {
        let several = PluginEnv {
            account_switch: true,
            ..off()
        };
        let of = |from: &[(&str, &str)], p: &PluginEnv| {
            let r = pty_env(&e(from), Some("pwsh"), Some(p), None, None, None);
            assert!(count_upper(&r, NO_ACCOUNT_DIALOG_VAR) <= 1);
            get(&r, NO_ACCOUNT_DIALOG_VAR).map(str::to_string)
        };
        assert_eq!(of(&[], &several).as_deref(), Some("1"));
        assert_eq!(of(&[], &off()), None);
        for own in ["0", ""] {
            let from = [("Claude_Code_Disable_Account_Dialog", own)];
            assert_eq!(of(&from, &several).as_deref(), Some(own));
        }
        assert_ne!(plugin_key(Some(&several)), plugin_key(Some(&off())));
    }

    #[test]
    fn plugin_key_distinguishes_on_and_off() {
        assert_eq!(plugin_key(None), "");
        assert_ne!(plugin_key(Some(&on())), plugin_key(Some(&off())));
        assert_eq!(plugin_key(Some(&on())), plugin_key(Some(&on().clone())));
    }

    #[test]
    fn with_plugin_dir_drops_empty_entries() {
        let sep = PLUGIN_DIRS_SEP;
        assert_eq!(
            with_plugin_dir(Some(&format!("{sep}a{sep}{sep}")), Some("b"), &|_| false),
            format!("a{sep}b")
        );
        assert_eq!(with_plugin_dir(None, None, &|_| false), "");
    }

    #[test]
    fn prompt_reaches_cmd_through_its_environment_only() {
        let r = pty_env(
            &e(&[("PROMPT", "$P$G")]),
            Some("cmd"),
            None,
            None,
            None,
            None,
        );
        assert_eq!(get(&r, "PROMPT"), Some("$e]9;9;$P$e\\$P$G"));
        let r = pty_env(&[], Some("cmd"), None, None, None, None);
        assert_eq!(get(&r, "PROMPT"), Some("$e]9;9;$P$e\\$P$G"));
        let r = pty_env(
            &e(&[("PROMPT", "$P$G")]),
            Some("pwsh"),
            None,
            None,
            None,
            None,
        );
        assert_eq!(get(&r, "PROMPT"), Some("$P$G"));
        let r = pty_env(&[], Some("pwsh"), None, None, None, None);
        assert_eq!(get(&r, "PROMPT"), None);
    }
}
