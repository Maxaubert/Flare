//! The agent settings (Task 16): the attention marks (done, question, failed, rainbow), the
//! exact status from Claude Code, the taskbar badge and Keep agent sessions open.
//!
//! The attention marks, the rainbow and the exact status from Claude Code are always on: their
//! switches were removed at the owner's request (2026-12-04), so their getters read true whatever
//! is stored. Every other switch is on
//! unless its stored value is "0". The indicator word and the three colour
//! picks are M4's `look` store and are NOT here (decision D13). The rows in the settings window
//! are M7's.

use crate::kv::{PrefStore, Subscription, bool_pref_get, bool_pref_set, on_any_change};

const TASKBAR_BADGE: &str = "flare.window.taskbarBadge";
/// The agents' icon animations (rule 1818): off unless stored on.
const AGENT_MOVES: &str = "flare.window.agentMoves";
const AGENT_GUARD: &str = "flare.window.agentGuard";
const NOTIFY_ASK: &str = "flare.window.notifyAsk";
const DEVICE_SHUTDOWN: &str = "flare.device.shutdown_on_quit";
/// Switching the Claude account by itself at the limit (rule 1666): off unless stored on.
const AUTO_SWITCH: &str = "flare.accounts.autoSwitch";
/// The two automatic messages (owner, 2026-12-25): each off unless stored on.
const CONTINUE_LIMIT: &str = "flare.agents.continueAfterLimit";
const TELL_PR: &str = "flare.agents.tellPullRequest";
/// The Claude relay as the live switch's fallback (rule 1731): off unless stored on. Hidden: no Settings row, read once
/// at start.
const LIVE_RELAY: &str = "flare.accounts.liveRelay";

/// The look keys the marks follow, for one subscription: M4's indicator and three colours.
pub const AGENT_LOOK_KEYS: [&str; 4] = [
    "flare.term.agentIndicator",
    "flare.term.agentColor",
    "flare.term.agentDoneColor",
    "flare.term.agentQuestionColor",
];

/// A finished agent marks its tab: always on (the switch was removed, 2026-12-04).
pub fn agent_done_on(_s: &PrefStore) -> bool {
    true
}

/// An agent's question marks its tab: always on (the switch was removed, 2026-12-04).
pub fn agent_question_on(_s: &PrefStore) -> bool {
    true
}

/// A failed agent marks its tab: always on (the switch was removed, 2026-12-04).
pub fn agent_failed_on(_s: &PrefStore) -> bool {
    true
}

/// The finished mark is the flowing rainbow: always on (the switch was removed, 2026-12-04).
pub fn agent_rainbow(_s: &PrefStore) -> bool {
    true
}

/// "Exact status from Claude Code": every new shell is handed the plugin. Always on (the switch
/// was removed, 2026-12-04).
pub fn agent_hooks_on(_s: &PrefStore) -> bool {
    true
}

pub fn taskbar_badge_on(s: &PrefStore) -> bool {
    bool_pref_get(s, TASKBAR_BADGE, true)
}

pub fn set_taskbar_badge_on(s: &PrefStore, on: bool) {
    bool_pref_set(s, TASKBAR_BADGE, on);
}

/// "Agent animations" (issue #442): a working agent's tab icon moves. Default OFF, so the look stays as it was for whoever
/// did not have the Agent moves plugin on.
pub fn agent_moves_on(s: &PrefStore) -> bool {
    bool_pref_get(s, AGENT_MOVES, false)
}

pub fn set_agent_moves_on(s: &PrefStore, on: bool) {
    bool_pref_set(s, AGENT_MOVES, on);
}

/// Whether the animations were ever switched, here or by the move from the plugin: such a choice is never replaced.
pub fn agent_moves_chosen(s: &PrefStore) -> bool {
    s.get(AGENT_MOVES).is_some()
}

/// "Notify me when an agent asks" (Surfaces stage 7): a Windows notification when an agent in a tab out of
/// sight, or in a window without the keyboard, raises a question. Default OFF (owner, 2026-10-24: the toasts were
/// unwanted); only a stored "1" is on.
pub fn notify_ask_on(s: &PrefStore) -> bool {
    bool_pref_get(s, NOTIFY_ASK, false)
}

pub fn set_notify_ask_on(s: &PrefStore, on: bool) {
    bool_pref_set(s, NOTIFY_ASK, on);
}

/// "Shut down simulators on quit" (device panel PR 4b, rule 1319). Default on; a simulator
/// the person started is never shut down by Flare either way.
pub fn device_shutdown_on_quit(s: &PrefStore) -> bool {
    bool_pref_get(s, DEVICE_SHUTDOWN, true)
}

pub fn set_device_shutdown_on_quit(s: &PrefStore, on: bool) {
    bool_pref_set(s, DEVICE_SHUTDOWN, on);
}

/// Keep agent sessions open: with an agent in the front tab Ctrl+D never reaches it.
pub fn agent_guard(s: &PrefStore) -> bool {
    bool_pref_get(s, AGENT_GUARD, true)
}

pub fn set_agent_guard(s: &PrefStore, on: bool) {
    bool_pref_set(s, AGENT_GUARD, on);
}

/// Switch the Claude account by itself at the limit (rule 1666). Off by default.
pub fn auto_switch_on(s: &PrefStore) -> bool {
    bool_pref_get(s, AUTO_SWITCH, false)
}

pub fn set_auto_switch_on(s: &PrefStore, on: bool) {
    bool_pref_set(s, AUTO_SWITCH, on);
}

/// "Continue after a usage limit" (owner, 2026-12-25): Flare types a fixed line into a Claude that stopped on a usage
/// limit, after the reset. Off by default: only a stored "1" lets Flare type by itself.
pub fn limit_continue_on(s: &PrefStore) -> bool {
    bool_pref_get(s, CONTINUE_LIMIT, false)
}

pub fn set_limit_continue_on(s: &PrefStore, on: bool) {
    bool_pref_set(s, CONTINUE_LIMIT, on);
}

/// "Tell the agent about its pull request" (owner, 2026-12-25): Flare types a fixed line into the idle Claude of a tab
/// whose pull request got failed checks, a conflict or a review. Off by default, as above.
pub fn pr_tell_on(s: &PrefStore) -> bool {
    bool_pref_get(s, TELL_PR, false)
}

pub fn set_pr_tell_on(s: &PrefStore, on: bool) {
    bool_pref_set(s, TELL_PR, on);
}

/// Route new Claude tabs through the relay (rules 1660 to 1664) instead of the plain live file (rule 1730). Off by
/// default: the relay's `ANTHROPIC_BASE_URL` turns Remote Control off in every tab. A hidden fallback for a Claude Code
/// that stops reading a changed login file by itself; read once at start.
pub fn live_relay_on(s: &PrefStore) -> bool {
    bool_pref_get(s, LIVE_RELAY, false)
}

pub fn set_live_relay_on(s: &PrefStore, on: bool) {
    bool_pref_set(s, LIVE_RELAY, on);
}

/// Any of `AGENT_LOOK_KEYS` changed.
pub fn on_agent_look_change(s: &PrefStore, cb: impl Fn() + Send + Sync + 'static) -> Subscription {
    on_any_change(s, &AGENT_LOOK_KEYS, cb)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const ALL_KEYS: [&str; 2] = [TASKBAR_BADGE, AGENT_GUARD];

    #[test]
    fn the_switches_are_on_unless_stored_zero() {
        let s = PrefStore::memory();
        assert!(taskbar_badge_on(&s));
        assert!(agent_guard(&s));

        set_taskbar_badge_on(&s, false);
        assert_eq!(s.get(TASKBAR_BADGE).as_deref(), Some("0"));
        set_taskbar_badge_on(&s, true);
        assert_eq!(s.get(TASKBAR_BADGE).as_deref(), Some("1"));

        set_taskbar_badge_on(&s, false);
        set_agent_guard(&s, false);
        assert!(!taskbar_badge_on(&s));
        assert!(!agent_guard(&s));

        s.set(TASKBAR_BADGE, "x");
        assert!(taskbar_badge_on(&s), "a stored value other than 0 reads on");
    }

    #[test]
    fn the_exact_status_from_claude_code_is_always_on_whatever_is_stored() {
        let s = PrefStore::memory();
        assert!(agent_hooks_on(&s));
        s.set("flare.term.agentHooks", "0");
        assert!(agent_hooks_on(&s));
    }

    #[test]
    fn the_tab_marks_are_always_on_whatever_is_stored() {
        let s = PrefStore::memory();
        for key in [
            "flare.term.agentDoneOn",
            "flare.term.agentQuestionOn",
            "flare.term.agentFailedOn",
            "flare.term.agentRainbow",
        ] {
            s.set(key, "0");
        }
        assert!(agent_done_on(&s));
        assert!(agent_question_on(&s));
        assert!(agent_failed_on(&s));
        assert!(agent_rainbow(&s));
    }

    /// Rule 1731: the relay fallback is off unless stored on, and it has no Settings row.
    #[test]
    fn the_live_relay_is_off_until_stored_on() {
        let s = PrefStore::memory();
        assert!(!live_relay_on(&s), "off by default");
        set_live_relay_on(&s, true);
        assert!(live_relay_on(&s));
        assert_eq!(s.get(LIVE_RELAY).as_deref(), Some("1"));
        set_live_relay_on(&s, false);
        assert!(!live_relay_on(&s));
    }

    #[test]
    fn the_question_notification_is_off_until_a_stored_one() {
        let s = PrefStore::memory();
        assert!(!notify_ask_on(&s), "off by default");
        set_notify_ask_on(&s, true);
        assert!(notify_ask_on(&s));
        assert_eq!(s.get(NOTIFY_ASK).as_deref(), Some("1"));
        assert!(NOTIFY_ASK.starts_with("flare."));
        set_notify_ask_on(&s, false);
        assert!(!notify_ask_on(&s));
        s.set(NOTIFY_ASK, "junk");
        assert!(!notify_ask_on(&s), "an unknown value reads as the default");
    }

    /// Flare types by itself only after a clear yes: anything but a stored "1" is off, and each switch is its own.
    #[test]
    fn both_automatic_messages_are_off_until_a_stored_one() {
        type Get = fn(&PrefStore) -> bool;
        type Set = fn(&PrefStore, bool);
        let switches: [(&str, Get, Set); 2] = [
            (CONTINUE_LIMIT, limit_continue_on, set_limit_continue_on),
            (TELL_PR, pr_tell_on, set_pr_tell_on),
        ];
        for (i, (key, get, set)) in switches.into_iter().enumerate() {
            let other = switches[1 - i].1;
            let s = PrefStore::memory();
            assert!(!get(&s), "{key} is off by default");
            set(&s, true);
            assert!(get(&s), "{key}");
            assert_eq!(s.get(key).as_deref(), Some("1"));
            assert!(!other(&s), "{key} leaves the other switch off");
            set(&s, false);
            assert!(!get(&s), "{key}");
            s.set(key, "junk");
            assert!(!get(&s), "{key}: an unknown value reads as off");
        }
    }

    #[test]
    fn the_keys_are_flares_own() {
        let s = PrefStore::memory();
        let setters: [fn(&PrefStore, bool); 2] = [set_taskbar_badge_on, set_agent_guard];
        for (setter, key) in setters.iter().zip(ALL_KEYS) {
            setter(&s, false);
            let raw = s.get(key).expect("setter writes its key");
            assert_eq!(raw, "0");
            assert!(key.starts_with("flare."), "{key} is not a flare.* key");
        }
        for key in AGENT_LOOK_KEYS {
            assert!(key.starts_with("flare."), "{key} is not a flare.* key");
        }
    }

    #[test]
    fn a_change_of_any_look_key_calls_the_listener_once() {
        let s = PrefStore::memory();
        let calls = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&calls);
        let sub = on_agent_look_change(&s, move || {
            c.fetch_add(1, Ordering::SeqCst);
        });

        s.set("flare.term.agentIndicator", "minimal");
        s.set("flare.term.agentColor", "#e07a2f");
        s.set("flare.term.agentDoneColor", "#00ff00");
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        set_taskbar_badge_on(&s, false);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            3,
            "taskbarBadge is not a look key"
        );

        sub.cancel();
        s.set("flare.term.agentQuestionColor", "#0000ff");
        assert_eq!(
            calls.load(Ordering::SeqCst),
            3,
            "a cancelled listener stays quiet"
        );
    }

    #[test]
    fn the_indicator_and_colour_keys_have_no_second_writer() {
        let src = include_str!("agent_prefs.rs");
        let before_tests = src.split("#[cfg(test)]").next().unwrap_or(src);
        // The one allowed mention of the indicator key is its entry in AGENT_LOOK_KEYS.
        let without_list = before_tests
            .split("pub const AGENT_LOOK_KEYS")
            .next()
            .unwrap_or(before_tests)
            .to_string()
            + before_tests.split("];").nth(1).unwrap_or("");
        assert!(!without_list.contains("agentIndicator\""));
        assert!(!without_list.contains("fn set_agent_colour"));
        assert!(!without_list.contains("fn agent_indicator"));
    }
}
