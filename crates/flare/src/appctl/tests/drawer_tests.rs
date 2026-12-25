//! The second shell's drawer through the real controller.

use super::*;

fn one_tab() -> Fx {
    let f = fx_with(Opts {
        saved: vec![("C:\\a", None)],
        ..Opts::default()
    });
    f.start_restore_and_wait();
    f.pump_until("the restored shell", |f| !f.made_with("C:\\a").is_empty());
    f
}

#[test]
fn the_drawers_key_never_reaches_the_tabs_shell_and_plain_ctrl_j_does() {
    let f = one_tab();
    let main = Arc::clone(&f.made_with("C:\\a")[0]);
    f.drain_writes();
    let before = main.written();
    let j = KeyEvent::new("J", "KeyJ").ctrl().shift();
    assert_eq!(f.key(j.clone()), KeyOutcome::Consumed);
    assert_eq!(f.key(j.held()), KeyOutcome::Consumed);
    f.drain_writes();
    assert_eq!(main.written(), before);
    // A new line in agents and shells.
    assert_eq!(f.key(KeyEvent::new("j", "KeyJ").ctrl()), KeyOutcome::Pty);
}
