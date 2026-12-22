//! rows, strip layout, the strip and sidebar drag (Task 26).
//!
//! Sources: `TabStrip.tsx`, `TabSidebar.tsx`, `tabList.ts`, `useTabReorder.ts`, `App.tsx`
//! (`tabProps`). Everything here is pure except [`to_slint_row`] and [`sync_rows`], which are the
//! one edge where a row meets Slint.
#![allow(dead_code)] // the controller (Task 30) is the caller

use crate::mark_colours::{UiMarks, colour_of};
use crate::usage_feed::About;
use flare_agent::icon::{IconKind, icon_kind};
use flare_agent::icon_motion::MotionPicks;
use flare_agent::kinds::{AgentKind, DetectedAgent};
use flare_agent::tab_look::{Switches, TabSets, tab_look, tab_title};
use flare_agent::tab_mark::{MarkColour, MarkPlace, MarkState};
use flare_settings::tab_line::TabLine;
use flare_tabs::decor::{Badge, Decors, MAX_DRAWN, Source, progress_code, room_for};
use flare_tabs::model::TabModel;
use flare_tabs::sidebar_rows::{PathRules, find_keeps, folder_line, folder_line_by};
use flare_tabs::strip_layout::{layout_strip_with, room_for_plan};
use flare_tabs::strip_plan::{MORE_BUTTON, StripSlot, more_button_css, plan_strip};
use flare_tabs::tab_drag::{Axis, Release, TabDrag};
use flare_tabs::tab_drop::Lane;
use flare_tabs::tabs::{Pending, TabKind};
use slint::Model;
use std::collections::{HashMap, HashSet};

/// The pitch and height of a sidebar row, in css pixels.
const SIDE_PITCH: f64 = 50.0;
const SIDE_ROW_H: f64 = 46.0;

/// What a tab that needs you says it needs (M6 colours them; M3 never has any).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkRole {
    Working,
    Done,
    Question,
    Failed,
}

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

/// One tab as the strip, the sidebar and the +N list draw it.
#[derive(Clone, Debug, PartialEq)]
pub struct RowData {
    pub id: String,
    pub label: String,
    pub tip: String,
    pub folder: String,
    pub settings: bool,
    pub active: bool,
    pub loading: bool,
    /// 0 named, 1 icon, 2 hidden.
    pub mode: i32,
    pub x: i32,
    pub w: i32,
    pub kept: bool,
    pub offset_css: f32,
    pub carried: bool,
    /// What this tab needs from you, if anything (the +N list sorts by it, the dots show it).
    pub need: Option<MarkRole>,
    /// 0 shell, 1 claude, 2 codex, 3 agy (the tab icon).
    pub agent: i32,
    /// The machine a remote tab runs on (remote sessions PR 7): 0 this one, 1 a Mac, 2 a PC, 3 a machine of a system
    /// not known. A Mac or a PC draws its logo (vertical: before the folder; horizontal: before the end).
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
    /// How many chips the strip has room for on this tab (0 to 2).
    pub room: i32,
}

impl Default for RowChips {
    fn default() -> Self {
        Self {
            chip1: (String::new(), 0),
            chip2: (String::new(), 0),
            count: 0,
            prog: -1.0,
            room: 0,
        }
    }
}

/// One dot on the +N button: the hidden tab's need, wearing the look's colour for it (a state
/// whose switch is off draws a transparent dot).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dot {
    pub role: MarkRole,
    pub colour: slint::Color,
}

/// The +N button, the + button and the dots on the +N button.
#[derive(Clone, Debug, PartialEq)]
pub struct GeomData {
    pub more_x: i32,
    pub more_w: i32,
    pub plus_x: i32,
    pub plus_w: i32,
    pub more_count: i32,
    pub dots: Vec<Dot>,
}

/// What the agent indicator says about the tabs (borrowed from the hub for one `build_view`).
pub struct AgentRows<'a> {
    pub sets: TabSets<'a>,
    pub sw: Switches,
    pub marks: &'a UiMarks,
    pub kinds: HashMap<String, DetectedAgent>,
    pub failed_kinds: HashMap<String, String>,
    /// Tabs coming back to an agent that the model does not know about yet.
    pub loading: HashSet<String>,
}

fn role_of(state: MarkState) -> MarkRole {
    match state {
        MarkState::Working => MarkRole::Working,
        MarkState::Done => MarkRole::Done,
        MarkState::Question => MarkRole::Question,
        MarkState::Failed => MarkRole::Failed,
    }
}

/// The `needs` of the strip: the done, question and failed tabs, RAW (before the switches). A
/// tab's role is its look's state when it has one, else the highest raw set it is in (question,
/// failed, done).
pub fn needs_of<'i>(
    ids: impl Iterator<Item = &'i str>,
    agent: &AgentRows<'_>,
) -> HashMap<String, MarkRole> {
    let mut out = HashMap::new();
    for id in ids {
        let (q, f, d) = (
            agent.sets.question.contains(id),
            agent.sets.failed.contains(id),
            agent.sets.done.contains(id),
        );
        if !(q || f || d) {
            continue;
        }
        let role = match tab_look(id, &agent.sets, &agent.sw).state {
            Some(state) => role_of(state),
            None if q => MarkRole::Question,
            None if f => MarkRole::Failed,
            None => MarkRole::Done,
        };
        out.insert(id.to_string(), role);
    }
    out
}

pub struct ViewInput<'a> {
    pub model: &'a TabModel,
    pub home: &'a str,
    pub query: &'a str,
    pub strip_phys: i32,
    pub scale: f64,
    pub needs: &'a HashMap<String, MarkRole>,
    pub agent: &'a AgentRows<'a>,
    pub offsets: &'a HashMap<String, f32>,
    pub carried: Option<&'a str>,
}

pub struct View {
    pub rows: Vec<RowData>,
    pub geom: GeomData,
    pub has_tabs: bool,
    pub front_kind: i32,
}

/// Most dots the +N button shows.
const MAX_DOTS: usize = 4;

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

/// label: tab_labels; tip: the folder path (Settings: ""); folder: tab_folder_line (Settings: "");
/// kept: find_keeps, or true when no query (the order never changes); loading: pending is an
/// agent; mode/x/w: plan_strip then layout_strip; dots: the roles of up to four hidden `needs`
/// tabs, in strip order. front_kind: nothing in front: 2 (start screen) once `restore_done`,
/// else 3; Settings 1; a placeholder 3; else 0.
pub fn build_view(inp: &ViewInput) -> View {
    let scale = if inp.scale.is_nan() || inp.scale <= 0.0 {
        1.0
    } else {
        inp.scale
    };
    let tabs = &inp.model.state.tabs;
    let active_id = inp.model.state.active_id.as_deref();
    let labels = inp.model.labels();
    let ids: Vec<String> = tabs.iter().map(|t| t.id.clone()).collect();
    let needy: HashSet<String> = inp.needs.keys().cloned().collect();
    let room = room_for_plan(f64::from(inp.strip_phys) / scale);
    // The +N button grows with its dots (Prism Terminal sizes it by its content): the plan is made
    // again with that much less room, once, so the strip still fits.
    let more_of = |plan: &[StripSlot]| {
        let hidden = ids
            .iter()
            .zip(plan)
            .filter(|(_, s)| **s == StripSlot::Hidden);
        let dots = hidden.clone().filter(|(id, _)| needy.contains(*id)).count();
        more_button_css(hidden.count(), dots)
    };
    let mut plan = plan_strip(&ids, active_id, &needy, room);
    let mut more_css = more_of(&plan);
    if more_css > MORE_BUTTON {
        plan = plan_strip(&ids, active_id, &needy, room - (more_css - MORE_BUTTON));
        more_css = more_of(&plan);
    }
    let layout = layout_strip_with(&plan, inp.strip_phys, scale, more_css);

    let mut rows = Vec::with_capacity(tabs.len());
    for (i, tab) in tabs.iter().enumerate() {
        let settings = tab.kind == TabKind::Settings;
        let slot = layout.slots.get(i).copied().flatten();
        let mode = match plan[i] {
            StripSlot::Full => 0,
            StripSlot::Icon => 1,
            StripSlot::Hidden => 2,
        };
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
            mode,
            x: slot.map_or(0, |s| s.x),
            w: slot.map_or(0, |s| s.w),
            kept: inp.query.trim().is_empty() || find_keeps(inp.query, &labels[i], &tab.cwd),
            offset_css: inp.offsets.get(&tab.id).copied().unwrap_or(0.0),
            carried: inp.carried == Some(tab.id.as_str()),
            need: inp.needs.get(&tab.id).copied(),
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
        });
    }

    let dots: Vec<Dot> = rows
        .iter()
        .filter(|r| r.mode == 2)
        .filter_map(|r| {
            r.need.map(|role| Dot {
                role,
                colour: r.mark_color,
            })
        })
        .take(MAX_DOTS)
        .collect();
    let geom = GeomData {
        more_x: layout.more.map_or(0, |s| s.x),
        more_w: layout.more.map_or(0, |s| s.w),
        plus_x: layout.plus.x,
        plus_w: layout.plus.w,
        more_count: rows.iter().filter(|r| r.mode == 2).count() as i32,
        dots,
    };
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
        geom,
        front_kind,
    }
}

/// Puts each tab's badges and progress on its row: the chips it draws (the progress first, then one badge per
/// source, at most two), how many of them the strip has room for at the tab's width, and one tooltip line for every
/// piece, each naming who set it ("Claude" or "Codex" for the tab's agent, "Agent" for any other). A tab with no decor keeps its row.
pub fn decorate(rows: &mut [RowData], decor: &Decors, scale: f64) {
    decorate_with(rows, decor, scale, &|_, _| None, &|id| id.to_string());
}

/// [`decorate`], with what the plugins say: the path of a plugin's own icon (`icon_of(plugin, name)`, from its
/// `contributes.icons`) and the name its tooltip lines start with (`name_of(plugin)`).
pub fn decorate_with(
    rows: &mut [RowData],
    decor: &Decors,
    scale: f64,
    icon_of: &dyn Fn(&str, &str) -> Option<String>,
    name_of: &dyn Fn(&str) -> String,
) {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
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
            room: room_for(f64::from(r.w) / scale, r.mode == 0) as i32,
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

/// The row's machine: 0 this one, 1 a Mac, 2 a PC, 3 a remote machine of a system not known.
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
    crate::TabRow {
        id: row.id.as_str().into(),
        label: row.label.as_str().into(),
        tip: row.tip.as_str().into(),
        folder: row.folder.as_str().into(),
        settings: row.settings,
        active: row.active,
        loading: row.loading,
        mode: row.mode,
        x: row.x,
        w: row.w,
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
        chip_room: row.chips.room,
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

/// The drag of a tab along the strip.
pub struct StripDrag {
    drag: TabDrag,
}

impl Default for StripDrag {
    fn default() -> Self {
        Self::new()
    }
}

impl StripDrag {
    pub fn new() -> Self {
        Self {
            drag: TabDrag::new(Axis::X),
        }
    }

    /// `row_index` = the row's index in `view.rows` (Slint's `for` index); this converts it to the
    /// index among the DRAWN tabs (hidden rows have no lane). Lanes are every drawn slot in WINDOW
    /// css pixels (`origin_css + slot.x / scale`); the container is the strip's width from the
    /// origin. Returns whether a press was taken.
    #[allow(clippy::too_many_arguments)]
    pub fn press(
        &mut self,
        id: &str,
        row_index: usize,
        pointer_x_css: f64,
        origin_css: f64,
        view: &View,
        strip_phys: i32,
        scale: f64,
    ) -> bool {
        let scale = if scale.is_nan() || scale <= 0.0 {
            1.0
        } else {
            scale
        };
        let Some(row) = view.rows.get(row_index) else {
            return false;
        };
        if row.mode == 2 || row.id != id {
            return false;
        }
        let drawn: Vec<&RowData> = view.rows.iter().filter(|r| r.mode != 2).collect();
        let Some(index) = drawn.iter().position(|r| r.id == id) else {
            return false;
        };
        let lanes: Vec<Lane> = drawn
            .iter()
            .map(|r| {
                let left = origin_css + f64::from(r.x) / scale;
                let width = f64::from(r.w) / scale;
                Lane {
                    left,
                    width,
                    mid: left + width / 2.0,
                }
            })
            .collect();
        let container = (origin_css, origin_css + f64::from(strip_phys) / scale);
        self.drag
            .press(id, index, pointer_x_css, lanes, container, false)
    }

    pub fn moved(&mut self, pointer_x_css: f64) {
        self.drag.moved(pointer_x_css);
    }

    pub fn release(&mut self) -> Release {
        self.drag.release()
    }

    pub fn cancel(&mut self) {
        self.drag.cancel();
    }

    /// `TabDrag::offset` per drawn row, in css pixels.
    pub fn offsets(&self, view: &View) -> HashMap<String, f32> {
        view.rows
            .iter()
            .filter(|r| r.mode != 2)
            .enumerate()
            .map(|(i, r)| (r.id.clone(), self.drag.offset(&r.id, i) as f32))
            .collect()
    }

    /// The id of the tab being carried, once the pointer has travelled past the slop.
    pub fn carried(&self) -> Option<String> {
        self.drag.carry().filter(|c| c.live).map(|c| c.id.clone())
    }

    pub fn carrying(&self) -> bool {
        self.drag.carry().is_some_and(|c| c.live)
    }

    /// The slot being aimed at, translated from the drawn index to the model's tab index.
    pub fn drop_index_in_model(&self, model: &TabModel, view: &View) -> Option<usize> {
        if !self.carrying() {
            return None;
        }
        slot_to_model(model, view, self.drag.drop_at()?)
    }
}

/// A slot among the DRAWN tabs (in `reorder_tabs` terms) as a slot in the model's list. A slot
/// past the last drawn tab lands right after it.
pub fn slot_to_model(model: &TabModel, view: &View, slot: usize) -> Option<usize> {
    let position = |id: &str| model.state.tabs.iter().position(|t| t.id == id);
    let drawn: Vec<usize> = view
        .rows
        .iter()
        .filter(|r| r.mode != 2)
        .filter_map(|r| position(&r.id))
        .collect();
    match drawn.get(slot) {
        Some(&at) => Some(at),
        None => drawn.last().map(|&last| last + 1),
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
            drag: TabDrag::new(Axis::Y),
        }
    }

    /// Lanes are `first_row_top + i * 50`, 46 high; the container is `rows_top..rows_bottom`.
    /// `refuse` (the find query is typed) starts nothing.
    #[allow(clippy::too_many_arguments)]
    pub fn press(
        &mut self,
        id: &str,
        index: usize,
        pointer_y: f64,
        first_row_top: f64,
        rows_top: f64,
        rows_bottom: f64,
        count: usize,
        refuse: bool,
    ) -> bool {
        let lanes: Vec<Lane> = (0..count)
            .map(|i| {
                let top = first_row_top + i as f64 * SIDE_PITCH;
                Lane {
                    left: top,
                    width: SIDE_ROW_H,
                    mid: top + SIDE_ROW_H / 2.0,
                }
            })
            .collect();
        self.drag
            .press(id, index, pointer_y, lanes, (rows_top, rows_bottom), refuse)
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
                loading: HashSet::new(),
            }
        }
    }

    fn set_of(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    fn view_in(m: &TabModel, strip_phys: i32, w: &World, sw: Switches) -> View {
        let marks = marks();
        let agent = w.rows(sw, &marks);
        let ids: Vec<&str> = m.state.tabs.iter().map(|t| t.id.as_str()).collect();
        let needs = needs_of(ids.into_iter(), &agent);
        let offsets = HashMap::new();
        build_view(&ViewInput {
            model: m,
            home: HOME,
            query: "",
            strip_phys,
            scale: 1.0,
            needs: &needs,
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

    fn view_of(m: &TabModel, strip_phys: i32, scale: f64, query: &str) -> View {
        let (needs, offsets) = (HashMap::new(), HashMap::new());
        let world = World::default();
        let marks = marks();
        let agent = world.rows(switches(Indicator::Ring), &marks);
        build_view(&ViewInput {
            model: m,
            home: HOME,
            query,
            strip_phys,
            scale,
            needs: &needs,
            offsets: &offsets,
            carried: None,
            agent: &agent,
        })
    }

    fn three() -> TabModel {
        model_of(&[r"C:\w\api", r"C:\w\web", r"D:\x\api"])
    }

    fn forty() -> TabModel {
        let paths: Vec<String> = (0..40).map(|i| format!(r"C:\w\p{i}")).collect();
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        model_of(&refs)
    }

    fn ids_of(m: &TabModel) -> Vec<String> {
        m.state.tabs.iter().map(|t| t.id.clone()).collect()
    }

    #[cfg(windows)]
    #[test]
    fn rows_carry_label_tip_folder_and_flags() {
        let m = three();
        let v = view_of(&m, 1000, 1.0, "");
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
        let v = view_of(&m, 1000, 1.0, "");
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
        let v = view_of(&m, 1000, 1.0, "");
        let s = v.rows.iter().find(|r| r.settings).expect("settings row");
        assert_eq!(s.label, "Settings");
        assert_eq!(s.tip, "");
        assert_eq!(s.folder, "");
    }

    fn saved_two() -> SavedTabs {
        SavedTabs {
            tabs: vec![
                SavedTab {
                    accounts: Vec::new(),
                    cwd: r"C:\a".into(),
                    agent: Some(AgentKind::Claude),
                    remote: None,
                    session: None,
                },
                SavedTab {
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
        let v = view_of(&m, 1000, 1.0, "");
        assert!(v.rows[0].loading);
        assert!(!v.rows[1].loading);
    }

    #[test]
    fn sixteen_tabs_in_a_thousand_pixels_are_one_name_and_icons() {
        let paths: Vec<String> = (0..16).map(|i| format!(r"C:\w\p{i}")).collect();
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        let m = model_of(&refs);
        let v = view_of(&m, 1000, 1.0, "");
        let named: Vec<&RowData> = v.rows.iter().filter(|r| r.mode == 0).collect();
        assert_eq!(named.len(), 1);
        assert!(named[0].active);
        assert_eq!(v.rows.iter().filter(|r| r.mode == 1).count(), 15);
        assert_eq!(v.geom.more_count, 0);
        for r in &v.rows {
            assert!([150, 40, 84].contains(&r.w), "width {}", r.w);
        }
    }

    #[test]
    fn forty_tabs_split_into_drawn_and_listed() {
        let m = forty();
        let v = view_of(&m, 1000, 1.0, "");
        let drawn = v.rows.iter().filter(|r| r.mode != 2).count() as i32;
        assert_eq!(drawn + v.geom.more_count, 40);
        assert!(v.geom.more_count > 0);
        assert!(v.rows.iter().find(|r| r.active).unwrap().mode != 2);
    }

    #[test]
    fn dots_are_the_needs_of_hidden_tabs_up_to_four() {
        let m = forty();
        let ids = ids_of(&m);
        let strs: Vec<&str> = ids.iter().map(String::as_str).collect();
        // Most tabs need you, so some needy ones are pushed into the list.
        let mut w = World::default();
        for (i, id) in strs.iter().enumerate().skip(1).take(35) {
            match i % 3 {
                0 => w.done.insert(id.to_string()),
                1 => w.question.insert(id.to_string()),
                _ => w.failed.insert(id.to_string()),
            };
        }
        let v = view_in(&m, 1000, &w, switches(Indicator::Ring));
        let hidden_needy: Vec<(MarkRole, slint::Color)> = v
            .rows
            .iter()
            .filter(|r| r.mode == 2)
            .filter_map(|r| r.need.map(|n| (n, r.mark_color)))
            .collect();
        assert!(hidden_needy.len() > 4);
        assert_eq!(v.geom.dots.len(), 4);
        let dots: Vec<(MarkRole, slint::Color)> =
            v.geom.dots.iter().map(|d| (d.role, d.colour)).collect();
        assert_eq!(dots, hidden_needy[..4].to_vec());
        for (role, colour) in dots {
            let want = match role {
                MarkRole::Done => rgb(DONE),
                MarkRole::Question => rgb(QUESTION),
                MarkRole::Failed => rgb(FAILED),
                MarkRole::Working => rgb(WORKING),
            };
            assert_eq!(colour, want);
        }
        // None hidden needy: no dots.
        let plain = view_of(&m, 1000, 1.0, "");
        assert!(plain.geom.dots.is_empty());
    }

    #[test]
    fn a_switched_off_state_draws_a_transparent_dot() {
        let m = forty();
        let ids = ids_of(&m);
        let mut w = World::default();
        for id in ids.iter().skip(1) {
            w.question.insert(id.clone());
        }
        let mut sw = switches(Indicator::Ring);
        sw.question_on = false;
        let v = view_in(&m, 1000, &w, sw);
        assert_eq!(v.geom.dots.len(), 4);
        for d in &v.geom.dots {
            assert_eq!(d.role, MarkRole::Question);
            assert_eq!(d.colour.alpha(), 0);
        }
    }

    #[test]
    fn needs_are_the_raw_sets_and_the_role_is_the_look_state() {
        let m = three();
        let ids = ids_of(&m);
        let mut w = World::default();
        w.done.insert(ids[0].clone());
        w.question.insert(ids[1].clone());
        w.agents.insert(ids[2].clone());
        w.working.insert(ids[2].clone());
        w.done.insert(ids[2].clone());
        let marks = marks();
        let strs: Vec<&str> = ids.iter().map(String::as_str).collect();
        let mut sw = switches(Indicator::Ring);
        let rows = w.rows(sw, &marks);
        let needs = needs_of(strs.iter().copied(), &rows);
        assert_eq!(needs[&ids[0]], MarkRole::Done);
        assert_eq!(needs[&ids[1]], MarkRole::Question);
        // Working wins in the look, and the tab is still a need through the done set.
        assert_eq!(needs[&ids[2]], MarkRole::Working);
        // A switched-off question still keeps its tab visible (the raw set), as a question.
        sw.question_on = false;
        let rows = w.rows(sw, &marks);
        assert_eq!(
            needs_of(strs.iter().copied(), &rows)[&ids[1]],
            MarkRole::Question
        );
    }

    #[test]
    fn find_filters_without_reordering() {
        let m = model_of(&[r"C:\w\api", r"C:\w\web", r"C:\x\snap", r"C:\ap\zed"]);
        let v = view_of(&m, 1000, 1.0, "ap");
        let kept: Vec<&str> = v
            .rows
            .iter()
            .filter(|r| r.kept)
            .map(|r| r.label.as_str())
            .collect();
        assert_eq!(kept, ["api", "snap", "zed"]);
        let order: Vec<&str> = v.rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(order, ["api", "web", "snap", "zed"]);
        let all = view_of(&m, 1000, 1.0, "");
        assert!(all.rows.iter().all(|r| r.kept));
    }

    #[test]
    fn front_kind_follows_the_front_tab() {
        let empty = TabModel::empty(0);
        assert_eq!(view_of(&empty, 1000, 1.0, "").front_kind, 3);
        let mut done = TabModel::empty(0);
        done.settle(&Restored {
            tabs: vec![],
            active: 0,
            hidden: Vec::new(),
        });
        assert_eq!(view_of(&done, 1000, 1.0, "").front_kind, 2);
        let mut s = three();
        s.open_settings();
        assert_eq!(view_of(&s, 1000, 1.0, "").front_kind, 1);
        let placeholder = TabModel::boot(&saved_two(), 0);
        assert_eq!(view_of(&placeholder, 1000, 1.0, "").front_kind, 3);
        assert_eq!(view_of(&three(), 1000, 1.0, "").front_kind, 0);
    }

    #[test]
    fn rows_use_the_layouts_device_pixel_slots() {
        let v = view_of(&three(), 2250, 2.25, "");
        let slots: Vec<(i32, i32)> = v.rows.iter().map(|r| (r.x, r.w)).collect();
        assert_eq!(slots, [(0, 338), (338, 337), (675, 338)]);
    }

    #[test]
    fn strip_lanes_are_the_slots_in_window_coordinates() {
        let m = three();
        let v = view_of(&m, 1000, 1.0, "");
        let ids = ids_of(&m);
        let mut d = StripDrag::new();
        assert!(d.press(&ids[1], 1, 260.0, 50.0, &v, 1000, 1.0));
        d.moved(380.0);
        assert!(d.carrying());
        assert_eq!(d.carried().as_deref(), Some(ids[1].as_str()));
        assert_eq!(d.offsets(&v)[&ids[1]], 120.0);
        assert_eq!(
            d.release(),
            Release::Drop {
                id: ids[1].clone(),
                slot: 3
            }
        );
    }

    #[test]
    fn dragging_the_second_tab_left_past_the_first_drops_in_slot_zero() {
        let m = three();
        let v = view_of(&m, 1000, 1.0, "");
        let ids = ids_of(&m);
        let mut d = StripDrag::new();
        d.press(&ids[1], 1, 260.0, 50.0, &v, 1000, 1.0);
        d.moved(100.0);
        assert_eq!(d.drop_index_in_model(&m, &v), Some(0));
        assert_eq!(
            d.release(),
            Release::Drop {
                id: ids[1].clone(),
                slot: 0
            }
        );
    }

    #[test]
    fn a_press_without_travel_is_a_pick_and_a_two_pixel_wobble_too() {
        let m = three();
        let v = view_of(&m, 1000, 1.0, "");
        let ids = ids_of(&m);
        let mut d = StripDrag::new();
        d.press(&ids[1], 1, 260.0, 50.0, &v, 1000, 1.0);
        assert_eq!(d.release(), Release::Pick);
        d.press(&ids[1], 1, 260.0, 50.0, &v, 1000, 1.0);
        d.moved(262.0);
        assert!(!d.carrying());
        assert_eq!(d.release(), Release::Pick);
        d.press(&ids[1], 1, 260.0, 50.0, &v, 1000, 1.0);
        d.moved(262.0);
        assert_eq!(d.drop_index_in_model(&m, &v), None);
    }

    #[test]
    fn hidden_tabs_are_not_lanes() {
        let m = forty();
        let v = view_of(&m, 1000, 1.0, "");
        let ids = ids_of(&m);
        let drawn: Vec<usize> = (0..40).filter(|&i| v.rows[i].mode != 2).collect();
        assert!(drawn.len() < 40);
        let first = drawn[0];
        let mut d = StripDrag::new();
        assert!(d.press(&ids[first], first, 25.0, 0.0, &v, 1000, 1.0));
        d.moved(5000.0);
        // Past every drawn tab: right after the last drawn one, in MODEL indices (the naive
        // drawn slot would be far smaller).
        assert_eq!(d.drop_index_in_model(&m, &v), Some(40));
        // A hidden row cannot be pressed.
        let hidden = (0..40).find(|&i| v.rows[i].mode == 2).unwrap();
        let mut d2 = StripDrag::new();
        assert!(!d2.press(&ids[hidden], hidden, 25.0, 0.0, &v, 1000, 1.0));
        // A slot among the drawn tabs maps to that drawn tab's model index.
        assert_eq!(slot_to_model(&m, &v, 1), Some(drawn[1]));
        assert_eq!(slot_to_model(&m, &v, drawn.len() - 1), Some(39));
    }

    #[test]
    fn sidebar_lanes_step_by_fifty() {
        let mut d = SideDrag::new();
        assert!(d.press("b", 1, 160.0, 100.0, 100.0, 300.0, 4, false));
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
        assert!(!d.press("b", 1, 160.0, 100.0, 100.0, 300.0, 4, true));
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
            mode: 0,
            x: 0,
            w: 150,
            kept: true,
            offset_css: offset,
            carried: false,
            need: None,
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
            loading: HashSet::new(),
        };
        let view = build_view(&ViewInput {
            model: &m,
            home: r"C:\Users\Admin",
            query: "",
            strip_phys: 1000,
            scale: 1.0,
            needs: &HashMap::new(),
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
    /// changes: the +N list and Dictation read it.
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
        let r = view_in(&m, 1000, &w, switches(Indicator::Ring))
            .rows
            .remove(0);
        assert_eq!((r.mark_kind, r.mark_state), (1, 1));
        let r = view_in(&m, 1000, &w, switches(Indicator::Bar))
            .rows
            .remove(0);
        assert_eq!((r.mark_kind, r.mark_state), (3, 1));
        assert_eq!(r.mark_color, rgb(WORKING));
        assert!(!r.mark_rainbow);

        let (m, _, w) = one_tab_world("question");
        let r = view_in(&m, 1000, &w, switches(Indicator::Ring))
            .rows
            .remove(0);
        assert_eq!((r.mark_kind, r.mark_state), (1, 2));
        let r = view_in(&m, 1000, &w, switches(Indicator::Bar))
            .rows
            .remove(0);
        assert_eq!((r.mark_kind, r.mark_state), (2, 2));
        assert_eq!(r.mark_color, rgb(QUESTION));

        let (m, _, w) = one_tab_world("done");
        let r = view_in(&m, 1000, &w, switches(Indicator::Bar))
            .rows
            .remove(0);
        assert_eq!((r.mark_kind, r.mark_state), (2, 3));
        assert!(
            r.mark_rainbow,
            "a finished line flows when the rainbow is on"
        );
        let mut sw = switches(Indicator::Bar);
        sw.rainbow = false;
        let r = view_in(&m, 1000, &w, sw).rows.remove(0);
        assert!(!r.mark_rainbow);
        assert_eq!(r.mark_color, rgb(DONE));

        let (m, _, w) = one_tab_world("failed");
        let r = view_in(&m, 1000, &w, switches(Indicator::Ring))
            .rows
            .remove(0);
        assert_eq!((r.mark_kind, r.mark_state), (1, 4));
        assert_eq!(r.mark_color, rgb(FAILED));

        let plain = view_of(&three(), 1000, 1.0, "");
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
        let r = view_in(&m, 1000, &w, sw).rows.remove(0);
        assert_eq!((r.mark_kind, r.mark_state), (0, 0));
        assert_eq!(r.mark_color.alpha(), 0);

        // Failed off: the tab shows finished when it is also in done.
        let (m, id, mut w) = one_tab_world("failed");
        w.done.insert(id);
        let mut sw = switches(Indicator::Ring);
        sw.failed_on = false;
        let r = view_in(&m, 1000, &w, sw).rows.remove(0);
        assert_eq!(r.mark_state, 3);
        // Done off too: none.
        sw.done_on = false;
        let r = view_in(&m, 1000, &w, sw).rows.remove(0);
        assert_eq!(r.mark_state, 0);
    }

    fn decor_of(f: impl FnOnce(&mut Decors)) -> Decors {
        let mut d = Decors::default();
        f(&mut d);
        d
    }

    #[test]
    fn a_decorated_row_carries_its_chips_room_and_tooltip_lines() {
        use flare_tabs::decor::Tone;
        let m = three();
        let mut v = view_of(&m, 1000, 1.0, "");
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
        decorate(&mut v.rows, &decor, 1.0);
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
        // The strip has room for two on a 150 px tab and the others are untouched.
        assert!(r.w >= 150, "{}", r.w);
        assert_eq!(r.chips.room, 2);
        assert_eq!(v.rows[1].chips, RowChips::default());
        assert_eq!(v.rows[1].tip, "C:\\w\\web");
        // The Slint row carries the same, flat.
        let s = to_slint_row(r);
        assert_eq!(
            (s.chip_count, s.prog, s.chip_room, s.chip1_tone),
            (1, 0.5, 2, 1)
        );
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
        let mut v = view_of(&m, 1000, 1.0, "");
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
            1.0,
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
        let mut v = view_of(&m, 1000, 1.0, "");
        decorate(&mut v.rows, &decor, 1.0);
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
        let mut v = view_of(&m, 1000, 1.0, "");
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
        decorate(&mut v.rows, &decor, 1.0);
        let tip = &v.rows[0].tip;
        assert!(tip.ends_with("\nAgent: Hi"), "{tip}");
        assert!(!tip.contains("Claude"), "{tip}");
    }

    #[test]
    fn the_room_follows_the_tab_in_css_pixels_and_an_icon_tab_has_none() {
        let m = three();
        let mut v = view_of(&m, 1000, 1.0, "");
        let decor = decor_of(|d| {
            for r in &v.rows {
                d.set_progress(&r.id, Source::Agent, "progress", None, "");
            }
        });
        v.rows[0].w = 120;
        v.rows[1].w = 300;
        v.rows[2].mode = 1;
        decorate(&mut v.rows, &decor, 2.0);
        // 120 device px at 2x is 60 css px: no room; 300 is 150: two.
        assert_eq!(v.rows[0].chips.room, 0);
        assert_eq!(v.rows[1].chips.room, 2);
        assert_eq!(v.rows[2].chips.room, 0);
        assert!(v.rows.iter().all(|r| r.chips.prog == -2.0));
    }

    #[test]
    fn a_codex_tab_names_its_agent_in_the_tooltip() {
        let m = three();
        let mut v = view_of(&m, 1000, 1.0, "");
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
        decorate(&mut v.rows, &decor, 1.0);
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
        let r = view_in(&m, 1000, &w, switches(Indicator::Ring))
            .rows
            .remove(0);
        assert_eq!(r.tip, "C:\\a\nFailed: rate limit");
        w.failed_kinds.clear();
        let r = view_in(&m, 1000, &w, switches(Indicator::Ring))
            .rows
            .remove(0);
        assert_eq!(r.tip, "C:\\a\nFailed");
        // A tab that is not failed keeps its plain path.
        let (m, _, w) = one_tab_world("done");
        let r = view_in(&m, 1000, &w, switches(Indicator::Ring))
            .rows
            .remove(0);
        assert_eq!(r.tip, "C:\\a");
        // The Settings tab has none.
        let mut m = three();
        m.open_settings();
        let v = view_in(&m, 1000, &World::default(), switches(Indicator::Ring));
        assert_eq!(v.rows.iter().find(|r| r.settings).unwrap().tip, "");
    }

    #[test]
    fn the_icon_follows_the_agent_only_while_present() {
        let m = model_of(&[r"C:\a"]);
        let id = ids_of(&m)[0].clone();
        let mut w = World::default();
        w.kinds.insert(id.clone(), DetectedAgent::Claude);
        let agent_of = |w: &World| view_in(&m, 1000, w, switches(Indicator::Ring)).rows[0].agent;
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
        let v = view_in(&m, 1000, &World::default(), switches(Indicator::Ring));
        assert_eq!(v.rows.iter().find(|r| r.settings).unwrap().agent, 0);
    }

    #[test]
    fn sixteen_tabs_six_hidden_five_marked_gives_four_dots_in_strip_order() {
        let paths: Vec<String> = (0..16).map(|i| format!(r"C:\w\p{i}")).collect();
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        let m = model_of(&refs);
        // Every tab but the first needs you, so the plan cannot keep them all visible.
        let ids = ids_of(&m);
        let mut w = World::default();
        for (i, id) in ids.iter().enumerate().skip(1) {
            match i % 3 {
                0 => w.done.insert(id.clone()),
                1 => w.question.insert(id.clone()),
                _ => w.failed.insert(id.clone()),
            };
        }
        let v = (200..=700)
            .rev()
            .step_by(20)
            .map(|px| view_in(&m, px, &w, switches(Indicator::Ring)))
            .find(|v| {
                v.rows
                    .iter()
                    .filter(|r| r.mode == 2 && r.need.is_some())
                    .count()
                    >= 5
            })
            .expect("a width that hides five tabs");
        let hidden_needs: Vec<(MarkRole, slint::Color)> = v
            .rows
            .iter()
            .filter(|r| r.mode == 2)
            .filter_map(|r| r.need.map(|n| (n, r.mark_color)))
            .collect();
        assert!(hidden_needs.len() >= 5);
        let dots: Vec<(MarkRole, slint::Color)> =
            v.geom.dots.iter().map(|d| (d.role, d.colour)).collect();
        assert_eq!(dots, hidden_needs[..4].to_vec(), "four, in strip order");
    }
}
