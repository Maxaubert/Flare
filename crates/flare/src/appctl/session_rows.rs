//! A past session as the history search and the folder window draw it.

use std::time::SystemTime;

use flare_convo::search::Part;
use flare_tabs::sidebar_rows::PathRules;
use flare_tabs::tabs::Os;
use slint::{Model, ModelRc, VecModel};

use super::AppCtl;
use crate::past_sessions::{Held, PastSession, Why};
use crate::{SessionPart, SessionSearchRow};

/// `AgentIcon`'s number for Claude, the agent whose sessions are read (`past_sessions::AGENT`).
const CLAUDE_ICON: i32 = 1;

fn pieces(parts: &[Part]) -> ModelRc<SessionPart> {
    let parts: Vec<SessionPart> = parts
        .iter()
        .map(|p| SessionPart {
            text: p.text.as_str().into(),
            hit: p.hit,
        })
        .collect();
    ModelRc::new(VecModel::from(parts))
}

/// A folder's own name, by the rules of the computer it is on.
pub(super) fn folder_name(folder: &str, rules: PathRules) -> &str {
    let seps: &[char] = match rules {
        PathRules::Windows => &['/', '\\'],
        PathRules::Posix => &['/'],
    };
    let whole = folder.trim_end_matches(seps);
    match whole.rsplit(seps).next() {
        Some(name) if !name.is_empty() => name,
        _ => folder,
    }
}

/// The word of a computer's system, as `MachineLogo` takes it.
pub(super) fn os_word(kind: Option<Os>) -> &'static str {
    match kind {
        Some(Os::Mac) => "mac",
        Some(Os::Pc) => "pc",
        None => "",
    }
}

/// This computer's name and the word of its system.
pub(super) const HERE: (&str, &str) = if cfg!(target_os = "macos") {
    ("This Mac", "mac")
} else if cfg!(windows) {
    ("This PC", "pc")
} else {
    ("This PC", "linux")
};

/// The row of a session. `place` are the words that name its folder there, `label` its computer's name and system.
pub(super) fn row_of(
    s: &PastSession,
    place: &str,
    label: Option<(&str, &str)>,
    now: SystemTime,
) -> SessionSearchRow {
    let name: String = s.title.iter().map(|p| p.text.as_str()).collect();
    let (computer, os) = label.unwrap_or_default();
    let mut row = SessionSearchRow {
        title: pieces(&s.title),
        name: name.into(),
        when: s.when(now).into(),
        line: pieces(&s.line),
        agent: "Claude".into(),
        kind: CLAUDE_ICON,
        folder: s.folder_shown.as_str().into(),
        place: place.into(),
        computer: computer.into(),
        os: os.into(),
        ..SessionSearchRow::default()
    };
    say_now(&mut row, s);
    row
}

/// Puts what runs now, and why the session cannot open, on its row. False when it says so already.
pub(super) fn say_now(row: &mut SessionSearchRow, s: &PastSession) -> bool {
    let why = s.why.as_ref().map(Why::words).unwrap_or_default();
    let new = (s.held == Held::Tab && s.why.is_none(), s.working, why);
    if (row.open, row.working, row.why.as_str()) == (new.0, new.1, new.2.as_str()) {
        return false;
    }
    (row.open, row.working, row.why) = (new.0, new.1, new.2.into());
    true
}

/// Row `at` of a list says what `s` says now.
pub(super) fn show_now(rows: &VecModel<SessionSearchRow>, at: usize, s: &PastSession) {
    if let Some(mut row) = rows.row_data(at)
        && say_now(&mut row, s)
    {
        rows.set_row_data(at, row);
    }
}

impl AppCtl {
    /// [`AppCtl::past_now`] on a row that is in a list already. True when it changed.
    pub(super) fn past_changed(&self, s: &mut PastSession) -> bool {
        let was = (s.held, s.working, s.why.clone());
        self.past_now(s);
        was != (s.held, s.working, s.why.clone())
    }

    /// The tabs changed: the open lists of past sessions say what runs now, and a tab that went is no "Open now".
    pub(super) fn past_rows_step(&mut self) {
        self.search_rows_step();
        self.rfolder_rows_step();
    }

    /// Whether the open one has every answer it waits for (`--scene`).
    pub(crate) fn past_settled(&self) -> bool {
        self.search_settled() && self.rfolder_settled()
    }

    /// Tab `tab` is in session `session` (`--scene`: no hook tells it there).
    pub(crate) fn scene_session(&mut self, tab: &str, session: &str) {
        self.hub.on_spawned(tab, "", Some(session));
    }

    /// Whether something of those windows moves: a ring turns or the lines that stand for an answer pulse.
    pub(super) fn past_rows_move(&self) -> bool {
        self.search_moves() || self.rfolder_moves()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_named_by_the_rules_of_its_computer() {
        let win = |f| folder_name(f, PathRules::Windows);
        assert_eq!(win("C:\\work\\Atlas"), "Atlas");
        assert_eq!(win("C:/work/Atlas/"), "Atlas");
        assert_eq!(win("C:\\"), "C:");
        let mac = |f| folder_name(f, PathRules::Posix);
        assert_eq!(mac("/work/a\\b"), "a\\b");
        assert_eq!(mac("/work/a/"), "a");
        assert_eq!(mac("/"), "/");
    }
}
