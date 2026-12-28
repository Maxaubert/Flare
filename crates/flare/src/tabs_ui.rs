//! rows and the sidebar drag (Task 26).
//!
//! Sources: `TabSidebar.tsx`, `tabList.ts`, `useTabReorder.ts`, `App.tsx`
//! (`tabProps`). Everything here is pure except [`to_slint_row`] and [`sync_rows`], which are the
//! one edge where a row meets Slint.
#![allow(dead_code)] // the controller (Task 30) is the caller

use crate::mark_colours::{UiMarks, colour_of};
use crate::tab_groups::Over;
use crate::usage_feed::About;
use flare_agent::icon::{IconKind, icon_kind};
use flare_agent::icon_motion::MotionPicks;
use flare_agent::kinds::{AgentKind, DetectedAgent};
use flare_agent::tab_look::{Switches, TabSets, tab_look, tab_title};
use flare_agent::tab_mark::{MarkColour, MarkPlace, MarkState};
use flare_settings::tab_line::TabLine;
use flare_tabs::decor::{Badge, Decors, MAX_DRAWN, Source, progress_code};
use flare_tabs::model::TabModel;
use flare_tabs::sidebar_rows::{PathRules, find_keeps, folder_line, folder_line_by};
use flare_tabs::tab_drag::{Release, TabDrag};
use flare_tabs::tab_drop::Lane;
use flare_tabs::tabs::{Pending, TabKind};
use slint::Model;
use std::collections::{HashMap, HashSet};

/// What a sidebar row draws under its name (rule 1819).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RowLine {
    /// [`RowData::folder`].
    #[default]
    Folder,
    Text(String),
    /// A bar and its percent, 0 to 100.
    Bar(u8),
    Hidden,
}

/// One tab as the sidebar draws it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowData {
    pub id: String,
    pub label: String,
    pub tip: String,
    pub folder: String,
    pub settings: bool,
    pub active: bool,
    pub loading: bool,
    pub kept: bool,
    pub offset_css: f32,
    pub carried: bool,
    /// 0 shell, 1 claude, 2 codex, 3 agy (the tab icon).
    pub agent: i32,
    /// The machine a remote tab runs on (remote sessions PR 7): 0 this one, 1 a Mac, 2 a PC, 3 a machine of a system
    /// not known. A Mac or a PC draws its logo before the folder.
    pub machine: i32,
    /// How the icon moves (`IconMotion::code`): a working agent's pick ([`wear_motions`] fills it), else 0 still.
    pub motion: i32,
    /// 0 none, 1 working, 2 question, 3 finished, 4 failed.
    pub mark_state: i32,
    /// 0 none, 1 ring, 2 line, 3 run.
    pub mark_kind: i32,
    /// The state's line colour; transparent while there is no state.
    pub mark_color: slint::Color,
    /// A finished Bar line wears the flowing rainbow.
    pub mark_rainbow: bool,
    /// The badges and progress the tab draws ([`decorate`] fills it; none until then).
    pub chips: RowChips,
    /// The plugins' hover buttons the tab draws while hovered (plugins phase 4; none until the window sets them),
    /// at most [`crate::plugin_ui::HOVER_MAX`].
    pub hover: Vec<crate::plugin_ui::Button>,
    /// The git marks after the name in the sidebar (rule 1532; none until the window sets them).
    pub git: crate::git_marks::RowMarks,
    /// The sidebar's second line ([`wear_line`] fills it; the folder until then).
    pub line: RowLine,
    /// Its part in the groups by computer ([`crate::tab_groups::wear_groups`] fills it; no groups until then).
    pub group: crate::tab_groups::RowGroup,
}

/// What a row carries of its decor, as the flat fields of the Slint row.
#[derive(Clone, Debug, PartialEq)]
pub struct RowChips {
    /// The badges in drawing order: a glyph path ("" for none) and its tone (0 ink, 1 accent, 2 muted). A plugin's
    /// own icon is its path from `contributes.icons`, drawn in the chip's one colour like a built-in.
    pub chip1: (String, i32),
    pub chip2: (String, i32),
    /// How many badges there are (0 to 2; with a progress, at most 2 chips in all).
    pub count: i32,
    /// -1 none, -2 an unknown amount, else 0 to 1.
    pub prog: f32,
}

impl Default for RowChips {
    fn default() -> Self {
        Self {
            chip1: (String::new(), 0),
            chip2: (String::new(), 0),
            count: 0,
            prog: -1.0,
        }
    }
}

/// What the agent indicator says about the tabs (borrowed from the hub for one `build_view`).
pub struct AgentRows<'a> {
    pub sets: TabSets<'a>,
    pub sw: Switches,
    pub marks: &'a UiMarks,
    pub kinds: HashMap<String, DetectedAgent>,
    pub failed_kinds: HashMap<String, String>,
    /// The words of what the tabs that ask are asking, where they are known (`AgentHub::asked_words`).
    pub asked: HashMap<String, String>,
    /// Tabs coming back to an agent that the model does not know about yet.
    pub loading: HashSet<String>,
}

pub struct ViewInput<'a> {
    pub model: &'a TabModel,
    pub home: &'a str,
    pub query: &'a str,
    pub agent: &'a AgentRows<'a>,
    pub offsets: &'a HashMap<String, f32>,
    pub carried: Option<&'a str>,
}

pub struct View {
    pub rows: Vec<RowData>,
    pub has_tabs: bool,
    pub front_kind: i32,
}

/// A tab's sidebar folder line. A local tab's folder reads by this machine's rules with `home` as `~`. A remote tab's
/// folder is its host's: it reads by the host's rules (its machine's system, else the path's shape) on any viewer, and
/// this machine's home is not the host's, so no `~` stands for it (rule 1279: `C:\Users\Admin` reads `C:\Users` on a
/// Mac too).
pub fn tab_folder_line(tab: &flare_tabs::tabs::Tab, home: &str) -> String {
    match &tab.remote {
        Some(m) => folder_line_by(&tab.cwd, "", PathRules::of_host(m.kind, &tab.cwd)),
        None => folder_line(&tab.cwd, home),
    }
}

/// The most characters of a question a tooltip shows.
const ASKED_MAX: usize = 160;

/// Pure: a tab's tooltip with the line of its question: "Question: Do you want to proceed?", or "Question" while the
/// words are not known. The words are a screen's, so they are one clean, short line.
fn question_tip(tip: &str, asked: Option<&str>) -> String {
    let words = asked.map_or(String::new(), |q| {
        flare_surfaces::notify::one_line(q, ASKED_MAX)
    });
    let line = if words.is_empty() {
        "Question".to_string()
    } else {
        format!("Question: {words}")
    };
    // A tab whose folder is not known starts with the question, not with an empty line.
    if tip.is_empty() {
        line
    } else {
        format!("{tip}\n{line}")
    }
}

/// label: tab_labels; tip: the folder path (Settings: ""); folder: tab_folder_line (Settings: "");
/// kept: find_keeps, or true when no query (the order never changes); loading: pending is an
/// agent. front_kind: nothing in front: 2 (start screen) once `restore_done`, else 3; Settings 1; a placeholder 3;
/// else 0.
pub fn build_view(inp: &ViewInput) -> View {
    let tabs = &inp.model.state.tabs;
    let active_id = inp.model.state.active_id.as_deref();
    let labels = inp.model.labels();
    let mut rows = Vec::with_capacity(tabs.len());
    for (i, tab) in tabs.iter().enumerate() {
        let settings = tab.kind == TabKind::Settings;
        let look = tab_look(&tab.id, &inp.agent.sets, &inp.agent.sw);
        let tab_agent = inp
            .agent
            .kinds
            .get(&tab.id)
            .filter(|_| inp.agent.sets.agents.contains(&tab.id))
            .copied();
        let tip = tab_title(
            &tab.cwd,
            settings,
            look.failed,
            inp.agent.failed_kinds.get(&tab.id).map(String::as_str),
        )
        .unwrap_or_default();
        // A remote tab's tooltip names its machine first (remote sessions PR 7).
        let tip = match &tab.remote {
            Some(m) if !tip.is_empty() => format!("{}: {tip}", m.name),
            _ => tip,
        };
        // While the question mark shows, what is asked goes under it, for a local and a remote tab alike.
        let tip = if look.state == Some(MarkState::Question) {
            question_tip(&tip, inp.agent.asked.get(&tab.id).map(String::as_str))
        } else {
            tip
        };
        rows.push(RowData {
            id: tab.id.clone(),
            label: labels[i].clone(),
            tip,
            folder: if settings {
                String::new()
            } else {
                tab_folder_line(tab, inp.home)
            },
            settings,
            active: Some(tab.id.as_str()) == active_id,
            loading: tab.pending == Some(Pending::Agent) || inp.agent.loading.contains(&tab.id),
            kept: inp.query.trim().is_empty() || find_keeps(inp.query, &labels[i], &tab.cwd),
            offset_css: inp.offsets.get(&tab.id).copied().unwrap_or(0.0),
            carried: inp.carried == Some(tab.id.as_str()),
            agent: match icon_kind(tab_agent, settings) {
                IconKind::Claude => 1,
                IconKind::Codex => 2,
                IconKind::Agy => 3,
                IconKind::Shell | IconKind::Settings => 0,
            },
            machine: machine_int(tab.remote.as_ref()),
            motion: 0,
            mark_state: look.state.map_or(0, state_int),
            mark_kind: match look.mark.place {
                MarkPlace::None => 0,
                MarkPlace::Ring => 1,
                MarkPlace::Line => 2,
                MarkPlace::Run => 3,
            },
            mark_color: look
                .state
                .map_or(slint::Color::from_argb_u8(0, 0, 0, 0), |s| {
                    colour_of(inp.agent.marks, s)
                }),
            mark_rainbow: look.mark.colour == Some(MarkColour::Rainbow),
            chips: RowChips::default(),
            hover: Vec::new(),
            git: Default::default(),
            line: RowLine::Folder,
            group: Default::default(),
        });
    }

    let front_kind = match inp.model.active() {
        None => {
            if inp.model.restore_done() {
                2
            } else {
                3
            }
        }
        Some(t) if t.kind == TabKind::Settings => 1,
        Some(t) if t.pending.is_some() => 3,
        Some(_) => 0,
    };
    View {
        has_tabs: !rows.is_empty(),
        rows,
        front_kind,
    }
}

/// Puts each tab's badges and progress on its row: the chips it draws (the progress first, then one badge per
/// source, at most two) and one tooltip line for every piece, each naming who set it ("Claude" or "Codex" for the
/// tab's agent, "Agent" for any other). A tab with no decor keeps its row.
pub fn decorate(rows: &mut [RowData], decor: &Decors) {
    decorate_with(rows, decor, &|_, _| None, &|id| id.to_string());
}

/// [`decorate`], with what the plugins say: the path of a plugin's own icon (`icon_of(plugin, name)`, from its
/// `contributes.icons`) and the name its tooltip lines start with (`name_of(plugin)`).
pub fn decorate_with(
    rows: &mut [RowData],
    decor: &Decors,
    icon_of: &dyn Fn(&str, &str) -> Option<String>,
    name_of: &dyn Fn(&str) -> String,
) {
    for r in rows.iter_mut() {
        let Some(d) = decor.get(&r.id).filter(|_| !r.settings) else {
            continue;
        };
        let drawn = d.drawn(MAX_DRAWN);
        let glyph = |b: Option<&&Badge>| {
            b.map_or((String::new(), 0), |b| {
                let path = match (crate::menus_ui::badge_glyph(&b.icon), &b.source) {
                    (Some(g), _) => crate::menus_ui::glyph_path(g).to_string(),
                    (None, Source::Plugin(id)) => icon_of(id, &b.icon).unwrap_or_default(),
                    (None, Source::Agent) => String::new(),
                };
                (path, b.tone.code())
            })
        };
        r.chips = RowChips {
            chip1: glyph(drawn.badges.first()),
            chip2: glyph(drawn.badges.get(1)),
            count: drawn.badges.len() as i32,
            prog: progress_code(drawn.progress),
        };
        // Named by the agent the row shows; another agent (or none yet) is no "Claude".
        let agent = match r.agent {
            1 => "Claude",
            2 => "Codex",
            3 => "Antigravity",
            _ => "Agent",
        };
        let lines = d.tip_lines(|s| match s {
            Source::Agent => agent.to_string(),
            Source::Plugin(id) => name_of(id),
        });
        if !lines.is_empty() {
            let mut tip = if r.tip.is_empty() {
                r.label.clone()
            } else {
                r.tip.clone()
            };
            for l in lines {
                tip.push('\n');
                tip.push_str(&l);
            }
            r.tip = tip;
        }
    }
}

/// The row's machine: 0 this one, 1 a Mac, 2 a PC, 3 a remote machine of a system not known. An icon picked for the
/// machine takes its place (`AppCtl::wear_groups`).
pub fn machine_int(remote: Option<&flare_tabs::tabs::MachineTag>) -> i32 {
    match remote.map(|m| m.kind) {
        None => 0,
        Some(Some(flare_tabs::tabs::Os::Mac)) => 1,
        Some(Some(flare_tabs::tabs::Os::Pc)) => 2,
        Some(None) => 3,
    }
}

/// 1 working, 2 question, 3 finished, 4 failed.
fn state_int(s: MarkState) -> i32 {
    match s {
        MarkState::Working => 1,
        MarkState::Question => 2,
        MarkState::Done => 3,
        MarkState::Failed => 4,
    }
}

/// The agent a row's icon int names (the inverse of the match in [`build_view`]).
fn agent_of_icon(agent: i32) -> Option<AgentKind> {
    match agent {
        1 => Some(AgentKind::Claude),
        2 => Some(AgentKind::Codex),
        3 => Some(AgentKind::Agy),
        _ => None,
    }
}

/// The agents' icon motions (owner decision 2026-10-26): the tab of an agent that is working (its Working mark is
/// on) wears the motion a plugin picked for that agent, or Flare's own (rule 1818); every other row stands still. The mark clock runs while a
/// tab works, so nothing new ticks for it.
pub fn wear_motions(rows: &mut [RowData], picks: &MotionPicks) {
    for r in rows {
        r.motion = match agent_of_icon(r.agent) {
            Some(kind) if r.mark_state == state_int(MarkState::Working) && !r.settings => {
                picks.of(kind).code()
            }
            _ => 0,
        };
    }
}

/// The sidebar's second line as Settings > Tabs says (rules 1819 and 1820): the folder, the context in use of a tab whose
/// agent is Claude (`context_of`, a percent by tab id), that Claude's model or effort (`about_of`), the folder's branch
/// (`branch_of`) or nothing. A tab where that is not known keeps its folder; the Settings tab has no second line.
pub fn wear_line<'a>(
    rows: &mut [RowData],
    choice: TabLine,
    context_of: &dyn Fn(&str) -> Option<u8>,
    about_of: &dyn Fn(&str) -> Option<&'a About>,
    branch_of: &dyn Fn(&str) -> Option<String>,
) {
    for r in rows.iter_mut().filter(|r| !r.settings) {
        let claude = agent_of_icon(r.agent) == Some(AgentKind::Claude);
        let about = claude.then(|| about_of(&r.id)).flatten();
        r.line = match choice {
            TabLine::Path => RowLine::Folder,
            TabLine::Context => claude
                .then(|| context_of(&r.id))
                .flatten()
                .map_or(RowLine::Folder, RowLine::Bar),
            TabLine::Model => about
                .and_then(|a| a.model.clone())
                .map_or(RowLine::Folder, RowLine::Text),
            TabLine::Effort => about
                .and_then(|a| a.effort.as_deref())
                .map_or(RowLine::Folder, |level| RowLine::Text(effort_words(level))),
            TabLine::Branch => branch_of(&r.id).map_or(RowLine::Folder, RowLine::Text),
            TabLine::Hidden => RowLine::Hidden,
        };
    }
}

/// An effort level as a row says it: "High effort". Claude Code's `xhigh` is spelled out.
fn effort_words(level: &str) -> String {
    if level == "xhigh" {
        return "Extra high effort".to_string();
    }
    let mut chars = level.chars();
    let first = chars.next().map(|c| c.to_uppercase().to_string());
    format!("{}{} effort", first.unwrap_or_default(), chars.as_str())
}

/// The edge: nothing else touches Slint.
pub fn to_slint_row(row: &RowData) -> crate::TabRow {
    let (line_kind, line, line_pct) = match &row.line {
        RowLine::Folder => (0, "", 0),
        RowLine::Text(t) => (1, t.as_str(), 0),
        RowLine::Bar(pct) => (2, "", i32::from(*pct)),
        RowLine::Hidden => (3, "", 0),
    };
    let none = crate::tab_groups::Header::default();
    let (head, header) = match &row.group.over {
        Over::Nothing => (0, &none),
        Over::Header(h) => (1, h),
        Over::Line => (2, &none),
    };
    crate::TabRow {
        id: row.id.as_str().into(),
        label: row.label.as_str().into(),
        tip: row.tip.as_str().into(),
        folder: row.folder.as_str().into(),
        settings: row.settings,
        active: row.active,
        loading: row.loading,
        offset: row.offset_css,
        carried: row.carried,
        kept: row.kept,
        mark_kind: row.mark_kind,
        mark_color: row.mark_color,
        mark_state: row.mark_state,
        mark_rainbow: row.mark_rainbow,
        agent: row.agent,
        machine: row.machine,
        motion: row.motion,
        failed_tip: "".into(),
        chip1_cmd: row.chips.chip1.0.as_str().into(),
        chip1_tone: row.chips.chip1.1,
        chip2_cmd: row.chips.chip2.0.as_str().into(),
        chip2_tone: row.chips.chip2.1,
        chip_count: row.chips.count,
        prog: row.chips.prog,
        hov_count: row.hover.len().min(crate::plugin_ui::HOVER_MAX) as i32,
        hov1_cmd: hover_of(row, 0).map_or("", |b| b.cmd.as_str()).into(),
        hov1_letter: hover_of(row, 0).map_or("", |b| b.letter.as_str()).into(),
        hov1_tip: hover_of(row, 0).map_or("", |b| b.tip.as_str()).into(),
        hov1_on: hover_of(row, 0).is_some_and(|b| b.checked),
        hov1_off: hover_of(row, 0).is_some_and(|b| !b.enabled),
        hov2_cmd: hover_of(row, 1).map_or("", |b| b.cmd.as_str()).into(),
        hov2_letter: hover_of(row, 1).map_or("", |b| b.letter.as_str()).into(),
        hov2_tip: hover_of(row, 1).map_or("", |b| b.tip.as_str()).into(),
        hov2_on: hover_of(row, 1).is_some_and(|b| b.checked),
        hov2_off: hover_of(row, 1).is_some_and(|b| !b.enabled),
        git_push: row.git.push.as_str().into(),
        git_pull: row.git.pull.as_str().into(),
        git_pr: row.git.pr.as_str().into(),
        git_pr_tone: row.git.pr_tone,
        git_pr_rank: row.git.pr_rank,
        line_kind,
        line: line.into(),
        line_pct,
        grouped: row.group.grouped,
        folded: row.group.folded,
        away: row.group.away,
        head,
        head_key: header.key.as_str().into(),
        head_name: header.name.as_str().into(),
        head_logo: header.logo,
        head_offline: header.offline,
        head_folded: header.folded,
        head_count: header.count,
        head_marks: header.marks,
        head_front: header.front,
        head_first: header.first,
        head_offset: header.offset,
    }
}

/// The row's hover button at place `i`, if it has one.
fn hover_of(row: &RowData, i: usize) -> Option<&crate::plugin_ui::Button> {
    row.hover.get(i).filter(|_| i < crate::plugin_ui::HOVER_MAX)
}

/// Updates the ONE `VecModel` that `tab-rows` was given at startup IN PLACE (a new model would
/// destroy the rows' TouchAreas and end a carry mid-drag): rows that differ are set, extra rows
/// are pushed or removed from the end. Never `set_vec`, never a new `ModelRc`.
pub fn sync_rows(target: &slint::VecModel<crate::TabRow>, rows: &[RowData]) {
    let shared = target.row_count().min(rows.len());
    for (i, row) in rows.iter().enumerate().take(shared) {
        let new = to_slint_row(row);
        if target.row_data(i).as_ref() != Some(&new) {
            target.set_row_data(i, new);
        }
    }
    for row in rows.iter().skip(shared) {
        target.push(to_slint_row(row));
    }
    while target.row_count() > rows.len() {
        target.remove(target.row_count() - 1);
    }
}

/// The drag of a tab down the sidebar.
pub struct SideDrag {
    drag: TabDrag,
}

impl Default for SideDrag {
    fn default() -> Self {
        Self::new()
    }
}

impl SideDrag {
    pub fn new() -> Self {
        Self {
            drag: TabDrag::new(),
        }
    }

    /// `lanes`: every row's card where it stands ([`crate::tab_groups::card_lanes`]); `container`: how far the carried
    /// card may go. `refuse` (the find query is typed) starts nothing.
    pub fn press(
        &mut self,
        id: &str,
        index: usize,
        pointer_y: f64,
        lanes: Vec<Lane>,
        container: (f64, f64),
        refuse: bool,
    ) -> bool {
        self.drag
            .press(id, index, pointer_y, lanes, container, refuse)
    }

    pub fn moved(&mut self, pointer_y: f64) {
        self.drag.moved(pointer_y);
    }

    pub fn release(&mut self) -> Release {
        self.drag.release()
    }

    pub fn cancel(&mut self) {
        self.drag.cancel();
    }

    /// The offset along y of each listed row, in css pixels (the list is the rows in order).
    pub fn offsets(&self, ids: &[String]) -> HashMap<String, f32> {
        ids.iter()
            .enumerate()
            .map(|(i, id)| (id.clone(), self.drag.offset(id, i) as f32))
            .collect()
    }

    pub fn drop_at(&self) -> Option<usize> {
        self.drag.drop_at()
    }

    pub fn carried(&self) -> Option<String> {
        self.drag.carry().filter(|c| c.live).map(|c| c.id.clone())
    }

    pub fn carrying(&self) -> bool {
        self.drag.carry().is_some_and(|c| c.live)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flare_agent::kinds::AgentKind;
    use flare_agent::tab_mark::Indicator;
    use flare_tabs::restore::{Restored, SavedTab, SavedTabs};

    const WORKING: (u8, u8, u8) = (1, 1, 1);
    const DONE: (u8, u8, u8) = (2, 2, 2);
    const QUESTION: (u8, u8, u8) = (3, 3, 3);
    const FAILED: (u8, u8, u8) = (4, 4, 4);

    fn rgb(c: (u8, u8, u8)) -> slint::Color {
        slint::Color::from_rgb_u8(c.0, c.1, c.2)
    }

    fn marks() -> UiMarks {
        UiMarks {
            working: rgb(WORKING),
            finished: rgb(DONE),
            question: rgb(QUESTION),
            failed: rgb(FAILED),
            rainbow: Vec::new(),
            ink: rgb((9, 9, 9)),
        }
    }

    /// Rule 1279: a remote tab's folder line follows its host's rules, on a Windows viewer and a Mac viewer alike, and
    /// this machine's home never stands for the host's.
    #[test]
    fn a_remote_tabs_folder_line_reads_by_its_hosts_rules_on_any_viewer() {
        use flare_tabs::tabs::{MachineTag, Os, Tab};
        let tab = |cwd: &str, kind: Option<Os>| Tab {
            id: "t".into(),
            kind: TabKind::Shell,
            cwd: cwd.into(),
            pending: None,
            remote: Some(MachineTag {
                id: "m".into(),
                name: "m".into(),
                kind,
            }),
        };
        let viewer_home = if cfg!(windows) {
            r"C:\Users\Admin"
        } else {
            "/Users/max"
        };
        let pc = tab(r"C:\Users\Admin", Some(Os::Pc));
        assert_eq!(tab_folder_line(&pc, viewer_home), r"C:\Users");
        assert_eq!(
            flare_tabs::folder_names::base_name(&pc.cwd),
            "Admin",
            "its title"
        );
        assert_eq!(
            tab_folder_line(&tab(r"C:\Users\Admin\code\api", Some(Os::Pc)), viewer_home),
            r"C:\Users\Admin\code",
            "the host's home is not this machine's, even when the words match"
        );
        assert_eq!(
            tab_folder_line(&tab("/Users/max/proj", Some(Os::Mac)), viewer_home),
            "/Users/max"
        );
        assert_eq!(
            tab_folder_line(&tab("/home/max/proj", None), viewer_home),
            "/home/max",
            "a Linux host"
        );
        assert_eq!(
            tab_folder_line(&tab(r"D:\work\site", None), viewer_home),
            r"D:\work"
        );
        assert_eq!(
            tab_folder_line(&tab("~", Some(Os::Pc)), viewer_home),
            "~",
            "not named yet"
        );
        // A local tab still reads this machine's home as `~`.
        let local = Tab {
            remote: None,
            ..tab(
                &format!("{viewer_home}{}x", std::path::MAIN_SEPARATOR),
                None,
            )
        };
        assert_eq!(tab_folder_line(&local, viewer_home), "~");
    }

    fn switches(indicator: Indicator) -> Switches {
        Switches {
            indicator,
            done_on: true,
            question_on: true,
            failed_on: true,
            rainbow: true,
        }
    }

    /// What the hub would hold, as owned sets.
    #[derive(Default)]
    struct World {
        agents: HashSet<String>,
        working: HashSet<String>,
        question: HashSet<String>,
        failed: HashSet<String>,
        done: HashSet<String>,
        kinds: HashMap<String, DetectedAgent>,
        failed_kinds: HashMap<String, String>,
        asked: HashMap<String, String>,
    }

    impl World {
        fn rows<'a>(&'a self, sw: Switches, m: &'a UiMarks) -> AgentRows<'a> {
            AgentRows {
                sets: TabSets {
                    agents: &self.agents,
                    working: &self.working,
                    question: &self.question,
                    failed: &self.failed,
                    done: &self.done,
                },
                sw,
                marks: m,
                kinds: self.kinds.clone(),
                failed_kinds: self.failed_kinds.clone(),
                asked: self.asked.clone(),
                loading: HashSet::new(),
            }
        }
    }

    fn view_in(m: &TabModel, w: &World, sw: Switches) -> View {
        let marks = marks();
        let agent = w.rows(sw, &marks);
        let offsets = HashMap::new();
        build_view(&ViewInput {
            model: m,
            home: HOME,
            query: "",
            offsets: &offsets,
            carried: None,
            agent: &agent,
        })
    }

    const HOME: &str = r"C:\Users\Admin";

    fn model_of(paths: &[&str]) -> TabModel {
        let mut m = TabModel::empty(0);
        for p in paths {
            m.open_tab(p);
        }
        m
    }

    fn view_of(m: &TabModel, query: &str) -> View {
        let offsets = HashMap::new();
        let world = World::default();
        let marks = marks();
        let agent = world.rows(switches(Indicator::Ring), &marks);
        build_view(&ViewInput {
            model: m,
            home: HOME,
            query,
            offsets: &offsets,
            carried: None,
            agent: &agent,
        })
    }

    fn three() -> TabModel {
        model_of(&[r"C:\w\api", r"C:\w\web", r"D:\x\api"])
    }

    fn ids_of(m: &TabModel) -> Vec<String> {
        m.state.tabs.iter().map(|t| t.id.clone()).collect()
    }

    #[cfg(windows)]
    #[test]
    fn rows_carry_label_tip_folder_and_flags() {
        let m = three();
        let v = view_of(&m, "");
        let labels: Vec<&str> = v.rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["api - w", "web", "api - x"]);
        let tips: Vec<&str> = v.rows.iter().map(|r| r.tip.as_str()).collect();
        assert_eq!(tips, [r"C:\w\api", r"C:\w\web", r"D:\x\api"]);
        let folders: Vec<&str> = v.rows.iter().map(|r| r.folder.as_str()).collect();
        assert_eq!(folders, [r"C:\w", r"C:\w", r"D:\x"]);
        assert!(v.rows[2].active && !v.rows[0].active && !v.rows[1].active);
        assert!(v.rows.iter().all(|r| !r.loading && r.kept));
        assert!(v.has_tabs);
    }

    #[cfg(not(windows))]
    #[test]
    fn rows_carry_label_tip_folder_and_flags_posix() {
        let m = model_of(&["/w/api", "/w/web", "/x/api"]);
        let v = view_of(&m, "");
        let labels: Vec<&str> = v.rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["api - w", "web", "api - x"]);
        let tips: Vec<&str> = v.rows.iter().map(|r| r.tip.as_str()).collect();
        assert_eq!(tips, ["/w/api", "/w/web", "/x/api"]);
        let folders: Vec<&str> = v.rows.iter().map(|r| r.folder.as_str()).collect();
        assert_eq!(folders, ["/w", "/w", "/x"]);
        assert!(v.rows[2].active && !v.rows[0].active && !v.rows[1].active);
        assert!(v.rows.iter().all(|r| !r.loading && r.kept));
        assert!(v.has_tabs);
    }

    #[test]
    fn the_settings_tab_has_no_tip_or_folder() {
        let mut m = three();
        m.open_settings();
        let v = view_of(&m, "");
        let s = v.rows.iter().find(|r| r.settings).expect("settings row");
        assert_eq!(s.label, "Settings");
        assert_eq!(s.tip, "");
        assert_eq!(s.folder, "");
    }

    fn saved_two() -> SavedTabs {
        SavedTabs {
            tabs: vec![
                SavedTab {
                    chat: false,
                    name: None,
                    accounts: Vec::new(),
                    cwd: r"C:\a".into(),
                    agent: Some(AgentKind::Claude),
                    remote: None,
                    session: None,
                },
                SavedTab {
                    chat: false,
                    name: None,
                    accounts: Vec::new(),
                    cwd: r"C:\b".into(),
                    agent: None,
                    remote: None,
                    session: None,
                },
            ],
            active: 0,
            hidden: Vec::new(),
        }
    }

    #[test]
    fn a_placeholder_row_is_loading_only_for_an_agent() {
        let m = TabModel::boot(&saved_two(), 0);
        let v = view_of(&m, "");
        assert!(v.rows[0].loading);
        assert!(!v.rows[1].loading);
    }

    #[test]
    fn find_filters_without_reordering() {
        let m = model_of(&[r"C:\w\api", r"C:\w\web", r"C:\x\snap", r"C:\ap\zed"]);
        let v = view_of(&m, "ap");
        let kept: Vec<&str> = v
            .rows
            .iter()
            .filter(|r| r.kept)
            .map(|r| r.label.as_str())
            .collect();
        assert_eq!(kept, ["api", "snap", "zed"]);
        let order: Vec<&str> = v.rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(order, ["api", "web", "snap", "zed"]);
        let all = view_of(&m, "");
        assert!(all.rows.iter().all(|r| r.kept));
    }

    #[test]
    fn front_kind_follows_the_front_tab() {
        let empty = TabModel::empty(0);
        assert_eq!(view_of(&empty, "").front_kind, 3);
        let mut done = TabModel::empty(0);
        done.settle(&Restored {
            tabs: vec![],
            active: 0,
            hidden: Vec::new(),
        });
        assert_eq!(view_of(&done, "").front_kind, 2);
        let mut s = three();
        s.open_settings();
        assert_eq!(view_of(&s, "").front_kind, 1);
        let placeholder = TabModel::boot(&saved_two(), 0);
        assert_eq!(view_of(&placeholder, "").front_kind, 3);
        assert_eq!(view_of(&three(), "").front_kind, 0);
    }

    /// Four rows from 100 down, as the list draws them.
    fn four_rows() -> Vec<Lane> {
        let row = crate::tab_groups::SlotIn {
            kept: true,
            ..Default::default()
        };
        crate::tab_groups::card_lanes(&crate::tab_groups::slots(&[row; 4], 100.0, 1.0))
    }

    #[test]
    fn dragging_the_second_tab_up_past_the_first_drops_in_slot_zero() {
        let mut d = SideDrag::new();
        assert!(d.press("b", 1, 160.0, four_rows(), (100.0, 300.0), false));
        // Row 1 is at 150: 60 px up it stops at the list's top (100), past the first row's middle (123).
        d.moved(100.0);
        assert_eq!(d.carried().as_deref(), Some("b"));
        assert_eq!(d.drop_at(), Some(0));
        assert_eq!(
            d.release(),
            Release::Drop {
                id: "b".into(),
                slot: 0
            }
        );
    }

    #[test]
    fn a_press_without_travel_is_a_pick_and_a_two_pixel_wobble_too() {
        let mut d = SideDrag::new();
        d.press("b", 1, 160.0, four_rows(), (100.0, 300.0), false);
        assert_eq!(d.release(), Release::Pick);
        d.press("b", 1, 160.0, four_rows(), (100.0, 300.0), false);
        d.moved(162.0);
        assert!(!d.carrying());
        assert_eq!(d.carried(), None);
        assert_eq!(d.release(), Release::Pick);
    }

    #[test]
    fn sidebar_lanes_step_by_fifty() {
        let mut d = SideDrag::new();
        assert!(d.press("b", 1, 160.0, four_rows(), (100.0, 300.0), false));
        d.moved(220.0);
        assert!(d.carrying());
        // 60 px down puts the row's lower edge (256) past the next row's middle (223) and short of
        // the one after (273): in front of row 3 in `reorder_tabs` terms (the plan's table says
        // Some(2), which would be "stay put" for row 1; the lanes make it 3).
        assert_eq!(d.drop_at(), Some(3));
        let ids: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        let off = d.offsets(&ids);
        assert_eq!(off["b"], 60.0);
        assert_eq!(off["c"], -46.0);
        assert_eq!(off["a"], 0.0);
        assert_eq!(
            d.release(),
            Release::Drop {
                id: "b".into(),
                slot: 3
            }
        );
    }

    #[test]
    fn a_sidebar_drag_is_refused_while_the_find_query_is_typed() {
        let mut d = SideDrag::new();
        assert!(!d.press("b", 1, 160.0, four_rows(), (100.0, 300.0), true));
        assert!(!d.carrying());
        assert_eq!(d.release(), Release::Nothing);
    }

    fn row(id: &str, offset: f32) -> RowData {
        RowData {
            id: id.into(),
            label: id.into(),
            tip: String::new(),
            folder: String::new(),
            settings: false,
            active: false,
            loading: false,
            kept: true,
            offset_css: offset,
            carried: false,
            agent: 0,
            machine: 0,
            motion: 0,
            mark_state: 0,
            mark_kind: 0,
            mark_color: slint::Color::from_argb_u8(0, 0, 0, 0),
            mark_rainbow: false,
            chips: RowChips::default(),
            hover: Vec::new(),
            git: Default::default(),
            line: RowLine::Folder,
            group: Default::default(),
        }
    }

    /// Remote sessions PR 7: a remote tab's row names its machine's system (its logo) and its tooltip its machine; a
    /// local tab has none.
    #[test]
    fn a_remote_tabs_row_carries_its_machines_logo_and_name() {
        use flare_tabs::tabs::{MachineTag, Os};
        let tag = |kind| MachineTag {
            id: "m".into(),
            name: "Mac Mini".into(),
            kind,
        };
        assert_eq!(machine_int(None), 0);
        assert_eq!(machine_int(Some(&tag(Some(Os::Mac)))), 1);
        assert_eq!(machine_int(Some(&tag(Some(Os::Pc)))), 2);
        assert_eq!(machine_int(Some(&tag(None))), 3);
        let mut m = TabModel::empty(0);
        m.open_tab(r"C:\w\local");
        m.open_remote_tab(
            tag(Some(Os::Mac)),
            "/Users/max/flare",
            flare_term::remote_pty::RemoteLive::default(),
        );
        let offsets = HashMap::new();
        let none = HashSet::new();
        let black = slint::Color::from_rgb_u8(0, 0, 0);
        let marks = crate::mark_colours::UiMarks {
            working: black,
            finished: black,
            question: black,
            failed: black,
            rainbow: Vec::new(),
            ink: black,
        };
        let agent = AgentRows {
            sets: TabSets {
                agents: &none,
                working: &none,
                question: &none,
                failed: &none,
                done: &none,
            },
            sw: Switches {
                indicator: flare_agent::tab_mark::Indicator::Ring,
                done_on: true,
                question_on: true,
                failed_on: true,
                rainbow: true,
            },
            marks: &marks,
            kinds: HashMap::new(),
            failed_kinds: HashMap::new(),
            asked: HashMap::new(),
            loading: HashSet::new(),
        };
        let view = build_view(&ViewInput {
            model: &m,
            home: r"C:\Users\Admin",
            query: "",
            offsets: &offsets,
            carried: None,
            agent: &agent,
        });
        assert_eq!(view.rows[0].machine, 0);
        assert_eq!(view.rows[1].machine, 1);
        assert_eq!(view.rows[1].tip, "Mac Mini: /Users/max/flare");
        assert_eq!(to_slint_row(&view.rows[1]).machine, 1);
    }

    /// Owner decision 2026-10-26: a working agent's tab wears its agent's pick; a tab that does not work, a shell, the
    /// Settings tab and an agent nobody picked for stand still.
    #[test]
    fn only_a_working_agents_tab_wears_its_agents_motion() {
        use flare_agent::icon_motion::IconMotion;
        let mut picks = MotionPicks::new();
        picks.set(AgentKind::Claude, "p", IconMotion::HopBlink);
        picks.set(AgentKind::Agy, "p", IconMotion::RainbowFlow);
        let with = |agent: i32, state: i32| {
            let mut r = row("t", 0.0);
            r.agent = agent;
            r.mark_state = state;
            r.motion = 9;
            r
        };
        let mut rows = vec![
            with(1, 1),
            with(1, 0),
            with(1, 2),
            with(1, 3),
            with(2, 1),
            with(3, 1),
            with(0, 1),
        ];
        rows.push({
            let mut s = with(1, 1);
            s.settings = true;
            s
        });
        wear_motions(&mut rows, &picks);
        let got: Vec<i32> = rows.iter().map(|r| r.motion).collect();
        assert_eq!(
            got,
            [
                IconMotion::HopBlink.code(),
                0,
                0,
                0,
                0,
                IconMotion::RainbowFlow.code(),
                0,
                0
            ]
        );
        assert_eq!(to_slint_row(&rows[0]).motion, IconMotion::HopBlink.code());
        // The pick goes: the tab stands still at the next refresh.
        picks.clear_plugin("p");
        wear_motions(&mut rows, &picks);
        assert!(rows.iter().all(|r| r.motion == 0));
    }

    /// Rule 1818: "Agent animations" with no pick moves the working agents' tabs only, each in its own motion.
    #[test]
    fn the_built_in_animations_move_only_a_working_agents_tab() {
        use flare_agent::icon_motion::IconMotion;
        let mut picks = MotionPicks::new();
        picks.set_builtin(true);
        let with = |agent: i32, state: i32, settings: bool| {
            let mut r = row("t", 0.0);
            (r.agent, r.mark_state, r.settings) = (agent, state, settings);
            r
        };
        let mut rows = vec![
            with(1, 1, false),
            with(2, 1, false),
            with(3, 1, false),
            with(1, 0, false),
            with(1, 2, false),
            with(1, 3, false),
            with(0, 1, false),
            with(1, 1, true),
        ];
        wear_motions(&mut rows, &picks);
        let got: Vec<i32> = rows.iter().map(|r| r.motion).collect();
        let (c, x, a) = (
            IconMotion::HopBlink.code(),
            IconMotion::SpinFade.code(),
            IconMotion::RainbowFlow.code(),
        );
        assert_eq!(got, [c, x, a, 0, 0, 0, 0, 0]);
    }

    /// Rule 1819: each choice of the second line, and the folder where nothing better is known. The folder itself never
    /// changes: Dictation reads it.
    #[test]
    fn the_second_line_shows_the_choice_or_the_folder() {
        let agent_row = |id: &str, agent: i32| {
            let mut r = row(id, 0.0);
            (r.agent, r.folder) = (agent, format!("~/{id}"));
            r
        };
        let mut settings = agent_row("settings", 1);
        settings.settings = true;
        let mut rows = vec![
            agent_row("claude", 1),
            agent_row("unread", 1),
            agent_row("codex", 2),
            agent_row("shell", 0),
            settings,
        ];
        let folders: Vec<String> = rows.iter().map(|r| r.folder.clone()).collect();
        let context = |id: &str| (id != "unread").then_some(62);
        let known = About {
            model: Some("Opus 5.6".to_string()),
            effort: Some("high".to_string()),
        };
        let about = |id: &str| (id != "unread").then_some(&known);
        let branch = |id: &str| (id != "shell").then(|| format!("feat/{id}"));
        let text = |s: &str| RowLine::Text(s.to_string());
        let f = || RowLine::Folder;
        for (choice, want) in [
            (TabLine::Context, [RowLine::Bar(62), f(), f(), f(), f()]),
            (TabLine::Model, [text("Opus 5.6"), f(), f(), f(), f()]),
            (TabLine::Effort, [text("High effort"), f(), f(), f(), f()]),
            (
                TabLine::Branch,
                [
                    text("feat/claude"),
                    text("feat/unread"),
                    text("feat/codex"),
                    f(),
                    f(),
                ],
            ),
            (
                TabLine::Hidden,
                [
                    RowLine::Hidden,
                    RowLine::Hidden,
                    RowLine::Hidden,
                    RowLine::Hidden,
                    f(),
                ],
            ),
            (TabLine::Path, [f(), f(), f(), f(), f()]),
        ] {
            wear_line(&mut rows, choice, &context, &about, &branch);
            let got: Vec<RowLine> = rows.iter().map(|r| r.line.clone()).collect();
            assert_eq!(got, want, "{choice:?}");
            assert!(rows.iter().map(|r| &r.folder).eq(&folders), "{choice:?}");
        }
        for (level, want) in [("xhigh", "Extra high effort"), ("42", "42 effort")] {
            assert_eq!(effort_words(level), want);
        }
        let mut r = row("a", 0.0);
        for (line, want) in [
            (RowLine::Folder, (0, "", 0)),
            (text("main"), (1, "main", 0)),
            (RowLine::Bar(7), (2, "", 7)),
            (RowLine::Hidden, (3, "", 0)),
        ] {
            r.line = line;
            let s = to_slint_row(&r);
            assert_eq!((s.line_kind, s.line.as_str(), s.line_pct), want);
        }
    }

    #[test]
    fn sync_rows_updates_in_place_and_only_grows_or_shrinks_at_the_end() {
        let target = slint::VecModel::<crate::TabRow>::default();
        let three = [row("a", 0.0), row("b", 0.0), row("c", 0.0)];
        sync_rows(&target, &three);
        assert_eq!(target.row_count(), 3);
        let before: Vec<crate::TabRow> = (0..3).map(|i| target.row_data(i).unwrap()).collect();
        let moved = [row("a", 0.0), row("b", 12.5), row("c", 0.0)];
        sync_rows(&target, &moved);
        assert_eq!(target.row_count(), 3);
        assert_eq!(target.row_data(1).unwrap().offset, 12.5);
        assert_eq!(target.row_data(0).unwrap(), before[0]);
        assert_eq!(target.row_data(2).unwrap(), before[2]);
        let five = [
            row("a", 0.0),
            row("b", 12.5),
            row("c", 0.0),
            row("d", 0.0),
            row("e", 0.0),
        ];
        sync_rows(&target, &five);
        assert_eq!(target.row_count(), 5);
        assert_eq!(target.row_data(1).unwrap().offset, 12.5);
        sync_rows(&target, &five[..2]);
        assert_eq!(target.row_count(), 2);
        assert_eq!(target.row_data(1).unwrap().id, "b");
    }

    fn one_tab_world(state: &str) -> (TabModel, String, World) {
        let m = model_of(&[r"C:\a"]);
        let id = ids_of(&m)[0].clone();
        let mut w = World::default();
        w.agents.insert(id.clone());
        match state {
            "working" => w.working.insert(id.clone()),
            "question" => w.question.insert(id.clone()),
            "done" => w.done.insert(id.clone()),
            _ => w.failed.insert(id.clone()),
        };
        (m, id, w)
    }

    #[test]
    fn a_working_tab_gets_a_ring_mark_row_under_ring_and_a_run_bar_under_bar() {
        let (m, _, w) = one_tab_world("working");
        let r = view_in(&m, &w, switches(Indicator::Ring)).rows.remove(0);
        assert_eq!((r.mark_kind, r.mark_state), (1, 1));
        let r = view_in(&m, &w, switches(Indicator::Bar)).rows.remove(0);
        assert_eq!((r.mark_kind, r.mark_state), (3, 1));
        assert_eq!(r.mark_color, rgb(WORKING));
        assert!(!r.mark_rainbow);

        let (m, _, w) = one_tab_world("question");
        let r = view_in(&m, &w, switches(Indicator::Ring)).rows.remove(0);
        assert_eq!((r.mark_kind, r.mark_state), (1, 2));
        let r = view_in(&m, &w, switches(Indicator::Bar)).rows.remove(0);
        assert_eq!((r.mark_kind, r.mark_state), (2, 2));
        assert_eq!(r.mark_color, rgb(QUESTION));

        let (m, _, w) = one_tab_world("done");
        let r = view_in(&m, &w, switches(Indicator::Bar)).rows.remove(0);
        assert_eq!((r.mark_kind, r.mark_state), (2, 3));
        assert!(
            r.mark_rainbow,
            "a finished line flows when the rainbow is on"
        );
        let mut sw = switches(Indicator::Bar);
        sw.rainbow = false;
        let r = view_in(&m, &w, sw).rows.remove(0);
        assert!(!r.mark_rainbow);
        assert_eq!(r.mark_color, rgb(DONE));

        let (m, _, w) = one_tab_world("failed");
        let r = view_in(&m, &w, switches(Indicator::Ring)).rows.remove(0);
        assert_eq!((r.mark_kind, r.mark_state), (1, 4));
        assert_eq!(r.mark_color, rgb(FAILED));

        let plain = view_of(&three(), "");
        assert!(
            plain
                .rows
                .iter()
                .all(|r| r.mark_kind == 0 && r.mark_state == 0)
        );
    }

    #[test]
    fn the_switches_hide_their_marks() {
        let (m, _, w) = one_tab_world("question");
        let mut sw = switches(Indicator::Ring);
        sw.question_on = false;
        let r = view_in(&m, &w, sw).rows.remove(0);
        assert_eq!((r.mark_kind, r.mark_state), (0, 0));
        assert_eq!(r.mark_color.alpha(), 0);

        // Failed off: the tab shows finished when it is also in done.
        let (m, id, mut w) = one_tab_world("failed");
        w.done.insert(id);
        let mut sw = switches(Indicator::Ring);
        sw.failed_on = false;
        let r = view_in(&m, &w, sw).rows.remove(0);
        assert_eq!(r.mark_state, 3);
        // Done off too: none.
        sw.done_on = false;
        let r = view_in(&m, &w, sw).rows.remove(0);
        assert_eq!(r.mark_state, 0);
    }

    fn decor_of(f: impl FnOnce(&mut Decors)) -> Decors {
        let mut d = Decors::default();
        f(&mut d);
        d
    }

    #[test]
    fn a_decorated_row_carries_its_chips_and_tooltip_lines() {
        use flare_tabs::decor::Tone;
        let m = three();
        let mut v = view_of(&m, "");
        let id = v.rows[0].id.clone();
        let decor = decor_of(|d| {
            d.set_badge(
                &id,
                Source::Agent,
                "call-me",
                "phone",
                "Call-me is on",
                Tone::Accent,
            )
            .unwrap();
            d.set_progress(&id, Source::Agent, "progress", Some(0.5), "Build");
        });
        // The row shows Claude, so the agent's lines say "Claude".
        v.rows[0].agent = 1;
        decorate(&mut v.rows, &decor);
        let r = &v.rows[0];
        assert_eq!(r.chips.prog, 0.5);
        assert_eq!(r.chips.count, 1);
        assert_eq!(
            (r.chips.chip1.0.as_str(), r.chips.chip1.1),
            (crate::menus_ui::glyph_path("badge-phone"), 1)
        );
        assert_eq!((r.chips.chip2.0.as_str(), r.chips.chip2.1), ("", 0));
        assert_eq!(
            r.tip,
            "C:\\w\\api\nClaude: Build 50%\nClaude: Call-me is on"
        );
        // The others are untouched.
        assert_eq!(v.rows[1].chips, RowChips::default());
        assert_eq!(v.rows[1].tip, "C:\\w\\web");
        // The Slint row carries the same, flat.
        let s = to_slint_row(r);
        assert_eq!((s.chip_count, s.prog, s.chip1_tone), (1, 0.5, 1));
        assert_eq!(
            s.chip1_cmd.as_str(),
            crate::menus_ui::glyph_path("badge-phone")
        );
        // A plain row says "no progress".
        assert_eq!(to_slint_row(&v.rows[1]).prog, -1.0);
    }

    /// A plugin's badge draws its own icon's path in the chip and its tooltip line starts with the plugin's name.
    #[test]
    fn a_plugins_badge_draws_its_own_icon_and_says_its_name() {
        let m = three();
        let mut v = view_of(&m, "");
        let id = v.rows[0].id.clone();
        let p = || Source::Plugin("badger".to_string());
        let decor = decor_of(|d| {
            d.set_badge(
                &id,
                p(),
                "seen",
                "tick",
                "Seen",
                flare_tabs::decor::Tone::Ink,
            )
            .unwrap();
        });
        decorate_with(
            &mut v.rows,
            &decor,
            &|plugin, icon| (plugin == "badger" && icon == "tick").then(|| "M4 12l5 5L20 6".into()),
            &|plugin| format!("The {plugin}"),
        );
        let r = &v.rows[0];
        assert_eq!(r.chips.chip1.0, "M4 12l5 5L20 6");
        assert!(r.tip.ends_with("\nThe badger: Seen"), "{}", r.tip);
        // An icon nobody declares draws nothing, and without the plugins' words the id names it.
        let decor = decor_of(|d| {
            d.set_badge(&id, p(), "seen", "gone", "", flare_tabs::decor::Tone::Ink)
                .unwrap();
        });
        let mut v = view_of(&m, "");
        decorate(&mut v.rows, &decor);
        assert_eq!(v.rows[0].chips.chip1.0, "");
        assert!(
            v.rows[0].tip.ends_with("\nbadger: gone"),
            "{}",
            v.rows[0].tip
        );
    }

    /// A row that shows no Claude (another agent, say) never names Claude in its tooltip.
    #[test]
    fn a_row_with_no_claude_names_no_claude_in_the_tooltip() {
        let m = three();
        let mut v = view_of(&m, "");
        v.rows[0].agent = 0;
        let id = v.rows[0].id.clone();
        let decor = decor_of(|d| {
            d.set_badge(
                &id,
                Source::Agent,
                "k",
                "star",
                "Hi",
                flare_tabs::decor::Tone::Ink,
            )
            .unwrap();
        });
        decorate(&mut v.rows, &decor);
        let tip = &v.rows[0].tip;
        assert!(tip.ends_with("\nAgent: Hi"), "{tip}");
        assert!(!tip.contains("Claude"), "{tip}");
    }

    #[test]
    fn a_codex_tab_names_its_agent_in_the_tooltip() {
        let m = three();
        let mut v = view_of(&m, "");
        v.rows[0].agent = 2;
        let id = v.rows[0].id.clone();
        let decor = decor_of(|d| {
            d.set_badge(
                &id,
                Source::Agent,
                "k",
                "star",
                "",
                flare_tabs::decor::Tone::Ink,
            )
            .unwrap();
        });
        decorate(&mut v.rows, &decor);
        assert!(
            v.rows[0].tip.ends_with("\nCodex: star"),
            "{}",
            v.rows[0].tip
        );
    }

    #[test]
    fn a_failed_tab_tooltip_carries_the_kind() {
        let (m, id, mut w) = one_tab_world("failed");
        w.failed_kinds.insert(id.clone(), "rate_limit".into());
        let r = view_in(&m, &w, switches(Indicator::Ring)).rows.remove(0);
        assert_eq!(r.tip, "C:\\a\nFailed: rate limit");
        w.failed_kinds.clear();
        let r = view_in(&m, &w, switches(Indicator::Ring)).rows.remove(0);
        assert_eq!(r.tip, "C:\\a\nFailed");
        // A tab that is not failed keeps its plain path.
        let (m, _, w) = one_tab_world("done");
        let r = view_in(&m, &w, switches(Indicator::Ring)).rows.remove(0);
        assert_eq!(r.tip, "C:\\a");
        // The Settings tab has none.
        let mut m = three();
        m.open_settings();
        let v = view_in(&m, &World::default(), switches(Indicator::Ring));
        assert_eq!(v.rows.iter().find(|r| r.settings).unwrap().tip, "");
    }

    /// Issue #393: the tooltip of a tab that asks names the question, for a local and a remote tab alike, as one clean
    /// line; it says only "Question" while the words are not known, and nothing with the question mark turned off.
    #[test]
    fn an_asking_tabs_tooltip_names_the_question_local_or_remote() {
        let mut m = model_of(&[r"C:\a"]);
        m.open_remote_tab(
            flare_tabs::tabs::MachineTag {
                id: "m".into(),
                name: "Mac Mini".into(),
                kind: None,
            },
            "/srv/p",
            flare_term::remote_pty::RemoteLive::default(),
        );
        let ids = ids_of(&m);
        let mut w = World::default();
        for id in &ids {
            w.agents.insert(id.clone());
            w.question.insert(id.clone());
        }
        let tips = |w: &World, sw: Switches| -> Vec<String> {
            view_in(&m, w, sw).rows.into_iter().map(|r| r.tip).collect()
        };
        let on = switches(Indicator::Ring);
        let plain = ["C:\\a", "Mac Mini: /srv/p"];
        assert_eq!(tips(&w, on), plain.map(|p| format!("{p}\nQuestion")));
        for id in &ids {
            w.asked
                .insert(id.clone(), "Do you want\nto proceed?\u{202e}".into());
        }
        assert_eq!(
            tips(&w, on),
            plain.map(|p| format!("{p}\nQuestion: Do you want to proceed?"))
        );
        let off = Switches {
            question_on: false,
            ..on
        };
        assert_eq!(tips(&w, off), plain);
        w.asked.insert(ids[1].clone(), "long ".repeat(100));
        let long = tips(&w, on).remove(1);
        assert!(long.chars().count() < 200 && long.ends_with('\u{2026}'));
        // Work under the question outranks it: no question mark, no question line.
        w.working.extend(ids.iter().cloned());
        assert_eq!(tips(&w, on), plain);
        assert_eq!(question_tip("", None), "Question", "no folder known");
    }

    #[test]
    fn the_icon_follows_the_agent_only_while_present() {
        let m = model_of(&[r"C:\a"]);
        let id = ids_of(&m)[0].clone();
        let mut w = World::default();
        w.kinds.insert(id.clone(), DetectedAgent::Claude);
        let agent_of = |w: &World| view_in(&m, w, switches(Indicator::Ring)).rows[0].agent;
        assert_eq!(agent_of(&w), 0, "a Claude kind without a present agent");
        w.agents.insert(id.clone());
        assert_eq!(agent_of(&w), 1);
        w.kinds.insert(id.clone(), DetectedAgent::Codex);
        assert_eq!(agent_of(&w), 2);
        w.kinds.insert(id.clone(), DetectedAgent::Agy);
        assert_eq!(agent_of(&w), 3);
        w.kinds.insert(id, DetectedAgent::Other);
        assert_eq!(agent_of(&w), 0);
        let mut m = three();
        m.open_settings();
        let v = view_in(&m, &World::default(), switches(Indicator::Ring));
        assert_eq!(v.rows.iter().find(|r| r.settings).unwrap().agent, 0);
    }
}
