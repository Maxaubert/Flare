//! `sessionsList` (issue #61): `flare sessions` against the built app.
//!
//! No Flare runs at first: the command says so, exits 3 and starts none. Then the app opens with two saved tabs, and the
//! command prints both, as JSON and as a table, with or without a tab's own variables (no agent is in the tab). Over the
//! raw channel neither a caller with no secret nor a tab's own secret gets the list, and no secret is in what the command
//! printed. An agent's tab, which lists itself only, is held by the app's unit tests.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use flare_ctl::Method;
use serde_json::{json, Value};

use super::ctl::{hello, info, remote_code};
use crate::ctx::{App, Ctx, Launch};
use crate::session::Session;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const WAIT: Duration = Duration::from_secs(10);

/// The command as a shell of this world runs it.
struct Shell {
    exe: PathBuf,
    root: PathBuf,
    profile: PathBuf,
    env: Vec<(String, String)>,
}

impl Shell {
    /// `flare sessions <args>`, with `tab` set as well: exit code, stdout, stderr.
    fn sessions(
        &self,
        args: &[&str],
        tab: &[(&str, &str)],
    ) -> Result<(Option<i32>, String, String), String> {
        let mut cmd = Command::new(&self.exe);
        cmd.arg("sessions")
            .args(args)
            .arg(format!("--user-data-dir={}", self.profile.display()))
            .arg("--e2e")
            .current_dir(&self.root)
            .envs(self.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            // This run may itself be inside a Flare tab; the command must not think so.
            .env_remove("FLARE_TAB_ID")
            .env_remove("FLARE_TAB_TOKEN")
            .env_remove("FLARE_CTL_PIPE")
            .env_remove("FLARE_CTL_PID")
            .envs(tab.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        let out = cmd
            .output()
            .map_err(|e| format!("run flare sessions: {e}"))?;
        let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
        Ok((out.status.code(), text(&out.stdout), text(&out.stderr)))
    }
}

/// True when both name one folder, however each is spelled (a link, a short name).
fn same_folder(said: &Value, want: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).ok();
    let said = said.as_str().and_then(|s| real(Path::new(s)));
    said.is_some() && said == real(want)
}

pub fn sessions_list(ctx: &mut Ctx) -> Result<(), String> {
    let exe = ctx.exe.clone();
    let world = ctx.ensure_world();
    let folders = [world.alpha.clone(), world.beta.clone()];
    let shell = Shell {
        exe,
        root: world.root.clone(),
        profile: world.profile.clone(),
        env: world.env(),
    };
    super::lifecycle::write_tabs(&shell.profile, &folders)?;

    let (code, out, err) = shell.sessions(&["--json"], &[])?;
    ctx.ok(
        code == Some(3) && out.is_empty() && err.lines().count() == 1,
        format!(
            "with no Flare running it exits 3 with one line on stderr ({code:?} {out:?} {err:?})"
        ),
    );
    ctx.ok(
        Session::connect(&shell.profile, Duration::from_millis(500)).is_err(),
        "and starts none",
    );

    let mut app = ctx.launch(Launch {
        renderer: Some("software"),
        ..Launch::default()
    })?;
    let r = listed(ctx, &mut app, &shell, &folders);
    let left = app.close();
    ctx.ok(left, "the app quits by itself");
    r
}

fn listed(
    ctx: &mut Ctx,
    app: &mut App,
    shell: &Shell,
    folders: &[PathBuf; 2],
) -> Result<(), String> {
    // No wait first: the command itself waits for the saved tabs.
    let (code, raw, err) = shell.sessions(&["--json"], &[])?;
    let list: Value = serde_json::from_str(&raw).unwrap_or_default();
    ctx.ok(
        code == Some(0) && raw.lines().count() == 1 && list.is_object(),
        format!("--json prints one line of JSON ({code:?} {raw:?} {err:?})"),
    );
    ctx.ok(
        list["version"] == json!(1) && list["scope"] == json!("all"),
        "it is version 1 and holds every tab",
    );
    let tabs = list["tabs"].as_array().cloned().unwrap_or_default();
    ctx.ok(
        tabs.len() == 2
            && tabs
                .iter()
                .zip(folders)
                .all(|(t, want)| same_folder(&t["folder"], want)),
        format!("the two saved tabs are listed in the sidebar's order ({tabs:?})"),
    );
    ctx.ok(
        !tabs.is_empty()
            && tabs.iter().all(|t| {
                t["state"] == json!("none")
                    && ["agent", "session", "machine"]
                        .iter()
                        .all(|k| t.get(k) == Some(&Value::Null))
                    && t["name"].as_str().is_some_and(|n| !n.is_empty())
                    && t["changed_at"].as_str().is_some_and(|at| at.ends_with('Z'))
            }),
        "a plain shell has a name, a UTC time, the state none and no agent",
    );

    let (code, table, err) = shell.sessions(&[], &[])?;
    let lines: Vec<&str> = table.lines().collect();
    ctx.ok(
        code == Some(0)
            && lines.len() == 3
            && lines[0].starts_with("STATE")
            && lines[1..].iter().zip(folders).all(|(line, folder)| {
                let name = folder.file_name().unwrap_or_default().to_string_lossy();
                line.starts_with("none") && line.contains(&*name)
            }),
        format!(
            "without --json it is a table of a header and two rows ({code:?} {table:?} {err:?})"
        ),
    );

    let mut found = None;
    ctx.until("both tabs to have a secret", 20_000, &mut || {
        found = info(app).filter(|i| i.tabs.len() == 2);
        found.is_some()
    });
    let inf = found.ok_or("ctl.info names no two tabs")?;
    let (id, _, secret) = inf
        .tabs
        .iter()
        .find(|t| t.1)
        .cloned()
        .ok_or("no tab is in front")?;
    let pid = inf.pid.to_string();
    let inside = [
        ("FLARE_TAB_ID", id.as_str()),
        ("FLARE_TAB_TOKEN", secret.as_str()),
        ("FLARE_CTL_PIPE", inf.pipe.as_str()),
        ("FLARE_CTL_PID", pid.as_str()),
    ];
    let (code, own, err) = shell.sessions(&["--json"], &inside)?;
    let list: Value = serde_json::from_str(&own).unwrap_or_default();
    ctx.ok(
        code == Some(0)
            && list["scope"] == json!("all")
            && list["tabs"].as_array().is_some_and(|t| t.len() == 2),
        format!("the person's shell in a tab gets every tab too ({code:?} {own:?} {err:?})"),
    );

    // The channel itself: without the list key nobody gets the list.
    let mut anon = hello(&inf.pipe, None).map_err(|e| format!("hello without a secret: {e}"))?;
    let refused = remote_code(&anon.call(Method::SessionsList, json!({}), WAIT));
    ctx.ok(
        refused == "forbidden",
        format!("a caller with no secret is refused the list ({refused})"),
    );
    let none = anon.call(Method::TabsList, json!({}), WAIT);
    ctx.ok(
        none.is_ok_and(|v| v["tabs"].as_array().is_some_and(Vec::is_empty)),
        "and still sees no tabs",
    );
    let mut tab = hello(&inf.pipe, Some(&secret)).map_err(|e| format!("hello as the tab: {e}"))?;
    let refused = remote_code(&tab.call(Method::SessionsList, json!({}), WAIT));
    ctx.ok(
        refused == "forbidden",
        format!("a tab's secret alone is refused the list ({refused})"),
    );

    let key = std::fs::read_to_string(shell.profile.join("session-list.key")).unwrap_or_default();
    let key = key.trim();
    let printed = [raw, table, own].concat();
    ctx.ok(
        !key.is_empty()
            && !printed.contains(key)
            && inf.tabs.iter().all(|(_, _, s)| !printed.contains(s)),
        "neither the list key nor a tab's secret is in what the command printed",
    );
    Ok(())
}
