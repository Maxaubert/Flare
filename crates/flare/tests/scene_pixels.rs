//! Scenes through the built binary: what only the executable shows, the exit code of a bad scene and the
//! picture it writes. (The theme-sample scene left with the themes on 2026-12-21; its mark line check now runs on
//! the start scene, the one with the title row that has the line.)

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_flare"));
    cmd.args(args);
    cmd.env_remove("FLARE_FORCE_GPU_FAIL");
    cmd.env_remove("FLARE_RENDERER");
    cmd.output().expect("run flare")
}

/// A scratch folder under the system temp dir, removed when the test ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("flare-pixels-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn decode(path: &Path) -> (u32, u32, Vec<u8>) {
    let file = std::fs::File::open(path).expect("the screenshot exists");
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .expect("png header");
    let mut buf = vec![0; reader.output_buffer_size().expect("png size")];
    let info = reader.next_frame(&mut buf).expect("png frame");
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

#[test]
fn an_unknown_scene_is_an_error() {
    let dir = TempDir::new("unknown");
    let png = dir.0.join("shot.png");
    let png = png.to_str().expect("utf-8 path");
    let out = run(&["--scene", "no-such-scene", "--screenshot", png]);
    assert_eq!(out.status.code(), Some(1), "an unknown scene exits 1");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("sidebar-open"),
        "the error names the scenes: {err}"
    );
    assert!(
        !err.contains("theme-sample"),
        "the theme sample is gone: {err}"
    );
    assert!(!Path::new(png).exists(), "no picture is written");
}

/// Colours without themes (2026-12-21): `--theme` is no flag any more, so a run that names it stops with an error.
#[test]
fn the_theme_flag_is_refused() {
    let dir = TempDir::new("theme-flag");
    let png = dir.0.join("shot.png");
    let png = png.to_str().expect("utf-8 path");
    let out = run(&[
        "--scene",
        "sidebar-open",
        "--theme",
        "paper",
        "--screenshot",
        png,
    ]);
    assert_ne!(out.status.code(), Some(0), "--theme is refused");
    assert!(!Path::new(png).exists(), "no picture is written");
}

/// Prism Terminal's TitleMark is `pl-3.5 pr-3` around a 17px mark (a 43px box) with its line drawn
/// INSIDE the box (`after:absolute after:right-0 after:w-px`), so the line's first device pixel is
/// where the 42nd css pixel ends. Measured on PT 0.58.0's own captures (Task 31): 42 at 100, 63 at
/// 150 and 95 at 225. Flare drew the line one hairline later (43, 65, 97).
/// The start screen's title row has the line; the row beside the sidebar has none.
#[test]
fn the_mark_line_sits_where_prism_terminal_draws_it() {
    let dir = TempDir::new("mark-line");
    for (scale, want) in [("1.0", 42usize), ("1.5", 63), ("2.25", 95)] {
        let png = dir.0.join(format!("mark-{scale}.png"));
        let out = run(&[
            "--scene",
            "start",
            "--renderer",
            "software",
            "--scale",
            scale,
            "--size",
            "1000x640",
            "--screenshot",
            png.to_str().expect("utf-8 path"),
        ]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let (w, _, px) = decode(&png);
        let s: f32 = scale.parse().expect("scale");
        let y = (6.0 * s) as usize;
        let at = |x: usize| {
            let i = (y * w as usize + x) * 4;
            [px[i], px[i + 1], px[i + 2]]
        };
        let ground = at((600.0 * s) as usize);
        let first = ((35.0 * s) as usize..w as usize)
            .find(|&x| at(x) != ground)
            .expect("a line after the mark");
        assert_eq!(
            (first, at(first)),
            (want, [0x27, 0x27, 0x27]),
            "the mark line at scale {scale}"
        );
    }
}
