//! The terminal preview under Settings > Appearance > Terminal colours (rule 1808).
//! Source: the approved mockup `docs/mockups/2026-12-21-colours-builder/simple.html` (its `S` samples).
//!
//! Each tab is a few sample lines, each line a list of runs, each run in one slot of the terminal palette. The runs
//! are resolved against the look in force when the page is drawn, so a pick repaints the preview at once. Drawn by
//! `TermPreview` in `ui/settings/preview.slint`, at one fixed height whatever tab is shown.

use flare_theme::ansi::idx;
use flare_theme::look::AppliedLook;
use slint::{ModelRc, VecModel};

use crate::{PreviewLine, PreviewRun};

/// The preview's tabs, in the order they are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Code,
    PowerShell,
    Git,
    Claude,
}

impl Tab {
    pub const ALL: [Tab; 4] = [Tab::Code, Tab::PowerShell, Tab::Git, Tab::Claude];

    /// The tab at `i` (0 Code, 1 PowerShell, 2 Git, 3 Claude); anything else is PowerShell, the mockup's first shown.
    pub fn from_index(i: i32) -> Tab {
        usize::try_from(i)
            .ok()
            .and_then(|i| Tab::ALL.get(i).copied())
            .unwrap_or(Tab::PowerShell)
    }

    pub fn index(self) -> i32 {
        match self {
            Tab::Code => 0,
            Tab::PowerShell => 1,
            Tab::Git => 2,
            Tab::Claude => 3,
        }
    }
}

/// The palette slot a run is drawn in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    /// The terminal's text.
    Fg,
    /// An ANSI colour, 0 to 15.
    Ansi(usize),
    /// The window's accent (Claude Code's mark).
    Accent,
    /// The cursor: a block in the caret's fill.
    Cursor,
}

/// One run of a sample line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub text: &'static str,
    pub ink: Ink,
    pub bold: bool,
}

const fn t(text: &'static str) -> Run {
    Run {
        text,
        ink: Ink::Fg,
        bold: false,
    }
}

const fn a(text: &'static str, i: usize) -> Run {
    Run {
        text,
        ink: Ink::Ansi(i),
        bold: false,
    }
}

const fn ab(text: &'static str, i: usize) -> Run {
    Run {
        text,
        ink: Ink::Ansi(i),
        bold: true,
    }
}

const fn tb(text: &'static str) -> Run {
    Run {
        text,
        ink: Ink::Fg,
        bold: true,
    }
}

const CURSOR: Run = Run {
    text: " ",
    ink: Ink::Cursor,
    bold: false,
};

const RED: usize = idx::RED;
const GREEN: usize = idx::GREEN;
const YELLOW: usize = idx::YELLOW;
const BLUE: usize = idx::BLUE;
const MAGENTA: usize = idx::MAGENTA;
const CYAN: usize = idx::CYAN;
const GREY: usize = idx::BRIGHT_BLACK;

const PS: &str = "PS C:\\Users\\dev\\Flare>";
const GIT_AT: &str = "~/flare";

const CODE: &[&[Run]] = &[
    &[a("// The Flare preview", GREY)],
    &[a("fn", BLUE), t(" "), a("main", CYAN), t("() {")],
    &[
        t("    "),
        a("let", BLUE),
        t(" name: "),
        a("String", CYAN),
        t(" = "),
        a("\"Flare\"", MAGENTA),
        t(".into();"),
    ],
    &[
        t("    "),
        a("if", BLUE),
        t(" name.len() > "),
        a("3", YELLOW),
        t(" {"),
    ],
    &[
        t("        println!("),
        a("\"hello {name}\"", MAGENTA),
        t(");"),
    ],
    &[t("    }")],
    &[t("}")],
];

const POWERSHELL: &[&[Run]] = &[
    &[
        a(PS, BLUE),
        t(" Get-ChildItem "),
        a("-Filter", GREY),
        t(" *.rs"),
    ],
    &[
        ab("    Directory:", GREEN),
        t(" C:\\Users\\dev\\Flare\\src"),
    ],
    &[a("-a---", CYAN), t("   12/21/2026   main.rs")],
    &[a("-a---", CYAN), t("   12/21/2026   theme.rs")],
    &[a(PS, BLUE), t(" cargo test")],
    &[ab("   Compiling", GREEN), t(" flare v0.1.0")],
    &[
        ab("warning", YELLOW),
        t(": unused import: "),
        a("FilePath", CYAN),
    ],
    &[ab("error[E0308]", RED), t(": mismatched types")],
    &[
        t("test result: "),
        a("ok", GREEN),
        t(". 4075 passed "),
        a("(4 slow)", GREY),
    ],
    &[a(PS, BLUE), t(" "), CURSOR],
];

const GIT: &[&[Run]] = &[
    &[
        a(GIT_AT, BLUE),
        t(" "),
        a("main", MAGENTA),
        t(" "),
        a("\u{2191}2", YELLOW),
        t(" $ git status"),
    ],
    &[t("On branch "), a("main", MAGENTA)],
    &[t("Changes not staged for commit:")],
    &[t("        "), a("modified:   src/theme.rs", RED)],
    &[t("        "), a("deleted:    src/themes.rs", RED)],
    &[t("Untracked files:")],
    &[t("        "), a("src/colours.rs", RED)],
    &[
        a(GIT_AT, BLUE),
        t(" "),
        a("main", MAGENTA),
        t(" $ git diff --stat"),
    ],
    &[
        t(" src/theme.rs | 12 "),
        a("++++++", GREEN),
        a("------", RED),
    ],
    &[
        a(GIT_AT, BLUE),
        t(" "),
        a("main", MAGENTA),
        t(" $ "),
        CURSOR,
    ],
];

const CLAUDE: &[&[Run]] = &[
    &[a(
        "\u{256d}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{256e}",
        GREY,
    )],
    &[
        a("\u{2502}", GREY),
        t(" "),
        Run {
            text: "\u{273b}",
            ink: Ink::Accent,
            bold: true,
        },
        t(" Welcome to "),
        tb("Claude Code"),
        t("            "),
        a("\u{2502}", GREY),
    ],
    &[a(
        "\u{2570}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{256f}",
        GREY,
    )],
    &[tb(">"), t(" remove the theme picker")],
    &[
        a("\u{25cf}", GREEN),
        t(" I'll read the Appearance page first."),
    ],
    &[
        t("  "),
        a("\u{23bf}", GREY),
        t(" Read "),
        a("appearance.rs", CYAN),
        t(" "),
        a("(1420 lines)", GREY),
    ],
    &[
        a("\u{25cf}", GREEN),
        t(" "),
        tb("Update"),
        t("("),
        a("named_colours.rs", CYAN),
        t(")"),
    ],
    &[
        t("  "),
        a("\u{23bf}", GREY),
        t(" "),
        a("+ 12 lines", GREEN),
        t(", "),
        a("- 4 lines", RED),
    ],
    &[a("\u{25cf}", YELLOW), t(" Running the tests\u{2026}")],
    &[a("  ? for shortcuts", GREY)],
];

/// The sample lines of a tab.
pub fn sample(tab: Tab) -> &'static [&'static [Run]] {
    match tab {
        Tab::Code => CODE,
        Tab::PowerShell => POWERSHELL,
        Tab::Git => GIT,
        Tab::Claude => CLAUDE,
    }
}

/// A run's text colour and fill (`None` for no fill), as `#rrggbb` from the look in force.
pub fn run_colours(run: &Run, look: &AppliedLook) -> (String, Option<String>) {
    let fg = look.term.foreground.clone();
    match run.ink {
        Ink::Fg => (fg, None),
        Ink::Ansi(i) => (look.term.ansi_at(i).map_or(fg, str::to_string), None),
        Ink::Accent => (
            look.chrome.vars.get("--p-accent").cloned().unwrap_or(fg),
            None,
        ),
        Ink::Cursor => (look.caret.ink.clone(), Some(look.caret.fill.clone())),
    }
}

fn slint_colour(c: &str) -> slint::Color {
    match flare_theme::colour::parse_colour(c) {
        Some(c) => {
            let b = |v: f64| v.round().clamp(0.0, 255.0) as u8;
            slint::Color::from_argb_u8(b(c.a * 255.0), b(c.r), b(c.g), b(c.b))
        }
        None => slint::Color::from_argb_u8(0, 0, 0, 0),
    }
}

/// The tab's lines for the bridge, in the colours of `look`.
pub fn lines_model(tab: Tab, look: &AppliedLook) -> ModelRc<PreviewLine> {
    let lines: Vec<PreviewLine> = sample(tab)
        .iter()
        .map(|line| {
            let runs: Vec<PreviewRun> = line
                .iter()
                .map(|run| {
                    let (ink, fill) = run_colours(run, look);
                    PreviewRun {
                        text: run.text.into(),
                        ink: slint_colour(&ink),
                        fill: fill
                            .map_or(slint::Color::from_argb_u8(0, 0, 0, 0), |f| slint_colour(&f)),
                        bold: run.bold,
                    }
                })
                .collect();
            PreviewLine {
                runs: ModelRc::new(VecModel::from(runs)),
            }
        })
        .collect();
    ModelRc::new(VecModel::from(lines))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The most lines any tab has: the preview's height is set for it (`layout::TERM_PREVIEW_H`).
    const MAX_LINES: usize = 10;

    #[test]
    fn every_tab_fits_the_fixed_height_and_index_round_trips() {
        for tab in Tab::ALL {
            assert!(sample(tab).len() <= MAX_LINES, "{tab:?}");
            assert_eq!(Tab::from_index(tab.index()), tab);
        }
        assert_eq!(
            Tab::ALL.iter().map(|t| sample(*t).len()).max(),
            Some(MAX_LINES)
        );
        assert_eq!(Tab::from_index(-1), Tab::PowerShell);
        assert_eq!(Tab::from_index(9), Tab::PowerShell);
    }

    #[test]
    fn a_red_run_takes_the_terminals_red() {
        use flare_theme::look::{LookInput, apply_look};
        let mut input = LookInput::default();
        input.overrides.red = Some("#aa1122".to_string());
        let look = apply_look(&input);
        let red = Run {
            text: "x",
            ink: Ink::Ansi(RED),
            bold: false,
        };
        assert_eq!(run_colours(&red, &look).0, "#aa1122");
        assert_eq!(run_colours(&CURSOR, &look).1, Some(look.caret.fill.clone()));
    }
}
