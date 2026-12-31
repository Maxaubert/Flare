//! The Accounts page (rules 1533 to 1541; approved mockup `docs/mockups/2026-12-13-settings-accounts.html`, the one
//! table): every AI's accounts in one table (avatar, Account with a read-only "In use" tag, AI, Plan, Weekly limit,
//! Status, ⋯; the limit: `docs/mockups/2026-12-29-account-week-left.html`, Settings A), then "Add account", then for agy one dim line. The page never picks the account in use: only the quick view switches
//! (Max, 2026-12-13).
//!
//! This is data only. The app's `accounts_page` reads the accounts, checks their status on a worker while the page
//! shows, and hands the page what it found in an [`AccountsInfo`].

use super::{BlockModel, Control, PageEnv, PageModel, RowModel, plain_row, section, switch_row};
use crate::rows::row;

/// The add row's id (its AI menu answers to it too).
pub const ADD_ROW: &str = "accounts-add";
/// Switching by itself at the limit (rule 1666): the one switch under the table.
pub const AUTO_ROW: &str = "accounts-auto-switch";
/// An account row's id is this prefix, its AI, ':' and its id (its ⋯ menu and its buttons answer to it).
pub const ACCOUNT_PREFIX: &str = "account:";
/// The row of an AI with no account left: this, then its AI.
pub const EMPTY_PREFIX: &str = "account-none:";
/// The ⋯ menu's choices, in its order (words only, no icons).
pub const CHANGE_AVATAR: &str = "avatar";
pub const DEFAULT_AVATAR: &str = "default-avatar";
pub const SIGN_IN: &str = "sign-in";
pub const OPEN_FOLDER: &str = "folder";
/// Only while the row says its login changed (rule 1606): the new login is the right one.
pub const KEEP_LOGIN: &str = "keep-login";
pub const REMOVE: &str = "remove";
/// The row's own buttons, as `row-button` names them: the status's "Sign in" or "Sign in again", the avatar, and the
/// inline question's two buttons.
pub const SIGN_IN_BUTTON: &str = "sign-in";
pub const AVATAR_BUTTON: &str = "avatar";
pub const CANCEL_BUTTON: &str = "cancel";
pub const REMOVE_BUTTON: &str = "remove";
/// This computer as the page names it (rule 1925): "this Mac" on macOS, "this PC" elsewhere.
pub const THIS_COMPUTER: &str = if cfg!(target_os = "macos") {
    "this Mac"
} else {
    "this PC"
};
/// The dim line under the table: agy has no Add account yet.
pub const AGY_NOTE: &str = if cfg!(target_os = "macos") {
    "agy keeps one login on this Mac for now."
} else {
    "agy keeps one login on this PC for now."
};
/// Why "Switch account at the limit" is greyed (rule 1926): it moves Claude only with the live switch, which runs on
/// Windows alone so far.
pub const AUTO_OFF_SUB: &str = "Not on this Mac yet: Claude's live account switch is Windows only.";

/// What an account's status is now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Status {
    /// Not checked yet: nothing is drawn.
    #[default]
    Unknown,
    Checking,
    /// Signed in; `checked` says when ("Checked 1 min ago").
    SignedIn,
    Expired,
    SignedOut,
    /// Its sign-out runs (rule 1600): the account goes once it is done.
    SigningOut,
}

impl Status {
    /// The word the row draws by.
    pub fn word(&self) -> &'static str {
        match self {
            Status::Unknown => "unknown",
            Status::Checking | Status::SigningOut => "checking",
            Status::SignedIn => "in",
            Status::Expired => "expired",
            Status::SignedOut => "out",
        }
    }

    /// The words shown.
    pub fn text(&self) -> &'static str {
        match self {
            Status::Unknown => "",
            Status::Checking => "Checking\u{2026}",
            Status::SignedIn => "Signed in",
            Status::Expired => "Login expired",
            Status::SignedOut => "Signed out",
            Status::SigningOut => "Signing out\u{2026}",
        }
    }

    /// The button beside it: "Sign in again" for an expired login, "Sign in" when signed out, none otherwise.
    pub fn button(&self) -> &'static str {
        match self {
            Status::Expired => "Sign in again",
            Status::SignedOut => "Sign in",
            _ => "",
        }
    }
}

/// "Checked N min ago" for a check `ago_s` seconds back ("Checked just now" under a minute).
pub fn checked_text(ago_s: i64) -> String {
    let min = ago_s.max(0) / 60;
    match min {
        0 => "Checked just now".to_string(),
        n if n < 60 => format!("Checked {n} min ago"),
        n => format!("Checked {} h ago", n / 60),
    }
}

/// How much of an account's weekly limit is used, as the Weekly limit column and the quick view's account menu draw it.
/// The app's `account_week` makes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WeekUsed {
    /// The percent used; `None`: no number.
    pub used: Option<u8>,
    /// 0 plain, 1 warn, 2 danger.
    pub tone: i32,
    /// Not a fresh reading: drawn dim, whatever its tone.
    pub dim: bool,
    /// The bar and the ring are drawn (an empty track without a number); else only the words.
    pub meter: bool,
    /// The menu's words: "26%", or why there is no number.
    pub short: String,
    /// The page's words: "26% used", or why there is no number.
    pub text: String,
    /// The page's second line: "Resets Sat 14:00".
    pub sub: String,
}

/// No reading yet: the empty track and the dash.
impl Default for WeekUsed {
    fn default() -> Self {
        WeekUsed {
            used: None,
            tone: 0,
            dim: true,
            meter: true,
            short: "\u{2013}".to_string(),
            text: "\u{2013}".to_string(),
            sub: "Asking".to_string(),
        }
    }
}

impl WeekUsed {
    /// What a screen reader says of it.
    pub fn spoken(&self) -> String {
        match self.used {
            Some(n) if self.dim => format!("{n}% of the weekly limit used, old reading"),
            Some(n) => format!("{n}% of the weekly limit used"),
            None if self.meter => "Weekly limit not known yet".to_string(),
            None => self.text.clone(),
        }
    }

    /// What a screen reader says of the page's cell: the second line too.
    pub fn spoken_row(&self) -> String {
        let waiting = self.used.is_none() && self.meter;
        if waiting || self.sub.is_empty() {
            self.spoken()
        } else {
            format!("{}. {}", self.spoken(), self.sub)
        }
    }
}

/// The name of an account whose email is not known.
pub const NEW_ACCOUNT: &str = "New account";

/// One account's row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountRow {
    /// `claude`, `codex` or `agy`.
    pub ai: &'static str,
    pub id: String,
    /// The email, or "" before the first read (the row then says "New account").
    pub email: String,
    /// The default avatar's letter.
    pub initial: String,
    /// The account's own picture (an absolute path), when it has one.
    pub avatar: Option<String>,
    pub plan: String,
    pub in_use: bool,
    pub status: Status,
    /// "Checked N min ago" under Signed in; "" otherwise.
    pub checked: String,
    /// The inline "Remove <email>?" is open.
    pub confirm: bool,
    /// The user's own home: Remove signs this computer out of it (rule 1600); agy's has no Remove.
    pub default: bool,
    /// Its login changed, or is another row's (rule 1606).
    pub notice: Option<crate::accounts::Notice>,
    /// Why its sign-out failed (rule 1600); "" for none.
    pub failed: String,
    /// No account of this AI is left (rule 1601): the row says so and offers Add account, and nothing else.
    pub empty: bool,
    /// How much of its weekly limit is used.
    pub week: WeekUsed,
}

/// The line of an account whose login changed or is another row's (rule 1606).
pub fn notice_text(n: &crate::accounts::Notice) -> String {
    use crate::accounts::Notice;
    match n {
        Notice::Changed { was, same: false } => {
            format!(
                "Another login took this account's place. It was {}.",
                was.as_str()
            )
        }
        Notice::Changed { was, same: true } => format!(
            "The same login as another row took this account's place. It was {}.",
            was.as_str()
        ),
        Notice::Same => {
            "The same login as another row. Sign in with another one, or remove it.".to_string()
        }
    }
}

impl AccountRow {
    /// The row of an AI with no account left (rule 1601).
    pub fn none_left(ai: &'static str) -> AccountRow {
        AccountRow {
            ai,
            id: String::new(),
            email: String::new(),
            initial: String::new(),
            avatar: None,
            plan: String::new(),
            in_use: false,
            status: Status::Unknown,
            checked: String::new(),
            confirm: false,
            default: false,
            notice: None,
            failed: String::new(),
            empty: true,
            week: WeekUsed::default(),
        }
    }

    pub fn row_id(&self) -> String {
        if self.empty {
            return format!("{EMPTY_PREFIX}{}", self.ai);
        }
        format!("{ACCOUNT_PREFIX}{}:{}", self.ai, self.id)
    }

    /// The line under the row: why its sign-out failed, else what is odd about its login; "" for none.
    pub fn note(&self) -> String {
        if !self.failed.is_empty() {
            return self.failed.clone();
        }
        self.notice.as_ref().map(notice_text).unwrap_or_default()
    }

    /// The inline question (rules 1538 and 1600).
    pub fn question(&self) -> String {
        let who = self.shown_email();
        if self.default {
            format!(
                "Remove {who}? This signs {THIS_COMPUTER} out of it, also outside Flare. Open sessions on it stop \
                 until you sign in again. Your chats and settings stay."
            )
        } else {
            format!("Remove {who}? Its login in Flare is deleted.")
        }
    }

    /// The question's red button.
    pub fn remove_button(&self) -> &'static str {
        if self.default {
            "Remove and sign out"
        } else {
            "Remove"
        }
    }

    /// What the Account column shows.
    pub fn shown_email(&self) -> &str {
        if self.empty {
            "No account"
        } else if self.email.is_empty() {
            NEW_ACCOUNT
        } else {
            &self.email
        }
    }

    /// The status's button ("Sign in again", "Sign in"); "Sign in again" too when its login changed or is another
    /// row's (rule 1606), and "Add account" when none is left. None for agy, whose sign-in Flare never starts (rule
    /// 1533).
    pub fn sign_in_button(&self) -> &'static str {
        if self.empty {
            "Add account"
        } else if self.ai == "agy" || self.status == Status::SigningOut {
            ""
        } else if self.status.button().is_empty() && self.notice.is_some() {
            "Sign in again"
        } else {
            self.status.button()
        }
    }

    /// The ⋯ menu's choices for this row: the avatar's two, Sign in again, Keep this login (when it changed), Open its
    /// folder, then Remove. agy keeps its login with the system, not in a folder: no Open its folder, and no
    /// Remove.
    pub fn menu(&self) -> Vec<&'static str> {
        let mut out = vec![CHANGE_AVATAR, DEFAULT_AVATAR];
        // agy keeps one login on this computer (rule 1533): Flare never starts its sign-in, so neither choice is offered.
        let keep = matches!(self.notice, Some(crate::accounts::Notice::Changed { .. }));
        if self.ai != "agy" {
            out.push(SIGN_IN);
        }
        // For agy too: it is the only way to end its notice (rule 1606).
        if keep {
            out.push(KEEP_LOGIN);
        }
        if self.ai != "agy" {
            out.push(OPEN_FOLDER);
            out.push(REMOVE);
        }
        out
    }
}

/// The AI whose "No account" row this is.
pub fn parse_empty_row(row_id: &str) -> Option<&str> {
    row_id
        .strip_prefix(EMPTY_PREFIX)
        .filter(|ai| crate::accounts::multi(ai))
}

/// The (ai, id) an account row's id names.
pub fn parse_row_id(row_id: &str) -> Option<(&str, &str)> {
    let rest = row_id.strip_prefix(ACCOUNT_PREFIX)?;
    let (ai, id) = rest.split_once(':')?;
    (crate::accounts::AIS.contains(&ai) && crate::accounts::valid_id(id)).then_some((ai, id))
}

/// The words of a ⋯ choice.
pub fn choice_label(choice: &str) -> &'static str {
    match choice {
        CHANGE_AVATAR => "Change avatar\u{2026}",
        DEFAULT_AVATAR => "Use the default avatar",
        SIGN_IN => "Sign in again",
        KEEP_LOGIN => "Keep this login",
        OPEN_FOLDER => "Open its folder",
        REMOVE => "Remove account",
        _ => "",
    }
}

/// What the page shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountsInfo {
    pub rows: Vec<AccountRow>,
    /// agy is found here: its one-login note shows under the table.
    pub agy_note: bool,
    /// "Switch account at the limit" can do nothing here (rule 1926: no live switch on this system): the row is greyed
    /// with [`AUTO_OFF_SUB`].
    pub auto_off: bool,
}

fn add_row() -> RowModel {
    let def = row(ADD_ROW).expect("accounts-add is a row");
    RowModel {
        sub: String::new(),
        tap: true,
        ..plain_row(def, Control::None)
    }
}

pub fn build(env: &PageEnv<'_>) -> PageModel {
    let empty = AccountsInfo::default();
    let info = env.accounts.unwrap_or(&empty);
    let mut blocks = Vec::new();
    if !info.rows.is_empty() {
        blocks.push(BlockModel::AccountHead);
        blocks.extend(info.rows.iter().cloned().map(BlockModel::Account));
    }
    blocks.push(BlockModel::Row(add_row()));
    let auto = row(AUTO_ROW).expect("accounts-auto-switch is a row");
    let mut auto = switch_row(auto, crate::agent_prefs::auto_switch_on(env.prefs));
    if info.auto_off {
        AUTO_OFF_SUB.clone_into(&mut auto.sub);
        auto.off = true;
        auto.tap = false;
    }
    blocks.push(BlockModel::Row(auto));
    if info.agy_note {
        blocks.push(BlockModel::Note(AGY_NOTE.to_string()));
    }
    PageModel {
        id: "accounts",
        label: "Accounts",
        sections: vec![section("accounts", blocks)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::test_env::with_env_accounts;

    pub(crate) fn sample(ai: &'static str, id: &str, in_use: bool) -> AccountRow {
        AccountRow {
            ai,
            id: id.into(),
            email: "name@example.com".into(),
            initial: "N".into(),
            avatar: None,
            plan: "Pro".into(),
            in_use,
            status: Status::SignedIn,
            checked: checked_text(60),
            confirm: false,
            default: id == "default",
            notice: None,
            failed: String::new(),
            empty: false,
            week: WeekUsed::default(),
        }
    }

    fn kinds(page: &PageModel) -> Vec<&'static str> {
        page.sections[0]
            .blocks
            .iter()
            .map(|b| match b {
                BlockModel::AccountHead => "head",
                BlockModel::Account(_) => "account",
                BlockModel::Row(r) if r.id == ADD_ROW => "add",
                BlockModel::Row(r) if r.id == AUTO_ROW => "auto",
                BlockModel::Note(_) => "note",
                _ => "other",
            })
            .collect()
    }

    #[test]
    fn the_table_then_the_add_row_then_agys_note() {
        let info = AccountsInfo {
            rows: vec![
                sample("claude", "default", true),
                sample("claude", "3fa9c2d1", false),
                sample("agy", "default", true),
            ],
            agy_note: true,
            auto_off: false,
        };
        with_env_accounts(info, |env| {
            let page = build(env);
            assert_eq!(page.id, "accounts");
            assert_eq!(page.sections.len(), 1);
            assert_eq!(page.sections[0].title, "Accounts");
            assert_eq!(
                kinds(&page),
                [
                    "head", "account", "account", "account", "add", "auto", "note"
                ]
            );
            let BlockModel::Row(r) = &page.sections[0].blocks[4] else {
                panic!("the add row");
            };
            assert_eq!(r.label, "Add account");
            assert_eq!(r.icon, "plus");
            assert!(r.sub.is_empty() && r.tap);
        });
        with_env_accounts(AccountsInfo::default(), |env| {
            assert_eq!(kinds(&build(env)), ["add", "auto"]);
        });
    }

    /// Rule 1600: the default account has Remove too; agy has none and no folder; the menu has no way to pick the account in use.
    #[test]
    fn the_menu_follows_the_account() {
        assert_eq!(
            sample("claude", "3fa9c2d1", false).menu(),
            [CHANGE_AVATAR, DEFAULT_AVATAR, SIGN_IN, OPEN_FOLDER, REMOVE]
        );
        assert_eq!(
            sample("codex", "default", true).menu(),
            [CHANGE_AVATAR, DEFAULT_AVATAR, SIGN_IN, OPEN_FOLDER, REMOVE]
        );
        assert_eq!(
            sample("agy", "default", true).menu(),
            [CHANGE_AVATAR, DEFAULT_AVATAR]
        );
        let mut agy = sample("agy", "default", true);
        agy.status = Status::SignedOut;
        assert_eq!(
            agy.sign_in_button(),
            "",
            "agy: Flare never starts its sign-in"
        );
        let mut claude = sample("claude", "default", true);
        claude.status = Status::SignedOut;
        assert_eq!(claude.sign_in_button(), "Sign in");
        let words: Vec<&str> = [CHANGE_AVATAR, DEFAULT_AVATAR, SIGN_IN, OPEN_FOLDER, REMOVE]
            .iter()
            .map(|c| choice_label(c))
            .collect();
        assert_eq!(
            words,
            [
                "Change avatar\u{2026}",
                "Use the default avatar",
                "Sign in again",
                "Open its folder",
                "Remove account"
            ]
        );
    }

    /// Rule 1600: the default account's question says what its Remove does; an extra one's is as it was.
    #[test]
    fn the_default_accounts_question_says_it_signs_this_pc_out() {
        let d = sample("claude", "default", true);
        let q = d.question();
        for words in [
            "Remove name@example.com?",
            &format!("signs {THIS_COMPUTER} out of it, also outside Flare"),
            "Open sessions on it stop until you sign in again",
            "chats and settings stay",
        ] {
            assert!(q.contains(words), "{words}: {q}");
        }
        assert_eq!(d.remove_button(), "Remove and sign out");
        let x = sample("codex", "3fa9c2d1", true);
        assert_eq!(
            x.question(),
            "Remove name@example.com? Its login in Flare is deleted."
        );
        assert_eq!(x.remove_button(), "Remove");
    }

    /// Rule 1601: an AI with no account left has one row, with Add account and nothing else to press.
    #[test]
    fn no_account_left_offers_add_account() {
        let r = AccountRow::none_left("codex");
        assert_eq!(
            (r.shown_email(), r.sign_in_button()),
            ("No account", "Add account")
        );
        assert_eq!(r.row_id(), "account-none:codex");
        assert_eq!(parse_empty_row(&r.row_id()), Some("codex"));
        assert_eq!(parse_row_id(&r.row_id()), None);
        assert_eq!(
            parse_empty_row("account-none:agy"),
            None,
            "agy keeps its own"
        );
    }

    /// Rule 1606: a changed login and a repeated one say so on the row, with a way out.
    #[test]
    fn a_login_notice_has_words_and_a_way_out() {
        use crate::accounts::{Email, Notice};
        let was = Email::new("old@example.com").unwrap();
        let mut r = sample("claude", "default", true);
        for same in [false, true] {
            r.notice = Some(Notice::Changed {
                was: was.clone(),
                same,
            });
            assert!(r.note().contains("It was old@example.com."), "{}", r.note());
            assert_eq!(r.sign_in_button(), "Sign in again");
            assert!(r.menu().contains(&KEEP_LOGIN));
        }
        // agy's login changed outside Flare: Flare never starts its sign-in, and the notice still has a way to end.
        let mut agy = sample("agy", "default", true);
        agy.notice = r.notice.clone();
        assert_eq!(agy.sign_in_button(), "");
        assert_eq!(agy.menu(), [CHANGE_AVATAR, DEFAULT_AVATAR, KEEP_LOGIN]);
        r.notice = Some(Notice::Same);
        assert!(r.note().starts_with("The same login as another row."));
        assert_eq!(r.sign_in_button(), "Sign in again");
        assert!(!r.menu().contains(&KEEP_LOGIN));
        r.notice = None;
        r.failed = "Claude was not signed out.".into();
        assert_eq!(r.note(), r.failed);
        assert_eq!(
            r.sign_in_button(),
            "",
            "a failed sign-out is no login notice"
        );
        assert_eq!(choice_label(KEEP_LOGIN), "Keep this login");
    }

    #[test]
    fn row_ids_round_trip_and_junk_names_nothing() {
        let r = sample("claude", "3fa9c2d1", false);
        assert_eq!(r.row_id(), "account:claude:3fa9c2d1");
        assert_eq!(parse_row_id(&r.row_id()), Some(("claude", "3fa9c2d1")));
        for bad in [
            "account:x:default",
            "account:claude:../x",
            "account:claude",
            "claude:default",
        ] {
            assert_eq!(parse_row_id(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_weekly_limit_is_spoken_in_words() {
        let mut w = WeekUsed::default();
        assert_eq!(w.spoken(), "Weekly limit not known yet");
        (w.used, w.dim) = (Some(26), false);
        assert_eq!(w.spoken(), "26% of the weekly limit used");
        w.dim = true;
        assert_eq!(w.spoken(), "26% of the weekly limit used, old reading");
        (w.used, w.meter, w.text) = (None, false, "Sign in to see it".into());
        assert_eq!(w.spoken(), "Sign in to see it");
    }

    /// The page's second line is heard too, also under words: what to do, or when it resets.
    #[test]
    fn the_second_line_of_the_weekly_limit_is_spoken_too() {
        let mut w = WeekUsed::default();
        assert_eq!(w.spoken_row(), "Weekly limit not known yet");
        (w.used, w.dim, w.sub) = (Some(26), false, "Resets Sat 14:00".into());
        assert_eq!(
            w.spoken_row(),
            "26% of the weekly limit used. Resets Sat 14:00"
        );
        (w.used, w.meter, w.text) = (None, false, "Usage is off".into());
        w.sub = "Turn it on in Agents".into();
        assert_eq!(w.spoken_row(), "Usage is off. Turn it on in Agents");
    }

    #[test]
    fn the_status_words_and_buttons() {
        assert_eq!(Status::SignedIn.text(), "Signed in");
        assert_eq!(Status::Expired.button(), "Sign in again");
        assert_eq!(Status::SignedOut.button(), "Sign in");
        assert_eq!(Status::Checking.button(), "");
        assert_eq!(checked_text(20), "Checked just now");
        assert_eq!(checked_text(61), "Checked 1 min ago");
        assert_eq!(checked_text(7300), "Checked 2 h ago");
        let mut n = sample("codex", "00c0ffee", false);
        n.email.clear();
        assert_eq!(n.shown_email(), "New account");
    }

    /// Rule 1926: with no live switch here, "Switch account at the limit" is greyed with its reason and cannot be
    /// flipped; with one it is as it was.
    #[test]
    fn the_auto_switch_row_is_greyed_without_a_live_switch() {
        let auto_of = |info: AccountsInfo| {
            with_env_accounts(info, |env| {
                build(env).sections[0]
                    .blocks
                    .iter()
                    .find_map(|b| match b {
                        BlockModel::Row(r) if r.id == AUTO_ROW => Some(r.clone()),
                        _ => None,
                    })
                    .expect("the auto row")
            })
        };
        let on = auto_of(AccountsInfo::default());
        assert!(!on.off && on.tap);
        assert_eq!(
            on.sub,
            "Switches Claude at its limit. Stopped tabs continue."
        );
        let off = auto_of(AccountsInfo {
            auto_off: true,
            ..AccountsInfo::default()
        });
        assert!(off.off && !off.tap);
        assert_eq!(off.sub, AUTO_OFF_SUB);
    }

    /// Rule 1925: a Mac is "this Mac", never "this PC".
    #[cfg(target_os = "macos")]
    #[test]
    fn a_mac_is_this_mac() {
        let q = sample("claude", "default", true).question();
        assert!(q.contains("signs this Mac out of it"), "{q}");
        for t in [q.as_str(), AGY_NOTE, AUTO_OFF_SUB] {
            assert!(!t.contains("PC"), "{t}");
        }
    }
}
