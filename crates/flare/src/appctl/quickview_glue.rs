//! The sidebar quick view in the window (issue #354, rules 1403 to 1417): the card's sections and the popover's list
//! from the status line's numbers (`usage_feed`), the Claude account's (`usage_api`, opt-in), the agent hub and the PC
//! sampler; the choices written to the prefs; the popover's drag; and the timers. What an item reads and where it
//! sits is `crate::quick_items`'s, the drag's maths `crate::quick_drag`'s; here the facts are gathered and the models
//! typed.
//!
//! Both lists are models kept for the window's life and changed row by row, so a new reading (every 2 s while a PC
//! item shows) never rebuilds a row under the pointer or ends a drag. While a drag runs, the list's structure is
//! frozen (a change in what this machine can read waits for the commit), and only the rows' offsets and values change.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flare_agent::kinds::DetectedAgent;
use flare_settings::quick_view::{
    QuickSection, SectionStyle, hidden_ais, quickview_on, quickview_provider, quickview_sections,
    set_quickview_provider, set_quickview_sections,
};
use slint::{Model, ModelRc, VecModel};

use super::AppCtl;
use crate::account_limits::{self, AccountUse, Line, Unread};
use crate::agy_usage::AgyReading;
use crate::codex_usage::CodexReading;
use crate::pc_stats::{Caps, PcReading, PcSampler, bit};
use crate::quick_drag::{Drag, GLIDE_MS, Slot};
use crate::quick_items::{self as qi, AccountNote, CardRow, Facts, Foot, Pick};
use crate::usage_api::{
    ApiAnswer, ApiPoller, BACKGROUND_S, ClaudeReading, EVERY_S, FRESH_S, Failure,
};
use crate::usage_feed::{AgentKind, AiUsage};
use crate::{AppWindow, QuickAccount, QuickAi, QuickLimitLine, QuickPick, QuickRow};

/// Where "How to set it up" leads: the feed's setup page, in the tab's browser panel.
pub(crate) const SETUP_URL: &str =
    "https://github.com/Maxaubert/Flare/blob/main/docs/quick-view.md";
/// While the card shows, a passed reset turns to "–" within this.
const QUICK_TICK: Duration = Duration::from_secs(30);

/// What a drag moves.
#[derive(Clone, Debug, PartialEq)]
enum DragWhat {
    /// An item inside its section (the section's id).
    Item(String),
    /// A whole section.
    Section,
}

/// A drag (or a key's glide) in progress.
#[derive(Clone, Debug)]
pub(crate) struct DragRun {
    what: DragWhat,
    /// The ids of the list being reordered, in their order at the start: the section's listed items, or the
    /// sections.
    ids: Vec<String>,
    pub(crate) drag: Drag,
    /// 1 following the pointer, 2 gliding to its slot.
    pub(crate) phase: i32,
    /// The lifted block's frozen top and height in the list.
    lift: (f32, f32),
    /// The item to keep highlighted after the commit (a key move).
    keep_hi: Option<String>,
}

/// What the window keeps for the quick view.
pub(crate) struct QuickState {
    /// The popover is open.
    pub(crate) open: bool,
    /// Settings' Accounts page is in front: it shows how much of each account's weekly limit is used.
    pub(super) accounts_page: bool,
    /// The newest PC reading (none while the sampler is off).
    pub(crate) pc: PcReading,
    /// What this machine can read (the probe's answer; the basics until it comes).
    pub(crate) caps: Caps,
    /// A probe's answer that came during a drag, applied at its commit.
    caps_later: Option<Caps>,
    pub(crate) sampler: PcSampler,
    /// The account source's worker (rules 1408 to 1411): running only while the card shows Claude.
    pub(crate) api: ApiPoller<ClaudeReading>,
    /// How the account's last try ended since its switch went on (none: no try has ended yet).
    pub(crate) api_last: Option<Result<(), (Failure, i64)>>,
    /// When that try ended (Unix seconds): a status line reading after it is newer than its failure.
    pub(crate) api_at: i64,
    /// That try found no login at all, for the account in use now.
    pub(crate) api_gone: bool,
    /// Codex's source (`wham/usage`, else its session files): running only while the card shows Codex (rule 1464).
    pub(crate) codex: ApiPoller<CodexReading>,
    /// Why Codex's last try gave no live reading (an expired login read from the files counts); none: fine.
    pub(crate) codex_note: Option<Failure>,
    /// `agy usage --json`: running only while the card shows agy and its status line is quiet (rule 1465).
    pub(crate) agy: ApiPoller<AgyReading>,
    pub(crate) agy_note: Option<Failure>,
    /// When agy's status line last reported (Unix seconds).
    pub(crate) agy_line_at: Option<i64>,
    /// Credits is ticked: `agy usage` also asks `/credits`.
    pub(super) agy_credits: Arc<AtomicBool>,
    /// The AIs found on this computer (the start's look; a reading adds its AI). Empty until then: the card shows Claude
    /// alone while none is found.
    pub(crate) found: Vec<AgentKind>,
    /// The agy hook's state last applied (Some(true) installed or kept, Some(false) restored); none: not yet.
    hook_applied: Option<bool>,
    /// The start's look for AIs has answered.
    pub(super) looked: bool,
    /// No worker for Codex, agy, the look or the hook: tests and `--e2e` (which runs with the real home).
    quiet: bool,
    timer: slint::Timer,
    /// The glide's end: the order is committed when it fires.
    glide: slint::Timer,
    /// What was last given to the window, so an unchanged view is not pushed again.
    pushed: Option<Pushed>,
    /// The popover's list in force (the drag and the keys map onto it).
    pub(crate) picks: Vec<Pick>,
    pub(crate) drag: Option<DragRun>,
    rows_model: Rc<VecModel<QuickRow>>,
    picks_model: Rc<VecModel<QuickPick>>,
    /// Every account's limits, over the popover's list. A model of its own: the drag, the keys and the ticks go by the
    /// list's.
    accounts_model: Rc<VecModel<QuickLimitLine>>,
    /// The account menu's lines, changed in place: readings come while it is open, and a line under the pointer keeps
    /// its hover and its press (rule 1547).
    pub(super) menu_model: Rc<VecModel<QuickAccount>>,
    /// What is used on an account changed since Settings' Accounts page was last given it.
    pub(super) weeks_due: bool,
    /// The AI strip's logos, changed in place: a new model rebuilt the cells, and the one under the pointer lost its
    /// hover each time the card was given again (a tooltip, a reading, the PC sampler), rule 1547.
    ais_model: Rc<VecModel<QuickAi>>,
    /// The models were handed to the window.
    bound: bool,
    /// The CPU temperature helper (rule 1485): the popover's offer and the sheet; shared with Settings' row.
    pub(crate) temp: Rc<RefCell<crate::temp_helper::TempHelper>>,
}

#[derive(Clone, Debug, PartialEq)]
struct Pushed {
    shown: bool,
    rows: Vec<CardRow>,
    content_h: f32,
    open: bool,
    picks: Vec<Pick>,
    list_h: f32,
    offsets: Vec<(f32, bool)>,
    foot: Foot,
    offer: Option<crate::temp_helper::Offer>,
    ais: Vec<AgentKind>,
    ai: AgentKind,
}

impl QuickState {
    pub(crate) fn new(post: super::Post, e2e: bool) -> Self {
        let quiet = cfg!(test) || e2e;
        let agy_credits = Arc::new(AtomicBool::new(false));
        let codex = ApiPoller::with(
            {
                let post = Arc::clone(&post);
                Arc::new(move |a| post(super::UiMsg::CodexApi(a)))
            },
            Arc::new(|now| {
                let home = crate::codex_usage::codex_home().ok_or(Failure::NoLogin)?;
                crate::codex_usage::fetch_live(&home, now)
            }),
            Arc::new(|| {
                crate::codex_usage::codex_home().and_then(|h| crate::codex_usage::auth_stamp(&h))
            }),
            !quiet,
        );
        let agy = ApiPoller::paced(
            {
                let post = Arc::clone(&post);
                Arc::new(move |a| post(super::UiMsg::AgyApi(a)))
            },
            {
                let credits = Arc::clone(&agy_credits);
                // `agy -p "/credits"` is a full headless agy start: at most once in 30 min (A5).
                let credits_at = Arc::new(std::sync::atomic::AtomicI64::new(i64::MIN));
                Arc::new(move |now| {
                    let last = credits_at.load(Ordering::Relaxed);
                    let due = credits.load(Ordering::Relaxed)
                        && crate::agy_usage::credits_due((last != i64::MIN).then_some(last), now);
                    if due {
                        credits_at.store(now, Ordering::Relaxed);
                    }
                    crate::agy_usage::fetch_live(due)
                })
            },
            Arc::new(|| None),
            !quiet,
            crate::agy_usage::EVERY_S,
        );
        if !quiet {
            let post = Arc::clone(&post);
            let spawned = std::thread::Builder::new()
                .name("flare-quick-look".into())
                .spawn(move || post(super::UiMsg::QuickFound(look_for_ais())));
            if let Err(e) = spawned {
                log::warn!("the quick view's look for AIs did not start: {e}");
            }
        }
        let temp = {
            let post = std::sync::Arc::clone(&post);
            crate::temp_helper::TempHelper::new(
                std::sync::Arc::new(crate::temp_helper::NoHelperOs),
                std::sync::Arc::new(move |m| post(super::UiMsg::TempHelper(m))),
            )
        };
        Self {
            open: false,
            accounts_page: false,
            pc: PcReading::default(),
            caps: Caps::basic(),
            caps_later: None,
            sampler: PcSampler::new(
                {
                    let post = std::sync::Arc::clone(&post);
                    std::sync::Arc::new(move |r| post(super::UiMsg::Pc(r)))
                },
                {
                    let post = std::sync::Arc::clone(&post);
                    std::sync::Arc::new(move |c| post(super::UiMsg::PcCaps(c)))
                },
            ),
            api: ApiPoller::new(std::sync::Arc::new(move |a| {
                post(super::UiMsg::UsageApi(a))
            })),
            api_last: None,
            api_at: 0,
            api_gone: false,
            codex,
            codex_note: None,
            agy,
            agy_note: None,
            agy_line_at: None,
            agy_credits,
            found: Vec::new(),
            hook_applied: None,
            looked: false,
            quiet,
            timer: slint::Timer::default(),
            glide: slint::Timer::default(),
            pushed: None,
            picks: Vec::new(),
            drag: None,
            rows_model: Rc::new(VecModel::default()),
            picks_model: Rc::new(VecModel::default()),
            accounts_model: Rc::new(VecModel::default()),
            menu_model: Rc::new(VecModel::default()),
            weeks_due: false,
            ais_model: Rc::new(VecModel::default()),
            bound: false,
            temp: Rc::new(RefCell::new(temp)),
        }
    }
}

/// The AIs found on this computer (rule 1469), in the strip's order. BLOCKING (file reads, a PATH look): the start's
/// worker only. Claude: its login file, or its folder (a status line user); Codex: a ChatGPT login or a session record
/// with limits; agy: its folder or program, with no Gemini API key.
fn look_for_ais() -> Vec<AgentKind> {
    let home = flare_agent::resume::claude_home();
    let mut found = Vec::new();
    let claude = crate::usage_api::creds_file().is_some_and(|f| f.is_file())
        || home.as_deref().is_some_and(|h| h.join(".claude").is_dir());
    if claude {
        found.push(AgentKind::Claude);
    }
    // The account in use, or the user's own Codex home: an extra account that is not signed in yet never hides Codex
    // from the strip, where its account menu switches back (rule 1534).
    let own_codex = crate::codex_usage::codex_home_of(
        std::env::var_os("CODEX_HOME").as_deref(),
        home.as_deref(),
    );
    if [crate::codex_usage::codex_home(), own_codex]
        .into_iter()
        .flatten()
        .any(|h| crate::codex_usage::codex_found(&h).is_some())
    {
        found.push(AgentKind::Codex);
    }
    if let Some(h) = home.as_deref()
        && crate::agy_usage::agy_found(h, crate::agy_usage::agy_program_here().as_deref())
    {
        found.push(AgentKind::Agy);
    }
    found
}

/// What the agy hook should become, or `None` to leave it (rules 1466 to 1468): in (`true`) while the quick view is
/// on, agy is found and agy is not hidden; out (`false`) otherwise, but only once the start's look has answered (an
/// agy not looked for yet is never restored). A dev build (`dev`) never touches it at all: it neither puts it in nor
/// takes out the one an installed Flare put there. `applied` is the last state applied.
pub(crate) fn hook_wanted(
    on: bool,
    found: bool,
    hidden: bool,
    looked: bool,
    applied: Option<bool>,
    dev: bool,
) -> Option<bool> {
    if dev {
        return None;
    }
    let want = on && found && !hidden;
    if applied == Some(want) || (applied.is_none() && !want && !looked) {
        return None;
    }
    Some(want)
}

/// Flare's agy status line state file, in this Flare's profile folder: `%APPDATA%\Flare` (or a renamed copy's) on
/// Windows, `~/Library/Application Support/Flare` on macOS (rule 1901; it read `APPDATA`, unset on a Mac, and landed
/// in `$TMPDIR`). BLOCKING (one path lookup): a worker only.
fn agy_state_file() -> std::path::PathBuf {
    let profile = crate::startup::profile_dir(
        crate::startup::effective_user_data_dir(None).as_deref(),
        flare_win::paths::roaming_app_data().as_deref(),
    );
    flare_agent::agy_hook::state_file(&profile)
}

/// Puts Flare's agy status line helper in, or takes it out (rules 1466 to 1468). BLOCKING (file reads and writes): a
/// worker only. The state file lives in this Flare's profile folder; the helper is `flare-mcp` beside this exe.
fn apply_agy_hook(install: bool) {
    let Some(home) = flare_agent::resume::claude_home() else {
        return;
    };
    let settings = crate::agy_usage::settings_file(&home);
    let state = agy_state_file();
    let exe = std::env::current_exe()
        .ok()
        .and_then(|e| crate::ctl_app::mcp_exe_beside(&e));
    let once = || {
        if install {
            match &exe {
                Some(exe) => flare_agent::agy_hook::install(
                    &settings,
                    &state,
                    std::path::Path::new(exe),
                    cfg!(windows),
                )
                .map(Some),
                None => Ok(None),
            }
        } else {
            flare_agent::agy_hook::restore(&settings, &state).map(Some)
        }
    };
    // agy wrote the file between the read and the write: read it again, once.
    let done = match once() {
        Ok(Some(flare_agent::agy_hook::Outcome::Changed)) => once(),
        other => other,
    };
    let done = match done {
        Ok(Some(o)) => Ok(o),
        Ok(None) => return,
        Err(e) => Err(e),
    };
    match done {
        Ok(o) => log::info!("agy status line hook: {o:?}"),
        Err(e) => log::warn!("agy status line hook: {e}"),
    }
}

/// Takes Flare's agy helper out at uninstall (rule 1468). BLOCKING: the uninstall hook only.
pub(crate) fn restore_agy_hook_now() {
    apply_agy_hook(false);
}

/// The logo's number in the strip.
fn logo_of(ai: AgentKind) -> i32 {
    match ai {
        AgentKind::Claude => 0,
        AgentKind::Codex => 1,
        AgentKind::Agy => 2,
    }
}

fn row_model(r: &CardRow) -> QuickRow {
    let i = &r.item;
    QuickRow {
        id: i.id.into(),
        label: i.label.as_str().into(),
        value: i.value.as_str().into(),
        dial: i.dial.as_str().into(),
        ticks: qi::ticks_on(i.fraction),
        tone: i.tone,
        arc: qi::arc_path(i.fraction).into(),
        kind: match i.kind {
            _ if i.na => 2,
            qi::Kind::Cores => 1,
            qi::Kind::Text => 2,
            qi::Kind::Heading => 3,
            qi::Kind::Strip => 4,
            qi::Kind::Account => 5,
            _ => 0,
        },
        na: i.na,
        style: i32::from(r.style == SectionStyle::Dials),
        col: r.col,
        y: r.y,
        h: r.h,
        rule: r.rule,
        cores: ModelRc::new(VecModel::from(i.cores.clone())),
    }
}

/// The popover's row as the window draws it, with the drag's offset.
pub(crate) fn pick_model(p: &Pick, shift: f32, lifted: bool) -> QuickPick {
    QuickPick {
        id: p.id().into(),
        kind: i32::from(p.item.is_some()),
        sec: p.sec as i32,
        name: p.name.as_str().into(),
        value: p
            .item
            .as_ref()
            .map_or(String::new(), |i| i.detail.clone())
            .into(),
        ticked: p.ticked,
        locked: p.locked,
        tone: p.item.as_ref().map_or(0, |i| i.tone),
        style: i32::from(p.style == SectionStyle::Dials),
        y: p.y,
        h: p.h,
        shift,
        lifted,
        na: p.item.as_ref().is_some_and(|i| i.na),
    }
}

/// A line of the block of every account's limits, as the window draws it.
pub(crate) fn limit_line(l: &Line) -> QuickLimitLine {
    QuickLimitLine {
        head: l.head,
        name: l.name.as_str().into(),
        value: l.value.as_str().into(),
        tone: l.tone,
        dim: l.dim,
        y: l.y,
        h: l.h,
    }
}

/// The model takes `rows` changing only the rows that differ; a new length replaces the list.
pub(super) fn sync_model<T: Clone + 'static>(
    model: &VecModel<T>,
    rows: Vec<T>,
    same: impl Fn(&T, &T) -> bool,
) {
    if model.row_count() != rows.len() {
        model.set_vec(rows);
        return;
    }
    for (i, r) in rows.into_iter().enumerate() {
        if !model.row_data(i).is_some_and(|old| same(&old, &r)) {
            model.set_row_data(i, r);
        }
    }
}

/// Two card rows are the same when everything but the cores' model is, and the cores' values are too.
fn same_row(a: &QuickRow, b: &QuickRow) -> bool {
    let cores = |r: &QuickRow| r.cores.iter().collect::<Vec<f32>>();
    QuickRow {
        cores: ModelRc::default(),
        ..a.clone()
    } == QuickRow {
        cores: ModelRc::default(),
        ..b.clone()
    } && cores(a) == cores(b)
}

/// The frozen slots of a drag over the list `picks`: the section's items, or the sections; and the dragged one's
/// index. `None` for an id the list does not hold.
fn slots_for(
    picks: &[Pick],
    id: &str,
    section: bool,
) -> Option<(DragWhat, Vec<String>, Vec<Slot>, usize)> {
    if section {
        let sec = picks
            .iter()
            .find(|p| p.item.is_none() && p.sec_id == id)?
            .sec;
        let mut ids = Vec::new();
        let mut slots: Vec<Slot> = Vec::new();
        for p in picks {
            if p.item.is_none() {
                ids.push(p.sec_id.clone());
                slots.push(Slot { top: p.y, h: p.h });
            } else if let Some(s) = slots.last_mut() {
                s.h = p.y + p.h - s.top;
            }
        }
        for s in &mut slots {
            s.h += qi::SECTION_FOOT;
        }
        return Some((DragWhat::Section, ids, slots, sec));
    }
    let me = picks.iter().find(|p| p.item.is_some() && p.id() == id)?;
    let mine: Vec<&Pick> = picks
        .iter()
        .filter(|p| p.item.is_some() && p.sec_id == me.sec_id)
        .collect();
    let from = mine.iter().position(|p| p.id() == id)?;
    Some((
        DragWhat::Item(me.sec_id.clone()),
        mine.iter().map(|p| p.id().to_string()).collect(),
        mine.iter().map(|p| Slot { top: p.y, h: p.h }).collect(),
        from,
    ))
}

/// Each pick's offset and whether it is lifted, for the drag in progress.
fn offsets(picks: &[Pick], run: Option<&DragRun>) -> Vec<(f32, bool)> {
    let Some(run) = run else {
        return vec![(0.0, false); picks.len()];
    };
    picks
        .iter()
        .map(|p| {
            let slot = match &run.what {
                DragWhat::Section => Some(p.sec),
                DragWhat::Item(sec) if p.item.is_some() && *sec == p.sec_id => {
                    run.ids.iter().position(|i| i == p.id())
                }
                DragWhat::Item(_) => None,
            };
            match slot {
                Some(k) if k == run.drag.from => (0.0, true),
                Some(k) => (run.drag.shift(k), false),
                None => (0.0, false),
            }
        })
        .collect()
}

impl AppCtl {
    /// The facts the items read now. Hidden sessions are not counted among the agents (rule 1302); no per-session
    /// number is read (rule 1418).
    pub(super) fn quick_facts(&self) -> Facts {
        let now = crate::usage_feed::unix_now();
        let ai = self.quick_ai();
        let ind = self.hub.indicator();
        // A tab whose agent is not named yet counts as Claude's (only Claude's hooks start before a name).
        let agents = qi::agents_count(
            ind.agent_ids(),
            ind.working_ids(),
            ind.question_ids(),
            ind.failed_ids(),
            &|id| self.model.is_hidden(id),
            &|id| {
                self.hub
                    .agent_kind(id)
                    .map_or(ai == AgentKind::Claude, |k| {
                        DetectedAgent::resumable(k) == Some(ai)
                    })
            },
        );
        let mut usage = self.usage.ai(ai, now);
        // Rule 1529: before this run's first reading of the plan, the one last read (kept across restarts). Under an
        // extra account (rule 1536) the plan the accounts read for it, never the default account's.
        if usage.plan.is_none() {
            usage.plan = match self.accounts.as_ref() {
                Some(h)
                    if h.borrow().store().active_id(ai.as_str()) != crate::accounts::DEFAULT_ID =>
                {
                    h.borrow()
                        .store()
                        .of(ai.as_str())
                        .and_then(|a| a.active())
                        .and_then(|a| a.plan.clone())
                }
                // No account left (rule 1601): no plan either.
                Some(h) if h.borrow().no_account(ai.as_str()) => None,
                _ => flare_settings::quick_view::remembered_plan(&self.prefs, ai.as_str()),
            };
        }
        let limits_at = if ai == AgentKind::Claude {
            self.usage.limits_at()
        } else {
            usage.at
        };
        Facts {
            now_unix: now,
            ai,
            usage,
            strip: self.quick_ais().len() > 1,
            na: Vec::new(),
            agents,
            pc: self.quick.pc.clone(),
            limits_at,
            account: self.quick_has_account(ai),
        }
    }

    /// The AIs the strip shows (rule 1469): those found here and not hidden in Settings, in the fixed order; Claude
    /// alone when none is left, so the card looks as it did before the tabs.
    pub(crate) fn quick_ais(&self) -> Vec<AgentKind> {
        let hidden = hidden_ais(&self.prefs);
        let shown: Vec<AgentKind> = flare_agent::kinds::RESUMABLE_AGENTS
            .into_iter()
            .filter(|a| self.quick.found.contains(a) && !hidden.iter().any(|h| h == a.as_str()))
            .collect();
        if shown.is_empty() {
            vec![AgentKind::Claude]
        } else {
            shown
        }
    }

    /// The AI the card shows: the last one picked, else the first shown.
    pub(crate) fn quick_ai(&self) -> AgentKind {
        let shown = self.quick_ais();
        quickview_provider(&self.prefs)
            .and_then(|p| AgentKind::parse(&p))
            .filter(|a| shown.contains(a))
            .unwrap_or(shown[0])
    }

    /// A press on a logo in the strip (the card's or the popover's), or Left and Right on it.
    pub(crate) fn quick_ai_picked(&mut self, id: &str) {
        let Some(ai) = AgentKind::parse(id).filter(|a| self.quick_ais().contains(a)) else {
            return;
        };
        self.clear_tip();
        if ai != self.quick_ai() {
            set_quickview_provider(&self.prefs, ai.as_str());
            // Its source ran slowly until now (rule 2217).
            self.quick_poke_old(&[ai]);
            let now = crate::usage_feed::unix_now();
            let at = self.usage.ai(AgentKind::Agy, now).at;
            if ai == AgentKind::Agy && at.is_none_or(|at| now - at > crate::agy_usage::STALE_S) {
                self.quick.agy.poke();
            }
        }
        self.quick_limits_opened();
        self.quick_redraw();
    }

    /// The start's look for AIs answered (a reading may have added one already).
    pub(super) fn quick_found(&mut self, found: Vec<AgentKind>) {
        self.quick.looked = true;
        for a in found {
            if !self.quick.found.contains(&a) {
                self.quick.found.push(a);
            }
        }
        self.quick_keep_found();
        self.quick_redraw();
    }

    pub(super) fn quick_saw(&mut self, ai: AgentKind) {
        if !self.quick.found.contains(&ai) {
            self.quick.found.push(ai);
            self.quick_keep_found();
        }
    }

    /// Settings reads what was found (its AI switches grey an AI not found here).
    fn quick_keep_found(&self) {
        let names: Vec<&str> = self.quick.found.iter().map(|a| a.as_str()).collect();
        flare_settings::quick_view::set_found_ais(&self.prefs, &names);
    }

    /// One agy status line reading (rule 1463: never Claude's): its quota and plan, and the time, which keeps
    /// `agy usage` quiet for 5 min only when the line gave limits (a plan-only line leaves `agy usage` on).
    pub(crate) fn quick_agy_line(&mut self, usage: AiUsage) {
        let now = crate::usage_feed::unix_now();
        self.quick_saw(AgentKind::Agy);
        if !usage.limits.is_empty() {
            self.quick.agy_line_at = Some(now);
            self.quick.agy_note = None;
        }
        let limits = !usage.limits.is_empty();
        self.usage.take(AgentKind::Agy, usage, now);
        if limits {
            self.quick_keep_agy(now);
        }
        self.quick_keep_plan(AgentKind::Agy, false);
        self.quick_redraw();
    }

    /// Keeps `ai`'s plan as read this run for the next start (rule 1529); `forget` drops the kept one (Claude signed
    /// out, agy in API-key mode). A plan not read this run leaves the kept one as it is.
    fn quick_keep_plan(&self, ai: AgentKind, forget: bool) {
        let plan = self.usage.ai(ai, crate::usage_feed::unix_now()).plan;
        if forget {
            flare_settings::quick_view::remember_plan(&self.prefs, ai.as_str(), None);
        } else if let Some(p) = plan {
            flare_settings::quick_view::remember_plan(&self.prefs, ai.as_str(), Some(&p));
        }
    }

    /// Keeps agy's limits, read at `at`, for the next start (rule 2215).
    fn quick_keep_agy(&self, at: i64) {
        if let Some(h) = &self.accounts {
            let used = self.usage.ai(AgentKind::Agy, at);
            h.borrow_mut().one_login_seen("agy", used, at);
        }
    }

    /// One try's answer from Codex's source; one that comes after it stopped, or that was asked before the account in
    /// use changed (rule 1536), is dropped.
    pub(super) fn quick_codex(&mut self, a: ApiAnswer<CodexReading>) {
        if !self.quick.codex.running() || a.account != self.quick.codex.account() {
            return;
        }
        self.quick.codex_note = match a.result {
            Ok(r) => {
                self.default_account_seen(AgentKind::Codex);
                // Never numbers of the session files after a login problem: every Codex account shares those files.
                if r.login.is_none()
                    && let Some(h) = &self.accounts
                {
                    let used = AccountUse::Codex(r.usage.clone());
                    h.borrow_mut().limits_seen("codex", used, a.at_unix);
                }
                self.usage.take(AgentKind::Codex, r.usage, a.at_unix);
                self.quick_keep_plan(AgentKind::Codex, false);
                r.login
            }
            Err(f) => Some(f),
        };
        self.quick_redraw();
    }

    /// One try's answer from `agy usage`. API-key mode hides the tab (agy has no limits to give then).
    pub(super) fn quick_agy(&mut self, a: ApiAnswer<AgyReading>) {
        if !self.quick.agy.running() {
            return;
        }
        self.quick.agy_note = match a.result {
            Ok(r) if r.api_key => {
                self.quick.found.retain(|x| *x != AgentKind::Agy);
                self.quick_keep_found();
                self.quick_keep_plan(AgentKind::Agy, true);
                None
            }
            Ok(r) => {
                let limits = !r.usage.limits.is_empty();
                self.usage.take(AgentKind::Agy, r.usage, a.at_unix);
                if limits {
                    self.quick_keep_agy(a.at_unix);
                }
                self.quick_keep_plan(AgentKind::Agy, false);
                None
            }
            // Rule 1529: a failed try never forgets agy's kept plan. "Not found" can be a brief spawn failure, and
            // the plan comes back only from a whole agy session in a Flare tab.
            Err(f) => Some(f),
        };
        self.quick_redraw();
    }

    /// Starts the sources of the AIs the card has tabs for: the selected one at its normal pace (rules 1408, 1464,
    /// 1465), the others slowly, so a press on a tab shows a number at once (rule 2217). agy's runs only while its status
    /// line is quiet, at once only on a reading over 2 min old.
    fn quick_sources(&mut self, shown: bool, ai: AgentKind, facts: &Facts, ticked: &[&str]) {
        let now = facts.now_unix;
        let tabs = if shown { self.quick_ais() } else { Vec::new() };
        let pace = |fast: bool, normal: i64| if fast { normal } else { BACKGROUND_S };
        // Also while switching by itself is on (rule 1733): the usage call is then its reading of the account in use.
        // And while a tab that stopped on a usage limit needs one, to be continued.
        let claude = (shown && ai == AgentKind::Claude)
            || self.accounts_page_reads(AgentKind::Claude)
            || self.auto_poll
            || self.auto_msg.asking;
        self.quick.api.set_every(pace(claude, EVERY_S));
        self.quick
            .api
            .set_running(claude || tabs.contains(&AgentKind::Claude));
        let codex = (shown && ai == AgentKind::Codex) || self.accounts_page_reads(AgentKind::Codex);
        self.quick.codex.set_every(pace(codex, EVERY_S));
        self.quick
            .codex
            .set_running(codex || tabs.contains(&AgentKind::Codex));
        let line_fresh = self
            .quick
            .agy_line_at
            .is_some_and(|at| now - at < crate::agy_usage::LINE_FRESH_S);
        let agy = (shown && ai == AgentKind::Agy) || self.accounts_page_reads(AgentKind::Agy);
        let stale = self
            .usage
            .ai(AgentKind::Agy, now)
            .at
            .is_none_or(|at| now - at > crate::agy_usage::STALE_S);
        // Settings' Accounts page asks no credits: they start agy in full.
        let credits = shown && ai == AgentKind::Agy && ticked.contains(&"ai.credits");
        self.quick.agy_credits.store(credits, Ordering::Relaxed);
        self.quick
            .agy
            .set_every(pace(agy, crate::agy_usage::EVERY_S));
        let agy = agy || tabs.contains(&AgentKind::Agy);
        self.quick.agy.set_running_then(agy && !line_fresh, stale);
    }

    /// The agy hook follows its switches (rules 1466 to 1468): in while agy is found, the quick view is on and agy is
    /// not hidden; out otherwise. Applied on a worker, once per change; never in tests, `--e2e` or a dev build (debug
    /// assertions on), so no dev run edits the real agy settings.
    fn quick_hook(&mut self) {
        if self.quick.quiet {
            return;
        }
        let Some(want) = hook_wanted(
            quickview_on(&self.prefs),
            self.quick.found.contains(&AgentKind::Agy),
            hidden_ais(&self.prefs)
                .iter()
                .any(|h| h == AgentKind::Agy.as_str()),
            self.quick_looked(),
            self.quick.hook_applied,
            cfg!(debug_assertions),
        ) else {
            return;
        };
        self.quick.hook_applied = Some(want);
        let spawned = std::thread::Builder::new()
            .name("flare-agy-hook".into())
            .spawn(move || apply_agy_hook(want));
        if let Err(e) = spawned {
            log::warn!("the agy status line hook did not start: {e}");
        }
    }

    fn quick_looked(&self) -> bool {
        self.quick.looked
    }

    /// The sections in force (the defaults' ticks join when nothing ticked can be drawn here).
    fn quick_sections(&self) -> Vec<QuickSection> {
        qi::in_force(&quickview_sections(&self.prefs), &self.quick.caps)
    }

    /// The card shows: the switch is on, the sidebar is open and an item is ticked (rule 1404).
    pub(crate) fn quick_shown(&self, collapsed: bool) -> bool {
        quickview_on(&self.prefs)
            && !collapsed
            && !qi::shown_ids(&self.quick_sections(), &self.quick.caps).is_empty()
    }

    /// Gives the window the quick view as it stands, starts or stops the sampler and the timer. Called from every
    /// refresh, after the sidebar's state is set.
    pub(super) fn push_quick_view(&mut self, app: &AppWindow) {
        if !self.quick.bound {
            app.set_quick_rows(ModelRc::from(Rc::clone(&self.quick.rows_model)));
            app.set_quick_picks(ModelRc::from(Rc::clone(&self.quick.picks_model)));
            app.set_quick_accounts(ModelRc::from(Rc::clone(&self.quick.accounts_model)));
            app.set_quick_account_lines(ModelRc::from(Rc::clone(&self.quick.menu_model)));
            app.set_quick_ais(ModelRc::from(Rc::clone(&self.quick.ais_model)));
            self.quick.bound = true;
        }
        let shown = self.quick_shown(app.get_sidebar_collapsed()) && app.get_has_tabs();
        if !shown {
            if self.quick.drag.is_some() {
                self.quick_commit_now(app);
            }
            self.quick.open = false;
        }
        let list = self.quick_sections();
        let caps = self.quick.caps;
        let facts = self.quick_facts();
        let tz = qi::local_fields;
        let (rows, content_h) = if shown {
            qi::card_layout(&list, &caps, &facts, &tz)
        } else {
            (Vec::new(), 0.0)
        };
        let (picks, list_h) = if self.quick.open {
            qi::picks(&list, &caps, &facts, &tz)
        } else {
            (Vec::new(), 0.0)
        };
        let account = match self.quick.api_last {
            None => AccountNote::Asking,
            Some(Ok(())) => AccountNote::Fine,
            Some(Err((f, retry))) => AccountNote::Failed(f, retry),
        };
        let shown_ids = qi::shown_ids(&list, &caps);
        let limits_ticked = shown_ids
            .iter()
            .any(|id| matches!(*id, "ai.five_hour" | "ai.weekly" | "ai.models"));
        let ais = self.quick_ais();
        let ai = facts.ai;
        // The foot speaks for the selected AI (rule 1416).
        let foot = match ai {
            AgentKind::Claude => qi::foot(facts.limits_at, account, limits_ticked, &tz),
            _ => {
                let note = if ai == AgentKind::Codex {
                    self.quick.codex_note
                } else {
                    self.quick.agy_note
                };
                let problem = qi::other_problem(ai, note);
                let missing = if limits_ticked && facts.limits_at.is_none() && note.is_none() {
                    format!("Asking {}.", ai.display_name())
                } else {
                    String::new()
                };
                qi::Foot {
                    missing,
                    problem,
                    link: false,
                }
            }
        };
        let view = Pushed {
            shown,
            content_h,
            open: self.quick.open,
            offsets: offsets(&picks, self.quick.drag.as_ref()),
            foot,
            offer: self.quick.temp.borrow().offer(caps.cpu_temp),
            rows,
            picks,
            list_h,
            ais: ais.clone(),
            ai,
        };
        // Rule 1407: the PC is read only for the items on screen: the card's, or all the popover lists.
        let mut wants = 0;
        if shown {
            self.quick.sampler.probe();
            for id in &shown_ids {
                wants |= bit(id);
            }
            if self.quick.open {
                for p in &view.picks {
                    if let Some(i) = &p.item {
                        wants |= bit(i.id);
                    }
                }
            }
        }
        self.quick.sampler.set_wants(wants);
        if wants == 0 {
            self.quick.pc = PcReading::default();
        }
        // Rule 1408: the selected AI's source is asked while the card shows.
        self.quick_sources(shown, ai, &facts, &shown_ids);
        self.quick_hook();
        self.quick_timer(shown || self.quick.accounts_page);
        // The account row and menu (rule 1534): the accounts change without the rows changing, so they are given
        // every time.
        let account_y = view
            .rows
            .iter()
            .find(|r| r.item.kind == qi::Kind::Account)
            .map(|r| r.y);
        self.account_weeks_step();
        self.push_quick_account(app, ai, account_y, facts.usage.plan.as_deref());
        self.push_quick_accounts(app, &facts);
        // The other accounts are asked at the normal pace while the popover, the account menu or Settings' Accounts page
        // shows them (rule 1410), slowly while only the card shows (rule 2217), and one at a time.
        let open = self.quick.open || (shown && app.get_quick_account_open());
        self.account_limits_step(open.then_some(ai), shown);
        if self.quick.pushed.as_ref() == Some(&view) {
            return;
        }
        sync_model(
            &self.quick.rows_model,
            view.rows.iter().map(row_model).collect(),
            same_row,
        );
        app.set_quick_content_h(view.content_h);
        let items: Vec<qi::Item> = view.rows.iter().map(|r| r.item.clone()).collect();
        let named = (view.ais.len() > 1).then(|| ai.display_name());
        app.set_quick_label(qi::accessible(&items, named).into());
        let strip_y = view
            .rows
            .iter()
            .find(|r| r.item.kind == qi::Kind::Strip)
            .map_or(0.0, |r| r.y);
        app.set_quick_strip_y(strip_y);
        let ai_models: Vec<QuickAi> = view
            .ais
            .iter()
            .map(|a| QuickAi {
                id: a.as_str().into(),
                name: a.display_name().into(),
                logo: logo_of(*a),
                on: *a == ai,
            })
            .collect();
        sync_model(&self.quick.ais_model, ai_models, |a, b| a == b);
        app.set_quick_ai_sel(
            view.ais
                .iter()
                .position(|a| *a == ai)
                .map_or(-1, |k| k as i32),
        );
        app.set_quick_shown(view.shown);
        app.set_quick_open(view.open);
        let models: Vec<QuickPick> = view
            .picks
            .iter()
            .zip(&view.offsets)
            .map(|(p, (s, l))| pick_model(p, *s, *l))
            .collect();
        sync_model(&self.quick.picks_model, models, |a, b| a == b);
        app.set_quick_list_h(view.list_h);
        app.set_quick_missing(view.foot.missing.as_str().into());
        app.set_quick_link(view.foot.link);
        app.set_quick_problem(view.foot.problem.as_str().into());
        app.set_quick_offer(view.offer.as_ref().map_or("", |o| o.line).into());
        app.set_quick_offer_button(view.offer.as_ref().is_some_and(|o| o.button));
        self.quick.picks = view.picks.clone();
        self.quick.pushed = Some(view);
    }

    /// Every account's limits over the open popover's list. They change without the rows changing, so they are given
    /// every time; while a drag runs they stay as they are, so the list does not move under the pointer.
    fn push_quick_accounts(&self, app: &AppWindow, facts: &Facts) {
        if self.quick.open && self.quick.drag.is_some() {
            return;
        }
        let all = match &self.accounts {
            Some(h) if self.quick.open => {
                let Ok(h) = h.try_borrow() else {
                    return;
                };
                let (active, failed) = self.limits_in_use(facts.ai);
                h.limits_of_all(facts.ai.as_str(), &active, failed)
            }
            _ => Vec::new(),
        };
        let (lines, height) = account_limits::lines(&all, facts.now_unix, &qi::local_fields);
        sync_model(
            &self.quick.accounts_model,
            lines.iter().map(limit_line).collect(),
            |a, b| a == b,
        );
        app.set_quick_accounts_h(height);
    }

    /// What `ai`'s own source read of the account in use, and why its last try gave nothing.
    pub(super) fn limits_in_use(&self, ai: AgentKind) -> (AiUsage, Option<Unread>) {
        let why = |failure| Unread {
            failure,
            gone: false,
        };
        let usage = || self.usage.ai(ai, crate::usage_feed::unix_now());
        match ai {
            AgentKind::Claude => (usage(), self.claude_unread(self.usage.limits_at())),
            // The usage kept here may be from the session files, which all Codex accounts share: the hub's own copy holds
            // only what the account's login gave.
            AgentKind::Codex => (AiUsage::default(), self.quick.codex_note.map(why)),
            AgentKind::Agy => (usage(), self.quick.agy_note.map(why)),
        }
    }

    /// Why the last try for the Claude account in use gave nothing; none once a status line reported after it.
    pub(super) fn claude_unread(&self, limits_at: Option<i64>) -> Option<Unread> {
        let (failure, _) = self.quick.api_last.and_then(Result::err)?;
        let newer = limits_at.is_some_and(|at| at > self.quick.api_at);
        (!newer).then_some(Unread {
            failure,
            gone: self.quick.api_gone,
        })
    }

    /// The 30 s tick runs only while the card, or Settings' Accounts page, shows: a reset time that passes turns its value
    /// to "–", and the accounts whose turn has come are asked.
    fn quick_timer(&mut self, shown: bool) {
        if !shown {
            if self.quick.timer.running() {
                self.quick.timer.stop();
            }
            return;
        }
        if self.quick.timer.running() {
            return;
        }
        let weak = self.me.clone();
        self.quick
            .timer
            .start(slint::TimerMode::Repeated, QUICK_TICK, move || {
                if let Some(rc) = weak.upgrade()
                    && let Ok(mut c) = rc.try_borrow_mut()
                {
                    c.quick_redraw();
                }
            });
    }

    /// The numbers changed (a status line reading, a PC reading, the timer): only the quick view is pushed again.
    pub(crate) fn quick_redraw(&mut self) {
        if let Some(app) = self.app() {
            self.push_quick_view(&app);
        }
    }

    /// A PC reading from the sampler; one that comes after the sampler stopped is dropped. A drag in progress goes on:
    /// the rows keep their places and only their values change.
    pub(super) fn quick_pc(&mut self, r: PcReading) {
        if self.quick.sampler.running() {
            self.quick.pc = r;
            self.quick_redraw();
        }
    }

    /// What this machine can read (the probe). During a drag it waits for the commit, so no row comes or goes under
    /// the pointer.
    pub(super) fn quick_caps(&mut self, caps: Caps) {
        if self.quick.drag.is_some() {
            self.quick.caps_later = Some(caps);
            return;
        }
        self.quick.caps = caps;
        self.quick_redraw();
    }

    /// One try's answer from the account source; one that comes after it stopped, or that was asked before the account
    /// in use changed (rule 1536), is dropped. A reading goes into the limits like a status line's (rule 1411).
    pub(super) fn quick_api(&mut self, a: ApiAnswer<ClaudeReading>) {
        if !self.quick.api.running() || a.account != self.quick.api.account() {
            return;
        }
        self.quick.api_at = a.at_unix;
        self.quick.api_gone = matches!(a.result, Err(Failure::NoLogin));
        self.quick.api_last = Some(match a.result {
            // Rule 1529: a failed try still brings the plan from the login, and only the plan.
            Ok(ClaudeReading {
                failed: Some(f),
                plan,
                ..
            }) => {
                self.usage.claude_extras(plan, None);
                self.quick_keep_plan(AgentKind::Claude, false);
                self.auto_usage_failed();
                Err((f, a.retry_unix))
            }
            Ok(r) => {
                // The account in use's use, for switching by itself (rule 1666) and for when it is not in use any more.
                if let Some(h) = &self.accounts {
                    let used = AccountUse::Claude(r.report.clone());
                    let mut h = h.borrow_mut();
                    // A call that was under way when a turn stopped says nothing of the stop: it is asked again. The
                    // two clocks' whole seconds may differ by one.
                    let asked = self.quick.api.held().asked_ago();
                    let early = (h.refused_ago().zip(asked)).is_some_and(|(r, a)| a > r + 1);
                    if early {
                        self.quick.api.poke();
                    }
                    h.usage_seen(used.reading(), (!early).then_some(r.room));
                    h.limits_seen("claude", used, a.at_unix);
                }
                self.auto_msg_reading(&r.report, r.room, a.at_unix);
                self.default_account_seen(AgentKind::Claude);
                self.quick_saw(AgentKind::Claude);
                self.usage.account(r.report, a.at_unix);
                self.usage.claude_extras(r.plan, r.credits);
                self.quick_keep_plan(AgentKind::Claude, false);
                Ok(())
            }
            Err(f) => {
                // Only a truly gone login comes here as NoLogin (`only_a_gone_login_signs_out`): forget the plan in
                // this run and for the next start alike.
                if f == Failure::NoLogin {
                    self.usage.claude_signed_out();
                    self.quick_keep_plan(AgentKind::Claude, true);
                }
                self.auto_usage_failed();
                Err((f, a.retry_unix))
            }
        });
        self.quick_redraw();
        self.chat_limits();
        // The account switch reads the answer first, then a stopped tab (never the other way round). With every tab
        // stopped nothing else wakes the window for either.
        if self.auto_poll || self.auto_msg.limits.active() {
            self.claude_step();
        }
    }

    /// The popover opened, or its AI changed: old readings of that AI's other accounts are asked again.
    fn quick_limits_opened(&self) {
        if self.quick.open
            && let Some(h) = &self.accounts
        {
            h.borrow_mut().limits_opened(self.quick_ai().as_str());
        }
    }

    /// The running sources of `ais` whose reading is over 30 s old ask the account in use again, when its pace allows.
    pub(super) fn quick_poke_old(&mut self, ais: &[AgentKind]) {
        let now = crate::usage_feed::unix_now();
        if ais.contains(&AgentKind::Claude)
            && self.usage.limits_at().is_none_or(|at| now - at > FRESH_S)
        {
            self.quick.api.poke();
        }
        let codex_at = self.usage.ai(AgentKind::Codex, now).at;
        if ais.contains(&AgentKind::Codex) && codex_at.is_none_or(|at| now - at > FRESH_S) {
            self.quick.codex.poke();
        }
    }

    /// A click on the card, Enter or Space: the popover opens; a second click closes it (rule 1405). An open on a
    /// reading over 30 s old asks the account again (the 60 s floor and any backoff still hold, rule 1410).
    pub(super) fn quick_clicked(&mut self) {
        self.close_menu_quietly();
        self.clear_tip();
        self.quick_finish_glide();
        self.quick.open = !self.quick.open;
        if self.quick.open {
            self.quick_poke_old(&flare_agent::kinds::RESUMABLE_AGENTS);
        }
        self.quick_limits_opened();
        // The helper's offer is looked at again on each open (rule 1485): one registry read and one pipe read, on a
        // worker.
        if self.quick.open {
            self.quick.temp.borrow().refresh();
        }
        self.quick_redraw();
    }

    /// A press outside, Escape, or a second press on the card. A glide still running is committed first.
    pub(super) fn quick_dismissed(&mut self) {
        self.quick_finish_glide();
        if self.quick.open {
            self.quick.open = false;
            self.quick_redraw();
            self.focus_terminal();
        }
    }

    /// A tick or an untick, the list's order kept; the last item the card draws stays (rule 1404).
    pub(super) fn quick_toggle(&mut self, id: &str) {
        self.quick_finish_glide();
        let list = self.quick_sections();
        if let Some(next) = qi::flip(&list, &self.quick.caps, id) {
            set_quickview_sections(&self.prefs, &next);
            self.quick_redraw();
        }
    }

    /// Bars or Dials for one section (rule 1414: each section has its own).
    pub(super) fn quick_style_picked(&mut self, sec: &str, style: i32) {
        self.quick_finish_glide();
        let style = if style == 1 {
            SectionStyle::Dials
        } else {
            SectionStyle::Bars
        };
        let list = self.quick_sections();
        set_quickview_sections(&self.prefs, &qi::restyle(&list, sec, style));
        self.quick_redraw();
    }

    /// A grip's drag began on the row `id` (kind 0 a section's heading, 1 an item): the layout is frozen now.
    pub(super) fn quick_drag_start(&mut self, id: &str, kind: i32) {
        self.quick_finish_glide();
        let Some((what, ids, slots, from)) = slots_for(&self.quick.picks, id, kind == 0) else {
            return;
        };
        let lift = (slots[from].top, slots[from].h);
        let gap = if what == DragWhat::Section {
            qi::SECTION_SPACE
        } else {
            0.0
        };
        let Some(drag) = Drag::new(slots, gap, from) else {
            return;
        };
        self.quick.drag = Some(DragRun {
            what,
            ids,
            drag,
            phase: 1,
            lift,
            keep_hi: None,
        });
        if let Some(app) = self.app() {
            app.set_quick_lift_y(lift.0);
            app.set_quick_lift_h(lift.1);
            app.set_quick_drag_dy(0.0);
            app.set_quick_phase(1);
            self.push_quick_view(&app);
        }
    }

    /// The pointer moved `dy` px from the press: the lifted rows follow it 1:1, held in their list; the others move
    /// aside when the slot changes.
    pub(super) fn quick_drag_move(&mut self, dy: f32) {
        let Some(run) = self.quick.drag.as_mut().filter(|r| r.phase == 1) else {
            return;
        };
        let changed = run.drag.follow(dy);
        let at = run.drag.dy;
        if let Some(app) = self.app() {
            app.set_quick_drag_dy(at);
            if changed {
                self.push_quick_view(&app);
            }
        }
    }

    /// The release: the row glides to its slot, then the order is committed.
    pub(super) fn quick_drag_end(&mut self) {
        let Some(run) = self.quick.drag.as_mut().filter(|r| r.phase == 1) else {
            return;
        };
        run.phase = 2;
        let to = run.drag.settle_dy();
        if let Some(app) = self.app() {
            app.set_quick_phase(2);
            app.set_quick_drag_dy(to);
        }
        self.quick_glide_timer();
    }

    /// Alt+Up or Alt+Down on the item `id`: it (or, with Shift, its section) glides one place, then is committed.
    pub(super) fn quick_key_move(&mut self, id: &str, delta: i32, section: bool) {
        self.quick_finish_glide();
        let sec_id = self
            .quick
            .picks
            .iter()
            .find(|p| p.item.is_some() && p.id() == id)
            .map(|p| p.sec_id.clone());
        let target = if section {
            sec_id
        } else {
            Some(id.to_string())
        };
        let Some(target) = target else {
            return;
        };
        let Some((what, ids, slots, from)) = slots_for(&self.quick.picks, &target, section) else {
            return;
        };
        let to = from as i64 + i64::from(delta);
        if delta == 0 || to < 0 || to >= ids.len() as i64 {
            return;
        }
        let lift = (slots[from].top, slots[from].h);
        let gap = if section { qi::SECTION_SPACE } else { 0.0 };
        let Some(mut drag) = Drag::new(slots, gap, from) else {
            return;
        };
        drag.aim(to as usize);
        let settle = drag.settle_dy();
        self.quick.drag = Some(DragRun {
            what,
            ids,
            drag,
            phase: 2,
            lift,
            keep_hi: Some(id.to_string()),
        });
        if let Some(app) = self.app() {
            app.set_quick_lift_y(lift.0);
            app.set_quick_lift_h(lift.1);
            app.set_quick_drag_dy(0.0);
            app.set_quick_phase(2);
            self.push_quick_view(&app);
            app.set_quick_drag_dy(settle);
        }
        self.quick_glide_timer();
    }

    fn quick_glide_timer(&mut self) {
        let weak = self.me.clone();
        self.quick.glide.start(
            slint::TimerMode::SingleShot,
            Duration::from_millis(GLIDE_MS),
            move || {
                if let Some(rc) = weak.upgrade()
                    && let Ok(mut c) = rc.try_borrow_mut()
                {
                    c.quick_finish_glide();
                }
            },
        );
    }

    /// A glide that has not ended yet is committed now (a key, a tick, a close or a new drag came first).
    fn quick_finish_glide(&mut self) {
        if self.quick.drag.as_ref().is_some_and(|r| r.phase == 2)
            && let Some(app) = self.app()
        {
            self.quick_commit_now(&app);
        }
    }

    /// The order the drag showed is written, and in the same frame the offsets go back to none and the rows take
    /// their new places, with no easing: nothing moves on screen.
    fn quick_commit_now(&mut self, app: &AppWindow) {
        self.quick.glide.stop();
        let Some(run) = self.quick.drag.take() else {
            return;
        };
        let list = self.quick_sections();
        let order = run.drag.reorder(&run.ids);
        let listed: Vec<&str> = order.iter().map(String::as_str).collect();
        let next = match &run.what {
            DragWhat::Section => qi::reorder_sections(&list, &listed),
            DragWhat::Item(sec) => qi::reorder_items(&list, sec, &listed),
        };
        if run.drag.from != run.drag.to
            && let Some(next) = next
        {
            set_quickview_sections(&self.prefs, &next);
        }
        if let Some(c) = self.quick.caps_later.take() {
            self.quick.caps = c;
        }
        app.set_quick_phase(0);
        app.set_quick_drag_dy(0.0);
        self.push_quick_view(app);
        if let Some(id) = run.keep_hi
            && let Some(i) = self.quick.picks.iter().position(|p| p.id() == id)
        {
            app.set_quick_hi(i as i32);
        }
    }

    /// "How to set it up": the setup page in the front tab's browser panel, else in the default browser.
    pub(super) fn quick_link_clicked(&mut self) {
        self.quick.open = false;
        self.quick_redraw();
        let front = self.front_id().filter(|id| self.is_shell_tab(id));
        let shown = front.is_some_and(|tab| self.browser_open(&tab, SETUP_URL).is_ok());
        if !shown {
            (self.deps.open_url)(SETUP_URL);
        }
    }
}

/// The CPU temperature helper in the window (rule 1485): the popover's Install helper, the sheet and the workers'
/// answers. Settings' row reads the same state and posts its buttons here.
impl AppCtl {
    /// The window hands over the real OS calls (startup; `--e2e` and tests keep none) and the first look starts.
    pub(crate) fn set_temp_os(&mut self, os: std::sync::Arc<dyn crate::temp_helper::HelperOs>) {
        let mut t = self.quick.temp.borrow_mut();
        t.set_os(os);
        t.refresh();
    }

    /// The shared state, for Settings' row.
    pub(crate) fn temp_helper(&self) -> Rc<RefCell<crate::temp_helper::TempHelper>> {
        Rc::clone(&self.quick.temp)
    }

    pub(super) fn temp_helper_msg(&mut self, m: crate::temp_helper::TempMsg) {
        use crate::temp_helper::TempMsg;
        {
            let mut t = self.quick.temp.borrow_mut();
            match m {
                TempMsg::Facts(f) => t.facts = f,
                TempMsg::Done(job, ran) => t.done(job, &ran),
                TempMsg::Button(id) => t.ask_for(&id),
            }
        }
        self.temp_pushed();
    }

    /// The popover's Install helper: the popover closes and the sheet opens.
    pub(super) fn quick_offer_clicked(&mut self) {
        self.quick_finish_glide();
        self.quick.open = false;
        self.quick
            .temp
            .borrow_mut()
            .ask_for(crate::temp_helper::INSTALL);
        self.temp_pushed();
    }

    pub(super) fn temp_sheet_cancel(&mut self) {
        self.quick.temp.borrow_mut().cancel();
        self.temp_pushed();
        self.focus_terminal();
    }

    /// Install or Remove: the run starts (one UAC prompt) and the sheet closes.
    pub(super) fn temp_sheet_primary(&mut self) {
        self.quick.temp.borrow_mut().confirm();
        self.temp_pushed();
        self.focus_terminal();
    }

    pub(super) fn temp_sheet_tick(&mut self) {
        self.quick.temp.borrow_mut().toggle_tick();
        self.temp_pushed();
    }

    /// The state changed: the sheet, the popover's offer and Settings' row follow.
    fn temp_pushed(&mut self) {
        if let Some(app) = self.weak.upgrade() {
            let sheet = self.quick.temp.borrow().sheet();
            app.set_temp_sheet_open(sheet.is_some());
            if let Some(s) = sheet {
                app.set_temp_sheet(crate::TempSheetLook {
                    title: s.title.into(),
                    body: s.body.into(),
                    faceit: s.faceit.into(),
                    tick_shown: s.tick_shown,
                    ticked: s.ticked,
                    primary: s.primary.into(),
                });
            }
        }
        self.quick_redraw();
        if let Some(s) = self.settings.clone()
            && let Ok(mut s) = s.try_borrow_mut()
        {
            s.temp_helper_changed();
        }
    }
}

#[cfg(test)]
mod tests {
    /// Rule 1901: on a Mac the agy state file is in Flare's profile folder, never in `$TMPDIR`.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_agy_state_file_is_in_the_mac_profile_folder() {
        let home = flare_win::paths::home().expect("HOME");
        assert_eq!(
            super::agy_state_file(),
            home.join("Library/Application Support/Flare/agy-statusline.json")
        );
    }
}
