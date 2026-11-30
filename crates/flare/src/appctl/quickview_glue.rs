//! The sidebar quick view in the window (issue #354, rules 1403 to 1407): the card's rows and the popover's checklist
//! from the status line's numbers (`usage_feed`), the agent hub and the PC sampler, the choices written to the prefs,
//! and the timers. What an item reads is `crate::quick_items`'s; here the facts are gathered and the models typed.
//!
//! Both lists are models kept for the window's life and changed row by row, so a new reading (every 2 s while RAM or
//! CPU shows) never rebuilds a row under the pointer or ends a drag. While the popover is open its order is fixed: a
//! tick flips a box in place, so the row under the pointer stays the same item.

use std::rc::Rc;
use std::time::Duration;

use flare_settings::quick_view::{
    QuickLook, quickview_items, quickview_look, quickview_on, set_quickview_items,
    set_quickview_look,
};
use slint::{Model, ModelRc, VecModel};

use super::AppCtl;
use crate::pc_stats::{PcReading, PcSampler};
use crate::quick_items::{self as qi, Facts, Item, Pick};
use crate::{AppWindow, QuickPick, QuickRow};

/// Where "How to set it up" leads: the feed's setup page, in the tab's browser panel.
pub(crate) const SETUP_URL: &str =
    "https://github.com/Maxaubert/Flare/blob/main/docs/quick-view.md";
/// While the card shows, a passed reset turns to "–" and the popover's age moves on within this.
const QUICK_TICK: Duration = Duration::from_secs(30);

/// What the window keeps for the quick view.
pub(crate) struct QuickState {
    /// The popover is open.
    pub(crate) open: bool,
    /// The newest RAM and CPU reading (none while the sampler is off).
    pub(crate) pc: PcReading,
    pub(crate) sampler: PcSampler,
    timer: slint::Timer,
    /// What was last given to the window, so an unchanged view is not pushed again.
    pushed: Option<Pushed>,
    /// The checklist in force (the drop and the keys map onto it).
    picks: Vec<Pick>,
    /// The popover's order while it is open (empty while closed).
    order: Vec<&'static str>,
    rows_model: Rc<VecModel<QuickRow>>,
    picks_model: Rc<VecModel<QuickPick>>,
    /// The two models were handed to the window.
    bound: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Pushed {
    shown: bool,
    look: i32,
    rows: Vec<Item>,
    open: bool,
    picks: Vec<Pick>,
    note: String,
    source: String,
    link: bool,
}

impl QuickState {
    pub(crate) fn new(post: super::Post) -> Self {
        Self {
            open: false,
            pc: PcReading::default(),
            sampler: PcSampler::new(std::sync::Arc::new(move |r| post(super::UiMsg::Pc(r)))),
            timer: slint::Timer::default(),
            pushed: None,
            picks: Vec::new(),
            order: Vec::new(),
            rows_model: Rc::new(VecModel::default()),
            picks_model: Rc::new(VecModel::default()),
            bound: false,
        }
    }
}

fn row_model(i: &Item) -> QuickRow {
    QuickRow {
        id: i.id.into(),
        label: i.label.into(),
        value: i.value.as_str().into(),
        dial: i.dial.as_str().into(),
        ticks: qi::ticks_on(i.fraction),
        tone: i.tone,
        arc: qi::arc_path(i.fraction).into(),
    }
}

/// The model takes `rows` changing only the rows that differ; a new length replaces the list.
fn sync_model<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    if model.row_count() != rows.len() {
        model.set_vec(rows);
        return;
    }
    for (i, r) in rows.into_iter().enumerate() {
        if model.row_data(i).as_ref() != Some(&r) {
            model.set_row_data(i, r);
        }
    }
}

impl AppCtl {
    /// The facts the items read now. The context is the front tab's own; a hidden session's or a remote tab's is never
    /// shown, and hidden sessions are not counted among the agents (rule 1302).
    fn quick_facts(&self) -> Facts {
        let now = crate::usage_feed::unix_now();
        let front = self.model.state.active_id.clone();
        let context = front
            .as_deref()
            .filter(|id| !self.model.is_hidden(id) && !self.hub.is_remote(id))
            .and_then(|id| self.usage.context(id));
        let ind = self.hub.indicator();
        let agents = qi::agents_count(
            ind.agent_ids(),
            ind.working_ids(),
            ind.question_ids(),
            ind.failed_ids(),
            &|id| self.model.is_hidden(id),
        );
        Facts {
            now_unix: now,
            five_hour: self.usage.five_hour(now),
            weekly: self.usage.weekly(now),
            context,
            agents,
            ram: self.quick.pc.ram,
            cpu: self.quick.pc.cpu,
            limits_at: self.usage.limits_at(),
        }
    }

    /// The ticked ids in force (the defaults join when none is known here).
    fn quick_items(&self) -> Vec<String> {
        qi::in_force(&quickview_items(&self.prefs))
    }

    /// The card shows: the switch is on, tabs are vertical, the sidebar is open and an item is ticked (rule 1404).
    pub(crate) fn quick_shown(&self, collapsed: bool) -> bool {
        quickview_on(&self.prefs)
            && self.vertical()
            && !collapsed
            && !qi::ticked(&self.quick_items()).is_empty()
    }

    /// Gives the window the quick view as it stands, starts or stops the sampler and the timer. Called from every
    /// refresh, after the sidebar's state is set.
    pub(super) fn push_quick_view(&mut self, app: &AppWindow) {
        if !self.quick.bound {
            app.set_quick_rows(ModelRc::from(Rc::clone(&self.quick.rows_model)));
            app.set_quick_picks(ModelRc::from(Rc::clone(&self.quick.picks_model)));
            self.quick.bound = true;
        }
        let shown = self.quick_shown(app.get_sidebar_collapsed()) && app.get_has_tabs();
        if !shown {
            self.quick.open = false;
        }
        let raw = self.quick_items();
        if !self.quick.open {
            self.quick.order.clear();
        } else if self.quick.order.is_empty() {
            self.quick.order = qi::list_order(&raw);
        }
        let dials = quickview_look(&self.prefs) == QuickLook::Dials;
        let facts = self.quick_facts();
        let tz = qi::local_fields;
        let rows = if shown {
            qi::card_items(&raw, dials, &facts, &tz)
        } else {
            Vec::new()
        };
        let picks = if self.quick.open {
            qi::picks(&self.quick.order, &raw, &facts, &tz)
        } else {
            Vec::new()
        };
        let hidden_dials = dials && qi::ticked(&raw).len() > qi::DIALS_MAX;
        let view = Pushed {
            shown,
            look: i32::from(dials),
            rows,
            open: self.quick.open,
            note: if hidden_dials {
                "Dials show 3 items".to_string()
            } else {
                String::new()
            },
            source: qi::source_line(facts.limits_at, facts.now_unix),
            link: facts.limits_at.is_none(),
            picks,
        };
        // Rule 1407: RAM and CPU are read only while an item that shows them is on screen.
        let pc_seen = shown && (self.quick.open || view.rows.iter().any(|r| qi::is_pc(r.id)));
        self.quick.sampler.set_running(pc_seen);
        if !pc_seen {
            self.quick.pc = PcReading::default();
        }
        self.quick_timer(shown);
        if self.quick.pushed.as_ref() == Some(&view) {
            return;
        }
        sync_model(
            &self.quick.rows_model,
            view.rows.iter().map(row_model).collect(),
        );
        app.set_quick_label(qi::accessible(&view.rows).into());
        app.set_quick_look(view.look);
        app.set_quick_shown(view.shown);
        app.set_quick_open(view.open);
        let (tops, list_h) = qi::pick_tops(&view.picks);
        let picks: Vec<QuickPick> = view
            .picks
            .iter()
            .zip(tops)
            .map(|(p, y)| QuickPick {
                id: p.item.id.into(),
                heading: p.heading.into(),
                name: p.item.name.into(),
                value: p.item.detail.as_str().into(),
                ticked: p.ticked,
                locked: p.locked,
                tone: p.item.tone,
                y,
            })
            .collect();
        sync_model(&self.quick.picks_model, picks);
        app.set_quick_list_h(list_h);
        app.set_quick_note(view.note.as_str().into());
        app.set_quick_source(view.source.as_str().into());
        app.set_quick_link(view.link);
        self.quick.picks = view.picks.clone();
        self.quick.pushed = Some(view);
    }

    /// The 30 s tick runs only while the card shows: a reset time that passes turns its value to "–".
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

    /// A RAM and CPU reading from the sampler; one that comes after the sampler stopped is dropped.
    pub(super) fn quick_pc(&mut self, r: PcReading) {
        if self.quick.sampler.running() {
            self.quick.pc = r;
            self.quick_redraw();
        }
    }

    /// A click on the card, Enter or Space: the popover opens; a second click closes it (rule 1405).
    pub(super) fn quick_clicked(&mut self) {
        self.close_menu_quietly();
        self.close_overflow_quietly();
        self.clear_tip();
        self.quick.open = !self.quick.open;
        self.quick_redraw();
    }

    /// A press outside, Escape, or a second press on the card.
    pub(super) fn quick_dismissed(&mut self) {
        if self.quick.open {
            self.quick.open = false;
            self.quick_redraw();
            self.focus_terminal();
        }
    }

    /// A tick or an untick, the list's order kept; the last ticked item stays (rule 1404).
    pub(super) fn quick_toggle(&mut self, id: &str) {
        let raw = self.quick_items();
        let order = if self.quick.order.is_empty() {
            qi::list_order(&raw)
        } else {
            self.quick.order.clone()
        };
        if let Some(next) = qi::flip(&order, &raw, id) {
            set_quickview_items(&self.prefs, &next);
            self.quick_redraw();
        }
    }

    /// Alt+Up or Alt+Down, or a drag by the grip: the row moves `delta` places (across the groups too) and the card
    /// follows the list's order.
    pub(super) fn quick_shift(&mut self, id: &str, delta: i32) {
        let raw = self.quick_items();
        let order = if self.quick.order.is_empty() {
            qi::list_order(&raw)
        } else {
            self.quick.order.clone()
        };
        if let Some(next) = qi::moved(&order, id, delta) {
            set_quickview_items(&self.prefs, &qi::stored_for(&next, &raw));
            if self.quick.open {
                self.quick.order = next;
            }
            self.quick_redraw();
        }
    }

    /// A row dropped by its grip at `y` in the list.
    pub(super) fn quick_dropped(&mut self, id: &str, y: f32) {
        if let Some(delta) = qi::drop_delta(&self.quick.picks, id, y) {
            self.quick_shift(id, delta);
        }
    }

    /// Ticks or Dials at the top of the popover.
    pub(super) fn quick_look_picked(&mut self, i: i32) {
        let look = if i == 1 {
            QuickLook::Dials
        } else {
            QuickLook::Ticks
        };
        set_quickview_look(&self.prefs, look);
        self.quick_redraw();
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
