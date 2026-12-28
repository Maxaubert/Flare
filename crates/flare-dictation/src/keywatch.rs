//! Whether the keyboard hook that said `Ready` really hears the dictation key (issue 492, Windows).
//!
//! Windows takes a slow low-level hook out without a word, and another program's hook or the way a process reads its
//! own input can keep keys from it. `SetWindowsHookExW` answered long before, so "ready" said nothing about that.
//! Here the hook thread's 250 ms timer compares two views of the binding's own keys: what the hook was told, and what
//! Windows says is down (`GetAsyncKeyState`). A key Windows saw go down and the hook did not is a miss.
//!
//! `GetLastInputInfo` alone cannot say it: the mouse moves it too. It is only the gate that keeps a key state left
//! stuck (no input since the hook's last key) from reading as a miss.
//!
//! A miss puts the hook in again, at most `MAX_AGAIN` times until the key is heard. After that the hook is deaf: the
//! owner says so and the window reads the key itself. PRIVACY: only the binding's own keys are asked for, and a
//! `Miss` holds fixed words and numbers, never a key.

use crate::keyfeed::{HookEvent, Miss, MissKind};
use std::collections::{HashMap, HashSet};

/// How often a hook that missed the key is put in again before it is called deaf.
pub const MAX_AGAIN: u8 = 3;

/// Whose window is in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Front {
    /// None named: the lock screen, the UAC prompt, or a moment between two windows.
    Nobody,
    Own,
    Other,
}

/// Windows' side, a stand-in in the tests.
pub trait Sys {
    /// Milliseconds since the system started, wrapping (`GetTickCount`).
    fn now(&self) -> u32;
    /// When Windows last saw any input, on the same clock. The mouse counts.
    fn last_input(&self) -> Option<u32>;
    /// Whether the key is down now, and whether it went down since the last look.
    fn key(&self, vk: u16) -> (bool, bool);
    fn front(&self) -> Front;
    /// The window in front runs with more rights than this process, so Windows keeps its keys from the hook.
    fn front_higher(&self) -> bool;
    /// Takes the hook out and puts it in again. True when Windows had already removed it; None when the new one
    /// could not be put in.
    fn put_in_again(&mut self) -> Option<bool>;
}

/// What a look found.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Fine,
    /// Tell the owner.
    Say(HookEvent),
    /// Put the hook in again, then call `put_in` and tell the owner this miss.
    Again(Miss),
}

/// The hook's own account of what it heard. Lives beside the hook's state.
#[derive(Debug, Default)]
pub struct Watch {
    /// Keys heard since the hook was put in, and the count at the last look.
    seen: u32,
    seen_before: u32,
    /// When the last key was heard (or the hook was put in).
    last_key: u32,
    /// Binding keys heard going down since the last look, and between the two looks before it: Windows notes a key
    /// down only after the hook answered, so a look may come in between.
    heard: [HashSet<u16>; 2],
    /// The binding's keys at the last look: down or not. A key with no entry is only noted, never judged.
    was: HashMap<u16, bool>,
    looked: Option<u32>,
    /// The longest a look came late: the hook's thread did not get to run.
    late: u32,
    again: u8,
    deaf: bool,
    /// Deaf, and the key was heard after all.
    back: bool,
    higher_said: bool,
    /// The window in front at the last look had more rights.
    was_higher: bool,
}

impl Watch {
    pub fn new(now: u32) -> Self {
        Watch {
            last_key: now,
            ..Watch::default()
        }
    }

    /// The hook was called for a key. `bound`: one of the binding's.
    pub fn on_key(&mut self, vk: u16, down: bool, bound: bool, now: u32) {
        self.seen = self.seen.saturating_add(1);
        self.last_key = now;
        if bound && down {
            self.heard[0].insert(vk);
            self.again = 0;
            self.higher_said = false;
            self.back = self.deaf;
        }
    }

    /// The timer's look. `held`: the binding keys the hook holds down.
    pub fn look(
        &mut self,
        keys: &HashSet<u16>,
        held: &HashSet<u16>,
        every_ms: u32,
        sys: &dyn Sys,
    ) -> Verdict {
        let now = sys.now();
        if let Some(t) = self.looked.replace(now) {
            let late = now.wrapping_sub(t).saturating_sub(every_ms);
            self.late = self.late.max(late);
        }
        let mut missed = false;
        let mut is = HashMap::new();
        for vk in keys {
            let (down, tapped) = sys.key(*vk);
            let heard = held.contains(vk) || self.heard.iter().any(|h| h.contains(vk));
            if self.was.get(vk) == Some(&false) && (down || tapped) && !heard {
                missed = true;
            }
            is.insert(*vk, down);
        }
        self.was = is;
        self.heard[1] = std::mem::take(&mut self.heard[0]);
        let seen_before = std::mem::replace(&mut self.seen_before, self.seen);
        if self.deaf {
            // Heard again: said once the key is up, so this press is not read by the window and the hook both.
            if self.back && held.is_empty() {
                self.deaf = false;
                self.back = false;
                return Verdict::Say(HookEvent::Ready);
            }
            return Verdict::Fine;
        }
        let front = sys.front();
        if front == Front::Nobody {
            // Keys of the lock screen are not the hook's: start over when a window is back.
            self.was.clear();
            return Verdict::Fine;
        }
        let input_since = sys
            .last_input()
            .is_none_or(|t| t.wrapping_sub(self.last_key) as i32 > 0);
        let higher = front == Front::Other && sys.front_higher();
        // A key pressed in a window with more rights may show only once another window is in front: not a miss there.
        let from_higher = std::mem::replace(&mut self.was_higher, higher) && !higher;
        if !missed || !input_since || from_higher {
            return Verdict::Fine;
        }
        let mut miss = Miss {
            kind: if self.seen == 0 {
                MissKind::Silent
            } else if self.seen != seen_before {
                MissKind::Partial
            } else {
                MissKind::Quiet
            },
            own_front: front == Front::Own,
            seen: self.seen,
            quiet_ms: now.wrapping_sub(self.last_key),
            late_ms: self.late,
            removed: false,
            again: 0,
            deaf: false,
        };
        if higher {
            // Windows' own rule, and no new hook changes it.
            if std::mem::replace(&mut self.higher_said, true) {
                return Verdict::Fine;
            }
            miss.kind = MissKind::Higher;
            return Verdict::Say(HookEvent::Miss(miss));
        }
        if self.again >= MAX_AGAIN {
            self.deaf = true;
            miss.deaf = true;
            return Verdict::Say(HookEvent::Miss(miss));
        }
        self.again += 1;
        miss.again = self.again;
        Verdict::Again(miss)
    }

    /// The hook was put in again: it starts with nothing heard, and the press that showed the miss is not judged twice.
    pub fn put_in(&mut self, now: u32) {
        let again = self.again;
        *self = Watch::new(now);
        self.again = again;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const CTRL: u16 = 0xa2;
    const WIN: u16 = 0x5b;
    const EVERY: u32 = 250;

    struct Fake {
        now: u32,
        input: u32,
        down: HashSet<u16>,
        tapped: RefCell<HashSet<u16>>,
        front: Front,
        higher: bool,
    }

    impl Sys for Fake {
        fn now(&self) -> u32 {
            self.now
        }
        fn last_input(&self) -> Option<u32> {
            Some(self.input)
        }
        fn key(&self, vk: u16) -> (bool, bool) {
            (
                self.down.contains(&vk),
                self.tapped.borrow_mut().remove(&vk),
            )
        }
        fn front(&self) -> Front {
            self.front
        }
        fn front_higher(&self) -> bool {
            self.higher
        }
        fn put_in_again(&mut self) -> Option<bool> {
            unreachable!("the watch only decides")
        }
    }

    struct Bench {
        w: Watch,
        sys: Fake,
        keys: HashSet<u16>,
        held: HashSet<u16>,
    }

    impl Bench {
        /// A hook put in at `start`, looked at once with nothing down.
        fn new(start: u32) -> Self {
            let mut b = Bench {
                w: Watch::new(start),
                sys: Fake {
                    now: start,
                    input: start,
                    down: HashSet::new(),
                    tapped: RefCell::default(),
                    front: Front::Other,
                    higher: false,
                },
                keys: [CTRL, WIN].into(),
                held: HashSet::new(),
            };
            assert_eq!(b.look(), Verdict::Fine);
            b
        }

        fn look(&mut self) -> Verdict {
            self.sys.now = self.sys.now.wrapping_add(EVERY);
            self.w.look(&self.keys, &self.held, EVERY, &self.sys)
        }

        /// A tap between two looks that Windows sees and the hook does not.
        fn unheard_tap(&mut self) -> Verdict {
            self.sys.input = self.sys.now.wrapping_add(100);
            self.sys.tapped.borrow_mut().insert(CTRL);
            self.look()
        }

        /// The same tap, heard.
        fn heard_tap(&mut self) -> Verdict {
            let at = self.sys.now.wrapping_add(100);
            self.w.on_key(CTRL, true, true, at);
            self.w.on_key(CTRL, false, true, at);
            self.unheard_tap()
        }
    }

    fn again(v: &Verdict) -> &Miss {
        match v {
            Verdict::Again(m) => m,
            other => panic!("not put in again: {other:?}"),
        }
    }

    #[test]
    fn a_hook_that_never_heard_a_key_windows_saw_is_put_in_again() {
        let mut b = Bench::new(1000);
        b.sys.down.insert(CTRL);
        b.sys.input = b.sys.now + 10;
        let v = b.look();
        let m = again(&v);
        assert_eq!((m.kind, m.seen, m.again), (MissKind::Silent, 0, 1));
        assert!(!m.own_front && !m.deaf);
        // The press still held is not judged twice.
        b.w.put_in(b.sys.now);
        assert_eq!(b.look(), Verdict::Fine);
        assert_eq!(b.look(), Verdict::Fine);
    }

    #[test]
    fn the_mouse_alone_never_puts_the_hook_in_again() {
        let mut b = Bench::new(1000);
        for _ in 0..1000 {
            b.sys.input = b.sys.now + 200;
            assert_eq!(b.look(), Verdict::Fine);
        }
    }

    #[test]
    fn a_key_the_hook_heard_is_never_a_miss() {
        let mut b = Bench::new(1000);
        for _ in 0..20 {
            assert_eq!(b.heard_tap(), Verdict::Fine);
        }
        // Windows notes the key only after the look that came right behind the hook.
        b.w.on_key(CTRL, true, true, b.sys.now + 249);
        assert_eq!(b.look(), Verdict::Fine);
        b.sys.input = b.sys.now + 1;
        b.sys.tapped.borrow_mut().insert(CTRL);
        assert_eq!(b.look(), Verdict::Fine);
        // Held for long.
        b.held.insert(WIN);
        b.sys.down.insert(WIN);
        for _ in 0..5 {
            b.sys.input = b.sys.now + 1;
            assert_eq!(b.look(), Verdict::Fine);
        }
    }

    #[test]
    fn a_key_down_before_the_first_look_or_with_no_input_since_is_no_miss() {
        // Ctrl+Win still held from the capture in Settings when the hook starts.
        let mut b = Bench::new(1000);
        b.w = Watch::new(b.sys.now);
        b.sys.down = [CTRL, WIN].into();
        b.sys.input = b.sys.now + 1;
        assert_eq!(b.look(), Verdict::Fine);
        assert_eq!(b.look(), Verdict::Fine);
        // A key state left stuck: nothing was put in since the hook's last key.
        let mut b = Bench::new(1000);
        b.w.on_key(0x41, true, false, b.sys.now + 5);
        b.sys.input = b.sys.now + 5;
        b.sys.down.insert(CTRL);
        assert_eq!(b.look(), Verdict::Fine);
    }

    #[test]
    fn it_is_put_in_again_three_times_then_called_deaf_and_ready_once_it_hears() {
        let mut b = Bench::new(1000);
        for n in 1..=MAX_AGAIN {
            assert_eq!(again(&b.unheard_tap()).again, n);
            b.w.put_in(b.sys.now);
            assert_eq!(b.look(), Verdict::Fine);
        }
        let v = b.unheard_tap();
        assert!(
            matches!(&v, Verdict::Say(HookEvent::Miss(m)) if m.deaf && m.again == 0),
            "{v:?}"
        );
        for _ in 0..10 {
            assert_eq!(b.unheard_tap(), Verdict::Fine, "said once, tried no more");
        }
        // Heard after all: ready only when the key is up.
        b.w.on_key(CTRL, true, true, b.sys.now + 1);
        b.held.insert(CTRL);
        assert_eq!(b.look(), Verdict::Fine);
        b.held.clear();
        assert_eq!(b.look(), Verdict::Say(HookEvent::Ready));
        assert_eq!(b.look(), Verdict::Fine);
    }

    #[test]
    fn a_key_heard_gives_the_tries_back() {
        let mut b = Bench::new(1000);
        for _ in 0..10 {
            assert_eq!(again(&b.unheard_tap()).again, 1);
            b.w.put_in(b.sys.now);
            b.look();
            assert_eq!(b.heard_tap(), Verdict::Fine);
            b.look();
            b.look();
        }
    }

    #[test]
    fn the_kind_says_whether_it_went_quiet_or_hears_other_keys() {
        let mut b = Bench::new(1000);
        b.w.on_key(0x41, true, false, b.sys.now + 1);
        b.look();
        b.look();
        let v = b.unheard_tap();
        assert_eq!(
            (again(&v).kind, again(&v).seen),
            (MissKind::Quiet, 1),
            "worked, then nothing"
        );
        assert_eq!(again(&v).quiet_ms, 749);
        let mut b = Bench::new(1000);
        b.w.on_key(0x41, true, false, b.sys.now + 1);
        b.sys.front = Front::Own;
        let v = b.unheard_tap();
        assert_eq!(again(&v).kind, MissKind::Partial);
        assert!(again(&v).own_front);
    }

    #[test]
    fn a_window_with_more_rights_is_said_once_and_never_put_in_again() {
        let mut b = Bench::new(1000);
        b.sys.higher = true;
        let v = b.unheard_tap();
        assert!(
            matches!(&v, Verdict::Say(HookEvent::Miss(m)) if m.kind == MissKind::Higher && !m.deaf),
            "{v:?}"
        );
        for _ in 0..10 {
            assert_eq!(b.look(), Verdict::Fine);
            assert_eq!(b.unheard_tap(), Verdict::Fine);
        }
    }

    #[test]
    fn a_key_pressed_in_a_window_with_more_rights_is_no_miss_once_another_is_in_front() {
        let mut b = Bench::new(1000);
        for _ in 0..10 {
            b.sys.higher = true;
            assert_eq!(b.look(), Verdict::Fine);
            // Pressed there, seen by the look after the switch.
            b.sys.higher = false;
            assert_eq!(b.unheard_tap(), Verdict::Fine);
        }
        assert_eq!(again(&b.unheard_tap()).again, 1, "a press here still is");
    }

    #[test]
    fn keys_of_the_lock_screen_are_not_judged() {
        let mut b = Bench::new(1000);
        b.sys.front = Front::Nobody;
        assert_eq!(b.unheard_tap(), Verdict::Fine);
        // Back on the desktop, a leftover "went down" is only noted.
        b.sys.front = Front::Other;
        assert_eq!(b.unheard_tap(), Verdict::Fine);
        assert_eq!(again(&b.unheard_tap()).again, 1);
    }

    #[test]
    fn a_late_look_is_measured_and_the_clock_may_wrap() {
        let mut b = Bench::new(u32::MAX - 600);
        b.sys.now = b.sys.now.wrapping_add(1500);
        let v = b.unheard_tap();
        assert_eq!(again(&v).late_ms, 1500);
        assert_eq!(again(&v).kind, MissKind::Silent);
    }
}
