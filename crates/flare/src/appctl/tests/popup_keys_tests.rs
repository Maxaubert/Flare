//! Rule 1825: a popup drawn over a terminal has the keys while it is open. The quick view's popover, its account menu,
//! the CPU temperature helper's sheet and the Plugins dropdown (in `mods_tests/plugin_surfaces.rs`) take their keys in
//! Slint, but the window sent a key there only for the popups that `chrome-has-focus` named: Escape went to the shell
//! and cleared what was typed.
//!
//! The keys go through `window::handle_key` as winit reports them, and reach Slint only when the window lets them
//! through, with a live shell in front that writes down what it was sent.

use flare_settings::tab_layout::{TabLayout, set_tab_layout};

use super::claude_sessions_tests::with_accounts;
use super::key_release_tests::{key_path, letter, named, tap};
use super::*;
use crate::temp_helper::{Facts, Reach, TempMsg};
use crate::window::KeyPath;

const CWD: &str = "C:\\a";

/// A live shell in front of vertical tabs (the quick view's layout).
fn live_side() -> (Fx, KeyPath) {
    let f = fx_with_prefs(
        Opts {
            saved: vec![(CWD, None)],
            ..Opts::default()
        },
        |p| set_tab_layout(p, TabLayout::Vertical),
    );
    f.start_restore_and_wait();
    f.wait_made(CWD);
    f.ctl.borrow_mut().refresh();
    f.h.activate();
    f.h.advance(0);
    let kp = key_path(&f, f.ctl.borrow().front_handle());
    (f, kp)
}

/// The keys the shell of `cwd` was sent, without the emulator's own answers to a starting shell's questions.
pub(super) fn typed(f: &Fx, cwd: &str) -> String {
    f.drain_writes();
    let mut w = String::from_utf8_lossy(&f.made_with(cwd)[0].written()).into_owned();
    for reply in ["\x1b[1;1R", "\x1b[?1;2c"] {
        w = w.replace(reply, "");
    }
    w
}

/// Presses `keys`, then Escape, on an open popup: it closes, the shell of `cwd` was sent nothing, and the next letter
/// is the shell's again.
pub(super) fn holds_the_keys(
    f: &Fx,
    kp: &KeyPath,
    cwd: &str,
    keys: &[KeyEvent],
    open: impl Fn(&Fx) -> bool,
) {
    f.h.advance(0);
    assert!(open(f), "it is open");
    let before = typed(f, cwd);
    for k in keys {
        tap(f, kp, k.clone());
        assert!(open(f), "{} keeps it open", k.key);
        assert_eq!(typed(f, cwd), before, "{} is not the shell's", k.key);
    }
    tap(f, kp, named("Escape", true));
    assert_eq!(typed(f, cwd), before, "Escape is not the shell's");
    assert!(!open(f), "Escape closes it");
    tap(f, kp, letter("y", true, false, false));
    assert_eq!(
        typed(f, cwd),
        format!("{before}y"),
        "closed, the keys are the shell's again"
    );
}

/// A letter, the arrows and Tab: none of them is the shell's under a popup, and none takes the keys off it.
pub(super) fn keys() -> Vec<KeyEvent> {
    vec![
        letter("x", true, false, false),
        named("ArrowDown", true),
        named("Tab", true),
    ]
}

#[test]
fn the_quick_views_popover_has_the_keys_over_a_terminal() {
    let (f, kp) = live_side();
    tap(&f, &kp, letter("a", true, false, false));
    assert_eq!(typed(&f, CWD), "a", "a plain key is the shell's");
    f.ctl.borrow_mut().quick_clicked();
    f.h.advance(0);
    let c = &f.h.comp;
    let grid = (c.get_grid_left() + 5.0, c.get_grid_top() + 5.0);
    assert!(
        !kp.wheel_is_terminals_at(c, grid),
        "the wheel under it is not the terminal's"
    );
    holds_the_keys(&f, &kp, CWD, &keys(), |f| f.h.comp.get_quick_popover_open());
    assert!(kp.wheel_is_terminals_at(c, grid));
}

#[test]
fn the_quick_views_account_menu_has_the_keys_over_a_terminal() {
    let (f, kp) = live_side();
    with_accounts(&f);
    f.pump();
    f.h.advance(0);
    let c = &f.h.comp;
    assert!(c.get_quick_visible(), "the card shows");
    c.set_quick_account_x(c.get_quick_card_x());
    c.set_quick_account_top(c.get_quick_card_y());
    c.set_quick_account_w(c.get_quick_card_w());
    c.set_quick_account_open(true);
    holds_the_keys(&f, &kp, CWD, &keys(), |f| f.h.comp.get_quick_account_open());
}

/// A menu whose card is hidden is not drawn, so it takes no key.
#[test]
fn an_account_menu_whose_card_is_hidden_takes_no_key() {
    let (f, kp) = live_side();
    f.h.comp.set_quick_account_open(true);
    f.ctl.borrow_mut().toggle_sidebar();
    f.h.advance(0);
    assert!(!f.h.comp.get_quick_visible());
    tap(&f, &kp, letter("a", true, false, false));
    assert_eq!(typed(&f, CWD), "a");
}

#[test]
fn the_temperature_helpers_sheet_has_the_keys_over_a_terminal() {
    let (f, kp) = live_side();
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::TempHelper(TempMsg::Facts(Facts {
            supported: true,
            record: None,
            reach: Some(Reach::Absent),
            pawnio_current: true,
        })));
    // The popover's Install helper opens it.
    let ask = || {
        f.ctl.borrow_mut().quick_clicked();
        f.h.advance(0);
        f.ctl.borrow_mut().quick_offer_clicked();
        f.h.advance(0);
    };
    ask();
    holds_the_keys(&f, &kp, CWD, &keys(), |f| f.h.comp.get_temp_sheet_open());
    // Enter is its Install, never the shell's Enter.
    ask();
    assert!(f.h.comp.get_temp_sheet_open());
    tap(&f, &kp, named("Enter", true));
    assert!(!f.h.comp.get_temp_sheet_open());
    assert_eq!(typed(&f, CWD), "y");
}

/// A chord that opens a tab hands the keys to the terminal; with the popover still open they go back to the popover,
/// so no key is lost between the two.
#[test]
fn a_new_tab_under_the_open_popover_leaves_it_the_keys() {
    let (f, kp) = live_side();
    f.ctl.borrow_mut().quick_clicked();
    f.h.advance(0);
    tap(&f, &kp, ctrl("t", "KeyT"));
    f.pump_until("the new tab", |f| f.cwds().len() == 2);
    f.h.advance(0);
    assert!(f.h.comp.get_quick_popover_open());
    tap(&f, &kp, named("Escape", true));
    assert!(!f.h.comp.get_quick_popover_open(), "Escape closes it");
    assert_eq!(typed(&f, CWD), "");
}

/// Collapsing the sidebar closes the popover, and the popover's hold on the keys does not bring the sidebar back.
#[test]
fn collapsing_the_sidebar_under_the_popover_does_not_reveal_it_again() {
    let (f, kp) = live_side();
    f.ctl.borrow_mut().quick_clicked();
    f.h.advance(0);
    f.ctl.borrow_mut().toggle_sidebar();
    for _ in 0..20 {
        f.clock.set(f.clock.get() + 100);
        f.h.advance(100);
        f.ctl.borrow_mut().tick();
        f.pump();
        assert!(!f.h.comp.get_sidebar_revealed(), "it stays away");
    }
    assert!(!f.h.comp.get_quick_popover_open());
    tap(&f, &kp, letter("a", true, false, false));
    assert_eq!(typed(&f, CWD), "a");
}
