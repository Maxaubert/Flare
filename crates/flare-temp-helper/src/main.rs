//! `flare-temp-helper.exe`: `--service`, `--install [--pawnio <file>]`, `--uninstall [--remove-pawnio]` or
//! `--self-test`. Nothing else is accepted: no argument sets the pipe, its ACL, the module or the offsets (rule 1481).

// The console window: the service and the elevated modes show none; `--self-test` is run from a console that is
// already there.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod selftest;

use flare_temp_helper::exit;

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
enum Mode {
    Service,
    Install(Option<std::path::PathBuf>),
    Uninstall { remove_pawnio: bool },
    SelfTest,
}

fn parse(args: &[String]) -> Option<Mode> {
    match args {
        [m] if m == "--service" => Some(Mode::Service),
        [m] if m == "--self-test" => Some(Mode::SelfTest),
        [m] if m == "--install" => Some(Mode::Install(None)),
        [m, p, f] if m == "--install" && p == "--pawnio" && !f.is_empty() => {
            Some(Mode::Install(Some(f.into())))
        }
        [m] if m == "--uninstall" => Some(Mode::Uninstall {
            remove_pawnio: false,
        }),
        [m, r] if m == "--uninstall" && r == "--remove-pawnio" => Some(Mode::Uninstall {
            remove_pawnio: true,
        }),
        _ => None,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match parse(&args) {
        Some(Mode::SelfTest) => selftest::run(),
        Some(m) => run(m, &args),
        None => exit::BAD_ARGS,
    };
    std::process::exit(code as i32);
}

#[cfg(windows)]
fn run(mode: Mode, args: &[String]) -> u32 {
    use flare_temp_helper::install_plan;
    use flare_temp_helper::win::{elevate, install::WinSys, service};
    if mode == Mode::Service {
        return service::run();
    }
    if !elevate::is_elevated() {
        // Windows' Apps list starts the uninstall unelevated: ask Windows for admin rights once, then pass the
        // elevated run's code on. Every argument is passed again, quoted.
        let Ok(me) = std::env::current_exe() else {
            return exit::NOT_ELEVATED;
        };
        let line: Option<Vec<String>> = args
            .iter()
            .map(|a| elevate::quoted(std::path::Path::new(a)))
            .collect();
        let Some(line) = line else {
            return exit::BAD_ARGS;
        };
        return match elevate::run_elevated(&me, &line.join(" ")) {
            elevate::Elevated::Exit(c) => c,
            elevate::Elevated::Declined => elevate::DECLINED,
            elevate::Elevated::Failed(_) => exit::NOT_ELEVATED,
        };
    }
    let Ok(mut sys) = WinSys::new() else {
        return exit::step(1);
    };
    match mode {
        Mode::Install(file) => install_plan::install(&mut sys, file.as_deref()),
        Mode::Uninstall { remove_pawnio } => install_plan::uninstall(&mut sys, remove_pawnio),
        Mode::Service | Mode::SelfTest => exit::BAD_ARGS,
    }
}

#[cfg(not(windows))]
fn run(_mode: Mode, _args: &[String]) -> u32 {
    // The helper is Windows only; elsewhere it builds to this stub.
    exit::BAD_ARGS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// Rule 1481: only these command lines; nothing names a pipe, an ACL, a module or an offset.
    #[test]
    fn only_the_four_modes_parse() {
        assert_eq!(parse(&a(&["--service"])), Some(Mode::Service));
        assert_eq!(parse(&a(&["--self-test"])), Some(Mode::SelfTest));
        assert_eq!(parse(&a(&["--install"])), Some(Mode::Install(None)));
        assert_eq!(
            parse(&a(&["--install", "--pawnio", "C:\\t\\PawnIO_setup.exe"])),
            Some(Mode::Install(Some("C:\\t\\PawnIO_setup.exe".into())))
        );
        assert_eq!(
            parse(&a(&["--uninstall"])),
            Some(Mode::Uninstall {
                remove_pawnio: false
            })
        );
        assert_eq!(
            parse(&a(&["--uninstall", "--remove-pawnio"])),
            Some(Mode::Uninstall {
                remove_pawnio: true
            })
        );
        for bad in [
            &[][..],
            &["--service", "--pipe", "x"],
            &["--install", "--pawnio"],
            &["--install", "--pawnio", ""],
            &["--uninstall", "--yes"],
            &["--module", "x.bin"],
        ] {
            assert_eq!(parse(&a(bad)), None, "{bad:?}");
        }
    }
}
