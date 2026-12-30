//! Remote sessions PR 2: `remoteLoopback`, the host end of a remote link against a live host Flare.
//!
//! The host is the built exe in its own world and profile (offscreen, as every launch here). The scenario plays the
//! viewing Flare: it starts `flare --serve-remote` with the host's profile the way ssh would start it, its stdin and
//! stdout piped to an in-process `StdioWire` (a loopback, no ssh and no other machine), and speaks `remote.*` over it.
//! The serve process relays to the host's pipe with the bridge key the host wrote into its profile.
//!
//! Steps: open a tab in the world's folder, attach, wait for its prompt in the polled output, type a command whose full
//! text this file wrote, read its output, resize, detach, attach again and poll on from the last `to` (no byte twice),
//! read a snapshot, close the tab, and close the link (the serve process ends by itself). Every wait is for an answer or
//! for bytes, never a fixed count (rule 259).

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use base64::Engine as _;
use flare_ctl::{Client, ClientError, Method, RemoteHelloParams, StdioWire};
use flare_e2e_proto::Request;
use serde_json::{json, Value};

use super::input_b::{prompt, type_line};
use crate::ctx::{App, Ctx, Launch};
use crate::standins::agent_proc;

const WAIT: Duration = Duration::from_secs(20);
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// The command typed over the link. Written here in full: nothing else is ever sent to the host's shell.
const MARK: &str = "remote-loop-7";

fn serve(exe: &Path, profile: &Path, env: &[(String, String)]) -> Result<Child, String> {
    let mut cmd = Command::new(exe);
    cmd.arg("--serve-remote")
        .arg(format!("--user-data-dir={}", profile.display()))
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.spawn()
        .map_err(|e| format!("start the serve process: {e}"))
}

fn call(c: &mut Client<StdioWire>, m: Method, p: Value) -> Result<Value, String> {
    c.call(m, p, WAIT).map_err(|e| format!("{}: {e}", m.name()))
}

fn bytes_of(v: &Value) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(v["data"].as_str().unwrap_or_default())
        .unwrap_or_default()
}

/// Polls `remote.output` from `since` until `want` says the text so far is enough, or the time is up. Returns the text
/// read and the `to` of the last poll.
fn poll_until(
    ctx: &mut Ctx,
    c: &mut Client<StdioWire>,
    tab: &str,
    since: u64,
    what: &str,
    want: impl Fn(&str) -> bool,
) -> Result<(String, u64), String> {
    let mut text = String::new();
    let mut at = since;
    let mut err = None;
    let ok = ctx.until(what, 30_000, &mut || {
        match c.call(Method::RemoteOutput, json!({"tab": tab, "since": at}), WAIT) {
            Ok(v) => {
                text.push_str(&String::from_utf8_lossy(&bytes_of(&v)));
                at = v["to"].as_u64().unwrap_or(at);
            }
            Err(e) => err = Some(e.to_string()),
        }
        err.is_some() || want(&text)
    });
    if let Some(e) = err {
        return Err(format!("remote.output: {e}"));
    }
    if !ok {
        return Err(format!("{what}: not seen in the polled output"));
    }
    Ok((text, at))
}

pub fn remote_loopback(ctx: &mut Ctx) -> Result<(), String> {
    let (alpha, env) = {
        let w = ctx.ensure_world();
        (w.alpha.clone(), w.env())
    };
    let mut app = ctx.launch(Launch {
        folders: vec![alpha.clone()],
        ..Launch::default()
    })?;
    let r = loopback_on(ctx, &mut app, &alpha, &env);
    let left = app.close();
    ctx.ok(left, "the host quits by itself after the link closed");
    r
}

fn loopback_on(
    ctx: &mut Ctx,
    app: &mut App,
    alpha: &Path,
    env: &[(String, String)],
) -> Result<(), String> {
    prompt(app)?;
    let mut child = serve(&ctx.exe.clone(), &app.profile, env)?;
    let wire = StdioWire::from_child(
        child.stdin.take().ok_or("the serve process has no stdin")?,
        child
            .stdout
            .take()
            .ok_or("the serve process has no stdout")?,
    )
    .map_err(|e| format!("a wire over the serve process: {e}"))?;
    let mut c = Client::new(wire);
    let hello = c
        .remote_hello(
            &RemoteHelloParams {
                machine: "e2e-viewer".into(),
                flare_version: "e2e".into(),
            },
            WAIT,
        )
        .map_err(|e| format!("remote.hello: {e}"))?;
    ctx.ok(
        hello.capabilities.iter().any(|m| m == "remote.output"),
        "the serve process says remote.hello and lists the remote methods",
    );

    let folder = alpha.to_string_lossy().into_owned();
    let opened = call(&mut c, Method::RemoteOpen, json!({"folder": folder}))?;
    let tab = opened["tab"].as_str().unwrap_or_default().to_string();
    ctx.ok(!tab.is_empty(), "remote.open opens a tab on the host");
    let tabs = call(&mut c, Method::RemoteTabs, json!({}))?;
    ctx.ok(
        tabs["tabs"]
            .as_array()
            .is_some_and(|l| l.iter().any(|t| t["tab"] == tab.as_str())),
        "remote.tabs lists the new tab",
    );
    // A worker starts the new tab's shell, so an attach right after the open can be too early.
    let mut at = Err(String::new());
    ctx.until("the new tab's shell to run", 20_000, &mut || {
        at = call(&mut c, Method::RemoteAttach, json!({"tab": tab}));
        at.is_ok()
    });
    let at = at?;
    let seq0 = at["seq"].as_u64().unwrap_or(0);

    // The new shell's prompt arrives in the polled output.
    let (_, after_prompt) = poll_until(ctx, &mut c, &tab, seq0, "the new tab's prompt", |t| {
        t.contains("PS ") || t.contains('>') || t.contains('$')
    })?;
    let typed = call(
        &mut c,
        Method::RemoteInput,
        json!({"tab": tab, "intents": [
            {"text": format!("echo {MARK}")},
            {"key": {"key": "Enter", "code": "Enter"}},
        ]}),
    )?;
    ctx.ok(typed["typed"] == 2, "remote.input types a text and a key");
    // The echo shows twice: the command line, and its output on a line of its own.
    let (text, last_to) = poll_until(
        ctx,
        &mut c,
        &tab,
        after_prompt,
        "the command's output",
        |t| t.matches(MARK).count() >= 2,
    )?;
    ctx.ok(
        text.contains(MARK),
        "the typed command's output comes back over the link",
    );

    let sized = call(
        &mut c,
        Method::RemoteResize,
        json!({"tab": tab, "cols": 70, "rows": 20}),
    )?;
    ctx.ok(
        sized["cols"] == 70 && sized["rows"] == 20,
        "remote.resize gives the host tab the viewer's size",
    );

    let det = call(&mut c, Method::RemoteDetach, json!({"tab": tab}))?;
    ctx.ok(det["detached"] == true, "remote.detach answers");
    let gone = c.call(
        Method::RemoteOutput,
        json!({"tab": tab, "since": last_to}),
        WAIT,
    );
    ctx.ok(
        matches!(&gone, Err(ClientError::Remote(e)) if e.code == "no_tab"),
        "a detached tab is not polled",
    );
    let again = call(&mut c, Method::RemoteAttach, json!({"tab": tab}))?;
    ctx.ok(
        again["seq"].as_u64().is_some_and(|s| s >= last_to),
        "the tab is still there after a detach, its output numbered on",
    );
    // Poll on from the last `to`: nothing read before comes again.
    let more = call(
        &mut c,
        Method::RemoteOutput,
        json!({"tab": tab, "since": last_to}),
    )?;
    let more_text = String::from_utf8_lossy(&bytes_of(&more)).into_owned();
    ctx.ok(
        more["from"].as_u64() == Some(last_to) && more["gap"] == false && !more_text.contains(MARK),
        "polling on from the last `to` gives no byte twice",
    );
    let snap = call(&mut c, Method::RemoteSnapshot, json!({"tab": tab}))?;
    ctx.ok(
        String::from_utf8_lossy(&bytes_of(&snap)).contains(MARK),
        "remote.snapshot holds the screen's text",
    );

    let closed = call(&mut c, Method::RemoteClose, json!({"tab": tab}))?;
    ctx.ok(
        closed["closed"] == true,
        "remote.close closes a plain shell tab at once",
    );
    let after = c.call(Method::RemoteOutput, json!({"tab": tab, "since": 0}), WAIT);
    ctx.ok(
        matches!(&after, Err(ClientError::Remote(e)) if e.code == "no_tab"),
        "a closed tab is followed no more",
    );

    drop(c);
    let mut ended = None;
    ctx.until("the serve process ends with its link", 10_000, &mut || {
        ended = child.try_wait().ok().flatten();
        ended.is_some()
    });
    if ended.is_none() {
        let _ = child.kill();
    }
    ctx.ok(
        ended.is_some_and(|s| s.success()),
        "the serve process ends with exit code 0 when its link closes",
    );
    Ok(())
}

// ---- remote sessions PR 3: `remoteViewer`, a viewing Flare and a host Flare ----

/// What is typed into the remote tab. Written here in full: nothing else is ever sent to the host's shell.
const VIEW_MARK: &str = "remote-view-7";
const VIEW_MARK_2: &str = "remote-view-8";

/// The env of a viewing Flare whose link is a loopback `flare --serve-remote` of the host's profile (never ssh), and,
/// when `open`, the remote tab it opens at start in `folder`.
fn viewer_env(exe: &Path, host: &Path, folder: &Path, open: bool) -> Vec<(String, String)> {
    let cmd = json!([
        exe.to_string_lossy(),
        "--serve-remote",
        format!("--user-data-dir={}", host.display()),
    ]);
    let mut env = vec![(
        concat!("FLARE_E2E", "_REMOTE_COMMAND").to_string(),
        cmd.to_string(),
    )];
    if open {
        env.push((
            concat!("FLARE_E2E", "_REMOTE_OPEN").to_string(),
            json!({"machine": "loop", "folder": folder.to_string_lossy()}).to_string(),
        ));
    }
    env
}

/// The front tab of `app` once its grid holds `want`; the text then.
fn front_rows_until(
    ctx: &mut Ctx,
    app: &mut App,
    what: &str,
    want: impl Fn(&str) -> bool,
) -> Result<String, String> {
    front_rows_within(ctx, app, what, 30_000, want)
}

/// As [`front_rows_until`], waiting up to `ms`.
fn front_rows_within(
    ctx: &mut Ctx,
    app: &mut App,
    what: &str,
    ms: u64,
    want: impl Fn(&str) -> bool,
) -> Result<String, String> {
    let mut text = String::new();
    let ok = ctx.until(what, ms, &mut || {
        text = super::input_b::rows(app);
        want(&text)
    });
    if ok {
        Ok(text)
    } else {
        Err(format!("{what}: not on the viewer's screen: {text:?}"))
    }
}

/// `remoteViewer`: Flare A (the viewer) shows a tab that runs in Flare B (the host), joined by a stdio loopback. A opens
/// it, types into it and sees the output; A quits and starts again, and the restored tab attaches to the same host
/// session with no line twice. Both are offscreen on the hidden desktop, as every launch here.
pub fn remote_viewer(ctx: &mut Ctx) -> Result<(), String> {
    let alpha = ctx.ensure_world().alpha.clone();
    let mut host = ctx.launch(Launch {
        folders: vec![alpha.clone()],
        ..Launch::default()
    })?;
    let r = viewer_on(ctx, &mut host, &alpha);
    let left = host.close();
    ctx.ok(left, "the host quits by itself");
    r
}

/// The host's strip tab count and its hidden sessions (rule 1302: a session another machine opened is never a strip
/// tab), from `app.state`.
fn host_counts(app: &mut App) -> (usize, usize) {
    let v = probe(app, "app.state", Value::Null);
    (
        v["tabs"].as_array().map_or(0, Vec::len),
        v["hidden"].as_array().map_or(0, Vec::len),
    )
}

fn viewer_on(ctx: &mut Ctx, host: &mut App, alpha: &Path) -> Result<(), String> {
    prompt(host)?;
    let (host_tabs, host_hidden) = host_counts(host);
    let world = ctx.new_world();
    let exe = ctx.exe.clone();
    let mut a = ctx.launch_in(
        &world,
        Launch {
            env: viewer_env(&exe, &host.profile, alpha, true),
            ..Launch::default()
        },
    )?;
    let typed = (|| -> Result<(), String> {
        front_rows_until(ctx, &mut a, "the host's prompt in the remote tab", |t| {
            t.contains("PS ")
        })?;
        let mut more = 0;
        ctx.until("the host has the new session", 20_000, &mut || {
            more = host_counts(host).1;
            more > host_hidden
        });
        ctx.ok(
            more == host_hidden + 1,
            "remote.open opened one hidden session on the host",
        );
        ctx.ok(
            host_counts(host).0 == host_tabs,
            "the host's strip shows nothing new (rule 1302)",
        );
        type_line(&mut a, &format!("echo {VIEW_MARK}"))?;
        let t = front_rows_until(ctx, &mut a, "the typed command's output", |t| {
            t.matches(VIEW_MARK).count() >= 2
        })?;
        ctx.ok(
            t.matches(VIEW_MARK).count() == 2,
            "the command and its output show once each on the viewer",
        );
        Ok(())
    })();
    let quit = a.close();
    typed?;
    ctx.ok(quit, "the viewer quits");
    ctx.ok(
        host_counts(host) == (host_tabs, host_hidden + 1),
        "the viewer's quit leaves the host's session running",
    );

    // The viewer starts again: the restored tab attaches to the same session and shows its screen, no line twice.
    let mut a = ctx.launch_in(
        &world,
        Launch {
            env: viewer_env(&exe, &host.profile, alpha, false),
            ..Launch::default()
        },
    )?;
    let again = (|| -> Result<(), String> {
        let t = front_rows_until(ctx, &mut a, "the restored remote tab", |t| {
            t.contains(VIEW_MARK)
        })?;
        ctx.ok(
            t.matches(VIEW_MARK).count() == 2,
            "after a restart the host's lines show once each",
        );
        ctx.ok(
            host_counts(host) == (host_tabs, host_hidden + 1),
            "the restore attached and opened no new host session",
        );
        type_line(&mut a, &format!("echo {VIEW_MARK_2}"))?;
        let t = front_rows_until(ctx, &mut a, "typing after the restore", |t| {
            t.matches(VIEW_MARK_2).count() >= 2
        })?;
        ctx.ok(
            t.matches(VIEW_MARK).count() == 2 && t.matches(VIEW_MARK_2).count() == 2,
            "the restored tab takes typing and no earlier line comes again",
        );
        Ok(())
    })();
    let quit = a.close();
    again?;
    ctx.ok(quit, "the viewer quits again");
    Ok(())
}

// ---- remote sessions PR 5: `remoteOpen`, `flare open --on` and the host's hidden start ----

/// `remoteOpen`: Flare A (the viewer) runs; Flare B (the host) does not. `flare open --on loop <folder>` (the command,
/// run here with no window) asks A for a tab on machine `loop`, which `machines.json` in A's profile names and whose
/// link is a loopback `flare --serve-remote` of B's profile (never ssh). The serve process finds no Flare for B and
/// starts one with `--start-hidden` (and `--e2e`, so it is a test app with its hook), waits for its pipe and answers the
/// hello. The tab shows B's prompt on A; B runs, parked off every screen, not in front and no-activate (rule 301), and
/// holds the session. Both on the hidden desktop: B is A's grandchild and inherits it.
pub fn remote_open(ctx: &mut Ctx) -> Result<(), String> {
    let hw = ctx.new_world();
    let world = ctx.new_world();
    std::fs::create_dir_all(&world.profile).map_err(|e| e.to_string())?;
    std::fs::write(
        world.profile.join("machines.json"),
        json!({"machines": [{"id": "loop", "name": "Loopback", "kind": "pc", "ssh": "loop"}]})
            .to_string(),
    )
    .map_err(|e| e.to_string())?;
    let exe = ctx.exe.clone();
    let cmd = json!([
        exe.to_string_lossy(),
        "--serve-remote",
        format!("--user-data-dir={}", hw.profile.display()),
        "--e2e",
    ]);
    let mut a = ctx.launch_in(
        &world,
        Launch {
            env: vec![(
                concat!("FLARE_E2E", "_REMOTE_COMMAND").to_string(),
                cmd.to_string(),
            )],
            folders: vec![world.alpha.clone()],
            ..Launch::default()
        },
    )?;
    let r = open_on(ctx, &mut a, &exe, &world, &hw);
    let quit = a.close();
    // B was started by the serve process, not by this harness: it is asked to quit, then reaped by its profile.
    if let Ok(mut b) = crate::session::Session::connect(&hw.profile, Duration::from_secs(2)) {
        let _ = b.call(&Request::Quit { force: true });
    }
    let t = std::time::Instant::now();
    ctx.until("the hidden host to quit", 15_000, &mut || {
        t.elapsed() > Duration::from_secs(1)
            && crate::session::Session::connect(&hw.profile, Duration::from_millis(200)).is_err()
    });
    crate::proc::reap_by_profile(&hw.profile);
    ctx.ok(quit, "the viewer quits");
    r
}

fn open_on(
    ctx: &mut Ctx,
    a: &mut App,
    exe: &Path,
    world: &crate::world::World,
    hw: &crate::world::World,
) -> Result<(), String> {
    prompt(a)?;
    ctx.ok(
        crate::session::Session::connect(&hw.profile, Duration::from_millis(500)).is_err(),
        "no Flare runs for the host's profile before the command",
    );
    let folder = hw.alpha.to_string_lossy().into_owned();
    let mut cmd = Command::new(exe);
    cmd.args([
        "open".to_string(),
        "--on".to_string(),
        "loop".to_string(),
        folder.clone(),
        format!("--user-data-dir={}", world.profile.display()),
    ])
    .envs(world.env())
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().map_err(|e| format!("run flare open: {e}"))?;
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    ctx.ok(
        out.status.success() && said.contains("Opened a tab on loop"),
        format!(
            "flare open --on answers and exits 0 ({:?}: {said:?} {:?})",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        ),
    );
    // The serve process starts the host hidden and waits for it; the tab then shows the host's prompt.
    front_rows_until(ctx, a, "the hidden host's prompt in the remote tab", |t| {
        t.contains("PS ")
    })?;
    let mut b = crate::session::Session::connect(&hw.profile, Duration::from_secs(20))
        .map_err(|e| format!("the hidden host's hook: {e}"))?;
    b.hello()?;
    let park = b.probe_str("window.park")?;
    ctx.ok(
        crate::ctx::park_problems(&park).is_empty(),
        format!("the hidden host's window is parked, no-activate and not in front ({park})"),
    );
    let hidden = b
        .probe("app.state", Value::Null)
        .map_or(0, |v| v["hidden"].as_array().map_or(0, Vec::len));
    ctx.ok(
        hidden == 1,
        format!("the host holds the session hidden (rule 1302, {hidden} hidden)"),
    );
    type_line(a, &format!("echo {OPEN_MARK}"))?;
    let t = front_rows_until(ctx, a, "typing reaches the hidden host", |t| {
        t.matches(OPEN_MARK).count() >= 2
    })?;
    ctx.ok(
        t.matches(OPEN_MARK).count() == 2,
        "the command and its output show once each on the viewer",
    );

    // Rule 1307: B's Flare quits (it saves the hidden session) and the viewer's next link starts it again, hidden. The
    // session comes back under a new id; the viewer's tab finds it by its open id and goes on, with one line.
    let _ = b.call(&Request::Quit { force: true });
    drop(b);
    ctx.until("the host's Flare to quit", 15_000, &mut || {
        crate::session::Session::connect(&hw.profile, Duration::from_millis(200)).is_err()
    });
    let t = front_rows_within(ctx, a, "the restart line on the viewer", 90_000, |t| {
        t.contains("Flare restarted on")
    })?;
    ctx.ok(
        t.matches("Flare restarted on").count() == 1,
        "the viewer's tab goes on after the host's restart, with one line (rule 1307)",
    );
    let mut b = crate::session::Session::connect(&hw.profile, Duration::from_secs(20))
        .map_err(|e| format!("the restarted host's hook: {e}"))?;
    b.hello()?;
    let hidden = b
        .probe("app.state", Value::Null)
        .map_or(0, |v| v["hidden"].as_array().map_or(0, Vec::len));
    ctx.ok(
        hidden == 1,
        format!("the restarted host holds the one session hidden, no second one ({hidden} hidden)"),
    );
    // The restored shell starts fresh: on a slow runner its prompt comes after the line, and typing before it lands in
    // a shell that is not reading yet (seen on macOS CI).
    front_rows_until(ctx, a, "the restored shell's prompt", |t| t.contains("PS "))?;
    type_line(a, &format!("echo {OPEN_MARK_2}"))?;
    let t = front_rows_until(ctx, a, "typing reaches the found session", |t| {
        t.matches(OPEN_MARK_2).count() >= 2
    })?;
    ctx.ok(
        t.matches(OPEN_MARK_2).count() == 2,
        "the found session takes typing, and its output shows once",
    );
    Ok(())
}

/// What is typed into the tab `remoteOpen` opens. Written here in full: nothing else is sent to the host's shell.
const OPEN_MARK: &str = "remote-open-5";
/// What is typed into it after the host's restart (rule 1307).
const OPEN_MARK_2: &str = "remote-open-6";

// ---- remote sessions PR 4: `remoteStatus`, the host's agent marks on the viewer ----

/// "Notify me when an agent asks" on (it is off by default), stored in the profile before the launch.
fn notify_on(profile: &Path) -> Result<(), String> {
    std::fs::create_dir_all(profile).map_err(|e| e.to_string())?;
    std::fs::write(
        profile.join("settings.json"),
        json!({"flare.window.notifyAsk": "1"}).to_string(),
    )
    .map_err(|e| e.to_string())
}

/// `[Console]::Write` of an OSC with the payload: the line the stand-in agent runs on the host.
fn osc_line(payload: &str) -> String {
    let p = payload.replace('\'', "''");
    format!("[Console]::Write(([string][char]27)+']{p}'+([string][char]7))")
}

fn hook(state: &str) -> String {
    osc_line(&format!("777;flare-agent;state={state}"))
}

/// The state word of the viewer's or the host's tab `id`: `none`, `working`, `question`, `finished` or `failed`.
fn tab_state(app: &mut App, id: &str) -> String {
    let v = super::input_b::probe(app, "agent.state", Value::Null);
    v["tabs"]
        .as_array()
        .and_then(|t| t.iter().find(|t| t["id"] == id))
        .and_then(|t| t["state"].as_str())
        .unwrap_or("?")
        .to_string()
}

fn toast_count(app: &mut App) -> usize {
    super::input_b::probe(app, "notify.log", Value::Null)["toasts"]
        .as_array()
        .map_or(0, Vec::len)
}

/// Lets `ms` of real time go by (a wait that holds nothing, to see that nothing happens).
fn pass(ctx: &mut Ctx, ms: u64) {
    let t = std::time::Instant::now();
    ctx.until("time to pass", ms + 5_000, &mut || {
        t.elapsed() >= Duration::from_millis(ms)
    });
}

/// `remoteStatus`: Flare B (the host) runs a stand-in agent in the tab Flare A (the viewer) follows, started by what A
/// types. It works, asks and finishes. A shows the work, the question (one notification on A, none on B, rule 295) and
/// its own Finished mark (rule 294); A quits and starts again, attaches, and the finished turn is not raised a second
/// time. Both are offscreen on the hidden desktop, as every launch here.
pub fn remote_status(ctx: &mut Ctx) -> Result<(), String> {
    let hw = ctx.new_world();
    notify_on(&hw.profile)?;
    let mut host = ctx.launch_in(
        &hw,
        Launch {
            folders: vec![hw.alpha.clone()],
            ..Launch::default()
        },
    )?;
    let r = status_on(ctx, &mut host, &hw.alpha);
    let left = host.close();
    ctx.ok(left, "the host quits by itself");
    r
}

fn status_on(ctx: &mut Ctx, host: &mut App, alpha: &Path) -> Result<(), String> {
    prompt(host)?;
    let world = ctx.new_world();
    notify_on(&world.profile)?;
    let exe = ctx.exe.clone();
    let mut a = ctx.launch_in(
        &world,
        Launch {
            env: viewer_env(&exe, &host.profile, alpha, true),
            ..Launch::default()
        },
    )?;
    let marked = (|| -> Result<(), String> {
        front_rows_until(ctx, &mut a, "the host's prompt in the remote tab", |t| {
            t.contains("PS ")
        })?;
        let tab = super::input_b::front_tab(&mut a);
        // The viewer is away (its window does not have the keyboard): a finished turn is news there.
        a.session.call(&Request::Focus { on: false })?;
        // A stand-in agent process on the host, so the host's own poll believes the hooks (review #47).
        type_line(&mut a, &agent_proc::command(&host.profile)?)?;
        pass(ctx, agent_proc::SETTLE_MS);
        type_line(&mut a, &hook("working"))?;
        let w = ctx.until("the viewer shows the work", 20_000, &mut || {
            tab_state(&mut a, &tab) == "working"
        });
        ctx.ok(w, "the host's work shows on the viewer's remote tab");
        type_line(&mut a, &hook("question"))?;
        let q = ctx.until("the viewer shows the question", 20_000, &mut || {
            tab_state(&mut a, &tab) == "question"
        });
        ctx.ok(q, "the host's question shows on the viewer");
        let told = ctx.until("the viewer's notification", 15_000, &mut || {
            toast_count(&mut a) >= 1
        });
        ctx.ok(told, "the viewer announces the question");
        pass(ctx, 2_000);
        ctx.ok(
            toast_count(&mut a) == 1,
            format!(
                "one notification for one question on the viewer ({})",
                toast_count(&mut a)
            ),
        );
        ctx.ok(
            toast_count(host) == 0,
            format!(
                "none on the host for a hidden session (rule 1304, {})",
                toast_count(host)
            ),
        );
        type_line(&mut a, &hook("done"))?;
        let d = ctx.until("the viewer's finished mark", 20_000, &mut || {
            tab_state(&mut a, &tab) == "finished"
        });
        ctx.ok(d, "the turn's end is a finished mark on the viewer");
        Ok(())
    })();
    let quit = a.close();
    marked?;
    ctx.ok(quit, "the viewer quits");

    // The viewer starts again: the restored tab attaches and hears the host still say `done`; nothing is raised again.
    let mut a = ctx.launch_in(
        &world,
        Launch {
            env: viewer_env(&exe, &host.profile, alpha, false),
            ..Launch::default()
        },
    )?;
    let again = (|| -> Result<(), String> {
        front_rows_until(ctx, &mut a, "the restored remote tab", |t| {
            t.contains("PS ")
        })?;
        let tab = super::input_b::front_tab(&mut a);
        a.session.call(&Request::Focus { on: false })?;
        // Two status polls and more go by.
        pass(ctx, 4_000);
        let s = tab_state(&mut a, &tab);
        ctx.ok(
            s != "finished",
            format!("a reconnect does not raise the finished turn again ({s})"),
        );
        ctx.ok(toast_count(&mut a) == 0, "and announces no old question");
        Ok(())
    })();
    let quit = a.close();
    again?;
    ctx.ok(quit, "the viewer quits again");
    Ok(())
}

// ---- remote sessions PR 6: `remoteFiles`, a file link fetched from the host and a file dropped onto it ----

/// The host's file the remote tab links to.
const FILES_NOTE: &str = "remote note one\nremote note two\n";
/// What is typed into the remote tab: it prints the host file's name between the file-link marks. Written here in
/// full: nothing else is typed into the host's shell (the drop pastes a path, never an Enter).
const FILES_LINE: &str =
    "cls; $o = [char]0x27E6; $c = [char]0x27E7; Write-Host ('note: ' + $o + 'remote-note.txt' + $c)";

/// `TEMP` and `TMP` in a folder of the world, so the host's uploads and the viewer's copies are removed with it.
fn temp_in(root: &Path) -> Result<Vec<(String, String)>, String> {
    let temp = root.join("temp");
    std::fs::create_dir_all(&temp).map_err(|e| format!("make the world's temp folder: {e}"))?;
    let t = temp.to_string_lossy().into_owned();
    Ok(vec![
        ("TEMP".to_string(), t.clone()),
        ("TMP".to_string(), t),
    ])
}

/// A 4 by 4 picture: what is dropped on the remote tab.
fn small_png() -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, 4, 4);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().map_err(|e| e.to_string())?;
        let px: Vec<u8> = (0..16).flat_map(|_| [10u8, 200, 90, 255]).collect();
        w.write_image_data(&px).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// The host path the remote tab's prompt shows for `name`: the quoted path's text holding `flare-remote`.
fn pasted_path(screen: &str, name: &str) -> Option<String> {
    let flat: String = screen.lines().map(str::trim_end).collect();
    let end = flat.find(name)? + name.len();
    let start = flat[..end].rfind('\'')? + 1;
    let p = &flat[start..end];
    p.contains("flare-remote").then(|| p.to_string())
}

/// `remoteFiles`: Flare A (the viewer) shows a tab that runs in Flare B (the host), joined by a stdio loopback. B's
/// folder holds a text file; the tab prints its name between the file-link marks, and a click on it in A fetches the
/// host's file over the link (`remote.fetch`) and shows A's copy in A's side panel, with nothing handed to Windows
/// (rule 303). A picture of A's world is then dropped on A's remote tab: it is copied to B's upload folder
/// (`remote.put`) and B's path for it is pasted at the host's prompt, never A's path (rule 304). Both are offscreen on
/// the hidden desktop. The roles on one PC are the same both ways round: the Mac to PC direction is the by-hand list.
pub fn remote_files(ctx: &mut Ctx) -> Result<(), String> {
    let (alpha, root) = {
        let w = ctx.ensure_world();
        (w.alpha.clone(), w.root.clone())
    };
    std::fs::write(alpha.join("remote-note.txt"), FILES_NOTE)
        .map_err(|e| format!("make the host's note: {e}"))?;
    let mut host = ctx.launch(Launch {
        folders: vec![alpha.clone()],
        env: temp_in(&root)?,
        ..Launch::default()
    })?;
    let r = files_on(ctx, &mut host, &alpha);
    let left = host.close();
    ctx.ok(left, "the host quits by itself");
    r
}

fn files_on(ctx: &mut Ctx, host: &mut App, alpha: &Path) -> Result<(), String> {
    use flare_e2e_proto::Button;
    prompt(host)?;
    let world = ctx.new_world();
    let picture = world.alpha.join("dropped-pic.png");
    let png = small_png()?;
    std::fs::write(&picture, &png).map_err(|e| format!("make the picture: {e}"))?;
    let exe = ctx.exe.clone();
    let mut env = viewer_env(&exe, &host.profile, alpha, true);
    env.extend(temp_in(&world.root)?);
    let mut a = ctx.launch_in(
        &world,
        Launch {
            env,
            ..Launch::default()
        },
    )?;
    let r = (|| -> Result<(), String> {
        front_rows_until(ctx, &mut a, "the host's prompt in the remote tab", |t| {
            t.contains("PS ")
        })?;
        type_line(&mut a, FILES_LINE)?;
        let lit = ctx.until("the host file's name to be a link", 15_000, &mut || {
            super::input_b::path_texts(&mut a)
                .iter()
                .any(|p| p.contains("remote-note.txt"))
        });
        ctx.ok(lit, "the marked name in the remote tab is a file link");
        let before = super::input_b::opened(&mut a).len();
        super::input_b::click_on(&mut a, "remote-note.txt", 2, Button::Left)?;
        let shown = ctx.until("the host's note in the panel", 20_000, &mut || {
            let s = super::panel::state(&mut a);
            s["shown"] == json!(true) && s["kind"] == json!(2) && s["lines"] == json!(2)
        });
        let s = super::panel::state(&mut a);
        ctx.ok(
            shown && s["title"] == json!("remote-note.txt"),
            format!(
                "a click on a remote file link shows the host's file in the panel ({} {} {})",
                s["title"], s["kind"], s["lines"]
            ),
        );
        ctx.ok(
            super::input_b::opened(&mut a).len() == before,
            "nothing was handed to Windows for a remote link",
        );

        // The drop: A's picture goes to B, and B's path for it comes to the prompt.
        let grid = a
            .session
            .probe("ui.rect", json!({"name": "grid"}))
            .map_err(|e| format!("ui.rect grid: {e}"))?;
        let (x, y, w, h) = super::input_b::css(&grid).ok_or("the grid has no rect")?;
        a.session.call(&Request::DropFiles {
            paths: vec![picture.to_string_lossy().into_owned()],
            x: (x + w / 4.0) as f32,
            y: (y + h / 2.0) as f32,
        })?;
        let mut host_path = None;
        let pasted = ctx.until("the host's path at the prompt", 20_000, &mut || {
            host_path = pasted_path(&super::input_b::rows(&mut a), "dropped-pic.png");
            host_path.is_some()
        });
        ctx.ok(
            pasted,
            "a file dropped on the remote tab pastes a host path",
        );
        let viewer_path = picture.to_string_lossy().into_owned();
        ctx.ok(
            !super::input_b::rows(&mut a).contains(&viewer_path),
            "the viewer's own path is never typed into the host's shell",
        );
        if let Some(p) = host_path {
            let same = std::fs::read(&p).is_ok_and(|b| b == png);
            ctx.ok(
                same,
                format!("the picture is in the host's upload folder whole ({p})"),
            );
        }
        Ok(())
    })();
    let quit = a.close();
    r?;
    ctx.ok(quit, "the viewer quits");
    Ok(())
}

/// `remoteUi` (remote sessions PR 7): the folder menu of Flare A lists the machine its `machines.json` links, with the
/// machine's logo; picking it opens the folder browser at B's home (rule 1282, listed with `remote.ls` over the stdio
/// loopback, no ssh), and its Open here opens a session on Flare B (the host) there, hidden on B (rule 1302: B's strip
/// keeps its tab count); the tab wears the machine's logo. Its menu has no "Hide here only"; its Close ends the session
/// on B with no ask there (rule 1305).
/// Both are offscreen on the hidden desktop, as every launch here.
/// A probe's answer, Null when it fails (`tour::probe` is Windows-only).
fn probe(app: &mut App, name: &str, arg: Value) -> Value {
    app.session.probe(name, arg).unwrap_or(Value::Null)
}

pub fn remote_ui(ctx: &mut Ctx) -> Result<(), String> {
    let alpha = ctx.ensure_world().alpha.clone();
    let mut host = ctx.launch(Launch {
        folders: vec![alpha.clone()],
        ..Launch::default()
    })?;
    let r = ui_on(ctx, &mut host, &alpha);
    let left = host.close();
    ctx.ok(left, "the host quits by itself");
    r
}

/// The rows of the open menu, once one is open (4 s at most). A closed menu keeps the rows it had, so rows alone say nothing.
fn open_menu_labels(ctx: &mut Ctx, app: &mut App) -> Vec<Value> {
    let mut rows = Vec::new();
    ctx.until("an open menu", 4_000, &mut || {
        let menu = probe(app, "app.state", Value::Null)["menu"].clone();
        if menu["open"] == json!(true) {
            rows = menu["rows"].as_array().cloned().unwrap_or_default();
        }
        !rows.is_empty()
    });
    rows
}

/// Types the keys that pick a row of the open menu (rule 1724).
fn menu_keys(app: &mut App, keys: &[&str]) -> Result<(), String> {
    for k in keys {
        app.session.key(k)?;
    }
    Ok(())
}

fn ui_on(ctx: &mut Ctx, host: &mut App, alpha: &Path) -> Result<(), String> {
    prompt(host)?;
    let (host_tabs, host_hidden) = host_counts(host);
    let world = ctx.new_world();
    std::fs::create_dir_all(&world.profile).map_err(|e| e.to_string())?;
    std::fs::write(
        world.profile.join("machines.json"),
        json!({"machines": [{"id": "loop", "name": "Loopback", "kind": "pc", "ssh": "loop"}]})
            .to_string(),
    )
    .map_err(|e| e.to_string())?;
    // The menu without the folders that are open: only the rows this scenario is about.
    std::fs::write(
        world.profile.join("settings.json"),
        json!({"flare.newtab.hideOpen": "1"}).to_string(),
    )
    .map_err(|e| e.to_string())?;
    let exe = ctx.exe.clone();
    let mut a = ctx.launch_in(
        &world,
        Launch {
            env: viewer_env(&exe, &host.profile, alpha, false),
            folders: vec![world.alpha.clone()],
            ..Launch::default()
        },
    )?;
    let r = (|| -> Result<(), String> {
        prompt(&mut a)?;
        let local_tabs = a.session.state()?.tabs.len();
        let (x, y, w, h) =
            super::input_b::css(&probe(&mut a, "ui.rect", json!({ "name": "plus" })))
                .ok_or("no folder arrow")?;
        a.session
            .click((x + w / 2.0) as f32, (y + h / 2.0) as f32)?;
        let rows = open_menu_labels(ctx, &mut a);
        let idx = rows.iter().position(|r| r["label"] == json!("Loopback"));
        ctx.ok(
            idx.is_some(),
            "the folder menu lists the linked machine by its name",
        );
        let idx = idx.ok_or("no machine row")?;
        ctx.ok(
            rows[idx]["icon"]
                .as_str()
                .is_some_and(|i| i.starts_with("M3 3h7.5v7.5H3z")),
            "the machine's row wears the Windows logo",
        );
        ctx.ok(
            rows[idx]["logo_icon"] == json!(true),
            "the machine's logo fills in the label's ink",
        );
        ctx.ok(
            idx == 1
                && rows[0]["label"] == json!("Cloud computer")
                && rows[idx]["parent"] == json!(0),
            "the machine is in the flyout of the menu's first row",
        );
        menu_keys(&mut a, &["ArrowDown", "ArrowRight", "Enter"])?;
        // Rule 1282: the pick opens the folder browser at the host's home, listed over the loopback link.
        let mut browser = Value::Null;
        let listed = ctx.until("the folder browser's list", 20_000, &mut || {
            browser = probe(&mut a, "app.state", Value::Null)["remote_folder"].clone();
            browser["open"] == json!(true) && browser["loading"] == json!(false)
        });
        ctx.ok(listed, "the machine's row opens the folder browser");
        ctx.ok(
            browser["error"] == json!("")
                && browser["path"].as_str().is_some_and(|p| !p.is_empty()),
            format!("it lists the host's home ({})", browser["path"]),
        );
        ctx.ok(
            browser["title"] == json!("Choose a folder on Loopback"),
            "it names the machine",
        );
        let (x, y, w, h) = super::input_b::css(&probe(
            &mut a,
            "ui.rect",
            json!({ "name": "remote-folder-open" }),
        ))
        .ok_or("no Open here button")?;
        a.session
            .click((x + w / 2.0) as f32, (y + h / 2.0) as f32)?;
        front_rows_until(
            ctx,
            &mut a,
            "the host's prompt in the new remote tab",
            |t| t.contains("PS "),
        )?;
        let mut more = 0;
        ctx.until("the host has the new session", 20_000, &mut || {
            more = host_counts(host).1;
            more > host_hidden
        });
        ctx.ok(
            more == host_hidden + 1,
            "the pick opened one hidden session on the host",
        );
        ctx.ok(
            host_counts(host).0 == host_tabs,
            "the host's strip has the same tab count as before (rule 1302)",
        );
        let tabs = probe(&mut a, "app.state", Value::Null)["tabs"].clone();
        let front = tabs
            .as_array()
            .and_then(|t| t.iter().find(|t| t["front"] == json!(true)).cloned())
            .unwrap_or(Value::Null);
        ctx.ok(
            tabs.as_array().map_or(0, Vec::len) == local_tabs + 1,
            "one new tab on the viewer",
        );
        ctx.ok(
            front["machine"] == json!("pc"),
            "the new tab wears the PC logo",
        );
        ctx.ok(
            front["tooltip"]
                .as_str()
                .is_some_and(|t| t.starts_with("Loopback: ")),
            "its tooltip names the machine",
        );
        // No "Hide here only" (Max 2026-11-19); Close ends the session on the host with no ask there (rule 1305).
        let rect = super::input_b::css(&front["rect"]).ok_or("no tab rectangle")?;
        a.session.right_click(
            (rect.0 + rect.2 / 2.0) as f32,
            (rect.1 + rect.3 / 2.0) as f32,
        )?;
        let rows = open_menu_labels(ctx, &mut a);
        ctx.ok(
            !rows.iter().any(|r| r["label"] == json!("Hide here only")),
            "the remote tab's menu has no Hide here only",
        );
        let close = rows
            .iter()
            .position(|r| r["label"] == json!("Close tab"))
            .ok_or_else(|| {
                let labels: Vec<&Value> = rows.iter().map(|r| &r["label"]).collect();
                format!("no Close tab on the remote tab's menu: {labels:?}")
            })?;
        ctx.ok(close + 1 == rows.len(), "Close tab is the menu's last row");
        menu_keys(&mut a, &["ArrowUp", "Enter"])?;
        let mut left = 0;
        ctx.until("the remote tab gone from the viewer", 10_000, &mut || {
            left = a.session.state().map_or(usize::MAX, |s| s.tabs.len());
            left == local_tabs
        });
        ctx.ok(left == local_tabs, "Close takes the tab from the viewer");
        let mut ended = (0, 0);
        ctx.until("the host's session ended", 10_000, &mut || {
            ended = host_counts(host);
            ended.1 == host_hidden
        });
        ctx.ok(
            ended == (host_tabs, host_hidden),
            "Close ended the host's hidden session",
        );
        ctx.ok(
            probe(host, "app.state", Value::Null)["dialog"]["open"] == json!(false),
            "and asked nothing on the host",
        );
        Ok(())
    })();
    let quit = a.close();
    r?;
    ctx.ok(quit, "the viewer quits");
    Ok(())
}

// ---- rule 2111: `remoteAnswer`, a plugin on the viewer answers a form that a session on the host asks ----

/// The stand-in Claude's form, drawn as Claude Code draws it and moved by the keys that reach it: the hooks' report goes
/// through the real `flare-mcp`, as Claude Code's own hook does. Then a permission prompt, which nothing may answer.
const ANSWER_FORM: &str = r#"param([string]$Mcp)
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false
$e = [string][char]27; $bell = [string][char]7
function Hook($state) { [Console]::Write($e + ']777;flare-agent;state=' + $state + $bell) }
function Tell($json) {
  $f = [IO.Path]::GetTempFileName(); [IO.File]::WriteAllText($f, $json)
  if ($env:OS -eq 'Windows_NT') { cmd /c "`"$Mcp`" --hook-context --question < `"$f`"" | Out-Null }
  else { Get-Content -Raw $f | & $Mcp --hook-context --question | Out-Null }
  Remove-Item $f
}
$line = [string][char]0x2500 * 60
$page = 0; $cur = 1; $color = ''; $name = ''; $typed = ''; $ticks = @($false, $false, $false)
$feat = @('Single choice', 'Multi select', 'Free text')
function Row($n, $words) { $m = if ($script:cur -eq $n) { [string][char]0x276F } else { ' ' }; "$m $n. $words" }
function Box($on) { if ($on) { [string][char]0x2612 } else { [string][char]0x2610 } }
function Show($rows) { [Console]::Write($e + '[2J' + $e + '[3J' + $e + '[H' + ($rows -join "`r`n")) }
function Paint {
  $any = $ticks -contains $true
  $r = @(([string][char]0x276F + ' Test the link with a form.'), $line,
    ([string][char]0x2190 + "  $(Box $color) Color  $(Box $any) Features  $(Box $name) Name  " + [char]0x2714 + ' Submit  ' + [char]0x2192), '')
  $foot = @('', ('Enter to select ' + [char]0xB7 + ' Tab/Arrow keys to navigate ' + [char]0xB7 + ' Esc to cancel'))
  if ($page -eq 0) {
    $r += @('Pick a color?', '', (Row 1 'Red'), (Row 2 'Blue'), (Row 3 'Type something.'), $line, (Row 4 'Chat about this')) + $foot
  } elseif ($page -eq 1) {
    $r += @('Which features?', '')
    for ($i = 0; $i -lt 3; $i++) { $r += Row ($i + 1) ($(if ($ticks[$i]) { '[' + [char]0x2714 + '] ' } else { '[ ] ' }) + $feat[$i]) }
    $r += @((Row 4 '[ ] Type something'), $(if ($cur -eq 5) { '  ' + [char]0x276F + ' Next' } else { '     Next' }), $line, '  5. Chat about this') + $foot
  } elseif ($page -eq 2) {
    $r += @('What is its name?', '', (Row 1 'Bridge test'), (Row 2 'Form test'), (Row 3 $(if ($typed) { $typed } else { 'Type something.' })), $line, (Row 4 'Chat about this')) + $foot
  } else {
    $dot = ' ' + [char]0x25CF + ' '; $to = '   ' + [char]0x2192 + ' '
    $picked = @(0..2 | Where-Object { $ticks[$_] } | ForEach-Object { $feat[$_] }) -join ', '
    $r += @('Review your answers', '', ($dot + 'Pick a color?'), ($to + $color), ($dot + 'Which features?'), ($to + $picked),
      ($dot + 'What is its name?'), ($to + $name), '', 'Ready to submit your answers?', '', (Row 1 'Submit answers'), (Row 2 'Cancel'))
  }
  Show $r
}
Hook 'working'
Tell '{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Pick a color?","header":"Color","multiSelect":false,"options":[{"label":"Red"},{"label":"Blue"}]},{"question":"Which features?","header":"Features","multiSelect":true,"options":[{"label":"Single choice"},{"label":"Multi select"},{"label":"Free text"}]},{"question":"What is its name?","header":"Name","multiSelect":false,"options":[{"label":"Bridge test"},{"label":"Form test"}]}]}}'
Hook 'question'
Paint
while ($page -lt 4) {
  $k = [Console]::ReadKey($true); $c = $k.KeyChar
  [IO.File]::AppendAllText($PSCommandPath + '.keys', "$($k.Key)=$([int]$c) ")
  $text = $page -eq 2 -and $cur -eq 3
  if ($k.Key -eq 'DownArrow') { $cur = [Math]::Min($cur + 1, $(if ($page -eq 1) { 5 } elseif ($page -eq 3) { 2 } else { 3 })) }
  elseif ($k.Key -eq 'UpArrow') { $cur = [Math]::Max($cur - 1, 1) }
  elseif ($k.Key -eq 'RightArrow') { $page++; $cur = 1 }
  elseif ($k.Key -eq 'Enter') {
    if ($text -and $typed) { $name = $typed; $page = 3; $cur = 1 }
    elseif ($page -eq 1 -and $cur -eq 5) { $page = 2; $cur = 1 }
    elseif ($page -eq 3) { $page = 4 }
  }
  elseif ($text) { $typed += $c }
  elseif ($page -eq 0 -and '12'.Contains([string]$c)) { $color = @('Red', 'Blue')[[int][string]$c - 1]; $page = 1; $cur = 1 }
  elseif ($page -eq 1 -and $c -eq ' ' -and $cur -le 3) { $ticks[$cur - 1] = -not $ticks[$cur - 1] }
  if ($page -lt 4) { Paint }
}
Hook 'working'
$all = "GOT color=$color ticks=$($ticks -join '/') name=$name last=$cur"
Show @($all, '', $line, ([string][char]0x276F + ' '), $line)
Start-Sleep -Seconds 4
Tell '{"hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"echo hi"}}'
Hook 'question'
Show @($all, '', $line, ' Bash command', '', '   echo hi', '', ' Do you want to proceed?', (' ' + [char]0x276F + ' 1. Yes'), '   2. No', '', (' Esc to cancel ' + [char]0xB7 + ' Tab to amend'))
$n = 0
while ($true) { $k = [Console]::ReadKey($true); $n++; [Console]::Write("PRESSED $n ") }
"#;

/// The viewer's plugin: it answers each page of the form as `tabs.list` gives it, then tries the permission prompt.
const ANSWER_PAGE: &str = r#"<!doctype html><script>
const log = []; let form = null, tried = false, busy = false, lastDigest = null;
const keep = () => window.flare.call('storage.set', { value: { log } }).catch(() => {});
async function look() {
  if (busy) return; busy = true;
  try {
    const { tabs } = await window.flare.call('tabs.list', {});
    const t = tabs.find((t) => t.question);
    const q = t && t.question;
    if (!q) return;
    if (q.kind === 'permission' && !tried) {
      tried = true;
      let r;
      try { r = await window.flare.call('tabs.answer', { tab: t.id, id: q.id, digest: lastDigest, kind: 'permission', answer: 'allow_once', tool: q.tool || 'Bash' }); }
      catch (e) { r = { code: e.code, message: e.message }; }
      log.push({ kind: 'permission', digest: q.digest || null, answers: q.answers || null, r });
      return keep();
    }
    if (!q.digest || q.digest === lastDigest) return;
    const p = { tab: t.id, id: q.id, digest: q.digest, kind: q.kind };
    if (q.kind === 'review') Object.assign(p, { action: 'submit', form: q.form });
    else if (q.multi) p.labels = ['Free text', 'Single choice'];
    else if (q.text === 'What is its name?') p.text = 'Over the link';
    else p.label = 'Blue';
    let r;
    try { r = await window.flare.call('tabs.answer', p); lastDigest = q.digest; }
    catch (e) { r = { code: e.code, message: e.message }; }
    log.push({ kind: q.kind, text: q.text || null, r });
    await keep();
  } catch (e) { log.push({ failed: String(e && (e.message || e)) }); await keep(); }
  finally { busy = false; }
}
setInterval(look, 700);
</script>"#;

const ANSWER_ID: &str = "answertest";

fn answer_plugin(profile: &Path) -> Result<(), String> {
    let folder = profile.join("plugins").join(ANSWER_ID);
    let perms = ["input", "tabs", "sessions"];
    let manifest = json!({
        "id": ANSWER_ID, "name": "Answer test", "version": "1.0.0", "protocol": 2,
        "description": "The remoteAnswer scenario's plugin.", "author": "flare-e2e",
        "permissions": perms, "background": "bg.html",
    });
    let on = json!({"version": 1, "mods": {ANSWER_ID: {
        "on": true, "permissions": perms, "author": "flare-e2e",
    }}});
    std::fs::create_dir_all(&folder)
        .and_then(|()| std::fs::write(folder.join("plugin.json"), manifest.to_string()))
        .and_then(|()| std::fs::write(folder.join("bg.html"), ANSWER_PAGE))
        .and_then(|()| std::fs::write(profile.join("mods.json"), on.to_string()))
        .map_err(|e| format!("install the test plugin: {e}"))
}

/// `remoteAnswer` (rule 2111): a session on the host asks a form of three questions, and a plugin on the viewer answers
/// it whole over the link: one option, two ticks, typed words, Submit. The permission prompt after it gets no digest,
/// and an answer to it is refused with no key written.
pub fn remote_answer(ctx: &mut Ctx) -> Result<(), String> {
    let alpha = ctx.ensure_world().alpha.clone();
    let mut host = ctx.launch(Launch {
        folders: vec![alpha.clone()],
        ..Launch::default()
    })?;
    let r = answer_on(ctx, &mut host, &alpha);
    let left = host.close();
    ctx.ok(left, "the host quits by itself");
    r
}

fn answer_on(ctx: &mut Ctx, host: &mut App, alpha: &Path) -> Result<(), String> {
    prompt(host)?;
    let world = ctx.new_world();
    answer_plugin(&world.profile)?;
    let exe = ctx.exe.clone();
    let mcp = super::ctl::mcp_exe_of(ctx);
    if !mcp.is_file() {
        return Err(format!("build flare-mcp first: {}", mcp.display()));
    }
    let script = host.profile.join("answer-form.ps1");
    std::fs::write(&script, ANSWER_FORM).map_err(|e| format!("write the form: {e}"))?;
    let mut a = ctx.launch_in(
        &world,
        Launch {
            env: viewer_env(&exe, &host.profile, alpha, true),
            ..Launch::default()
        },
    )?;
    let store = world
        .profile
        .join("plugins-storage")
        .join(format!("{ANSWER_ID}.json"));
    let log = || -> Vec<Value> {
        std::fs::read_to_string(&store)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v["log"].as_array().cloned())
            .unwrap_or_default()
    };
    let done = (|| -> Result<(), String> {
        front_rows_until(ctx, &mut a, "the host's prompt in the remote tab", |t| {
            t.contains("PS ")
        })?;
        type_line(&mut a, &agent_proc::command(&host.profile)?)?;
        pass(ctx, agent_proc::SETTLE_MS);
        type_line(
            &mut a,
            &format!(
                "{}& '{}' '{}'",
                if cfg!(windows) {
                    "Set-ExecutionPolicy -Scope Process Bypass -Force; "
                } else {
                    ""
                },
                script.display(),
                mcp.display()
            ),
        )?;
        let got = front_rows_within(ctx, &mut a, "the whole form answered", 90_000, |t| {
            t.contains("GOT color=")
        });
        if got.is_err() {
            for l in log().iter().take(12) {
                println!("    the plugin: {l}");
            }
            let keys = std::fs::read_to_string(host.profile.join("answer-form.ps1.keys"));
            println!("    the keys that reached the form: {keys:?}");
        }
        ctx.ok(
            got?.contains("GOT color=Blue ticks=True/False/True name=Over the link last=1"),
            "the form on the host got the option, the two ticks, the typed words and Submit",
        );
        let tried = ctx.until(
            "the plugin tries the permission prompt",
            30_000,
            &mut || log().iter().any(|l| l["kind"] == "permission"),
        );
        let p = log().into_iter().find(|l| l["kind"] == "permission");
        ctx.ok(
            tried
                && p.as_ref().is_some_and(|p| {
                    p["digest"].is_null()
                        && p["answers"].is_null()
                        && p["r"]["code"] == "unavailable"
                }),
            format!("a permission prompt on the host is refused, with no digest ({p:?})"),
        );
        pass(ctx, 2_000);
        let rows = super::input_b::rows(&mut a);
        ctx.ok(
            rows.contains("Do you want to proceed?") && !rows.contains("PRESSED"),
            "and no key reached it",
        );
        Ok(())
    })();
    let quit = a.close();
    done?;
    ctx.ok(quit, "the viewer quits");
    Ok(())
}
