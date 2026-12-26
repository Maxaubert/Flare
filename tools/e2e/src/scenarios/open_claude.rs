//! `openClaude` (rule 1827): `flare open <folder> --claude` against the built app, with a stand-in `claude.exe`.
//!
//! No Flare runs at first and the profile holds two saved tabs. A missing folder and a message that could be a command of
//! Claude's own exit 1 and start nothing. The command then starts Flare as a normal launch (with `--e2e` passed on, so its
//! window is parked), the two saved tabs come back and the new one joins them in front; the stand-in got the name and the
//! message unchanged, once. The command run with a tab's own variables (an agent) opens behind. After a restart both Claude
//! tabs resume the session they named, and the message is not sent again.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use flare_e2e_proto::Request;
use flare_tabs::restore::parse_tabs;
use serde_json::{json, Value};

use crate::ctx::{Ctx, Launch};
use crate::session::{AppState, Session};
use crate::standins::claude_exe;
use crate::world::World;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Holds what a shell could take for more than text.
const MESSAGE: &str = "--print \"two words\" $(New-Item pwned) `x; echo a & b %PATH%\nline two: \u{65e5}\u{672c} it's";

/// Runs the command in the world's folder: exit code, stdout, stderr.
fn command(
    exe: &Path,
    world: &World,
    env: &[(String, String)],
    args: &[&str],
) -> Result<(Option<i32>, String, String), String> {
    let mut cmd = Command::new(exe);
    cmd.arg("open")
        .args(args)
        .arg(format!("--user-data-dir={}", world.profile.display()))
        .arg("--e2e")
        .current_dir(&world.root)
        // This run may itself be inside a Flare tab; the command must not think so.
        .env_remove("FLARE_TAB_ID")
        .env_remove("FLARE_TAB_TOKEN")
        .env_remove("FLARE_CTL_PIPE")
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().map_err(|e| format!("run flare open: {e}"))?;
    let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
    Ok((out.status.code(), text(&out.stdout), text(&out.stderr)))
}

pub fn open_claude(ctx: &mut Ctx) -> Result<(), String> {
    let world = ctx.new_world();
    let r = run(ctx, &world);
    // The command started this Flare, not the harness: asked to quit, then reaped by its profile.
    if let Ok(mut s) = Session::connect(&world.profile, Duration::from_secs(1)) {
        let _ = s.call(&Request::Quit { force: true });
    }
    ctx.until("the started Flare to quit", 15_000, &mut || gone(&world));
    crate::proc::reap_by_profile(&world.profile);
    r
}

fn gone(world: &World) -> bool {
    Session::connect(&world.profile, Duration::from_millis(200)).is_err()
}

fn front_cwd(s: &AppState) -> String {
    let front = s.front.as_deref().unwrap_or_default();
    s.tabs
        .iter()
        .find(|t| t.id == front)
        .map(|t| t.cwd.clone())
        .unwrap_or_default()
}

fn run(ctx: &mut Ctx, world: &World) -> Result<(), String> {
    let exe = ctx.exe.clone();
    let bin = world.root.join("bin");
    claude_exe::install(&bin)?;
    let target = world.root.join("my proj & co");
    std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
    super::lifecycle::write_tabs(&world.profile, &[world.alpha.clone(), world.beta.clone()])?;
    let mut env = world.env();
    let path = std::env::var("PATH").unwrap_or_default();
    env.push(("PATH".into(), format!("{};{path}", bin.display())));
    let config = world.root.join("claude-config");
    env.push(("CLAUDE_CONFIG_DIR".into(), config.display().to_string()));
    env.push(("FLARE_RENDERER".into(), "software".into()));
    // A test app resumes nothing unless the world has a Claude folder of its own, as here.
    env.push(("FLARE_E2E_SESSIONS".into(), "1".into()));

    // Nothing of a refused command starts a Flare.
    let (code, _, err) = command(&exe, world, &env, &["no such folder", "--claude"])?;
    ctx.ok(
        code == Some(1) && err.contains("there is no folder"),
        format!("a missing folder exits 1 and says so ({code:?} {err:?})"),
    );
    let (code, _, err) = command(
        &exe,
        world,
        &env,
        &["my proj & co", "--claude", "--message", "update"],
    )?;
    ctx.ok(
        code == Some(1) && err.contains("one word"),
        format!("one bare word is refused ({code:?} {err:?})"),
    );
    ctx.ok(gone(world), "and neither started a Flare");
    let (code, out, _) = command(&exe, world, &env, &["--help"])?;
    ctx.ok(
        code == Some(0) && out.contains("only when the person asked"),
        "flare open --help says when an agent may use it",
    );

    // None runs: a normal launch, the saved tabs kept, the new one in front.
    let (code, out, err) = command(
        &exe,
        world,
        &env,
        &["my proj & co", "--claude", "--message", MESSAGE],
    )?;
    ctx.ok(
        code == Some(0) && out.starts_with("Opened a Claude tab in ") && out.lines().count() == 1,
        format!("the command opens the tab and prints one line ({code:?} {out:?} {err:?})"),
    );
    let mut s = Session::connect(&world.profile, Duration::from_secs(20))?;
    s.hello()?;
    let mut park = Value::Null;
    ctx.until("the started window to be parked", 10_000, &mut || {
        park = s.probe_str("window.park").unwrap_or_default();
        crate::ctx::park_problems(&park).is_empty()
    });
    ctx.ok(
        crate::ctx::park_problems(&park).is_empty(),
        format!("the test window is off every screen ({park})"),
    );
    let st = s.state()?;
    let cwds: Vec<String> = st.tabs.iter().map(|t| t.cwd.clone()).collect();
    ctx.ok(
        cwds.len() == 3
            && Path::new(&cwds[0]) == world.alpha
            && Path::new(&cwds[1]) == world.beta
            && Path::new(&cwds[2]) == target,
        format!("the two saved tabs are kept and the new one is the third ({cwds:?})"),
    );
    ctx.ok(
        Path::new(&front_cwd(&st)) == target,
        "the new tab is in front",
    );
    ctx.until("Claude to start", 30_000, &mut || {
        claude_exe::starts(&bin).len() == 1
    });
    let first = claude_exe::starts(&bin)
        .into_iter()
        .next()
        .unwrap_or_default();
    ctx.ok(
        first["args"] == json!(["--remote-control=my proj & co", "--", MESSAGE]),
        format!("Claude gets the name and the message unchanged ({first})"),
    );
    ctx.ok(
        first["left"] == json!([]) && !target.join("pwned").exists(),
        "no variable is left in its environment and nothing in the message ran",
    );

    // As an agent runs it: with the variables of the tab it is in.
    let info = s.probe("ctl.info", Value::Null)?;
    let own = info["tabs"][0]["token"].as_str().unwrap_or_default();
    let mut inside = env.clone();
    inside.push(("FLARE_TAB_TOKEN".into(), own.to_string()));
    inside.push((
        "FLARE_CTL_PIPE".into(),
        info["pipe"].as_str().unwrap_or_default().to_string(),
    ));
    let before = s.state()?.front;
    let (code, out, err) = command(
        &exe,
        world,
        &inside,
        &[
            "beta",
            "--claude",
            "--no-remote-control",
            "--message",
            "second task",
        ],
    )?;
    ctx.ok(
        code == Some(0) && out.contains("behind the tab in front"),
        format!("from inside a tab it says it opened behind ({code:?} {out:?} {err:?})"),
    );
    ctx.until("the second Claude to start", 30_000, &mut || {
        claude_exe::starts(&bin).len() == 2
    });
    let st = s.state()?;
    ctx.ok(
        st.tabs.len() == 4 && st.front == before,
        format!("the tab in front stays in front ({} tabs)", st.tabs.len()),
    );
    let started = claude_exe::starts(&bin);
    ctx.ok(
        started.get(1).map(|v| &v["args"]) == Some(&json!(["--", "second task"])),
        "without Remote Control only the message is passed",
    );

    // Both sessions are saved as any Claude tab's, and the message is in no saved tab.
    let ids: Vec<String> = started
        .iter()
        .filter_map(|v| v["session"].as_str().map(str::to_string))
        .collect();
    let file = world.profile.join("tabs.json");
    let mut raw = String::new();
    let saved = ctx.until("both sessions to be saved", 20_000, &mut || {
        raw = std::fs::read_to_string(&file).unwrap_or_default();
        let have: Vec<String> = parse_tabs(&raw)
            .tabs
            .into_iter()
            .filter_map(|t| t.session)
            .collect();
        have == ids
    });
    ctx.ok(
        saved && !raw.contains("two words") && !raw.contains("second task"),
        format!("the sessions are saved and the messages are not ({raw})"),
    );

    let _ = s.call(&Request::Quit { force: true });
    drop(s);
    ctx.until("Flare to quit", 15_000, &mut || gone(world));
    let mut app = ctx.launch_in(
        world,
        Launch {
            renderer: Some("software"),
            env,
            ..Launch::default()
        },
    )?;
    ctx.until("both sessions to resume", 40_000, &mut || {
        claude_exe::starts(&bin).len() == 4
    });
    // A resume may carry `--allow-account-switch` too (rule 1543: more than one Claude account on this PC).
    let mut again: Vec<Value> = claude_exe::starts(&bin)
        .iter()
        .skip(2)
        .map(|v| {
            let args = v["args"].as_array().cloned().unwrap_or_default();
            let known = |a: &Value| a != "--allow-account-switch";
            Value::Array(args.into_iter().filter(known).collect())
        })
        .collect();
    let mut want: Vec<Value> = ids.iter().map(|id| json!(["--resume", id])).collect();
    again.sort_by_key(Value::to_string);
    want.sort_by_key(Value::to_string);
    ctx.ok(
        again == want,
        format!(
            "after a restart each tab resumes its session and no message is sent again ({again:?})"
        ),
    );
    let quit = app.close();
    ctx.ok(quit, "it quits");
    Ok(())
}
