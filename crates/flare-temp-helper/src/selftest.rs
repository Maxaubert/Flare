//! `flare-temp-helper --self-test` (CI and the release check, like `flare-emu-host --self-test`): the helper's own
//! parts work, and what this machine has is reported. JSON out; exit 0 when the own parts pass. No driver, no admin
//! rights or an unsupported CPU are reported as "skipped", never a failure: a runner has none of them. It installs
//! nothing, starts no service and opens the driver only when it already runs elevated.

use flare_temp_helper::frame::{Frame, Status};
use flare_temp_helper::{HELPER_VERSION, cpu, pawnio, pins, sensor, version_text};

fn esc(s: &str) -> String {
    s.chars()
        .flat_map(|c| match c {
            '"' => vec!['\\', '"'],
            '\\' => vec!['\\', '\\'],
            c if (c as u32) < 0x20 => vec![' '],
            c => vec![c],
        })
        .collect()
}

fn check(name: &str, ok: bool, detail: &str) -> String {
    format!(
        "{{\"name\": \"{name}\", \"ok\": {ok}, \"detail\": \"{}\"}}",
        esc(detail)
    )
}

/// The checks of the helper's own parts: (all passed, the JSON lines).
fn own_checks() -> (bool, Vec<String>) {
    let module = pawnio::module_ok();
    let f = Frame {
        tdie: Some(420),
        ccds: vec![360],
        ..Frame::status(Status::Ok)
    };
    let frame = Frame::decode(&f.encode()) == Some(f);
    let maths =
        sensor::tctl_eighths(420 << 21) == 420 && sensor::ccd_eighths(0x800 | 752) == Some(360);
    let ioctl = pawnio::IOCTL_LOAD_BINARY == 0xA1B2_2084 && pawnio::IOCTL_EXECUTE_FN == 0xA1B2_2104;
    let pin = pins::PAWNIO_SETUP_URL.contains("/download/2.2.0/")
        && pins::PAWNIO_SETUP_SHA256.len() == 64;
    let all = module && frame && maths && ioctl && pin;
    (
        all,
        vec![
            check(
                "module",
                module,
                &format!("AMDFamily17.bin sha256 {}", pawnio::MODULE_SHA256),
            ),
            check("frame", frame, "encode and decode"),
            check("sensor", maths, "Tctl and CCD maths"),
            check("ioctl", ioctl, "the driver's codes"),
            check("pawnio_pin", pin, pins::PAWNIO_SETUP_SHA256),
        ],
    )
}

/// What the driver gives here, or why it was skipped.
#[cfg(windows)]
fn driver(plan: Option<cpu::Plan>) -> Result<String, String> {
    use flare_temp_helper::sampler::Sampler;
    use flare_temp_helper::win::{driver::PawnIo, elevate};
    let Some(plan) = plan else {
        return Err("not an AMD CPU of family 17h to 1Ah".into());
    };
    if !elevate::is_elevated() {
        return Err("no admin rights (the device opens only for SYSTEM and Administrators)".into());
    }
    let mut s = Sampler::new(PawnIo::new(), Some(plan));
    let f = s.frame(std::time::Instant::now());
    match f.status {
        Status::Ok => Ok(format!("{:?} degC, CCDs {:?}", f.celsius(), f.ccds)),
        Status::NoDriver => Err("no PawnIO driver".into()),
        other => Err(format!("driver: {other:?}")),
    }
}

#[cfg(not(windows))]
fn driver(_plan: Option<cpu::Plan>) -> Result<String, String> {
    Err("not Windows".into())
}

pub fn run() -> u32 {
    let (ok, checks) = own_checks();
    let (_, _, brand) = cpu::this_cpu();
    let plan = cpu::this_plan();
    let mut out = format!(
        "{{\n  \"helper\": \"{}\",\n  \"own_ok\": {ok},\n  \"checks\": [\n    {}\n  ],\n  \"cpu\": \"{}\",\n  \"offsets\": {}",
        version_text(HELPER_VERSION),
        checks.join(",\n    "),
        esc(&brand),
        plan.map_or(0, |p| p.offsets().len()),
    );
    match driver(plan) {
        Ok(read) => out.push_str(&format!(",\n  \"driver\": \"{}\"", esc(&read))),
        Err(why) => out.push_str(&format!(",\n  \"skipped\": \"{}\"", esc(&why))),
    }
    out.push_str("\n}");
    println!("{out}");
    if ok { 0 } else { 1 }
}
