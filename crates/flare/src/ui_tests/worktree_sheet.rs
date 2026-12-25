//! The worktree sheet (Git worktree tabs), headless: the Dialog look at every scale with the longest folder, what turns
//! the button off, and what the keys and the pointer reach. A removal starts on Cancel, and only a press on its button,
//! or Tab and then Enter, says yes.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::platform::{Key, WindowEvent};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::ui_harness::{Frame, Harness, SCALES};
use crate::{AppWindow, SetOption, WorktreeLook, WorktreeSheetPreview};

const MAIN: &str = "refs/remotes/origin/main";
const HERE: &str = "refs/heads/feat/search";

fn bases() -> ModelRc<SetOption> {
    let one = |id: &str, name: &str| SetOption {
        id: id.into(),
        name: name.into(),
        ..SetOption::default()
    };
    ModelRc::new(VecModel::from(vec![
        one(MAIN, "origin/main"),
        one(HERE, "feat/search"),
    ]))
}

/// A folder about as long as Windows allows, with no space to break at.
fn long_path() -> String {
    format!(
        "C:/Work/{}/.claude/worktrees/work-1",
        "deep-folder/".repeat(18)
    )
}

/// The new worktree tab with git's answer in.
fn new_tab() -> WorktreeLook {
    WorktreeLook {
        title: "New worktree tab".into(),
        branch: "work-1".into(),
        bases: bases(),
        base: MAIN.into(),
        path: "C:/Work/app/.claude/worktrees/work-1".into(),
        can_go: true,
        primary: "Create".into(),
        ..WorktreeLook::default()
    }
}

/// The question before a removal.
fn removal() -> WorktreeLook {
    WorktreeLook {
        removing: true,
        title: "Remove this worktree?".into(),
        body: "The folder is deleted from disk. The branch work-1 stays.\nIgnored files go too: target and .env"
            .into(),
        path: "C:/Work/app/.claude/worktrees/work-1".into(),
        can_go: true,
        primary: "Remove".into(),
        ..WorktreeLook::default()
    }
}

/// A look put in the sheet, with the changes it starts and the rows it makes done.
fn put(h: &Harness<WorktreeSheetPreview>, look: WorktreeLook) {
    h.comp.set_look(look);
    h.advance(0);
    h.render();
    h.advance(0);
}

fn opened(s: f32, css: (u32, u32), look: WorktreeLook) -> Harness<WorktreeSheetPreview> {
    let h = Harness::new(s, css.0, css.1, || {
        WorktreeSheetPreview::new().expect("the preview builds")
    });
    h.activate();
    h.comp.set_open(true);
    put(&h, look);
    h
}

fn sheet(look: WorktreeLook) -> Harness<WorktreeSheetPreview> {
    opened(1.0, (900, 600), look)
}

fn key<C: ComponentHandle>(h: &Harness<C>, k: Key) {
    h.key_text(&char::from(k).to_string());
    h.advance(0);
}

/// A press in the middle of the Create or Remove button.
fn press_go(h: &Harness<WorktreeSheetPreview>) {
    let c = &h.comp;
    h.click(c.get_go_x() + c.get_go_w() / 2.0, c.get_go_y() + 15.0);
    h.advance(0);
}

fn rgba(c: slint::Color) -> [u8; 4] {
    [c.red(), c.green(), c.blue(), 255]
}

/// The box is in the window at every scale and in a narrow window, whatever the folder's length; its buttons are in the
/// box; and the button wears the accent, or the danger red for a removal.
#[test]
fn the_sheet_fits_the_window_at_every_scale_with_the_longest_folder() {
    for s in SCALES {
        for css in [(900, 600), (420, 600)] {
            for removing in [false, true] {
                let what = format!("{s}, {css:?}, removing {removing}");
                let short = if removing { removal() } else { new_tab() };
                let h = opened(s, css, short.clone());
                let c = &h.comp;
                let short_h = c.get_box_h();
                put(
                    &h,
                    WorktreeLook {
                        path: long_path().into(),
                        ..short
                    },
                );
                let (x, y, w, bh) = (c.get_box_x(), c.get_box_y(), c.get_box_w(), c.get_box_h());
                let want = (css.0 as f32 - 48.0).min(380.0);
                assert!((w - want).abs() < 0.5, "{what}: the box is {w} wide");
                assert!(
                    x >= 0.0 && y >= 0.0 && x + w <= css.0 as f32 && y + bh <= css.1 as f32,
                    "{what}: the box is in the window ({x} {y} {w} {bh})"
                );
                assert!(
                    bh > short_h + 24.0,
                    "{what}: the folder wraps over more lines ({bh} over {short_h})"
                );
                let (gx, gy, gw) = (c.get_go_x(), c.get_go_y(), c.get_go_w());
                let cx = c.get_cancel_x();
                assert!(
                    cx > x && gx > cx && gx + gw <= x + w - 19.0 && gy + 30.0 <= y + bh - 19.0,
                    "{what}: the buttons are in the box"
                );
                let f = h.render();
                let theme = c.global::<crate::Theme>();
                let fill = if removing {
                    theme.get_danger_fill()
                } else {
                    theme.get_accent()
                };
                let p = f.px(h.phys(gx + 7.0), h.phys(gy + 15.0));
                assert!(Frame::near(p, rgba(fill), 3), "{what}: {p:?}");
            }
        }
    }
}

/// While git is read and while it works the button is off, whatever `can-go` says. Cancel is not.
#[test]
fn the_button_is_off_while_git_is_read_or_works() {
    for removing in [false, true] {
        for (loading, busy, can_go) in [
            (true, false, true),
            (false, true, true),
            (false, false, false),
        ] {
            let what = format!("removing {removing}, loading {loading}, busy {busy}");
            let base = if removing { removal() } else { new_tab() };
            let h = sheet(WorktreeLook {
                loading,
                busy,
                can_go,
                ..base.clone()
            });
            press_go(&h);
            // Tab never stops on it either, so no Enter reaches it.
            for _ in 0..5 {
                key(&h, Key::Tab);
                assert_ne!(h.comp.get_focused_part(), 3, "{what}");
            }
            assert_eq!(h.comp.get_gos(), 0, "{what}");
            let c = &h.comp;
            h.click(c.get_cancel_x() + 10.0, c.get_cancel_y() + 15.0);
            assert_eq!(c.get_cancels(), 1, "{what}: Cancel answers");
            put(&h, base);
            press_go(&h);
            assert_eq!(
                h.comp.get_gos(),
                1,
                "{what}: and the button once it is over"
            );
        }
    }
}

/// The name has the keys with its text selected once git answered, also on the second open after typing.
#[test]
fn a_new_tab_starts_in_the_name_and_typing_replaces_it() {
    let waiting = || WorktreeLook {
        loading: true,
        branch: SharedString::new(),
        bases: ModelRc::default(),
        path: SharedString::new(),
        can_go: false,
        ..new_tab()
    };
    let h = sheet(waiting());
    h.key_text("zz");
    assert_eq!(h.comp.get_branch_typed().as_str(), "", "nothing to type in");
    put(&h, new_tab());
    assert_eq!(h.comp.get_focused_part(), 0);
    h.key_text("a b");
    assert_eq!(
        h.comp.get_branch_typed().as_str(),
        "a b",
        "typing replaces the name, and Space is a letter in it"
    );
    h.comp.set_open(false);
    h.advance(0);
    h.comp.set_open(true);
    put(&h, waiting());
    put(
        &h,
        WorktreeLook {
            branch: "work-2".into(),
            ..new_tab()
        },
    );
    key(&h, Key::RightArrow);
    h.key_text("x");
    assert_eq!(
        h.comp.get_branch_typed().as_str(),
        "work-2x",
        "the second name is in the field, not what was typed in the first"
    );
}

/// Git's answer comes while a question is drawn over the sheet: what is typed for the question stays out of the sheet,
/// which gets the keys once the question is gone.
#[test]
fn a_sheet_under_a_question_takes_no_keys_until_it_is_answered() {
    for busy in [false, true] {
        let h = Harness::new(1.0, 900, 600, || {
            WorktreeSheetPreview::new().expect("the preview builds")
        });
        h.activate();
        h.comp.set_covered(true);
        h.comp.set_open(true);
        put(
            &h,
            WorktreeLook {
                loading: !busy,
                busy,
                ..new_tab()
            },
        );
        put(&h, new_tab());
        assert_eq!(h.comp.get_focused_part(), -1);
        h.key_text("zz");
        key(&h, Key::Return);
        assert_eq!(h.comp.get_branch_typed().as_str(), "");
        assert_eq!((h.comp.get_gos(), h.comp.get_cancels()), (0, 0));
        h.comp.set_covered(false);
        h.advance(0);
        assert_eq!(h.comp.get_focused_part(), 0);
        h.key_text("a");
        assert_eq!(h.comp.get_branch_typed().as_str(), "a");
    }
}

/// Enter creates from the name; Escape, Cancel and a press outside cancel; nothing behind the sheet is reached.
#[test]
fn enter_creates_and_escape_or_a_press_outside_cancels() {
    for s in [1.0, 2.25] {
        let h = opened(s, (900, 600), new_tab());
        key(&h, Key::Return);
        assert_eq!(h.comp.get_gos(), 1, "{s}: Enter creates");
        key(&h, Key::Escape);
        assert_eq!(h.comp.get_cancels(), 1, "{s}: Escape");
        h.click(10.0, 10.0);
        assert_eq!(h.comp.get_cancels(), 2, "{s}: a press outside");
        h.click(h.comp.get_box_x() + 6.0, h.comp.get_box_y() + 6.0);
        assert_eq!(h.comp.get_cancels(), 2, "{s}: a press in the box");
        assert_eq!(h.comp.get_gos(), 1, "{s}");
        assert_eq!(h.comp.get_behind_clicks(), 0, "{s}");
        put(
            &h,
            WorktreeLook {
                can_go: false,
                ..new_tab()
            },
        );
        key(&h, Key::Return);
        assert_eq!(h.comp.get_gos(), 1, "{s}: Enter waits for a good name");
        // Escape answers while git works too: the sheet hides.
        put(
            &h,
            WorktreeLook {
                busy: true,
                ..new_tab()
            },
        );
        key(&h, Key::Escape);
        assert_eq!(h.comp.get_cancels(), 3, "{s}: Escape while git works");
    }
}

/// The Enter that opened the sheet, still held, answers nothing.
#[test]
fn a_held_enter_neither_creates_nor_cancels() {
    for (look, once) in [(new_tab(), (1, 0)), (removal(), (0, 1))] {
        let removing = look.removing;
        let h = sheet(look);
        let held = |c: char| {
            h.comp
                .window()
                .dispatch_event(WindowEvent::KeyPressRepeated { text: c.into() });
            h.advance(0);
        };
        held(Key::Return.into());
        held(Key::Space.into());
        assert_eq!((h.comp.get_gos(), h.comp.get_cancels()), (0, 0));
        // A held letter does reach the sheet, and so does the same Enter pressed anew.
        if !removing {
            held('a');
            let typed = h.comp.get_branch_typed();
            assert!(typed.ends_with('a'), "{typed:?}");
        }
        key(&h, Key::Return);
        assert_eq!((h.comp.get_gos(), h.comp.get_cancels()), once);
    }
}

/// Tab goes field, base, Cancel, button and round, Backtab back; the arrows and Space pick the base, as a click does.
#[test]
fn tab_goes_round_the_sheet_and_the_base_can_be_picked() {
    let h = sheet(new_tab());
    let part = || h.comp.get_focused_part();
    for want in [1, 2, 3, 0] {
        key(&h, Key::Tab);
        assert_eq!(part(), want);
    }
    for want in [3, 2, 1] {
        key(&h, Key::Backtab);
        assert_eq!(part(), want);
    }
    key(&h, Key::RightArrow);
    assert_eq!(h.comp.get_base_picked().as_str(), HERE);
    key(&h, Key::LeftArrow);
    assert_eq!(h.comp.get_base_picked().as_str(), MAIN);
    key(&h, Key::Space);
    assert_eq!(h.comp.get_base_picked().as_str(), HERE, "the other one");
    assert_eq!((h.comp.get_gos(), h.comp.get_cancels()), (0, 0));
    let c = &h.comp;
    let y = c.get_base_y() + 16.0;
    h.click(c.get_base_x() + 14.0, y);
    assert_eq!(c.get_base_picked().as_str(), MAIN, "a click on the first");
    h.click(c.get_base_x() + c.get_base_w() - 14.0, y);
    assert_eq!(c.get_base_picked().as_str(), HERE, "and on the second");
    // While git works the base stays as it is.
    put(
        &h,
        WorktreeLook {
            busy: true,
            ..new_tab()
        },
    );
    h.click(c.get_base_x() + 14.0, y);
    assert_eq!(c.get_base_picked().as_str(), HERE);
}

/// A removal starts on Cancel: Enter there cancels, Space never confirms, a press on the button or Tab and Enter does.
/// After every wait for git it is back on Cancel.
#[test]
fn a_removal_is_confirmed_by_a_press_or_by_tab_and_enter_only() {
    let h = sheet(WorktreeLook {
        loading: true,
        ..removal()
    });
    let c = &h.comp;
    assert_eq!(c.get_focused_part(), 2, "on Cancel while it is checked");
    put(&h, removal());
    assert_eq!(c.get_focused_part(), 2, "and at the question");
    key(&h, Key::Return);
    assert_eq!((c.get_gos(), c.get_cancels()), (0, 1), "Enter cancels");
    key(&h, Key::Space);
    assert_eq!((c.get_gos(), c.get_cancels()), (0, 2), "Space cancels");
    key(&h, Key::Tab);
    assert_eq!(c.get_focused_part(), 3);
    key(&h, Key::Space);
    assert_eq!((c.get_gos(), c.get_cancels()), (0, 3), "also on the button");
    key(&h, Key::Return);
    assert_eq!((c.get_gos(), c.get_cancels()), (1, 3), "Tab and Enter");
    put(
        &h,
        WorktreeLook {
            busy: true,
            ..removal()
        },
    );
    key(&h, Key::Return);
    assert_eq!(c.get_gos(), 1, "once");
    put(&h, removal());
    assert_eq!(c.get_focused_part(), 2, "back on Cancel");
    press_go(&h);
    assert_eq!((c.get_gos(), c.get_cancels()), (2, 3), "a press");
}

/// The error line is a red dot and its words under the rest, and the buttons move down for it. A folder that is no
/// repository leaves nothing to type in, and Enter there closes the sheet.
#[test]
fn the_error_line_shows_and_pushes_the_buttons_down() {
    for s in SCALES {
        for look in [new_tab(), removal()] {
            let h = opened(s, (900, 600), look.clone());
            let c = &h.comp;
            let reds = |h: &Harness<WorktreeSheetPreview>| {
                let red = rgba(h.comp.global::<crate::Theme>().get_danger_fill());
                let (x, y) = (h.comp.get_box_x(), h.comp.get_box_y());
                // Left of the words and above the buttons.
                h.render().count_where(
                    h.phys(x + 19.0),
                    h.phys(y),
                    h.phys(x + 29.0),
                    h.phys(h.comp.get_go_y() - 4.0),
                    |p| Frame::near(p, red, 3),
                )
            };
            let (before, gap) = (c.get_box_h(), c.get_go_y() - c.get_box_y());
            assert_eq!(reds(&h), 0, "{s}: no error yet");
            put(
                &h,
                WorktreeLook {
                    error: "A branch with this name exists.".into(),
                    ..look
                },
            );
            assert!(c.get_box_h() > before + 16.0, "{s}: the box grows");
            assert!(
                c.get_go_y() - c.get_box_y() > gap + 16.0,
                "{s}: further down"
            );
            assert!(reds(&h) > 20, "{s}: the red dot");
        }
    }
    let h = sheet(WorktreeLook {
        title: "New worktree tab".into(),
        primary: "Create".into(),
        error: "This folder is not in a git repository.".into(),
        ..WorktreeLook::default()
    });
    h.key_text("abc");
    assert_eq!(h.comp.get_branch_typed().as_str(), "");
    assert_eq!(h.comp.get_focused_part(), 2);
    key(&h, Key::Return);
    assert_eq!((h.comp.get_gos(), h.comp.get_cancels()), (0, 1));
}

/// In the window: the sheet counts as chrome with the keys, its answers reach the glue's callbacks, and the keys asked
/// back for the terminal stay with it while it is open.
#[test]
fn the_window_gives_the_sheet_the_keys_until_it_closes() {
    let h = Harness::new(1.0, 900, 600, || {
        AppWindow::new().expect("the window builds")
    });
    let count = || Rc::new(Cell::new(0));
    let (gos, cancels) = (count(), count());
    let n = Rc::clone(&gos);
    h.comp.on_wtree_go(move || n.set(n.get() + 1));
    let n = Rc::clone(&cancels);
    h.comp.on_wtree_cancel(move || n.set(n.get() + 1));
    let typed = Rc::new(RefCell::new(String::new()));
    let t = Rc::clone(&typed);
    h.comp
        .on_wtree_branch(move |s| *t.borrow_mut() = s.to_string());
    assert!(!h.comp.get_chrome_has_focus());
    h.comp.set_wtree_look(new_tab());
    h.comp.set_wtree_open(true);
    h.advance(0);
    assert!(h.comp.get_chrome_has_focus());
    h.key_text("fix");
    h.comp.invoke_focus_terminal();
    h.key_text("-2");
    assert_eq!(typed.borrow().as_str(), "fix-2");
    key(&h, Key::Return);
    key(&h, Key::Escape);
    assert_eq!((gos.get(), cancels.get()), (1, 1));
    h.comp.set_wtree_open(false);
    h.advance(0);
    h.comp.invoke_focus_terminal();
    key(&h, Key::Escape);
    assert_eq!(cancels.get(), 1, "a closed sheet hears nothing");
    assert!(!h.comp.get_chrome_has_focus());
}
