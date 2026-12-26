//! The link scan keeps a line's marks while its raw cells are unchanged (perf 2026-12-23) and reads the
//! line again the moment any of them changes: its text, a hyperlink alone, a wide character, a wrap.

use flare_term::emulator::Emulator;
use flare_term::link_scan::LinkTarget;

fn targets(emu: &mut Emulator) -> Vec<LinkTarget> {
    emu.link_marks(Some("/w"), 1)
        .into_iter()
        .map(|m| m.target)
        .collect()
}

fn web(u: &str) -> LinkTarget {
    LinkTarget::Web(u.to_string())
}

#[test]
fn a_rewritten_line_is_read_again() {
    let mut emu = Emulator::new(80, 10);
    let _ = emu.feed(b"see https://a.example/one here\r\n");
    assert_eq!(targets(&mut emu), vec![web("https://a.example/one")]);
    // The same frame again: unchanged.
    assert_eq!(targets(&mut emu), vec![web("https://a.example/one")]);
    let scanned = emu.lines_scanned();
    assert_eq!(targets(&mut emu), vec![web("https://a.example/one")]);
    assert_eq!(
        emu.lines_scanned(),
        scanned,
        "an unchanged line is not scanned again"
    );
    // Back up over the line and write another address of the same length.
    let _ = emu.feed(b"\x1b[1A\rsee https://a.example/two here\r\n");
    assert_eq!(targets(&mut emu), vec![web("https://a.example/two")]);
    // One character only.
    let _ = emu.feed(b"\x1b[1A\rsee https://a.example/twx here\r\n");
    assert_eq!(targets(&mut emu), vec![web("https://a.example/twx")]);
    // Erased: no link.
    let _ = emu.feed(b"\x1b[1A\r\x1b[2K\r\n");
    assert!(targets(&mut emu).is_empty());
    // A blank line that gets text.
    let _ = emu.feed(b"\x1b[1A\rhttps://b.example/x\r\n");
    assert_eq!(targets(&mut emu), vec![web("https://b.example/x")]);
}

#[test]
fn a_hyperlink_that_changes_under_the_same_text_is_read_again() {
    let mut emu = Emulator::new(80, 10);
    let _ = emu.feed(b"\x1b]8;;https://one.example/\x1b\\label\x1b]8;;\x1b\\\r\n");
    assert_eq!(
        targets(&mut emu),
        vec![LinkTarget::Osc8 {
            uri: "https://one.example/".to_string()
        }]
    );
    let _ = emu.feed(b"\x1b[1A\r\x1b]8;;https://two.example/\x1b\\label\x1b]8;;\x1b\\\r\n");
    assert_eq!(
        targets(&mut emu),
        vec![LinkTarget::Osc8 {
            uri: "https://two.example/".to_string()
        }]
    );
    // The same text with no hyperlink at all.
    let _ = emu.feed(b"\x1b[1A\rlabel\r\n");
    assert!(targets(&mut emu).is_empty());
}

#[test]
fn a_line_that_wraps_or_unwraps_is_read_again() {
    let mut emu = Emulator::new(20, 10);
    let _ = emu.feed(b"https://w.example/abcdefghij\r\n");
    assert_eq!(targets(&mut emu), vec![web("https://w.example/abcdefghij")]);
    // The rows rewritten so the second row is no longer a wrap of the first.
    let _ = emu.feed(b"\x1b[2A\r\x1b[2Khttps://w.exa\r\n\x1b[2Kple/abcdefghij\r\n");
    assert_eq!(targets(&mut emu), vec![web("https://w.exa")]);
}

#[test]
fn a_file_mark_follows_its_rows() {
    let mut emu = Emulator::new(80, 10);
    let _ = emu.feed("open \u{27E6}/w/a.rs:3\u{27E7} now\r\n".as_bytes());
    let t = targets(&mut emu);
    assert!(
        matches!(&t[..], [LinkTarget::Path { text, line: Some(3), .. }] if text == "/w/a.rs"),
        "{t:?}"
    );
    let _ = emu.feed("\x1b[1A\ropen \u{27E6}/w/b.rs:4\u{27E7} now\r\n".as_bytes());
    let t = targets(&mut emu);
    assert!(
        matches!(&t[..], [LinkTarget::Path { text, line: Some(4), .. }] if text == "/w/b.rs"),
        "{t:?}"
    );
}

#[test]
fn a_file_mark_over_two_rows_follows_a_change_in_its_second_row() {
    let mut emu = Emulator::new(20, 10);
    let _ = emu.feed("\u{27E6}/w/aaaaaaaaaaaaaaaaa/b.rs\u{27E7}\r\n".as_bytes());
    let t = targets(&mut emu);
    assert!(
        matches!(&t[..], [LinkTarget::Path { text, .. }] if text == "/w/aaaaaaaaaaaaaaaaa/b.rs"),
        "{t:?}"
    );
    // Only the wrapped second row changes (its first cell held the last `a`).
    let _ = emu.feed("\x1b[1A\r/c.rs\u{27E7}\x1b[K\r\n".as_bytes());
    let t = targets(&mut emu);
    assert!(
        matches!(&t[..], [LinkTarget::Path { text, .. }] if text == "/w/aaaaaaaaaaaaaaaa/c.rs"),
        "{t:?}"
    );
}

#[test]
fn a_line_that_only_moved_keeps_its_marks_at_its_new_rows_without_a_new_read() {
    // A full scrollback: each new line moves every row's absolute index up by one.
    let mut emu = Emulator::new(60, 5);
    let mut s = String::new();
    for i in 0..10_050 {
        s.push_str(&format!("{i} https://m.example/{i}\r\n"));
    }
    let _ = emu.feed(s.as_bytes());
    let _ = emu.link_marks(None, 1);
    let scanned = emu.lines_scanned();
    let _ = emu.feed(b"plain words\r\n");
    let marks = emu.link_marks(None, 1);
    assert!(
        emu.lines_scanned() <= scanned + 1,
        "only the new line is read: {} -> {}",
        scanned,
        emu.lines_scanned()
    );
    let top = emu.viewport_top();
    for m in &marks {
        let row = m.pieces[0].row - top;
        let LinkTarget::Web(u) = &m.target else {
            panic!("{m:?}")
        };
        // The mark sits on the row that shows its address, as an uncached read puts it.
        let live = emu.link_live_at_view(row, m.pieces[0].col).expect("live");
        assert_eq!(&live, m, "{u}");
    }
    assert_eq!(marks.len(), 3, "{marks:?}");
}
