//! Green through the real ConPTY: every green form a program can ask for reaches the grid as the same
//! colour it asked for (rule 1490). ConPTY is Windows-only.
#![cfg(windows)]

mod common;

use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color, Rgb};
use common::{Rig, temp_dir_named};

/// The foreground of the first cell on the screen whose text starts with `tag`.
fn fg_of(rig: &Rig, tag: &str) -> Option<Color> {
    let e = rig.emu.lock();
    for r in 0..e.rows() {
        let line = i32::try_from(r).unwrap_or(0);
        let text = e.row_text(line);
        if let Some(col) = text.find(tag) {
            // The tag is ASCII and starts the row, so its byte index is its cell column.
            return Some(e.term().grid()[Point::new(Line(line), Column(col))].fg);
        }
    }
    None
}

/// A tag and the test its cell's foreground must pass.
type Check = (&'static str, fn(Color) -> bool);

fn is_index(c: Color, i: u8) -> bool {
    match c {
        Color::Indexed(n) => n == i,
        Color::Named(n) => n as usize == usize::from(i),
        _ => false,
    }
}

#[test]
fn every_green_form_reaches_the_grid_as_green() {
    let dir = temp_dir_named("flare-green");
    // PowerShell prints each form once, each line tagged so the test can find it. Write-Host's Green and
    // DarkGreen go through the console API (SetConsoleTextAttribute), which ConPTY turns into SGR.
    let script = concat!(
        "$e=[char]27;",
        "Write-Host \"$e[32mGA sgr32$e[0m\";",
        "Write-Host \"$e[92mGB sgr92$e[0m\";",
        "Write-Host \"$e[1;32mGC bold32$e[0m\";",
        "Write-Host \"$e[38;5;2mGD i2$e[0m\";",
        "Write-Host \"$e[38;5;10mGE i10$e[0m\";",
        "Write-Host \"$e[38;5;28mGF i28$e[0m\";",
        "Write-Host \"$e[38;5;46mGG i46$e[0m\";",
        "Write-Host \"$e[38;2;0;200;0mGH rgb$e[0m\";",
        "Write-Host -ForegroundColor Green 'GI host-green';",
        "Write-Host -ForegroundColor DarkGreen 'GJ host-darkgreen';",
        "Write-Host 'DONE-GREEN'",
    );
    let rig = Rig::spawn(
        "powershell.exe",
        &[
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            script,
        ],
        dir.path(),
        None,
        100,
        30,
    );
    assert!(
        rig.wait_for(20_000, |e| (0..e.rows()).any(|r| e
            .row_text(i32::try_from(r).unwrap_or(0))
            .contains("DONE-GREEN"))),
        "screen: {:?}",
        rig.screen()
    );
    let want: [Check; 10] = [
        ("GA", |c| is_index(c, 2)),
        ("GB", |c| is_index(c, 10)),
        ("GC", |c| is_index(c, 2)),
        ("GD", |c| is_index(c, 2)),
        ("GE", |c| is_index(c, 10)),
        // ConPTY may pass 38;5;n through or as the same colour in RGB; either is the colour asked for.
        ("GF", |c| {
            is_index(c, 28)
                || c == Color::Spec(Rgb {
                    r: 0,
                    g: 0x87,
                    b: 0,
                })
        }),
        ("GG", |c| {
            is_index(c, 46)
                || c == Color::Spec(Rgb {
                    r: 0,
                    g: 0xff,
                    b: 0,
                })
        }),
        ("GH", |c| c == Color::Spec(Rgb { r: 0, g: 200, b: 0 })),
        ("GI", |c| is_index(c, 10)),
        ("GJ", |c| is_index(c, 2)),
    ];
    let mut seen = Vec::new();
    for (tag, ok) in want {
        let fg = fg_of(&rig, tag);
        seen.push(format!("{tag}: {fg:?}"));
        assert!(
            fg.is_some_and(ok),
            "{tag} arrived as {fg:?}; all: {seen:?}; screen: {:?}",
            rig.screen()
        );
    }
    // Bold 32 keeps its BOLD flag: the painter brightens a bold low-eight colour (xterm's rule), so this
    // is the form that draws as bright green.
    let bold = {
        let e = rig.emu.lock();
        (0..e.rows()).find_map(|r| {
            let line = i32::try_from(r).unwrap_or(0);
            let col = e.row_text(line).find("GC")?;
            Some(e.term().grid()[Point::new(Line(line), Column(col))].flags)
        })
    };
    assert!(
        bold.is_some_and(|f| f.contains(Flags::BOLD)),
        "GC lost its bold: {bold:?}"
    );
    println!("{seen:#?}");
}
