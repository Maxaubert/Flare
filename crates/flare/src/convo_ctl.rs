//! ConvoCtl: the Changes panel of the conversation (Surfaces stage 6).
//!
//! A tab whose open panel is Changes, and whose Claude session is known, gets one transcript tracker
//! (`flare_convo::track`): a worker that follows the session's file and hands back snapshots. Nothing runs for a tab
//! without such a panel (the panels cost nothing while closed): closing the panel, switching it to another kind, losing
//! the session or closing the tab drops the tracker, which stops its thread.
//!
//! The snapshots arrive as `UiMsg::Convo`; this controller keeps the newest per tab and writes the front tab's into
//! the window's `panel-convo-*` properties. The diff of the selected file is made on the worker (the tracker is told
//! which file), so the UI thread only makes the window's rows of it, cut to the panel's columns while "Wrap long lines"
//! is on.
//!
//! The panel's header picks a source per tab ([`Source`]): what Claude edited in this session (the tracker), or what git
//! says changed in the tab's folder. The git reads are `appctl/review_glue.rs`'s; their answers are kept here, apart from
//! the tracker's, and go when the panel closes. `convo.state` always answers from the transcript.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use flare_convo::track::{self, Snapshot, Tracker};
use flare_convo::view::{DiffRow, FileDiff, FileSummary, LINE_CHARS, RowKind};
use flare_surfaces::PanelKind;
use flare_surfaces::wrap::{MIN_COLS, wrap_line};
use serde_json::{Value, json};
use slint::{Model, ModelRc, SharedString, VecModel};

use crate::appctl::{Post, UiMsg};
use crate::git_review::{GitFile, GitList, GitSource, NO_CHANGES, Reason, shown_text};
use crate::review_notes::{
    NOTE_CHARS, Note, Notes, keep_selection, note_from, place_of, reach, same_hunk,
};
use crate::{AppWindow, ConvoDiffRow, ConvoFileRow, ConvoNoteRow};

/// The window's `panel-kind` of the Changes panel.
pub const KIND_CHANGES: i32 = 4;

/// The most characters of a diff line the viewport is made wide for.
const COLS_MAX: usize = LINE_CHARS;
/// A note starts at the left edge, before the two number columns: it has at least this many more columns than a line.
const NOTE_MORE: usize = 8;
/// The most changed files `convo.state` lists.
const STATE_FILES: usize = 20;

/// Where a tab's Changes panel reads from. The header's switch has them in this order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    /// Claude's own edits, from the transcript.
    #[default]
    Session,
    Uncommitted,
    Branch,
}

impl Source {
    const ALL: [Self; 3] = [Self::Session, Self::Uncommitted, Self::Branch];

    /// The segment's place in the switch.
    pub fn index(self) -> i32 {
        self as i32
    }

    pub fn of_index(i: i32) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.index() == i)
    }

    pub fn git(self) -> Option<GitSource> {
        match self {
            Self::Session => None,
            Self::Uncommitted => Some(GitSource::Uncommitted),
            Self::Branch => Some(GitSource::Branch),
        }
    }
}

/// What a git read brought.
#[derive(Default)]
pub struct GitAnswer {
    /// None: only the file was read.
    pub list: Option<Result<Arc<GitList>, Reason>>,
    /// The file that was picked when the read started, and its diff.
    pub file: Option<(String, FileDiff)>,
}

/// What a git read of a tab needs to know.
pub struct GitAsk {
    pub source: GitSource,
    pub generation: u64,
    pub picked: Option<String>,
    pub list: Option<Arc<GitList>>,
}

/// What a worker (or a click) tells the controller.
pub enum ConvoMsg {
    /// A tracker made a snapshot. `session` says which session it follows: one for a session since left is dropped.
    Snap {
        tab: String,
        session: String,
        snap: Arc<Snapshot>,
    },
    /// A path clicked in a diff, re-resolved on a worker (rule 13) and cleared to be shown (rule 14).
    OpenFile {
        tab: String,
        kind: PanelKind,
        abs: String,
        /// The file the diff showed when the person clicked; an answer for another pick (or a panel since changed) is
        /// stale and dropped.
        picked: Option<String>,
    },
    /// A git read ended. `generation` says which list it was for: one for a source since left is dropped.
    Git {
        tab: String,
        generation: u64,
        answer: GitAnswer,
    },
}

/// A `ConvoMsg` that can sit in a `UiMsg` (which is `Debug`): it prints its kind only, never a path.
pub struct ConvoMsgBox(pub ConvoMsg);

impl std::fmt::Debug for ConvoMsgBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.0 {
            ConvoMsg::Snap { .. } => "ConvoMsg::Snap",
            ConvoMsg::OpenFile { .. } => "ConvoMsg::OpenFile",
            ConvoMsg::Git { .. } => "ConvoMsg::Git",
        })
    }
}

/// A tab that wants a tracker: its panel is open, and this is what is known of its agent.
pub struct Want {
    pub tab: String,
    /// The tab's folder (where Claude Code files the session).
    pub folder: String,
    /// The Claude session the hooks named, if any.
    pub session: Option<String>,
}

struct Tracked {
    session: String,
    tracker: Tracker,
    snap: Option<Arc<Snapshot>>,
    /// Count up when that piece of the snapshot changed, so the window rebuilds only the model that is out of date.
    files_v: u64,
    diff_v: u64,
}

/// What the person did in a tab's panel; it lasts as long as the tracker.
#[derive(Default)]
struct TabView {
    selected: Option<String>,
    /// The selected rows of its diff: where the selection began, and where it ends now.
    sel: Option<(usize, usize)>,
    /// Counts up with each pick, so the window knows its rows are out of date.
    version: u64,
}

/// A tab's source and what git said for it. The source stays until the tab closes; the rest goes with the panel.
#[derive(Default)]
struct GitTab {
    source: Source,
    /// The tab's Changes panel is open: only then is an answer kept.
    open: bool,
    /// Counts up when what was asked no longer counts (another source, a closed panel).
    generation: u64,
    /// None: not read yet.
    list: Option<Result<Arc<GitList>, Reason>>,
    /// The picked file, as git names it.
    selected: Option<String>,
    diff: Option<(String, FileDiff)>,
    /// As the ones of `TabView` and `Tracked`.
    sel: Option<(usize, usize)>,
    version: u64,
    files_v: u64,
    diff_v: u64,
}

impl GitTab {
    fn listed(&self) -> Option<&Arc<GitList>> {
        self.list.as_ref()?.as_ref().ok()
    }

    fn has(&self, path: &str) -> bool {
        self.listed()
            .is_some_and(|l| l.files.iter().any(|f| f.path == path))
    }

    fn let_go(&mut self) {
        self.generation += 1;
        self.list = None;
        self.selected = None;
        self.diff = None;
        self.sel = None;
        self.version += 1;
        self.files_v += 1;
        self.diff_v += 1;
    }

    /// The words over an empty list, or while the picked file is read.
    fn note(&self) -> &'static str {
        match &self.list {
            None => "Reading the changes\u{2026}",
            Some(Err(why)) => why.words(),
            Some(Ok(l)) if l.files.is_empty() => NO_CHANGES,
            Some(Ok(_)) if self.selected.is_some() && self.diff.is_none() => {
                "Reading the file\u{2026}"
            }
            Some(Ok(_)) => "",
        }
    }
}

/// What the window was last given, so a refresh that changes nothing rebuilds nothing.
#[derive(PartialEq, Eq)]
struct Pushed {
    tab: String,
    kind: i32,
    source: Source,
    seq: u64,
    session: Option<String>,
    version: u64,
    files_v: u64,
    diff_v: u64,
}

pub struct ConvoCtl {
    post: Post,
    /// The Claude folder to read (tests); None: `CLAUDE_CONFIG_DIR`, else `<profile>\.claude`.
    claude_dir: Option<PathBuf>,
    tracked: HashMap<String, Tracked>,
    views: HashMap<String, TabView>,
    git: HashMap<String, GitTab>,
    /// The person's notes on the changes, in memory until they are sent, removed or the tab closes: a closed panel, a new
    /// session and another source keep them.
    notes: HashMap<String, Notes>,
    /// The note being written, per tab. It is kept as long as the notes are.
    drafts: HashMap<String, String>,
    /// Counts up when a tab's notes changed, and the ones the window has.
    notes_v: u64,
    notes_shown: Option<(String, u64)>,
    pushed: Option<Pushed>,
    /// The window's models hold rows of ours.
    populated: bool,
    /// "Wrap long lines in previews", and the columns the diff's rows in the window were cut to (0: not cut).
    wrap: bool,
    cols: usize,
}

impl ConvoCtl {
    pub fn new(post: Post) -> Self {
        Self {
            post,
            claude_dir: None,
            tracked: HashMap::new(),
            views: HashMap::new(),
            git: HashMap::new(),
            notes: HashMap::new(),
            drafts: HashMap::new(),
            notes_v: 0,
            notes_shown: None,
            pushed: None,
            populated: false,
            wrap: false,
            cols: 0,
        }
    }

    /// Points the reader at a Claude folder of its own (a test's temp folder).
    #[cfg(test)]
    pub fn set_claude_dir(&mut self, dir: Option<PathBuf>) {
        self.claude_dir = dir;
    }

    /// The Claude folder: the one set, else `CLAUDE_CONFIG_DIR` (a Claude Code setting every tab inherits), else
    /// `<profile>\.claude`.
    pub(crate) fn claude_dir(&self) -> Option<PathBuf> {
        if let Some(d) = &self.claude_dir {
            return Some(d.clone());
        }
        let home = flare_agent::resume::claude_home()?;
        let cfg = std::env::var("CLAUDE_CONFIG_DIR").ok();
        Some(flare_convo::claude_dir(cfg.as_deref(), &home))
    }

    /// Brings the trackers in line with the tabs that want one. True when a tracker started or stopped.
    pub fn sync(&mut self, wants: &[Want]) -> bool {
        let mut changed = false;
        // A tab whose panel is open keeps its tracker when Claude leaves (the session is then unknown): what
        // Claude changed is what the person most wants to read at that moment. A different session
        // replaces it below, and a tab whose panel closed loses it.
        let open: HashSet<&str> = wants.iter().map(|w| w.tab.as_str()).collect();
        let before = self.tracked.len();
        self.tracked.retain(|tab, _| open.contains(tab.as_str()));
        changed |= self.tracked.len() != before;
        // A tab without a panel loses what the person picked in it; one that only lacks a session keeps it.
        self.views.retain(|tab, _| open.contains(tab.as_str()));
        for (tab, g) in &mut self.git {
            let now = open.contains(tab.as_str());
            if g.open && !now {
                g.let_go();
            }
            g.open = now;
        }
        let Some(dir) = self.claude_dir() else {
            return changed;
        };
        for w in wants {
            let Some(session) = w.session.as_deref() else {
                continue;
            };
            if self
                .tracked
                .get(&w.tab)
                .is_some_and(|t| t.session == session)
            {
                continue;
            }
            // A new session (a /clear, a resume, the first prompt): the old file and the pick are let go.
            self.views.remove(&w.tab);
            let Some(transcript) = flare_convo::transcript_path_in(&dir, &w.folder, session) else {
                self.tracked.remove(&w.tab);
                changed = true;
                continue;
            };
            let post = Arc::clone(&self.post);
            let (tab, sess) = (w.tab.clone(), session.to_string());
            let tracker = Tracker::start(
                track::Source {
                    transcript,
                    claude_dir: dir.clone(),
                    session: session.to_string(),
                },
                Arc::new(move |snap| {
                    post(UiMsg::Convo(ConvoMsgBox(ConvoMsg::Snap {
                        tab: tab.clone(),
                        session: sess.clone(),
                        snap: Arc::new(snap),
                    })));
                }),
            );
            self.tracked.insert(
                w.tab.clone(),
                Tracked {
                    session: session.to_string(),
                    tracker,
                    snap: None,
                    files_v: 0,
                    diff_v: 0,
                },
            );
            changed = true;
        }
        changed
    }

    /// A tab is gone.
    pub fn forget(&mut self, tab: &str) {
        self.tracked.remove(tab);
        self.views.remove(tab);
        self.git.remove(tab);
        self.clear_notes(tab);
        self.drafts.remove(tab);
    }

    /// The tab's notes, oldest first.
    pub fn notes(&self, tab: &str) -> &[Note] {
        self.notes.get(tab).map_or(&[], Notes::all)
    }

    /// Keeps a note on the rows `a` to `b` of the diff the tab shows (`ConvoDiffRow.line`, in either order). The error is
    /// the words that say why not.
    pub fn add_note(
        &mut self,
        tab: &str,
        a: usize,
        b: usize,
        text: &str,
    ) -> Result<(), &'static str> {
        let path = self.selected(tab).unwrap_or_default();
        let source = self.source(tab);
        let note = note_from(self.diff_of(tab), a, b, &path, source, text)?;
        self.notes.entry(tab.to_string()).or_default().add(note)?;
        self.notes_v += 1;
        Ok(())
    }

    /// Lets go of the tab's note at place `i`. False when there is none.
    pub fn remove_note(&mut self, tab: &str, i: usize) -> bool {
        let gone = self.notes.get_mut(tab).is_some_and(|n| n.remove(i));
        self.notes_v += u64::from(gone);
        gone
    }

    /// All the tab's notes as the one text the agent gets; None without notes.
    pub fn notes_text(&self, tab: &str) -> Option<String> {
        self.notes.get(tab)?.frame()
    }

    /// The tab's notes were sent.
    pub fn clear_notes(&mut self, tab: &str) {
        self.notes.remove(tab);
        self.notes_v += 1;
    }

    /// Keeps what is written in the note field, at most [`NOTE_CHARS`]. The text the field must have instead when it was
    /// longer: a full field takes no more, and a long paste is cut.
    pub fn set_draft(&mut self, tab: &str, text: &str) -> Option<String> {
        let long = |t: &str| t.chars().count() > NOTE_CHARS;
        if !long(text) {
            self.drafts.insert(tab.to_string(), text.to_string());
            return None;
        }
        let full = |t: &&String| t.chars().count() == NOTE_CHARS;
        let kept = match self.drafts.get(tab).filter(full) {
            Some(was) => was.clone(),
            None => text.chars().take(NOTE_CHARS).collect(),
        };
        self.drafts.insert(tab.to_string(), kept.clone());
        Some(kept)
    }

    /// The note in the field was kept: the field is empty again and nothing is selected.
    pub fn note_written(&mut self, tab: &str) {
        self.drafts.remove(tab);
        self.set_held(tab, None);
    }

    /// Where the tab's selection began and where it ends, as rows of the diff on show.
    fn held(&self, tab: &str) -> Option<(usize, usize)> {
        match self.git_of(tab) {
            Some(g) => g.sel,
            None => self.views.get(tab)?.sel,
        }
    }

    fn set_held(&mut self, tab: &str, sel: Option<(usize, usize)>) {
        if let Some(g) = self
            .git
            .get_mut(tab)
            .filter(|g| g.source != Source::Session)
        {
            g.sel = sel;
        } else if let Some(v) = self.views.get_mut(tab) {
            v.sel = sel;
        }
    }

    /// The first and the last selected row of the diff on show (`ConvoDiffRow.line`), lines of one hunk.
    pub fn selection(&self, tab: &str) -> Option<(usize, usize)> {
        self.held(tab)
            .map(|(a, b)| (a.min(b), a.max(b)))
            .filter(|&(a, b)| same_hunk(self.diff_of(tab), a, b))
    }

    /// The person pressed on `line` (None: under the last one). It is selected alone, or with `extend` (Shift) all from
    /// where the selection began. A press on a header or on nothing drops the selection.
    pub fn pick_line(&mut self, tab: &str, line: Option<usize>, extend: bool) {
        let from = self.held(tab).filter(|_| extend).map(|(a, _)| a);
        let sel = line.and_then(|to| {
            let from = from.unwrap_or(to);
            Some((from, reach(self.diff_of(tab), from, to)?))
        });
        self.set_held(tab, sel);
    }

    /// The held button moved to `line`: the selection goes that far, inside its hunk.
    pub fn drag_line(&mut self, tab: &str, line: usize) {
        if self.held(tab).is_some() {
            self.pick_line(tab, Some(line), true);
        }
    }

    /// The keys begin a selection: the first line that starts in the view.
    pub fn mark_line(&mut self, app: &AppWindow, tab: &str) {
        let rows = app.get_panel_convo_rows();
        let first = usize::try_from(app.get_panel_convo_diff_first()).unwrap_or(0);
        let line = (first..rows.row_count())
            .filter_map(|i| rows.row_data(i))
            .find(|r| (1..=3).contains(&r.kind) && !r.cont)
            .and_then(|r| usize::try_from(r.line).ok());
        self.pick_line(tab, line, false);
    }

    /// The keys go a line on (`back`: a line up) from where the selection ends. With `extend` (Shift) the selection goes
    /// that far, inside its hunk; else the next line is selected alone, also one past a header.
    pub fn step_line(&mut self, tab: &str, back: bool, extend: bool) {
        let Some((_, end)) = self.held(tab) else {
            return;
        };
        let to = if extend {
            // `reach` keeps it inside the hunk, and inside the diff.
            if back { end.saturating_sub(1) } else { end + 1 }
        } else {
            let rows = self.diff_of(tab);
            let is_line = |i: &usize| same_hunk(rows, *i, *i);
            let next = if back {
                (0..end).rev().find(is_line)
            } else {
                (end + 1..rows.len()).find(is_line)
            };
            next.unwrap_or(end)
        };
        self.pick_line(tab, Some(to), extend);
    }

    /// Scrolls the diff so the line the selection ends on is in view, with all its rows.
    pub fn reveal_selection(&self, app: &AppWindow, tab: &str) {
        let end = self.held(tab).and_then(|(_, end)| i32::try_from(end).ok());
        if let Some((first, last)) = end.and_then(|line| rows_of_line(app, line)) {
            app.invoke_panel_convo_diff_reveal(first, last);
        }
    }

    /// What a screen reader says of the selection: the line it ends on, after its place when it has more than one.
    fn said(&self, tab: &str, place: Option<&str>) -> Option<String> {
        let (a, b) = self.selection(tab)?;
        let row = self.diff_of(tab).get(self.held(tab)?.1)?;
        let line = line_label(row, &shown_text(&row.text));
        match place {
            Some(place) if a != b => Some(format!("{place} selected, {line}")),
            _ => Some(line),
        }
    }

    /// Writes the tab's selection into the window, with what a note on it would be on.
    pub fn show_selection(&self, app: &AppWindow, tab: &str) {
        let sel = self.selection(tab);
        let place = sel.and_then(|(a, b)| place_of(self.diff_of(tab), a, b, self.source(tab)));
        app.set_panel_convo_line_said(self.said(tab, place.as_deref()).unwrap_or_default().into());
        let row = |r: Option<usize>| r.and_then(|r| i32::try_from(r).ok()).unwrap_or(-1);
        app.set_panel_convo_sel_a(row(sel.map(|s| s.0)));
        app.set_panel_convo_sel_b(row(sel.map(|s| s.1)));
        app.set_panel_convo_note_label(
            place
                .map(|p| format!("Note on {p}"))
                .unwrap_or_default()
                .into(),
        );
    }

    /// Writes the tab's selection, the note being written and its notes into the window. The field is written only when
    /// it has other words: its caret and its undo stay.
    fn show_notes(&mut self, app: &AppWindow, tab: &str) {
        self.show_selection(app, tab);
        let draft = self.drafts.get(tab).map_or("", String::as_str);
        if app.get_panel_convo_note_draft() != draft {
            app.set_panel_convo_note_draft(draft.into());
        }
        let now = (tab.to_string(), self.notes_v);
        if self.notes_shown.as_ref() != Some(&now) {
            app.set_panel_convo_notes(model(note_rows(self.notes(tab))));
            self.notes_shown = Some(now);
        }
    }

    /// The tab's git state while git is its source.
    fn git_of(&self, tab: &str) -> Option<&GitTab> {
        self.git.get(tab).filter(|g| g.source != Source::Session)
    }

    pub fn source(&self, tab: &str) -> Source {
        self.git.get(tab).map_or(Source::Session, |g| g.source)
    }

    /// Changes the tab's source. False when it has that one already.
    pub fn set_source(&mut self, tab: &str, source: Source) -> bool {
        if self.source(tab) == source {
            return false;
        }
        let g = self.git.entry(tab.to_string()).or_default();
        g.source = source;
        g.let_go();
        true
    }

    /// What a read of the tab's git source starts from; None while its panel is closed or shows the session.
    pub fn git_ask(&self, tab: &str) -> Option<GitAsk> {
        let g = self.git_of(tab).filter(|g| g.open)?;
        Some(GitAsk {
            source: g.source.git()?,
            generation: g.generation,
            picked: g.selected.clone(),
            list: g.listed().cloned(),
        })
    }

    /// A git read's answer. False when it is for a source the tab has left, or changes nothing on show.
    pub fn on_git(&mut self, tab: &str, generation: u64, answer: GitAnswer) -> bool {
        let Some(g) = self.git.get_mut(tab) else {
            return false;
        };
        if !g.open || g.generation != generation {
            return false;
        }
        let mut news = false;
        if let Some(list) = answer.list
            && g.list.as_ref() != Some(&list)
        {
            g.list = Some(list);
            g.files_v += 1;
            news = true;
        }
        // The picked file is no longer changed: back to the list.
        if g.selected.as_deref().is_some_and(|s| !g.has(s)) {
            g.selected = None;
            g.diff = None;
            g.sel = None;
            g.version += 1;
            news = true;
        }
        if let Some(file) = answer.file
            && g.selected.as_deref() == Some(file.0.as_str())
            && g.diff.as_ref() != Some(&file)
        {
            let old: &[DiffRow] = g.diff.as_ref().map_or(&[], |(_, d)| d.rows.as_slice());
            g.sel = g
                .sel
                .filter(|&(a, b)| keep_selection(old, &file.1.rows, a, b));
            g.diff = Some(file);
            g.diff_v += 1;
            news = true;
        }
        news
    }

    /// The file on disk behind a path of the panel; None for one that is not in the git list.
    pub fn open_path(&self, tab: &str, path: &str) -> Option<String> {
        match self.git_of(tab) {
            Some(g) => g.listed()?.real_path(path),
            None => Some(path.to_string()),
        }
    }

    /// How many trackers run (the tests, and the "nothing runs when no panel is open" check).
    pub fn tracker_count(&self) -> usize {
        self.tracked.len()
    }

    /// The sessions the trackers follow, sorted (the e2e probe).
    pub fn sessions(&self) -> Vec<String> {
        let mut v: Vec<String> = self.tracked.values().map(|t| t.session.clone()).collect();
        v.sort();
        v
    }

    /// The session tab's tracker follows.
    #[cfg(test)]
    pub fn session_of(&self, tab: &str) -> Option<&str> {
        self.tracked.get(tab).map(|t| t.session.as_str())
    }

    /// The file picked in the tab's Changes panel.
    pub fn selected(&self, tab: &str) -> Option<String> {
        match self.git_of(tab) {
            Some(g) => g.selected.clone(),
            None => self.views.get(tab).and_then(|v| v.selected.clone()),
        }
    }

    /// A tracker's exit flag (a test waits for it to see the worker really stop).
    #[cfg(test)]
    pub fn exit_flag(&self, tab: &str) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        self.tracked.get(tab).map(|t| t.tracker.exit_flag())
    }

    /// Whether any tracker runs, or git answers are kept for an open panel.
    pub fn active(&self) -> bool {
        !self.tracked.is_empty() || self.git.values().any(|g| g.open)
    }

    /// A tracker's snapshot. False when it is for a session the tab has left, or changes nothing on show.
    pub fn on_snap(&mut self, tab: &str, session: &str, mut snap: Arc<Snapshot>) -> bool {
        let Some(t) = self.tracked.get_mut(tab) else {
            return false;
        };
        if t.session != session {
            return false;
        }
        // The same content again (the worker woke for a pick that is already on show): keep what is shown.
        if let Some(old) = &t.snap
            && same_content(old, &snap)
        {
            return false;
        }
        // The file the person picked is no longer in the list (the session started again): back to the list.
        if let Some(view) = self.views.get_mut(tab)
            && let Some(sel) = view.selected.clone()
            && !snap.files.iter().any(|f| same_path(&f.path, &sel))
            && snap.found
        {
            view.selected = None;
            view.sel = None;
            view.version += 1;
            t.tracker.select(None);
            snap = Arc::new(Snapshot {
                diff: None,
                ..(*snap).clone()
            });
        }
        if let Some(view) = self.views.get_mut(tab) {
            let old: &[DiffRow] = t.snap.as_deref().map_or(&[], snap_rows);
            view.sel = view
                .sel
                .filter(|&(a, b)| keep_selection(old, snap_rows(&snap), a, b));
        }
        // Which models the window has to rebuild: only the ones whose piece changed (rule 34).
        match &t.snap {
            Some(o) => {
                t.files_v += u64::from(o.files != snap.files);
                t.diff_v += u64::from(o.diff != snap.diff);
            }
            None => {
                t.files_v += 1;
                t.diff_v += 1;
            }
        }
        t.snap = Some(snap);
        true
    }

    /// The models the window holds, as (files, rows) rebuild counts (a test reads them).
    #[cfg(test)]
    pub fn piece_versions(&self, tab: &str) -> Option<(u64, u64)> {
        self.tracked.get(tab).map(|t| (t.files_v, t.diff_v))
    }

    /// Shows one file's diff (None: the list).
    pub fn select(&mut self, tab: &str, path: Option<String>) -> bool {
        if let Some(g) = self
            .git
            .get_mut(tab)
            .filter(|g| g.source != Source::Session)
        {
            if g.selected == path || path.as_deref().is_some_and(|p| !g.has(p)) {
                return false;
            }
            g.selected = path;
            g.diff = None;
            g.sel = None;
            g.version += 1;
            return true;
        }
        let Some(t) = self.tracked.get(tab) else {
            return false;
        };
        let view = self.views.entry(tab.to_string()).or_default();
        if view.selected == path {
            return false;
        }
        view.selected = path.clone();
        view.sel = None;
        view.version += 1;
        t.tracker.select(path);
        true
    }

    /// What `convo.state` answers for the tab.
    pub fn state_json(&self, tab: &str) -> Value {
        let Some(t) = self.tracked.get(tab) else {
            return json!({
                "tracking": false,
                "note": "Flare reads the conversation only while the Changes panel is open on this tab. \
                         panel.open with kind changes opens it.",
            });
        };
        let Some(s) = &t.snap else {
            return json!({"tracking": true, "session": t.session, "found": false, "files": 0,
                "edits": 0, "failed": 0, "changed": []});
        };
        let changed: Vec<Value> = s
            .files
            .iter()
            .take(STATE_FILES)
            .map(|f| json!({"path": f.path, "edits": f.edits, "failed": f.failed}))
            .collect();
        json!({
            "tracking": true,
            "session": t.session,
            "found": s.found,
            "files": s.summary.files,
            "edits": s.summary.edits,
            "failed": s.summary.failed,
            "changed": changed,
        })
    }

    /// Writes the front tab's panel into the window, or lets go of the rows when the front shows no conversation.
    /// `front` is the tab in front and the kind of its OPEN panel, when that kind is one of ours.
    pub fn push(&mut self, app: &AppWindow, front: Option<(&str, &PanelKind)>) {
        let Some((tab, _)) = front.filter(|(_, k)| k.is_convo()) else {
            self.release(app);
            return;
        };
        self.show_notes(app, tab);
        let code = KIND_CHANGES;
        let t = self.tracked.get(tab);
        let view = self.views.get(tab);
        let git = self.git_of(tab);
        let key = match git {
            Some(g) => Pushed {
                tab: tab.to_string(),
                kind: code,
                source: g.source,
                seq: 0,
                session: None,
                version: g.version,
                files_v: g.files_v,
                diff_v: g.diff_v,
            },
            None => Pushed {
                tab: tab.to_string(),
                kind: code,
                source: Source::Session,
                seq: t.and_then(|t| t.snap.as_ref()).map_or(0, |s| s.seq),
                session: t.map(|t| t.session.clone()),
                version: view.map_or(0, |v| v.version),
                files_v: t.map_or(0, |t| t.files_v),
                diff_v: t.map_or(0, |t| t.diff_v),
            },
        };
        // The setting changed, or the rows were made while the panel was out of sight. Another width is `wrap_again`'s.
        let flip = (self.cols > 0) != (self.want_cols(app) > 0);
        if !flip && self.pushed.as_ref() == Some(&key) && app.get_panel_kind() == code {
            return;
        }
        // A model is written again only when its piece changed (or the tab, kind, source, session or the person's pick
        // did).
        let (all, files_new, diff_new) = match &self.pushed {
            Some(p)
                if self.populated
                    && p.tab == key.tab
                    && p.kind == key.kind
                    && p.source == key.source
                    && p.session == key.session
                    && app.get_panel_kind() == code =>
            {
                let moved = p.version != key.version;
                (
                    false,
                    p.files_v != key.files_v,
                    moved || p.diff_v != key.diff_v,
                )
            }
            _ => (true, true, true),
        };
        let snap = t.and_then(|t| t.snap.as_ref());
        let sel = self.selected(tab);

        app.set_panel_kind(code);
        app.set_panel_picture(slint::Image::default());
        app.set_panel_alpha(false);
        app.set_panel_actual(false);
        app.set_panel_zoom(0.0);
        app.set_panel_lines(ModelRc::default());
        app.set_panel_max_cols(0);
        app.set_panel_foot("".into());
        let list: &[FileSummary] = snap.map_or(&[], |s| s.files.as_slice());
        if files_new {
            let rows = match git {
                Some(g) => git_file_rows(g.listed().map_or(&[], |l| l.files.as_slice())),
                None => file_rows(list),
            };
            let mark = if all { None } else { marked_row(app, &rows) };
            app.set_panel_convo_files(model(rows));
            app.set_panel_convo_mark(mark.unwrap_or(-1));
        }
        let cols = if diff_new || flip {
            self.write_rows(app, self.diff_of(tab), !diff_new)
        } else {
            self.cols
        };
        let (sub, note) = match git {
            Some(g) => (
                g.listed().map(|l| git_count(l)).unwrap_or_default(),
                g.note().to_string(),
            ),
            None if list.is_empty() => (
                String::new(),
                note_for(t.is_some(), snap, "Claude has not changed a file yet."),
            ),
            None => (file_count(list.len()), String::new()),
        };
        app.set_panel_title("Changes".into());
        app.set_panel_sub(sub.into());
        app.set_panel_note(note.into());
        app.set_panel_convo_source(key.source.index());
        let sel = sel.unwrap_or_default();
        app.set_panel_convo_selected_label((&*shown_text(&sel)).into());
        app.set_panel_convo_selected(sel.into());
        // The views are one set shared by every tab: a different tab, kind or session starts at the top.
        if all {
            app.invoke_panel_convo_reset_scroll();
        }
        self.populated = true;
        self.cols = cols;
        self.pushed = Some(key);
    }

    /// The rows of the file picked in the tab.
    fn diff_of(&self, tab: &str) -> &[DiffRow] {
        let diff = match self.git_of(tab) {
            Some(g) => g.diff.as_ref(),
            None => {
                let sel = self.views.get(tab).and_then(|v| v.selected.as_deref());
                self.tracked
                    .get(tab)
                    .and_then(|t| t.snap.as_ref())
                    .and_then(|s| s.diff.as_ref())
                    .filter(|(p, _)| sel.is_some_and(|sel| same_path(p, sel)))
            }
        };
        diff.map_or(&[], |(_, d)| d.rows.as_slice())
    }

    /// Makes the window's rows of `rows`, cut to the columns that fit now, and gives those columns. With `keep` the line
    /// at the top of the view stays there.
    fn write_rows(&self, app: &AppWindow, rows: &[DiffRow], keep: bool) -> usize {
        // The number columns' width depends on the numbers, so they are told before the columns are read.
        app.set_panel_convo_num_chars(num_chars(rows));
        let cols = self.want_cols(app);
        let top = if keep { top_line(app) } else { None };
        let (made, widest) = diff_rows(rows, cols);
        let row = top.and_then(|line| made.iter().position(|r| r.line == line));
        app.set_panel_convo_rows(model(made));
        app.set_panel_convo_max_cols(i32::try_from(widest).unwrap_or(i32::MAX));
        app.set_panel_convo_wrapped_cols(i32::try_from(cols).unwrap_or(0));
        if let Some(row) = row {
            app.invoke_panel_convo_diff_scroll_to_row(i32::try_from(row).unwrap_or(i32::MAX));
        }
        cols
    }

    /// The setting "Wrap long lines in previews", as the preview of a text file follows it.
    pub fn set_wrap(&mut self, on: bool) {
        self.wrap = on;
    }

    /// The columns to cut the rows to: what fits now, 0 while lines are not wrapped. A panel out of sight has no width to
    /// go by, so its rows stay as they are.
    fn want_cols(&self, app: &AppWindow) -> usize {
        if !self.wrap {
            0
        } else if app.get_panel_shown() {
            usize::try_from(app.get_panel_convo_wrap_cols()).unwrap_or(0)
        } else {
            self.cols
        }
    }

    /// A diff is on show and its rows are cut to other columns than fit now.
    pub fn wrap_due(&self, app: &AppWindow) -> bool {
        self.populated
            && self.want_cols(app) != self.cols
            && app.get_panel_convo_rows().row_count() > 0
    }

    /// Makes the rows of the diff on show again for the width it has now, when they are not cut to it already.
    pub fn wrap_again(&mut self, app: &AppWindow) {
        if !self.wrap_due(app) {
            return;
        }
        if let Some(p) = &self.pushed {
            self.cols = self.write_rows(app, self.diff_of(&p.tab), true);
        }
    }

    /// The window shows no conversation: its rows go, and the panel kind goes back to nothing when it was ours.
    fn release(&mut self, app: &AppWindow) {
        self.pushed = None;
        if !self.populated {
            return;
        }
        self.populated = false;
        self.cols = 0;
        app.set_panel_convo_files(ModelRc::default());
        app.set_panel_convo_rows(ModelRc::default());
        app.set_panel_convo_selected("".into());
        app.set_panel_convo_selected_label("".into());
        app.set_panel_convo_max_cols(0);
        app.set_panel_convo_wrapped_cols(0);
        self.notes_shown = None;
        app.set_panel_convo_sel_a(-1);
        app.set_panel_convo_sel_b(-1);
        app.set_panel_convo_note_label("".into());
        app.set_panel_convo_line_said("".into());
        app.set_panel_convo_mark(-1);
        app.set_panel_convo_note_draft("".into());
        app.set_panel_convo_notes(ModelRc::default());
        if app.get_panel_kind() == KIND_CHANGES {
            app.set_panel_kind(0);
            app.set_panel_title("".into());
            app.set_panel_sub("".into());
            app.set_panel_note("".into());
        }
    }
}

fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::from(Rc::new(VecModel::from(rows)))
}

fn snap_rows(s: &Snapshot) -> &[DiffRow] {
    s.diff.as_ref().map_or(&[], |(_, d)| d.rows.as_slice())
}

/// The notes as rows. Their parts were cleaned when they were made.
fn note_rows(notes: &[Note]) -> Vec<ConvoNoteRow> {
    notes
        .iter()
        .map(|n| ConvoNoteRow {
            path: n.path().into(),
            place: n.place().into(),
            text: n.text().into(),
        })
        .collect()
}

/// The empty-state words for a panel that has nothing to list yet.
fn note_for(tracking: bool, snap: Option<&Arc<Snapshot>>, empty: &str) -> String {
    if !tracking {
        return "Claude is not running in this tab yet. What it changes will show here."
            .to_string();
    }
    match snap {
        None => "Reading the conversation\u{2026}".to_string(),
        Some(s) if !s.found => "Waiting for the conversation file.".to_string(),
        Some(_) => empty.to_string(),
    }
}

/// Two spellings of one Windows path.
pub fn same_path(a: &str, b: &str) -> bool {
    a.replace('/', "\\")
        .eq_ignore_ascii_case(&b.replace('/', "\\"))
}

/// Everything a window shows is equal (the sequence number aside).
fn same_content(a: &Snapshot, b: &Snapshot) -> bool {
    a.found == b.found && a.files == b.files && a.summary == b.summary && a.diff == b.diff
}

/// How many files, for the header; nothing for none.
fn file_count(n: usize) -> String {
    match n {
        0 => String::new(),
        1 => "1 file".to_string(),
        n => format!("{n} files"),
    }
}

/// The count of a git list, which may hold only the first of them.
fn git_count(l: &GitList) -> String {
    match (l.files.len(), l.total, l.cut) {
        (n, total, false) if n < total => format!("first {n} of {total} files"),
        (n, total, true) if n < total => format!("first {n} of {total}+ files"),
        (n, _, true) => format!("first {n} files"),
        (n, _, false) => file_count(n),
    }
}

/// A file's row in words, for a screen reader: all that is drawn on it, without the parts it does not have.
fn row_label(parts: &[&str]) -> String {
    let said: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
    said.join(", ")
}

/// Git's files as rows. The path is the row's id and is never drawn; every text is cleaned first.
pub fn git_file_rows(files: &[GitFile]) -> Vec<ConvoFileRow> {
    let count = |sign: char, n: Option<u32>| match n {
        Some(n) if n > 0 => format!("{sign}{n}"),
        _ => String::new(),
    };
    let said = |n: Option<u32>, word: &str| match n {
        Some(n) if n > 0 => format!("{n} {word}"),
        _ => String::new(),
    };
    files
        .iter()
        .map(|f| {
            // A folder with its own repo ends in a slash, which stays on its name.
            let bare = f.path.strip_suffix('/').unwrap_or(&f.path);
            let at = bare.rfind('/');
            let dir = shown_text(at.map_or("", |i| &f.path[..i]));
            let name = shown_text(&f.path[at.map_or(0, |i| i + 1)..]);
            let state = f.state.word();
            let (added, removed) = (said(f.added, "added"), said(f.removed, "removed"));
            let label = row_label(&[&name, &dir, &added, &removed, state]);
            ConvoFileRow {
                path: f.path.as_str().into(),
                name: (&*name).into(),
                dir: (&*dir).into(),
                added: count('+', f.added).into(),
                removed: count('-', f.removed).into(),
                state: state.into(),
                label: label.into(),
                ..ConvoFileRow::default()
            }
        })
        .collect()
}

pub fn file_rows(files: &[FileSummary]) -> Vec<ConvoFileRow> {
    files
        .iter()
        .map(|f| {
            let edits = if f.edits == 1 {
                "1 edit".to_string()
            } else {
                format!("{} edits", f.edits)
            };
            let meta = if f.failed > 0 {
                format!("{edits}, {} failed", f.failed)
            } else {
                edits
            };
            let (name, dir) = (shown_text(&f.name), shown_text(&f.dir));
            ConvoFileRow {
                path: f.path.as_str().into(),
                name: (&*name).into(),
                dir: (&*dir).into(),
                label: row_label(&[&name, &dir, &meta]).into(),
                meta: meta.into(),
                failed: f.failed > 0,
                ..ConvoFileRow::default()
            }
        })
        .collect()
}

/// The line of the diff at the top of the view.
fn top_line(app: &AppWindow) -> Option<i32> {
    let rows = app.get_panel_convo_rows();
    let first = usize::try_from(app.get_panel_convo_diff_first()).unwrap_or(0);
    let row = rows.row_data(first.min(rows.row_count().checked_sub(1)?))?;
    Some(row.line)
}

/// Where the file the keys are on is in `rows`, the next list; None when it is gone.
fn marked_row(app: &AppWindow, rows: &[ConvoFileRow]) -> Option<i32> {
    let at = usize::try_from(app.get_panel_convo_mark()).ok()?;
    let path = app.get_panel_convo_files().row_data(at)?.path;
    let row = rows.iter().position(|r| r.path == path)?;
    i32::try_from(row).ok()
}

/// The first and the last row the window has of `line` (`ConvoDiffRow.line`, which only goes up from row to row).
fn rows_of_line(app: &AppWindow, line: i32) -> Option<(i32, i32)> {
    let rows = app.get_panel_convo_rows();
    // The first row of a line from `line` on.
    let from = |line: i32| {
        let (mut lo, mut hi) = (0, rows.row_count());
        while lo < hi {
            let mid = usize::midpoint(lo, hi);
            if rows.row_data(mid).is_some_and(|r| r.line < line) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    };
    let (first, end) = (from(line), from(line.saturating_add(1)));
    let last = end.checked_sub(1).filter(|last| *last >= first)?;
    Some((i32::try_from(first).ok()?, i32::try_from(last).ok()?))
}

/// A row in words, for a screen reader: "line 12, added, let x = 1;". `text` is the row's own, cleaned.
fn line_label(r: &DiffRow, text: &str) -> String {
    let (no, what) = match r.kind {
        RowKind::Header | RowKind::Note => return text.to_string(),
        RowKind::Context => (r.new_no, ""),
        RowKind::Removed => (r.old_no, "removed, "),
        RowKind::Added => (r.new_no, "added, "),
    };
    let text = if text.trim().is_empty() {
        "blank"
    } else {
        text
    };
    format!("line {no}, {what}{text}")
}

/// The digits of the largest line number.
fn num_chars(rows: &[DiffRow]) -> i32 {
    let most = rows.iter().map(|r| r.old_no.max(r.new_no)).max();
    most.unwrap_or(0).to_string().len() as i32
}

/// The rows, their text cleaned of what is hidden ([`shown_text`]), and the widest line in characters. With `cols` above 0
/// a longer line goes on in the rows below it, which have its kind and `line` and no numbers; a header is never cut. The
/// first row of a line says all of it (`label`), the others nothing.
pub fn diff_rows(rows: &[DiffRow], cols: usize) -> (Vec<ConvoDiffRow>, usize) {
    let mut widest = 0;
    let mut out = Vec::with_capacity(rows.len());
    let no = |n: u32| {
        if n == 0 {
            SharedString::new()
        } else {
            n.to_string().into()
        }
    };
    for (i, r) in rows.iter().enumerate() {
        let text = shown_text(&r.text);
        widest = widest.max(text.chars().count().min(COLS_MAX));
        let (kind, room) = match r.kind {
            RowKind::Header => (0, 0),
            RowKind::Context => (1, cols),
            RowKind::Removed => (2, cols),
            RowKind::Added => (3, cols),
            RowKind::Note => (4, if cols == 0 { 0 } else { cols + NOTE_MORE }),
        };
        let parts = if room == 0 {
            vec![&*text]
        } else {
            wrap_line(&text, room.max(MIN_COLS))
        };
        for (k, part) in parts.into_iter().enumerate() {
            let first = k == 0;
            out.push(ConvoDiffRow {
                kind,
                old_no: no(if first { r.old_no } else { 0 }),
                new_no: no(if first { r.new_no } else { 0 }),
                text: part.into(),
                line: i32::try_from(i).unwrap_or(i32::MAX),
                cont: !first,
                label: if first {
                    line_label(r, &text).into()
                } else {
                    SharedString::new()
                },
            });
        }
    }
    (out, widest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_review::State;
    use flare_convo::fold::Convo;
    use flare_convo::view;

    #[test]
    fn the_tracker_outlives_the_session_while_the_panel_is_open() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = ConvoCtl::new(Arc::new(|_| {}));
        c.set_claude_dir(Some(dir.path().to_path_buf()));
        let with = |session: Option<&str>| {
            vec![Want {
                tab: "t1".into(),
                folder: r"C:\a".into(),
                session: session.map(str::to_string),
            }]
        };
        c.sync(&with(Some("11111111-2222-4333-8444-555555555555")));
        assert_eq!(c.tracker_count(), 1);
        // Claude exits: the session is unknown, and the changes stay readable.
        c.sync(&with(None));
        assert_eq!(c.tracker_count(), 1, "the tracker was dropped at /exit");
        // The same session comes back: nothing starts over.
        c.sync(&with(Some("11111111-2222-4333-8444-555555555555")));
        assert_eq!(c.tracker_count(), 1);
        // The panel closes: now it goes.
        c.sync(&[]);
        assert_eq!(c.tracker_count(), 0);
    }

    #[test]
    fn file_rows_say_how_many_edits_and_how_many_failed() {
        let f = |edits, failed| FileSummary {
            path: r"C:\p\a.rs".into(),
            name: "a.rs".into(),
            dir: r"C:\p".into(),
            edits,
            failed,
            by_subagent: false,
        };
        let rows = file_rows(&[f(1, 0), f(3, 0), f(2, 1)]);
        let meta: Vec<&str> = rows.iter().map(|r| r.meta.as_str()).collect();
        assert_eq!(meta, ["1 edit", "3 edits", "2 edits, 1 failed"]);
        assert!(!rows[0].failed && rows[2].failed);
        let label: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(
            label,
            [
                r"a.rs, C:\p, 1 edit",
                r"a.rs, C:\p, 3 edits",
                r"a.rs, C:\p, 2 edits, 1 failed"
            ],
            "the folder that is drawn is said"
        );
        let bare = FileSummary {
            dir: String::new(),
            ..f(1, 0)
        };
        assert_eq!(file_rows(&[bare])[0].label.as_str(), "a.rs, 1 edit");
    }

    #[test]
    fn diff_rows_carry_kind_and_blank_numbers_and_the_widest_line() {
        let rows = vec![
            DiffRow {
                kind: RowKind::Header,
                old_no: 0,
                new_no: 0,
                text: "Edit".into(),
            },
            DiffRow {
                kind: RowKind::Context,
                old_no: 4,
                new_no: 4,
                text: "ab".into(),
            },
            DiffRow {
                kind: RowKind::Removed,
                old_no: 5,
                new_no: 0,
                text: "abcdefg".into(),
            },
            DiffRow {
                kind: RowKind::Added,
                old_no: 0,
                new_no: 5,
                text: "x".into(),
            },
        ];
        let (out, cols) = diff_rows(&rows, 0);
        let kinds: Vec<i32> = out.iter().map(|r| r.kind).collect();
        assert_eq!(kinds, [0, 1, 2, 3]);
        assert_eq!(out[2].new_no.as_str(), "");
        assert_eq!(out[3].old_no.as_str(), "");
        assert_eq!(out[3].new_no.as_str(), "5");
        assert_eq!(cols, 7);
    }

    #[test]
    fn a_long_line_becomes_rows_with_one_number_and_a_header_is_never_cut() {
        let line = format!("let a = \"{}\";", "\u{65e5}\u{672c}".repeat(30));
        let rows = [
            view::row(RowKind::Header, 0, 0, "Edit 1 of 2, failed"),
            view::row(RowKind::Removed, 41, 0, line.as_str()),
            view::row(RowKind::Context, 42, 41, ""),
            view::row(RowKind::Note, 0, 0, "a b".repeat(20)),
        ];
        let (out, _) = diff_rows(&rows, 12);
        assert_eq!(out[0].text.as_str(), "Edit 1 of 2, failed");
        let cut: Vec<&ConvoDiffRow> = out.iter().filter(|r| r.line == 1).collect();
        assert!(cut.len() > 5, "{} rows", cut.len());
        for (i, r) in cut.iter().enumerate() {
            assert_eq!(r.kind, 2, "every row keeps the tint");
            assert_eq!(r.cont, i > 0);
            assert_eq!(r.old_no.as_str(), if i == 0 { "41" } else { "" });
            assert_eq!(r.new_no.as_str(), "");
            assert!(flare_surfaces::wrap::display_cols(&r.text) <= 12, "{r:?}");
        }
        let joined: String = cut.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(joined, line, "no character is lost or split");
        // An empty line is still a row, and a note is readable without a side scroll.
        let empty: Vec<&ConvoDiffRow> = out.iter().filter(|r| r.line == 2).collect();
        assert_eq!((empty.len(), empty[0].new_no.as_str()), (1, "41"));
        let note = out.iter().filter(|r| r.line == 3);
        assert!(note.clone().count() > 1);
        assert!(
            note.map(|r| r.text.chars().count())
                .all(|n| n <= 12 + NOTE_MORE)
        );
        // A line that fits, and wrapping off: one row each.
        let (off, widest) = diff_rows(&rows, 0);
        assert_eq!(off.len(), rows.len());
        assert!(off.iter().all(|r| !r.cont));
        assert_eq!(off[1].text.as_str(), line);
        assert_eq!(widest, line.chars().count());
        assert_eq!(diff_rows(&rows, 200).0, off);
    }

    #[test]
    fn a_line_is_said_once_and_whole_however_it_wraps() {
        let long = "word ".repeat(20);
        let rows = [
            view::row(RowKind::Header, 0, 0, "Lines 7 to 9"),
            view::row(RowKind::Added, 0, 7, long.as_str()),
            view::row(RowKind::Removed, 12, 0, "a\u{202e}b"),
            view::row(RowKind::Context, 13, 8, " "),
        ];
        let want = [
            "Lines 7 to 9".to_string(),
            format!("line 7, added, {long}"),
            "line 12, removed, a<U+202E>b".to_string(),
            "line 8, blank".to_string(),
        ];
        for cols in [0, 12] {
            let (out, _) = diff_rows(&rows, cols);
            let said: Vec<&str> = out
                .iter()
                .filter(|r| !r.cont)
                .map(|r| r.label.as_str())
                .collect();
            assert_eq!(said, want, "{cols} columns");
            assert!(out.iter().filter(|r| r.cont).all(|r| r.label.is_empty()));
        }
    }

    #[test]
    fn a_capped_diff_gives_five_thousand_rows_no_wider_than_the_viewport() {
        let wide = "w".repeat(30 * 1024);
        let lines: String = (0..3000).map(|i| format!("line {i}\n")).collect();
        let big = format!("{wide}\n{lines}");
        let mut c = Convo::new();
        for i in 0..4 {
            c.fold_line(
                &json!({"type": "assistant", "message": {"content": [{"type": "tool_use",
                    "id": format!("e{i}"), "name": "Edit",
                    "input": {"file_path": r"C:\p\big.txt", "old_string": "", "new_string": big}}]}})
                .to_string(),
            );
        }
        let d = view::file_diff(&c, r"C:\p\big.txt");
        assert!(d.truncated);
        let (rows, cols) = diff_rows(&d.rows, 0);
        assert_eq!(
            rows.len(),
            view::MAX_ROWS + 1,
            "the cap and the closing note"
        );
        assert_eq!(cols, COLS_MAX);
        assert!(
            rows.iter().all(|r| r.text.chars().count() <= COLS_MAX),
            "no row hands the window more than a viewport of text"
        );
    }

    fn git_file(path: &str, state: State, added: Option<u32>, removed: Option<u32>) -> GitFile {
        GitFile {
            path: path.into(),
            state,
            added,
            removed,
            on_disk: false,
            skip: None,
        }
    }

    fn git_list(files: Vec<GitFile>) -> GitList {
        GitList {
            top: PathBuf::from("repo"),
            base: None,
            total: files.len(),
            files,
            cut: false,
        }
    }

    #[test]
    fn git_rows_have_counts_a_word_and_a_spoken_label() {
        let rows = git_file_rows(&[
            git_file("src/a.rs", State::PartlyStaged, Some(12), Some(3)),
            git_file("new.txt", State::New, Some(4), Some(0)),
            git_file("sub/own/", State::New, None, None),
            git_file("x/y.rs", State::Changed, Some(0), Some(1)),
        ]);
        let got: Vec<[&str; 6]> = rows
            .iter()
            .map(|r| {
                [&r.name, &r.dir, &r.added, &r.removed, &r.state, &r.label].map(|s| s.as_str())
            })
            .collect();
        assert_eq!(
            got,
            [
                [
                    "a.rs",
                    "src",
                    "+12",
                    "-3",
                    "partly staged",
                    "a.rs, src, 12 added, 3 removed, partly staged"
                ],
                ["new.txt", "", "+4", "", "new", "new.txt, 4 added, new"],
                ["own/", "sub", "", "", "new", "own/, sub, new"],
                ["y.rs", "x", "", "-1", "", "y.rs, x, 1 removed"],
            ]
        );
        assert_eq!(rows[2].path.as_str(), "sub/own/", "the id is git's own");
    }

    #[test]
    fn the_header_says_how_many_files_there_are_and_how_many_are_listed() {
        let mut l = git_list(vec![git_file("a", State::New, None, None)]);
        assert_eq!(git_count(&l), "1 file");
        l.total = 40;
        assert_eq!(git_count(&l), "first 1 of 40 files");
        l.cut = true;
        assert_eq!(git_count(&l), "first 1 of 40+ files");
        l.total = 1;
        assert_eq!(git_count(&l), "first 1 files");
        assert_eq!(git_count(&git_list(Vec::new())), "");
    }

    #[test]
    fn hidden_characters_are_marks_in_every_row_of_both_sources() {
        let git = git_file_rows(&[git_file("d\u{200B}/a\u{202E}b", State::New, None, None)]);
        assert_eq!(git[0].name.as_str(), "a<U+202E>b");
        assert_eq!(git[0].dir.as_str(), "d<U+200B>");
        assert!(git[0].label.starts_with("a<U+202E>b, d<U+200B>"));
        let session = file_rows(&[FileSummary {
            path: "p/a\u{202E}b".into(),
            name: "a\u{202E}b".into(),
            dir: "p\u{200B}".into(),
            edits: 1,
            failed: 0,
            by_subagent: false,
        }]);
        assert_eq!(session[0].name.as_str(), "a<U+202E>b");
        assert_eq!(session[0].label.as_str(), "a<U+202E>b, p<U+200B>, 1 edit");
        let (rows, cols) = diff_rows(
            &[
                view::row(RowKind::Header, 0, 0, "Lines 1 to 2"),
                view::row(RowKind::Added, 0, 100_000, "\tx\u{200B}"),
            ],
            0,
        );
        assert_eq!(rows[1].text.as_str(), "    x<U+200B>");
        assert_eq!(rows[1].line, 1, "its row in the diff");
        assert_eq!(cols, 13, "as wide as what is drawn");
        assert_eq!(num_chars(&[view::row(RowKind::Added, 0, 100_000, "x")]), 6);
        assert_eq!(num_chars(&[]), 1);
    }

    /// A tab with an open panel on "Not committed", and the generation of its reads.
    fn on_git_source() -> (ConvoCtl, Vec<Want>, u64) {
        let dir = tempfile::tempdir().unwrap();
        let mut c = ConvoCtl::new(Arc::new(|_| {}));
        c.set_claude_dir(Some(dir.path().to_path_buf()));
        let wants = vec![Want {
            tab: "t1".into(),
            folder: "repo".into(),
            session: None,
        }];
        assert!(c.set_source("t1", Source::Uncommitted));
        assert!(c.git_ask("t1").is_none(), "nothing to read while closed");
        c.sync(&wants);
        let generation = c.git_ask("t1").expect("a read").generation;
        (c, wants, generation)
    }

    fn listed(paths: &[&str]) -> GitAnswer {
        let files = paths
            .iter()
            .map(|p| git_file(p, State::NotStaged, Some(1), Some(1)))
            .collect();
        GitAnswer {
            list: Some(Ok(Arc::new(git_list(files)))),
            file: None,
        }
    }

    #[test]
    fn a_git_answer_for_a_source_since_left_or_a_closed_panel_is_dropped() {
        let (mut c, wants, first) = on_git_source();
        assert!(c.on_git("t1", first, listed(&["a"])));
        assert!(!c.on_git("t1", first, listed(&["a"])), "nothing new");
        assert!(c.set_source("t1", Source::Branch));
        assert!(!c.set_source("t1", Source::Branch));
        assert!(!c.on_git("t1", first, listed(&["b"])), "the old source's");
        let second = c.git_ask("t1").unwrap().generation;
        assert!(c.on_git("t1", second, listed(&["b"])));
        // The panel closes: what git said goes, the source stays.
        c.sync(&[]);
        assert!(!c.active());
        assert!(!c.on_git("t1", second, listed(&["c"])));
        c.sync(&wants);
        let ask = c.git_ask("t1").unwrap();
        assert_eq!(ask.source, GitSource::Branch);
        assert!(ask.list.is_none() && ask.generation != second);
        assert!(!c.on_git("t1", second, listed(&["c"])));
        c.forget("t1");
        assert_eq!(c.source("t1"), Source::Session);
    }

    #[test]
    fn a_git_pick_keeps_only_its_own_diff_and_a_file_that_is_gone_ends_it() {
        let (mut c, _, generation) = on_git_source();
        assert!(!c.select("t1", Some("a".into())), "nothing is listed yet");
        c.on_git("t1", generation, listed(&["a", "A"]));
        assert!(c.select("t1", Some("A".into())));
        assert_eq!(c.selected("t1").as_deref(), Some("A"));
        let diff = |path: &str| GitAnswer {
            list: None,
            file: Some((path.to_string(), FileDiff::default())),
        };
        assert!(!c.on_git("t1", generation, diff("a")), "another file");
        assert!(c.on_git("t1", generation, diff("A")));
        assert_eq!(c.open_path("t1", "nope"), None);
        assert!(c.open_path("t1", "A").is_some());
        assert!(c.on_git("t1", generation, listed(&["a"])));
        assert_eq!(c.selected("t1"), None, "back to the list");
    }

    /// A header, then these lines, all added, from line 1 on.
    fn added(lines: &[&str]) -> FileDiff {
        let mut rows = vec![view::row(RowKind::Header, 0, 0, "Lines")];
        for (i, l) in lines.iter().enumerate() {
            rows.push(view::row(RowKind::Added, 0, i + 1, *l));
        }
        FileDiff {
            rows,
            truncated: false,
        }
    }

    #[test]
    fn a_selection_goes_with_its_rows_and_the_draft_stays() {
        let (mut c, _, generation) = on_git_source();
        c.on_git("t1", generation, listed(&["a", "b"]));
        let file = |path: &str, lines: &[&str]| GitAnswer {
            list: None,
            file: Some((path.to_string(), added(lines))),
        };
        c.pick_line("t1", Some(1), false);
        assert_eq!(c.selection("t1"), None, "no diff is on show");
        c.select("t1", Some("a".into()));
        c.on_git("t1", generation, file("a", &["one", "two", "three"]));
        c.drag_line("t1", 2);
        assert_eq!(c.selection("t1"), None, "nothing was pressed");
        c.pick_line("t1", Some(2), false);
        c.drag_line("t1", 1);
        assert_eq!(c.selection("t1"), Some((1, 2)));
        // Shift goes from where it began, not from its first line.
        c.pick_line("t1", Some(3), true);
        assert_eq!(c.selection("t1"), Some((2, 3)));
        assert_eq!(c.set_draft("t1", "why?"), None);
        // New rows: the same lines there, then not.
        c.on_git("t1", generation, file("a", &["1", "two", "three", "4"]));
        assert_eq!(c.selection("t1"), Some((2, 3)));
        c.on_git("t1", generation, file("a", &["0", "1", "two", "three"]));
        assert_eq!(c.selection("t1"), None);
        // Another file, and back.
        c.pick_line("t1", Some(1), false);
        c.select("t1", Some("b".into()));
        c.select("t1", Some("a".into()));
        c.on_git("t1", generation, file("a", &["0", "1", "two", "three"]));
        assert_eq!(c.selection("t1"), None);
        // A header and the room under the last line select nothing.
        for line in [Some(0), None] {
            c.pick_line("t1", Some(1), false);
            c.pick_line("t1", line, false);
            assert_eq!(c.selection("t1"), None, "{line:?}");
        }
        assert_eq!(c.drafts["t1"], "why?");
        c.forget("t1");
        assert!(c.drafts.is_empty());
    }

    #[test]
    fn the_keys_step_over_a_header_and_shift_stays_in_the_hunk() {
        let (mut c, _, generation) = on_git_source();
        c.on_git("t1", generation, listed(&["a"]));
        c.select("t1", Some("a".into()));
        // A header, two lines, a header, one line, a note of Flare's.
        let mut diff = added(&["one", "two"]);
        diff.rows.extend(added(&["three"]).rows);
        diff.rows.push(view::row(RowKind::Note, 0, 0, "cut"));
        c.on_git(
            "t1",
            generation,
            GitAnswer {
                list: None,
                file: Some(("a".into(), diff)),
            },
        );
        c.step_line("t1", false, false);
        assert_eq!(c.selection("t1"), None, "nothing to step from");
        c.pick_line("t1", Some(1), false);
        let mut step = |back: bool, extend: bool, want: (usize, usize)| {
            c.step_line("t1", back, extend);
            assert_eq!(c.selection("t1"), Some(want), "{back} {extend}");
        };
        step(true, false, (1, 1));
        step(true, true, (1, 1));
        step(false, true, (1, 2));
        step(false, true, (1, 2));
        step(false, false, (4, 4));
        step(false, false, (4, 4));
        step(false, true, (4, 4));
        step(true, false, (2, 2));
        step(true, true, (1, 2));
        // From where it ends, which is the first line now.
        step(true, false, (1, 1));
    }

    #[test]
    fn a_selection_in_the_sessions_diff_goes_with_its_rows_too() {
        const SESSION: &str = "11111111-2222-4333-8444-555555555555";
        let dir = tempfile::tempdir().unwrap();
        let mut c = ConvoCtl::new(Arc::new(|_| {}));
        c.set_claude_dir(Some(dir.path().to_path_buf()));
        c.sync(&[Want {
            tab: "t1".into(),
            folder: "repo".into(),
            session: Some(SESSION.into()),
        }]);
        let snap = |seq, lines: &[&str]| {
            Arc::new(Snapshot {
                seq,
                found: true,
                files: vec![FileSummary {
                    path: "a".into(),
                    name: "a".into(),
                    dir: String::new(),
                    edits: 1,
                    failed: 0,
                    by_subagent: false,
                }],
                diff: Some(("a".to_string(), added(lines))),
                ..Snapshot::default()
            })
        };
        assert!(c.select("t1", Some("a".into())));
        assert!(c.on_snap("t1", SESSION, snap(1, &["one", "two"])));
        c.pick_line("t1", Some(1), false);
        assert!(c.on_snap("t1", SESSION, snap(2, &["one", "2"])));
        assert_eq!(c.selection("t1"), Some((1, 1)));
        assert!(c.on_snap("t1", SESSION, snap(3, &["1", "2"])));
        assert_eq!(c.selection("t1"), None);
    }

    #[test]
    fn a_full_note_field_takes_no_more_and_a_long_paste_is_cut() {
        let mut c = ConvoCtl::new(Arc::new(|_| {}));
        let full = "\u{e9}".repeat(NOTE_CHARS);
        assert_eq!(
            c.set_draft("t1", &format!("{full}more")).as_ref(),
            Some(&full)
        );
        assert_eq!(c.set_draft("t1", &format!("x{full}")).as_ref(), Some(&full));
        assert_eq!(c.drafts["t1"], full);
        assert_eq!(c.set_draft("t1", "short"), None);
        assert_eq!(c.drafts["t1"], "short");
    }

    #[test]
    fn the_empty_words_say_what_is_missing() {
        assert!(note_for(false, None, "x").starts_with("Claude is not running"));
        assert!(note_for(true, None, "x").starts_with("Reading"));
        let missing = Arc::new(Snapshot::default());
        assert!(note_for(true, Some(&missing), "x").starts_with("Waiting"));
        let found = Arc::new(Snapshot {
            found: true,
            ..Snapshot::default()
        });
        assert_eq!(note_for(true, Some(&found), "nothing yet"), "nothing yet");
    }

    #[test]
    fn two_spellings_of_a_path_are_one() {
        assert!(same_path(r"C:\p\A.rs", "c:/p/a.rs"));
        assert!(!same_path(r"C:\p\a.rs", r"C:\p\b.rs"));
    }
}
