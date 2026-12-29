//! The "Reconnecting" chip through the real window controller: when it comes, when it goes, and the tabs that never
//! have it.

use flare_term::remote_pty::{LinkState, RemoteLive};

use super::*;

/// A remote tab in front and the state of its link, which a real link's worker would set.
fn remote_tab(f: &Fx) -> (String, RemoteLive) {
    let made = f.remote.made().len();
    let id = f.ctl.borrow_mut().open_remote("mac", "/work/p", None, true);
    f.pump_until("the remote tab", |f| f.remote.made().len() == made + 1);
    let live = f
        .ctl
        .borrow()
        .model()
        .remote_live(&id)
        .expect("remote")
        .clone();
    (id, live)
}

/// The link's word, and the wake its worker gives with it.
fn link(f: &Fx, live: &RemoteLive, s: LinkState) {
    live.set_link(s);
    f.ctl.borrow_mut().host_wake();
}

fn shown(f: &Fx) -> bool {
    f.h.comp.get_reconnecting()
}

/// Steps of 100 ms.
fn wait(f: &Fx, ms: u64) {
    for _ in 0..ms / 100 {
        f.step(100);
    }
}

#[test]
fn the_chip_shows_a_second_after_the_link_broke_and_goes_at_once() {
    let f = Fx::new();
    let (_, live) = remote_tab(&f);
    link(&f, &live, LinkState::Live);
    wait(&f, 3000);
    assert!(!shown(&f), "a live link");
    link(&f, &live, LinkState::Down);
    wait(&f, 900);
    assert!(!shown(&f), "not before a second");
    // The next try is the same outage.
    link(&f, &live, LinkState::Connecting);
    wait(&f, 100);
    assert!(shown(&f), "a second after it broke");
    link(&f, &live, LinkState::Down);
    assert!(shown(&f));
    link(&f, &live, LinkState::Live);
    assert!(!shown(&f), "at once, with the link's own wake");

    // A short break shows nothing, and the next one counts from its own start, also when the window saw only its end.
    link(&f, &live, LinkState::Down);
    wait(&f, 900);
    live.set_link(LinkState::Live);
    link(&f, &live, LinkState::Down);
    wait(&f, 900);
    assert!(!shown(&f));
    wait(&f, 100);
    assert!(shown(&f));
}

#[test]
fn a_first_connect_an_ended_session_and_a_silent_machine_have_no_chip() {
    let f = Fx::new();
    let (_, live) = remote_tab(&f);
    for s in [
        LinkState::Connecting,
        LinkState::Down,
        LinkState::Connecting,
    ] {
        link(&f, &live, s);
        wait(&f, 2000);
        assert!(!shown(&f), "it never connected yet: {s:?}");
    }
    link(&f, &live, LinkState::Live);
    link(&f, &live, LinkState::Down);
    wait(&f, 1500);
    assert!(shown(&f));

    // The machine does not respond: its red line says so, and the chip goes.
    live.set_silent(true);
    f.ctl.borrow_mut().host_wake();
    assert!(!shown(&f), "one sign");
    wait(&f, 3000);
    assert!(!shown(&f));
    // It answers and the tab is not attached yet: the second counts anew.
    live.set_silent(false);
    f.ctl.borrow_mut().host_wake();
    assert!(!shown(&f));
    wait(&f, 1000);
    assert!(shown(&f));

    link(&f, &live, LinkState::Ended);
    assert!(!shown(&f), "the session ended");
    wait(&f, 3000);
    assert!(!shown(&f));
}

#[test]
fn the_chip_follows_the_tab_in_front() {
    let f = Fx::new();
    f.tabs(&["C:\\a"]);
    let (_, one) = remote_tab(&f);
    let (_, two) = remote_tab(&f);
    link(&f, &one, LinkState::Live);
    link(&f, &two, LinkState::Live);
    // The second is in front; the first breaks behind it.
    link(&f, &one, LinkState::Down);
    wait(&f, 2000);
    assert!(!shown(&f), "the front tab's link is live");
    f.visit(1);
    assert!(shown(&f), "at once: its link has been gone for long");
    f.visit(0);
    assert!(!shown(&f), "a local tab");
    f.visit(2);
    assert!(!shown(&f));
    f.visit(1);
    link(&f, &one, LinkState::Live);
    assert!(!shown(&f));
}

#[test]
fn the_ring_runs_on_the_mark_clock_and_costs_nothing_without_the_chip() {
    let f = Fx::new();
    let (_, live) = remote_tab(&f);
    let runs = |f: &Fx| f.ctl.borrow().mark_clock_running();
    link(&f, &live, LinkState::Live);
    wait(&f, 3000);
    assert!(!runs(&f), "a live link moves nothing");
    link(&f, &live, LinkState::Down);
    wait(&f, 500);
    assert!(!runs(&f), "nor does the wait");
    wait(&f, 500);
    assert!(shown(&f) && runs(&f));
    let was = f.motion().1;
    wait(&f, 300);
    assert_ne!(f.motion().1, was, "it turns");
    wait(&f, 2000);
    assert!(
        !f.ctl.borrow().timer_running(),
        "the wait's timer is done, the clock alone runs"
    );

    f.ctl.borrow_mut().on_minimised(true);
    assert!(!runs(&f), "no frames behind a minimised window");
    f.ctl.borrow_mut().on_minimised(false);
    assert!(runs(&f));

    f.ctl.borrow_mut().set_animations_source(Rc::new(|| false));
    assert!(shown(&f) && !runs(&f) && f.motion().0, "it stands still");
    f.ctl.borrow_mut().set_animations_source(Rc::new(|| true));
    assert!(runs(&f));

    link(&f, &live, LinkState::Live);
    assert!(!runs(&f), "the clock stops with the chip");
}

/// Draws the chip alone and beside the Preview chip into the folder `CHIP_PICTURES` names, to look at.
#[test]
#[ignore = "draws pictures for a person"]
fn write_pictures() {
    let dir = std::path::PathBuf::from(std::env::var_os("CHIP_PICTURES").expect("a folder"));
    for scale in [1.0, 2.0] {
        let f = Fx::with(
            Opts {
                scale,
                ..Opts::default()
            },
            |_| {},
        );
        let (_, live) = remote_tab(&f);
        link(&f, &live, LinkState::Live);
        link(&f, &live, LinkState::Down);
        wait(&f, 1300);
        // The terminal's own ground in place of the tests' red grid.
        f.h.comp.set_grid_image(slint::Image::default());
        for (name, preview) in [("alone", ""), ("preview", "localhost:5173")] {
            f.h.comp.set_preview_chip_label(preview.into());
            f.h.advance(0);
            let p = f.h.render();
            image::RgbaImage::from_raw(p.w, p.h, p.rgba)
                .expect("a whole frame")
                .save(dir.join(format!("chip-{name}-{scale}.png"))) // sync-ok: test code only, never the app
                .expect("the picture");
        }
    }
}
