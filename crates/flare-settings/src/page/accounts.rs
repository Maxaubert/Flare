//! The Accounts page (rules 1533 to 1541; approved mockup `docs/mockups/2026-12-13-settings-accounts.html`, the one
//! table): every AI's accounts in one table (avatar, Account with a read-only "In use" tag, AI, Plan, Status, ⋯), then
//! "Add account", then for agy one dim line. The page never picks the account in use: only the quick view switches
//! (Max, 2026-12-13).
//!
//! This is data only. The app's `accounts_page` reads the accounts, checks their status on a worker while the page
//! shows, and hands the page what it found in an [`AccountsInfo`].

use super::{BlockModel, Control, PageEnv, PageModel, RowModel, plain_row, section};
use crate::rows::row;

/// The add row's id (its AI menu answers to it too).
pub const ADD_ROW: &str = "accounts-add";
/// An account row's id is this prefix, its AI, ':' and its id (its ⋯ menu and its buttons answer to it).
pub const ACCOUNT_PREFIX: &str = "account:";
/// The ⋯ menu's choices, in its order (words only, no icons).
pub const CHANGE_AVATAR: &str = "avatar";
pub const DEFAULT_AVATAR: &str = "default-avatar";
pub const SIGN_IN: &str = "sign-in";
pub const OPEN_FOLDER: &str = "folder";
pub const REMOVE: &str = "remove";
/// The row's own buttons, as `row-button` names them: the status's "Sign in" or "Sign in again", the avatar, and the
/// inline question's two buttons.
pub const SIGN_IN_BUTTON: &str = "sign-in";
pub const AVATAR_BUTTON: &str = "avatar";
pub const CANCEL_BUTTON: &str = "cancel";
pub const REMOVE_BUTTON: &str = "remove";
/// The dim line under the table: agy has no Add account yet.
pub const AGY_NOTE: &str = "agy keeps one login on this PC for now.";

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
}

impl Status {
    /// The word the row draws by.
    pub fn word(&self) -> &'static str {
        match self {
            Status::Unknown => "unknown",
            Status::Checking => "checking",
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
    /// The user's own home: no Remove.
    pub default: bool,
}

impl AccountRow {
    pub fn row_id(&self) -> String {
        format!("{ACCOUNT_PREFIX}{}:{}", self.ai, self.id)
    }

    /// What the Account column shows.
    pub fn shown_email(&self) -> &str {
        if self.email.is_empty() {
            "New account"
        } else {
            &self.email
        }
    }

    /// The ⋯ menu's choices for this row: the avatar's two, Sign in again, Open its folder, then Remove (an extra
    /// account only). agy keeps its login in Windows, not a folder: no Open its folder.
    /// The status's button ("Sign in again", "Sign in"); none for agy, whose sign-in Flare never starts (rule 1533).
    pub fn sign_in_button(&self) -> &'static str {
        if self.ai == "agy" {
            ""
        } else {
            self.status.button()
        }
    }

    pub fn menu(&self) -> Vec<&'static str> {
        let mut out = vec![CHANGE_AVATAR, DEFAULT_AVATAR];
        // agy keeps one login on this PC (rule 1533): Flare never starts its sign-in, so neither choice is offered.
        if self.ai != "agy" {
            out.push(SIGN_IN);
            out.push(OPEN_FOLDER);
        }
        if !self.default {
            out.push(REMOVE);
        }
        out
    }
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
        };
        with_env_accounts(info, |env| {
            let page = build(env);
            assert_eq!(page.id, "accounts");
            assert_eq!(page.sections.len(), 1);
            assert_eq!(page.sections[0].title, "Accounts");
            assert_eq!(
                kinds(&page),
                ["head", "account", "account", "account", "add", "note"]
            );
            let BlockModel::Row(r) = &page.sections[0].blocks[4] else {
                panic!("the add row");
            };
            assert_eq!(r.label, "Add account");
            assert_eq!(r.icon, "plus");
            assert!(r.sub.is_empty() && r.tap);
        });
        with_env_accounts(AccountsInfo::default(), |env| {
            assert_eq!(kinds(&build(env)), ["add"]);
        });
    }

    /// Rule 1538: the default account has no Remove; agy has no folder; the menu has no way to pick the account in use.
    #[test]
    fn the_menu_follows_the_account() {
        assert_eq!(
            sample("claude", "3fa9c2d1", false).menu(),
            [CHANGE_AVATAR, DEFAULT_AVATAR, SIGN_IN, OPEN_FOLDER, REMOVE]
        );
        assert_eq!(
            sample("codex", "default", true).menu(),
            [CHANGE_AVATAR, DEFAULT_AVATAR, SIGN_IN, OPEN_FOLDER]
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
}
