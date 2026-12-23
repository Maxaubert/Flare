//! The GPU device is taken away while Flare runs (issue #380, rule 1824): `gpuLoss`, `gpuLossWidget`, `gpuLossDevice`,
//! `gpuLossStart`. And `deviceResize`: the window is resized while a phone's picture streams (rule 1826).
//!
//! Windows removes a program's Direct3D device when the graphics driver is updated or resets. `GpuLose` makes the same
//! happen to the app's own device only (`ID3D12Device5::RemoveDevice`). Each check then reads the real window from
//! outside with `PrintWindow`, so it sees what the swapchain presented and not what Slint would draw. A coloured band
//! printed by the shell, a new colour each time, proves that the picture is new and that the session still answers.
//!
//! What this cannot show: the adapter itself stays healthy here. A real driver install replaces it too.

use std::fs;
use std::time::{Duration, Instant};

use flare_e2e_proto::{Request, RouteResult};
use serde_json::{json, Value};

use super::anywhere::{routed, seed};
use super::device;
use super::input_b::{probe, prompt, rows};
use crate::ctx::{App, Ctx, Launch};
use crate::perf::process_cpu_100ns;
use crate::proc::Child;
use crate::session::Session;
use crate::winshot::{capture, windows_of, Shot};

type Rgb = [u8; 3];

/// How long a recovery may take here. The app waits longer between tries when losses come close together.
const RECOVERY_MS: u64 = 30_000;
/// The device pixels of a band's colour that count as "the band shows".
const BAND_PX: usize = 3_000;

fn gpu(app: &mut App) -> Value {
    probe(app, "gpu.state", Value::Null)
}

fn generation(app: &mut App) -> u64 {
    gpu(app)["generation"].as_u64().unwrap_or(0)
}

/// Pixels of `c` in a picture (a small tolerance for the blend at the edges).
fn count(s: &Shot, c: Rgb) -> usize {
    s.rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| (0..3).all(|i| p[i].abs_diff(c[i]) <= 4))
        .count()
}

/// The app's main window: its largest one.
fn main_window(pid: u32) -> Option<isize> {
    windows_of(pid).first().map(|w| w.hwnd)
}

fn shows(hwnd: isize, c: Rgb) -> bool {
    capture(hwnd).is_ok_and(|s| count(&s, c) >= BAND_PX)
}

/// The shell prints a band in `c`.
fn print_band(app: &mut App, c: Rgb) -> Result<(), String> {
    let line = format!(
        "[Console]::Write([char]27+'[48;2;{};{};{}m'+(' '*600)+[char]27+'[0m'+[char]10)",
        c[0], c[1], c[2]
    );
    app.session.type_text(&line)?;
    app.session.key("Enter")
}

/// The shell prints a band in `c` and the window shows it.
fn band(ctx: &mut Ctx, app: &mut App, hwnd: isize, c: Rgb, what: &str) -> Result<(), String> {
    prompt(app)?;
    print_band(app, c)?;
    let seen = ctx.until(what, 15_000, &mut || shows(hwnd, c));
    ctx.ok(seen, what);
    Ok(())
}

fn lose(app: &mut App, in_frame: bool, fail: u32, cpu: bool) -> Result<(), String> {
    lose_and_refuse(app, in_frame, fail, 0, cpu)
}

/// `refuse`: that many times the new device then refuses the window's surface.
fn lose_and_refuse(
    app: &mut App,
    in_frame: bool,
    fail: u32,
    refuse: u32,
    cpu: bool,
) -> Result<(), String> {
    app.session
        .call(&Request::GpuLose {
            in_frame,
            fail,
            refuse,
            cpu,
        })
        .map(|_| ())
}

/// `recovered_on`, on the very adapter the app started on. The name does not say so: a PC may list one card more than
/// once, and Windows refuses the entry of a lost device for as long as anything holds that device.
fn recovered(ctx: &mut Ctx, app: &mut App, before: u64, what: &str) -> Result<(), String> {
    recovered_any(ctx, app, before, what)?;
    let g = gpu(app);
    let home = app_home(app)?;
    ctx.ok(
        g["luid"] == home.as_str() && g["held"] == 0,
        format!(
            "on the same adapter, LUID {home} (now {}, {} references left on the lost device)",
            g["luid"], g["held"]
        ),
    );
    Ok(())
}

/// The LUID of the adapter the app started on.
fn app_home(app: &mut App) -> Result<String, String> {
    gpu(app)["home"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "gpu.state has no home".into())
}

/// Waits until the app draws on a device newer than `before`.
fn recovered_any(ctx: &mut Ctx, app: &mut App, before: u64, what: &str) -> Result<(), String> {
    let ok = ctx.until(what, RECOVERY_MS, &mut || {
        // An app that ended answers nothing more: stop waiting.
        if app.child.exited().is_some() {
            return true;
        }
        let g = gpu(app);
        g["generation"].as_u64().unwrap_or(0) > before && g["recovering"] == false
    });
    let code = app.child.exited();
    ctx.ok(
        ok && code.is_none(),
        match code {
            Some(c) => format!("{what}: the app ENDED with code {c}"),
            None => format!("{what} ({})", gpu(app)),
        },
    );
    match code {
        Some(c) => Err(format!("the app ended with code {c} after the loss")),
        None => Ok(()),
    }
}

/// The lines of the profile's diagnostic log.
fn diag(app: &App) -> String {
    fs::read_to_string(app.profile.join("logs").join("diag.jsonl")).unwrap_or_default()
}

/// Starts on the GPU renderer, or says why the scenario cannot run here.
fn start(ctx: &mut Ctx, env: Vec<(String, String)>) -> Result<(App, u32, isize), String> {
    let alpha = ctx.ensure_world().alpha.clone();
    let mut app = ctx.launch(Launch {
        folders: vec![alpha],
        renderer: Some("gpu"),
        env,
        ..Launch::default()
    })?;
    let hello = app.hello()?;
    if hello.renderer != "gpu" {
        app.close();
        return Err(format!("needs the GPU renderer, got {:?}", hello.renderer));
    }
    let hwnd = main_window(hello.pid).ok_or("the app has no window")?;
    Ok((app, hello.pid, hwnd))
}

/// Closes the app; after a good run it must quit by itself with code 0 (a lost device must not break the quit).
fn end(ctx: &mut Ctx, app: &mut App, r: Result<(), String>) -> Result<(), String> {
    let left = app.close();
    r?;
    ctx.ok(
        left && app.child.exited() == Some(0),
        format!(
            "the app quits by itself, exit code {:?}",
            app.child.exited()
        ),
    );
    Ok(())
}

pub fn gpu_loss(ctx: &mut Ctx) -> Result<(), String> {
    let (mut app, pid, hwnd) = start(ctx, Vec::new())?;
    let r = run(ctx, &mut app, pid, hwnd);
    let log = diag(&app);
    if r.is_err() {
        // The last lines say how the app ended (a panic writes its message).
        for l in log.lines().rev().take(3) {
            println!("  diag  {}", l.chars().take(400).collect::<String>());
        }
    }
    end(ctx, &mut app, r)?;
    let lost = log.matches("\"a\":\"gpu-lost\"").count();
    let back = log.matches("\"a\":\"gpu-back\"").count();
    ctx.ok(
        lost >= 11 && back >= 11,
        format!("the diagnostic log has each loss and recovery ({lost} and {back})"),
    );
    Ok(())
}

fn run(ctx: &mut Ctx, app: &mut App, pid: u32, hwnd: isize) -> Result<(), String> {
    const MAGENTA: Rgb = [255, 0, 200];
    app.session.call(&Request::Resize {
        w: 1100.0,
        h: 700.0,
    })?;
    band(ctx, app, hwnd, MAGENTA, "the first band shows")?;
    let mut at = generation(app);
    let g = gpu(app);
    ctx.ok(
        g["spare"] == true && g["windows"] == json!([1]),
        format!("Slint was handed the spare, and the window draws on the real device ({g})"),
    );

    // 1. The crash of #380: the device goes while the window is idle, then the window is resized.
    lose(app, false, 0, false)?;
    let _ = app.session.call(&Request::Resize { w: 980.0, h: 640.0 });
    recovered(ctx, app, at, "a loss followed by a resize is recovered")?;
    at = generation(app);
    let back = ctx.until("the old text again", 5_000, &mut || shows(hwnd, MAGENTA));
    ctx.ok(
        back,
        "the text from before the loss shows again, with no key pressed",
    );
    band(ctx, app, hwnd, [0, 200, 90], "the shell still answers")?;

    // 2. A second loss, and nobody touches the window: it notices by itself.
    lose(app, false, 0, false)?;
    recovered(
        ctx,
        app,
        at,
        "a second loss is seen while the window is idle",
    )?;
    at = generation(app);
    band(
        ctx,
        app,
        hwnd,
        [30, 90, 255],
        "it draws after a second loss",
    )?;

    // 3. Minimised, with one more loss right on top of the first.
    app.session.call(&Request::Window {
        op: "minimise".into(),
    })?;
    lose(app, false, 0, false)?;
    recovered(ctx, app, at, "a loss while minimised is recovered")?;
    at = generation(app);
    lose(app, false, 0, false)?;
    app.session.call(&Request::Window {
        op: "restore".into(),
    })?;
    recovered(ctx, app, at, "a loss just before the restore is recovered")?;
    at = generation(app);
    band(ctx, app, hwnd, [255, 140, 0], "it draws after the restore")?;

    // 4. No adapter for a while, as in the middle of a driver install.
    prompt(app)?;
    lose(app, false, 5, false)?;
    let waiting = ctx.until("the app to wait for an adapter", 5_000, &mut || {
        gpu(app)["recovering"] == true
    });
    ctx.ok(waiting, "with no adapter the app keeps waiting for one");
    let ticks = process_cpu_100ns(pid).unwrap_or(0);
    let t0 = Instant::now();
    let _ = ctx.poll(2_000, &mut || t0.elapsed() >= Duration::from_millis(1_500));
    let cpu_ms = process_cpu_100ns(pid)
        .unwrap_or(u64::MAX)
        .saturating_sub(ticks)
        / 10_000;
    ctx.ok(
        gpu(app)["recovering"] == true && cpu_ms < 400,
        format!("it does not spin while it waits ({cpu_ms} ms of CPU in 1.5 s)"),
    );
    print_band(app, [160, 0, 255])?;
    app.session.type_text("'WHILE-' + 'LOST'")?;
    app.session.key("Enter")?;
    let alive = ctx.until("the shell to answer meanwhile", 10_000, &mut || {
        rows(app).contains("WHILE-LOST")
    });
    ctx.ok(
        alive && gpu(app)["recovering"] == true,
        "the sessions run on while there is no adapter",
    );
    recovered(ctx, app, at, "it draws again once an adapter is there")?;
    at = generation(app);
    let seen = ctx.until("what the shell printed meanwhile", 5_000, &mut || {
        shows(hwnd, [160, 0, 255])
    });
    ctx.ok(seen, "what the shell printed meanwhile shows");

    // 5. In the middle of a frame.
    prompt(app)?;
    lose(app, true, 0, false)?;
    print_band(app, [200, 200, 0])?;
    recovered(ctx, app, at, "a loss inside a frame is recovered")?;
    at = generation(app);
    let seen = ctx.until("the band printed around that frame", 5_000, &mut || {
        shows(hwnd, [200, 200, 0])
    });
    ctx.ok(seen, "the band printed around that frame shows");

    // 6. Only Windows' CPU adapter is there at first, then the real one is back.
    lose(app, false, 0, true)?;
    let cpu = ctx.until("a device on the CPU adapter", RECOVERY_MS, &mut || {
        gpu(app)["cpu"] == true
    });
    ctx.ok(cpu, format!("it draws on the CPU adapter ({})", gpu(app)));
    band(ctx, app, hwnd, [0, 170, 200], "it draws there")?;
    at = at.max(1);
    let real = ctx.until("the real adapter again", 40_000, &mut || {
        let g = gpu(app);
        g["cpu"] == false && g["generation"].as_u64().unwrap_or(0) > at + 1
    });
    ctx.ok(real, format!("it goes back to the real GPU ({})", gpu(app)));
    let home = app_home(app)?;
    ctx.ok(
        gpu(app)["luid"] == home.as_str(),
        format!("the very adapter it started on, LUID {home}"),
    );
    band(ctx, app, hwnd, [220, 60, 60], "and draws on it")?;

    // 7. The CPU adapter is lost as well, before the real one is looked for.
    at = generation(app);
    lose(app, false, 0, true)?;
    let cpu = ctx.until("the CPU adapter once more", RECOVERY_MS, &mut || {
        let g = gpu(app);
        g["cpu"] == true && g["recovering"] == false
    });
    ctx.ok(cpu, "it draws on the CPU adapter once more");
    // Inside a frame, with the frames before it maybe still being drawn: that adapter draws on the app's own threads.
    prompt(app)?;
    lose(app, true, 0, false)?;
    print_band(app, [40, 160, 120])?;
    recovered(ctx, app, at + 1, "a loss of the CPU adapter is recovered")?;
    band(ctx, app, hwnd, [90, 60, 220], "and it draws again")?;

    // 8. The new device works, but the window's surface is refused twice (wgpu reports that as a validation error).
    at = generation(app);
    lose_and_refuse(app, false, 0, 2, false)?;
    // Each refused device counts, so the third one is it.
    recovered(ctx, app, at + 2, "a refused surface is tried again")?;
    band(ctx, app, hwnd, [60, 220, 220], "and the window draws")?;

    // 9. The same process, the same window, still the GPU renderer.
    let same = app.hello()?;
    ctx.ok(
        same.pid == pid && main_window(pid) == Some(hwnd) && same.renderer == "gpu",
        format!(
            "the same process and window, renderer {:?}, pid {}",
            same.renderer, same.pid
        ),
    );
    Ok(())
}

fn message(app: &mut App, text: &str) {
    let r = app.session.call(&Request::DictRouted {
        result: RouteResult::Message {
            message: text.into(),
        },
    });
    if let Err(e) = r {
        println!("  note  the message was refused: {e}");
    }
}

/// The widget's window: the app's window that is not `main`, on show.
fn widget_window(pid: u32, main: isize) -> Option<isize> {
    windows_of(pid)
        .into_iter()
        .map(|w| w.hwnd)
        .find(|h| *h != main && crate::winshot::state(*h).is_some_and(|s| s.on_screen))
}

/// The widget's picture has a drawing in it.
fn widget_drawn(pid: u32, main: isize) -> bool {
    widget_window(pid, main)
        .and_then(|h| capture(h).ok())
        .is_some_and(|s| !crate::winshot::look(&s).blank)
}

/// Shows `text` on the widget and checks that its window draws.
fn widget_says(ctx: &mut Ctx, app: &mut App, pid: u32, main: isize, text: &str, what: &str) {
    message(app, text);
    let ok = ctx.until(what, 15_000, &mut || {
        let w = probe(app, "dict.widget", Value::Null);
        w["visible"] == true && w.to_string().contains(text) && widget_drawn(pid, main)
    });
    let w = probe(app, "dict.widget", Value::Null);
    ctx.ok(
        ok,
        format!(
            "{what} (exists {}, visible {}, drawn {})",
            w["exists"],
            w["visible"],
            widget_drawn(pid, main)
        ),
    );
}

/// The dictation widget is a second window with its own surface, made at its first use.
pub fn gpu_loss_widget(ctx: &mut Ctx) -> Result<(), String> {
    let profile = ctx.ensure_world().profile.clone();
    seed(&profile)?;
    let env = vec![(
        concat!("FLARE_DICTATION", "_ROOT").to_string(),
        profile.join("dictation").to_string_lossy().into_owned(),
    )];
    let (mut app, pid, hwnd) = start(ctx, env.clone())?;
    let r = widget_run(ctx, &mut app, pid, hwnd);
    end(ctx, &mut app, r)?;
    // The other order: the widget is there before the first loss.
    let (mut app, pid, hwnd) = start(ctx, env)?;
    let r = widget_shown_run(ctx, &mut app, pid, hwnd);
    end(ctx, &mut app, r)
}

/// The widget is first used after a loss: its window is born with the dead first device.
fn widget_run(ctx: &mut Ctx, app: &mut App, pid: u32, hwnd: isize) -> Result<(), String> {
    prompt(app)?;
    let at = generation(app);
    lose(app, false, 0, false)?;
    recovered(ctx, app, at, "the loss before the widget's first use")?;
    widget_says(
        ctx,
        app,
        pid,
        hwnd,
        "First words",
        "the widget draws at its first use after a loss",
    );
    band(ctx, app, hwnd, [0, 200, 90], "the main window draws too")
}

/// The widget is on show, then hidden, when the device goes.
fn widget_shown_run(ctx: &mut Ctx, app: &mut App, pid: u32, hwnd: isize) -> Result<(), String> {
    prompt(app)?;
    widget_says(ctx, app, pid, hwnd, "Before it", "the widget draws");
    let at = generation(app);
    lose(app, false, 0, false)?;
    recovered(ctx, app, at, "a loss with the widget on show is recovered")?;
    widget_says(
        ctx,
        app,
        pid,
        hwnd,
        "After it",
        "the widget draws after the loss",
    );
    let hidden = ctx.until("the widget to hide", 20_000, &mut || {
        probe(app, "dict.widget", Value::Null)["visible"] == false
    });
    let at = generation(app);
    lose(app, false, 0, false)?;
    recovered(ctx, app, at, "a loss with the widget hidden is recovered")?;
    ctx.ok(hidden, "the widget was hidden then");
    widget_says(ctx, app, pid, hwnd, "Once more", "the widget draws again");
    // A text that is heard goes the usual way (no agent runs, so the widget says so).
    routed(app, "hello");
    band(ctx, app, hwnd, [30, 90, 255], "the main window draws too")
}

/// The device panel's picture is still there after a loss, though the device sends no new one.
pub fn gpu_loss_device(ctx: &mut Ctx) -> Result<(), String> {
    // The fake's frames as CPU pictures, then as region frames: only those are textures of the lost device.
    let env = |v: String| vec![(concat!("FLARE_E2E", "_DEVICE").to_string(), v)];
    let (mut app, _, hwnd) = start(ctx, env("android".into()))?;
    let r = device_run(ctx, &mut app, hwnd);
    end(ctx, &mut app, r)?;
    let dir = ctx.ensure_world().profile.join("regions");
    let (mut app, _, hwnd) = start(ctx, env(format!("android-region:{}", dir.display())))?;
    let r = device_run(ctx, &mut app, hwnd).and_then(|()| device_hidden(ctx, &mut app, hwnd));
    end(ctx, &mut app, r)
}

/// Rule 1826: a phone plays a video while the window is resized. No device is lost here. The frame thread hands the GPU
/// work all the time, and wgpu refuses to resize a surface when that happens in the middle of it.
pub fn device_resize(ctx: &mut Ctx) -> Result<(), String> {
    let dir = ctx.ensure_world().profile.join("regions");
    let stream = format!("android-stream:{}", dir.display());
    let env = vec![(concat!("FLARE_E2E", "_DEVICE").to_string(), stream)];
    let (mut app, _, hwnd) = start(ctx, env)?;
    let r = resize_run(ctx, &mut app, hwnd);
    end(ctx, &mut app, r)
}

/// Rounds of window sizes, and the sizes in each round. The picture is looked at after each round, and at once after a
/// size that wgpu refused: the next resize would hide a surface that kept its old size.
const ROUNDS: u32 = 20;
const SIZES: u32 = 8;
/// wgpu refuses about one resize in twenty-five here. With none in `ROUNDS` the run goes on this long to see one.
const ROUNDS_MAX: u32 = 100;

fn resize_run(ctx: &mut Ctx, app: &mut App, hwnd: isize) -> Result<(), String> {
    device_boot(ctx, app)?;
    let copied = |app: &mut App| device::state(app)["region"]["copied"].as_u64().unwrap_or(0);
    let of = |app: &mut App, k: &str| gpu(app)[k].as_u64().unwrap_or(0);
    let from = copied(app);
    let (mut wrong, mut refused, mut looked, mut n) = (Vec::new(), 0, 0, 0);
    while n < ROUNDS * SIZES || (refused == 0 && n < ROUNDS_MAX * SIZES) {
        app.session.call(&Request::Resize {
            w: 1000.0 + (n * 37 % 240) as f32,
            h: 640.0 + (n * 53 % 200) as f32,
        })?;
        n += 1;
        let now = of(app, "resize_refused");
        let new = now > refused;
        refused = now;
        if !new && n % SIZES != 0 {
            continue;
        }
        looked += u32::from(new);
        let mut place = Err(String::new());
        let ok = ctx.until("the picture at its place", 3_000, &mut || {
            place = picture_in_place(app, hwnd);
            place.is_ok()
        });
        if let (false, Err(why)) = (ok, place) {
            wrong.push(format!("size {n}, refused {new}: {why}"));
        }
    }
    let frames = copied(app) - from;
    ctx.ok(
        frames > u64::from(n),
        format!("the phone's picture came all the time ({frames} frames, {n} sizes)"),
    );
    let again = of(app, "resized_again");
    ctx.ok(
        refused > 0 && again > 0,
        format!("wgpu refused {refused} sizes, and the window was resized again {again} times"),
    );
    ctx.ok(
        wrong.is_empty(),
        format!(
            "the window is drawn at its new size after each round and {looked} refused sizes (not in {wrong:?})"
        ),
    );
    let g = gpu(app);
    ctx.ok(
        g["losses"] == 0,
        format!("no device was lost on the way ({g})"),
    );
    band(ctx, app, hwnd, [0, 200, 90], "the terminal draws too")
}

/// The phone's picture fills its place in the window and ends there: a window drawn at an older size is stretched or
/// cut, so its edges are elsewhere.
fn picture_in_place(app: &mut App, hwnd: isize) -> Result<(), String> {
    let scale = f64::from(app.hello()?.scale);
    let s = device::state(app);
    let at = |k: &str| s["picture"][k].as_f64().unwrap_or(0.0) * scale;
    let (x, y, w, h) = (at("x"), at("y"), at("w"), at("h"));
    let shot = capture(hwnd)?;
    let colours = fake_colours();
    let phone = |x: f64, y: f64| colours.contains(&pixel(&shot, x as u32, y as u32));
    let (mx, my) = (x + w / 2.0, y + h / 2.0);
    let inside = [
        (x + 4.0, my),
        (x + w - 4.0, my),
        (mx, y + 4.0),
        (mx, y + h - 4.0),
    ];
    // It may reach the window's bottom edge, so only the left and the top have an outside.
    let outside = [(x - 4.0, my), (mx, y - 4.0)];
    let (inside, outside) = (
        inside.map(|(x, y)| phone(x, y)),
        outside.map(|(x, y)| phone(x, y)),
    );
    if w > 50.0 && inside == [true; 4] && outside == [false; 2] {
        return Ok(());
    }
    Err(format!(
        "picture {x:.0},{y:.0} {w:.0}x{h:.0} in a window of {}x{}, inside {inside:?}, outside {outside:?}",
        shot.w, shot.h
    ))
}

/// The very first surface is refused: twice, then every time.
pub fn gpu_loss_start(ctx: &mut Ctx) -> Result<(), String> {
    let env = |n: u32| {
        vec![(
            concat!("FLARE_E2E", "_GPU_REFUSE").to_string(),
            n.to_string(),
        )]
    };
    let (mut app, _, hwnd) = start(ctx, env(2))?;
    let r = start_run(ctx, &mut app, hwnd);
    end(ctx, &mut app, r)?;
    start_without_gpu(ctx, env(u32::MAX))
}

fn start_run(ctx: &mut Ctx, app: &mut App, hwnd: isize) -> Result<(), String> {
    let g = gpu(app);
    ctx.ok(
        g["losses"] == 2 && g["generation"] == 3,
        format!("the window came up on the third device ({g})"),
    );
    band(ctx, app, hwnd, [0, 200, 90], "and it draws")
}

/// No device ever shows the window: Flare starts again with the software renderer. Both tabs come back: the one the run
/// before saved in this profile, and the one of the folder this start named.
fn start_without_gpu(ctx: &mut Ctx, env: Vec<(String, String)>) -> Result<(), String> {
    let (alpha, profile, mut all) = {
        let w = ctx.ensure_world();
        (w.alpha.clone(), w.profile.clone(), w.env())
    };
    all.extend(env);
    let folder = alpha.to_string_lossy().into_owned();
    let child = Child::launch(&ctx.exe, &["--renderer", "gpu", &folder], &all, &profile);
    let quit = ctx.until("the first process to give up", 40_000, &mut || {
        child.exited().is_some()
    });
    ctx.ok(
        quit && child.exited() == Some(0),
        format!("the first process ends, exit code {:?}", child.exited()),
    );
    let r = on_software(ctx, &profile);
    crate::proc::reap_by_profile(&profile);
    r
}

fn on_software(ctx: &mut Ctx, profile: &std::path::Path) -> Result<(), String> {
    let mut new = Session::connect(profile, Duration::from_secs(30))?;
    let hello = new.hello()?;
    ctx.ok(
        hello.renderer.starts_with("software"),
        format!("a new process runs on renderer {:?}", hello.renderer),
    );
    let ok = ctx.until("the window, parked and with its tabs", 15_000, &mut || {
        let park = new.probe("window.park", Value::Null).unwrap_or(Value::Null);
        let state = new.probe("app.state", Value::Null).unwrap_or(Value::Null);
        crate::ctx::park_problems(&park).is_empty()
            && state["tabs"].as_array().is_some_and(|t| t.len() == 2)
    });
    let tabs = new.probe("app.state", Value::Null).unwrap_or(Value::Null)["tabs"]
        .as_array()
        .map(Vec::len);
    ctx.ok(
        ok,
        format!("its window is up, offscreen, with its tabs ({tabs:?})"),
    );
    let _ = new.call(&Request::Quit { force: false });
    let gone = ctx.until("the new process to quit", 15_000, &mut || {
        Session::connect(profile, Duration::from_millis(100)).is_err()
    });
    ctx.ok(gone, "the new process quits");
    Ok(())
}

/// The colour in the middle of the device's picture.
fn device_colour(app: &mut App, hwnd: isize) -> Result<Rgb, String> {
    let scale = f64::from(app.hello()?.scale);
    let (x, y) = device::middle(&device::state(app)["picture"]);
    let at = |v: f32| (f64::from(v) * scale) as u32;
    Ok(pixel(&capture(hwnd)?, at(x), at(y)))
}

/// The device's picture is a texture of the GPU device and nobody looks at it when that device goes: the window is
/// minimised.
fn device_hidden(ctx: &mut Ctx, app: &mut App, hwnd: isize) -> Result<(), String> {
    let on_gpu = |app: &mut App| {
        let s = device::state(app);
        (s["path"] == "gpu" || s["path"] == "upload") && s["ring_showing"] == true
    };
    let ready = ctx.until("a frame on the GPU", 8_000, &mut || on_gpu(app));
    let s = device::state(app);
    ctx.ok(
        ready,
        format!("the device's picture is on the GPU ({})", s["path"]),
    );
    let first = device_colour(app, hwnd)?;
    let at = generation(app);
    app.session.call(&Request::Window {
        op: "minimise".into(),
    })?;
    let paused = ctx.until("the device to pause", 5_000, &mut || {
        device::state(app)["paused"] == true
    });
    ctx.ok(paused, "the device is paused while the window is minimised");
    lose(app, false, 0, false)?;
    recovered(
        ctx,
        app,
        at,
        "a loss while the window with the device is minimised is recovered",
    )?;
    app.session.call(&Request::Window {
        op: "restore".into(),
    })?;
    // The fake draws the next colour as it goes on.
    let want = fake_colours();
    let mut now = first;
    let seen = ctx.until("the device's next picture", 8_000, &mut || {
        now = device_colour(app, hwnd).unwrap_or(first);
        now != first && want.contains(&now)
    });
    ctx.ok(
        seen && app.child.exited().is_none(),
        format!("the device's new picture shows after the restore ({first:?}, then {now:?})"),
    );
    band(ctx, app, hwnd, [0, 200, 90], "the terminal draws too")
}

/// The fake device's first frames, one solid colour each (`flare_device::fake::colour`).
fn fake_colours() -> Vec<Rgb> {
    (1u64..20)
        .map(|n| [37, 91, 53].map(|k| ((n * k + k) % 256) as u8))
        .collect()
}

/// Opens the device panel in a window of 1200 x 800 and boots the fake: its picture shows.
fn device_boot(ctx: &mut Ctx, app: &mut App) -> Result<(), String> {
    app.session.call(&Request::Resize {
        w: 1200.0,
        h: 800.0,
    })?;
    prompt(app)?;
    app.session.call(&Request::DeviceOpen {
        target: Some("emu/Flare_Pixel".into()),
    })?;
    ctx.until("the panel to offer Boot", 5_000, &mut || {
        device::state(app)["button"] == "Boot"
    });
    let (x, y) = device::middle(&device::state(app)["button_rect"]);
    app.session.click(x, y)?;
    let live = ctx.until("a frame", 8_000, &mut || {
        let s = device::state(app);
        s["state"] == "live" && s["has_frame"] == true
    });
    ctx.ok(live, "the device panel shows a picture");
    Ok(())
}

fn device_run(ctx: &mut Ctx, app: &mut App, hwnd: isize) -> Result<(), String> {
    device_boot(ctx, app)?;
    // The picture's colours in the window, before and after.
    let s = device::state(app);
    let scale = f64::from(app.hello()?.scale);
    let at = |v: &Value, k: &str| (v[k].as_f64().unwrap_or(0.0) * scale) as u32;
    let (px, py) = (at(&s["picture"], "x"), at(&s["picture"], "y"));
    let (pw, ph) = (at(&s["picture"], "w"), at(&s["picture"], "h"));
    let ground = capture(hwnd).map(|c| pixel(&c, px.saturating_sub(4), py + ph / 2));
    let look = |h: isize| -> usize {
        let (Ok(c), Ok(g)) = (capture(h), ground.as_ref()) else {
            return 0;
        };
        // Points of the picture that are not the panel's own ground.
        (1..20)
            .flat_map(|i| (1..20).map(move |j| (px + pw * i / 20, py + ph * j / 20)))
            .filter(|(x, y)| {
                pixel(&c, *x, *y)
                    .iter()
                    .zip(g)
                    .any(|(a, b)| a.abs_diff(*b) > 6)
            })
            .count()
    };
    let before = look(hwnd);
    let gen0 = generation(app);
    lose(app, false, 0, false)?;
    recovered(ctx, app, gen0, "a loss with a device on show is recovered")?;
    let kept = ctx.until("the device's picture", 5_000, &mut || {
        look(hwnd) * 10 >= before * 8
    });
    ctx.ok(
        kept && before > 100,
        format!(
            "the device's picture still shows ({before} points before, {} after)",
            look(hwnd)
        ),
    );
    let s = device::state(app);
    ctx.ok(
        s["state"] == json!("live"),
        format!("the device is still live ({})", s["state"]),
    );
    Ok(())
}

fn pixel(s: &Shot, x: u32, y: u32) -> Rgb {
    let i = ((y.min(s.h - 1) * s.w + x.min(s.w - 1)) * 4) as usize;
    [s.rgba[i], s.rgba[i + 1], s.rgba[i + 2]]
}
