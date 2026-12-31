//! The numbers a Claude Code status line passes on (`usage.report`, sidebar quick view, issue #354, rules 1400 to
//! 1402): the account's 5-hour and weekly limits (and, from the account only, the model limits, rule 1419). Vetted on the call thread ([`Report::from_params`]); kept by the
//! window ([`UsageState`]) in memory only.
//!
//! The limits are the account's, so the newest reading from any tab, or from the account itself (`usage_api`, rules
//! 1408 to 1411), wins. A limit whose reset time has passed is no longer shown: it reads as unknown until a new
//! reading. The quick view keeps no per-session number (rule 1418). The report's `context` ([`ContextNews`]) is the
//! tab's own: it is kept per tab, apart from the limits, for the tab menu's "Compact" row (rule 1531) and the sidebar
//! row's context bar (rule 1819). So are its `model` and `effort` ([`About`]), for that row's second line (rule 1820).

use serde_json::Value;

/// A reset time further ahead than this is not a 5-hour or weekly window: the reading is dropped (rule 1400).
pub const RESET_AHEAD_MAX_S: i64 = 8 * 24 * 3600;
/// A reset time further back than this is a stale reading: dropped.
pub const RESET_BEHIND_MAX_S: i64 = 3600;

/// One limit: how much of it is used (0 to 100) and when it resets (Unix seconds).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limit {
    pub used: f32,
    pub resets_at: i64,
}

/// The [`ModelLimit::id`] of Fable, whose row is always there and always first (rule 1419).
pub const FABLE: &str = "fable";

/// The weekly limit on one model alone, as the account names it (rule 1419).
#[derive(Clone, Debug, PartialEq)]
pub struct ModelLimit {
    pub name: String,
    /// `None`: the account names the model but gives no usable numbers for it.
    pub limit: Option<Limit>,
}

impl ModelLimit {
    /// What tells one model from another: its name in lower case (the account gives no id).
    pub fn id(&self) -> String {
        self.name.to_lowercase()
    }
}

/// One `usage.report`, vetted. A field the status line did not give (or gave as null or nonsense) is `None` and
/// leaves the kept value as it is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub five_hour: Option<Limit>,
    pub weekly: Option<Limit>,
    /// The weekly limits on one model alone (rule 1419), in the answer's order. Only the account gives them; `None`
    /// (always so for a status line) means the source did not say.
    pub models: Option<Vec<ModelLimit>>,
}

impl Report {
    /// The report in `params` (`{five_hour?: {used, resets_at}, weekly?: {..}}`), with every number checked:
    /// percentages clamped to 0 to 100, non-numbers dropped, reset times outside the window around `now_unix`
    /// dropped. Unknown keys are ignored; `context` is read apart ([`ContextNews::from_params`]).
    pub fn from_params(params: &Value, now_unix: i64) -> Report {
        Report {
            five_hour: params.get("five_hour").and_then(|v| limit(v, now_unix)),
            weekly: params.get("weekly").and_then(|v| limit(v, now_unix)),
            models: None,
        }
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.five_hour.is_none()
            && self.weekly.is_none()
            && self.models.iter().flatten().all(|m| m.limit.is_none())
    }
}

/// What a report says of its tab's context (rule 1531).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ContextNews {
    /// No `context` (an older flare-mcp, or a status line with no `context_window`), or not a number: keep the last.
    #[default]
    Keep,
    /// `context: null`: not known now (before the first answer, or just after a compact): forget the last.
    Forget,
    /// The percent in use, 0 to 100 (100: Claude compacts next).
    Used(f32),
}

impl ContextNews {
    /// The `context` in `params`.
    pub fn from_params(params: &Value) -> ContextNews {
        match params.get("context") {
            None => ContextNews::Keep,
            Some(Value::Null) => ContextNews::Forget,
            Some(v) => pct(v).map_or(ContextNews::Keep, ContextNews::Used),
        }
    }
}

/// What a report says of a tab's model or effort (rule 1820).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum WordNews {
    /// Nothing about it: the kept one stays.
    #[default]
    Keep,
    /// The report has a null one (an effort: the model takes none): the kept one is forgotten.
    Forget,
    Is(String),
}

impl WordNews {
    /// The text at `key` in `params`: one short line.
    pub fn from_params(params: &Value, key: &str) -> WordNews {
        match params.get(key) {
            Some(Value::Null) => WordNews::Forget,
            Some(Value::String(s)) => match flare_ctl::text::clean_text(s, 40) {
                s if s.is_empty() => WordNews::Keep,
                s => WordNews::Is(s),
            },
            _ => WordNews::Keep,
        }
    }

    /// Puts it on `kept`. True when that changed.
    fn apply(self, kept: &mut Option<String>) -> bool {
        let new = match self {
            WordNews::Keep => return false,
            WordNews::Forget => None,
            WordNews::Is(s) => Some(s),
        };
        let changed = *kept != new;
        *kept = new;
        changed
    }
}

/// The model's name and the effort level a report gives.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AboutNews {
    pub model: WordNews,
    pub effort: WordNews,
}

impl AboutNews {
    pub fn from_params(params: &Value) -> AboutNews {
        AboutNews {
            model: WordNews::from_params(params, "model"),
            effort: WordNews::from_params(params, "effort"),
        }
    }
}

/// A tab's own model ("Opus 5.6") and effort level ("high"), while known (rule 1820).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// A percentage: a finite number, clamped to 0 to 100.
pub fn pct(v: &Value) -> Option<f32> {
    let f = v.as_f64()?;
    f.is_finite().then(|| f.clamp(0.0, 100.0) as f32)
}

fn limit(v: &Value, now_unix: i64) -> Option<Limit> {
    let used = pct(v.get("used")?)?;
    let resets_at = v.get("resets_at")?.as_i64()?;
    in_window(resets_at, now_unix).then_some(Limit { used, resets_at })
}

/// A reset time a 5-hour or weekly limit can have as of `now_unix`: at most 8 days ahead and an hour back.
pub fn in_window(resets_at: i64, now_unix: i64) -> bool {
    resets_at >= now_unix - RESET_BEHIND_MAX_S && resets_at <= now_unix + RESET_AHEAD_MAX_S
}

/// Where the newest limits reading came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LimitsFrom {
    /// A Claude Code status line in a Flare tab (`usage.report`).
    #[default]
    StatusLine,
    /// The Claude account itself (`usage_api`).
    Account,
}

/// Which window of time a limit counts over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    FiveHour,
    Weekly,
    /// Any other window (a new bucket): drawn with its own name.
    Other,
}

/// One limit of an AI, in the shared shape every AI maps into (provider tabs, rules 1462 and 1463).
#[derive(Clone, Debug, PartialEq)]
pub struct NamedLimit {
    /// `None`: the AI's main limits (the 5-hour and Weekly items). `Some(key)`: a Model limits group, keyed by the
    /// AI's own id (a Codex `limit_name`, an agy bucket prefix such as `3p`), or for Claude, which gives none, by the
    /// model's name in lower case ("fable").
    pub group: Option<String>,
    /// The group's name as the AI gives it ("Claude and GPT models"); empty for the main limits.
    pub group_name: String,
    pub window: Window,
    /// The row's label ("Fable", "5-hour", "Weekly", a bucket's own name).
    pub name: String,
    /// Percent used, 0 to 100. `None`: no reading (its reset passed, rule 1402), or only an amount was given.
    pub used: Option<f32>,
    /// When it resets (Unix seconds). `None`: the AI gave no time (an unused agy bucket); it never expires by time,
    /// unless [`NamedLimit::expires_at`] says so.
    pub resets_at: Option<i64>,
    /// With no reset time, when the reading can no longer be current (Unix seconds): a Codex session record's time
    /// plus its window. Never shown; it only ends the reading like a passed reset does.
    pub expires_at: Option<i64>,
    /// An amount left, for a bucket that gives no fraction ("12 left").
    pub left: Option<f64>,
    /// The AI reports what is left (agy): the popover says "70 % left".
    pub as_left: bool,
    /// How long its window is, in seconds. `None`: not known, so nothing is said of its pace.
    pub span: Option<i64>,
    /// When this limit's own numbers were read (Unix seconds): a report that leaves it out does not make it newer.
    pub read_at: Option<i64>,
}

/// A window's length in seconds; `None` for one that is neither of the two.
pub fn window_span(w: Window) -> Option<i64> {
    match w {
        Window::FiveHour => Some(18_000),
        Window::Weekly => Some(604_800),
        Window::Other => None,
    }
}

impl NamedLimit {
    /// A main or model limit with a percent and an optional reset.
    pub fn pct(
        group: Option<&str>,
        window: Window,
        name: &str,
        used: f32,
        resets_at: Option<i64>,
    ) -> Self {
        NamedLimit {
            group: group.map(str::to_string),
            group_name: String::new(),
            window,
            name: name.to_string(),
            used: Some(used.clamp(0.0, 100.0)),
            resets_at,
            expires_at: None,
            left: None,
            as_left: false,
            span: window_span(window),
            read_at: None,
        }
    }
}

/// A window's place in a group: 5-hour, then Weekly, then any other (rule 1462, "one order everywhere").
pub fn window_rank(w: Window) -> u8 {
    match w {
        Window::FiveHour => 0,
        Window::Weekly => 1,
        Window::Other => 2,
    }
}

/// `limits` in the one order every AI draws (rule 1462, Max 2026-12-11): the main limits first, then each model group
/// in the order it first appears; inside each, 5-hour, then Weekly, then any other window by its name.
pub fn ordered<'a>(limits: impl IntoIterator<Item = &'a NamedLimit>) -> Vec<&'a NamedLimit> {
    let mut v: Vec<&NamedLimit> = limits.into_iter().collect();
    let mut groups: Vec<&Option<String>> = Vec::new();
    for l in &v {
        if l.group.is_some() && !groups.contains(&&l.group) {
            groups.push(&l.group);
        }
    }
    v.sort_by(|a, b| {
        let key = |l: &NamedLimit| {
            (
                groups
                    .iter()
                    .position(|g| **g == l.group)
                    .map_or(0, |i| i + 1),
                window_rank(l.window),
            )
        };
        key(a)
            .cmp(&key(b))
            .then_with(|| match (a.window, b.window) {
                (Window::Other, Window::Other) => a.name.cmp(&b.name),
                _ => std::cmp::Ordering::Equal,
            })
    });
    v
}

/// Puts `limits` in the [`ordered`] order.
pub fn order(limits: &mut Vec<NamedLimit>) {
    *limits = ordered(limits.iter()).into_iter().cloned().collect();
}

/// One AI's numbers in the shared shape: its limits, plan and credits, and when they came.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AiUsage {
    pub limits: Vec<NamedLimit>,
    /// "Max 20x", "Plus", "Pro".
    pub plan: Option<String>,
    /// "Off", "120 left", "Unlimited".
    pub credits: Option<String>,
    /// When the newest reading came (Unix seconds).
    pub at: Option<i64>,
}

impl AiUsage {
    /// The main limit of `window`, if any.
    pub fn main(&self, window: Window) -> Option<&NamedLimit> {
        self.limits
            .iter()
            .find(|l| l.group.is_none() && l.window == window)
    }

    /// The Model limits, in their order.
    pub fn models(&self) -> impl Iterator<Item = &NamedLimit> {
        self.limits.iter().filter(|l| l.group.is_some())
    }

    /// The same numbers as of `now_unix`: a limit whose reset (or, with none, its expiry) has passed reads as no
    /// reading (rule 1402).
    pub fn live(&self, now_unix: i64) -> AiUsage {
        let mut out = self.clone();
        for l in &mut out.limits {
            if l.resets_at.or(l.expires_at).is_some_and(|t| t <= now_unix) {
                l.used = None;
                l.left = None;
            }
        }
        out
    }
}

/// What the window keeps: the newest limits, with the Unix time they came and where from. Claude's limits keep their
/// own fields (rules 1408 to 1411, 1419); Codex and agy keep an [`AiUsage`] each, so two AIs never mix (rule 1463).
#[derive(Debug, Default)]
pub struct UsageState {
    five_hour: Option<Limit>,
    weekly: Option<Limit>,
    models: Vec<ModelLimit>,
    limits_at: Option<i64>,
    /// When each of Claude's limits last came with numbers, by [`KEY_FIVE`], [`KEY_WEEK`] or [`model_key`].
    read_at: std::collections::HashMap<String, i64>,
    limits_from: LimitsFrom,
    claude_plan: Option<String>,
    claude_credits: Option<String>,
    others: std::collections::HashMap<AgentKind, AiUsage>,
    /// Each tab's context in use (rule 1531), by tab id: never drawn on the quick view (rule 1418).
    contexts: std::collections::HashMap<String, f32>,
    /// Each tab's model and effort (rule 1820), by tab id: never drawn on the quick view either.
    abouts: std::collections::HashMap<String, About>,
}

pub use flare_agent::kinds::AgentKind;

const KEY_FIVE: &str = "5h";
const KEY_WEEK: &str = "week";

fn model_key(id: &str) -> String {
    format!("model:{id}")
}

impl UsageState {
    /// The account in use of `ai` changed (rule 1536): its numbers, its plan and its credits are forgotten, so the
    /// card never shows one account's numbers under another. A tab's context, model and effort are its session's, not
    /// the account's, and are sent again only once they move (rule 1580), so they stay (rules 1531 and 1820).
    pub fn forget(&mut self, ai: AgentKind) {
        if ai == AgentKind::Claude {
            let others = std::mem::take(&mut self.others);
            let contexts = std::mem::take(&mut self.contexts);
            let abouts = std::mem::take(&mut self.abouts);
            *self = UsageState {
                others,
                contexts,
                abouts,
                ..UsageState::default()
            };
        } else {
            self.others.remove(&ai);
        }
    }

    /// Takes one status line report at `now_unix`. True when something the quick view shows changed.
    pub fn report(&mut self, r: Report, now_unix: i64) -> bool {
        let mut changed = false;
        if r.five_hour.is_some() || r.weekly.is_some() {
            changed |= self.limits_from != LimitsFrom::StatusLine;
            self.limits_at = Some(now_unix);
            self.limits_from = LimitsFrom::StatusLine;
        }
        changed | self.take_limits(r, now_unix)
    }

    /// Takes what a report of `tab` says of its context (rule 1531). True when the kept percent changed.
    pub fn context(&mut self, tab: &str, news: ContextNews) -> bool {
        match news {
            ContextNews::Keep => false,
            ContextNews::Forget => self.contexts.remove(tab).is_some(),
            ContextNews::Used(c) => self.contexts.insert(tab.to_string(), c) != Some(c),
        }
    }

    /// `tab`'s context in use as a whole percent, while known (rule 1531).
    pub fn context_of(&self, tab: &str) -> Option<u8> {
        self.contexts
            .get(tab)
            .map(|c| c.round().clamp(0.0, 100.0) as u8)
    }

    /// Takes what a report of `tab` says of its model and effort (rule 1820). True when a kept one changed.
    pub fn about(&mut self, tab: &str, news: AboutNews) -> bool {
        let kept = self.abouts.entry(tab.to_string()).or_default();
        let model = news.model.apply(&mut kept.model);
        news.effort.apply(&mut kept.effort) || model
    }

    /// When the used-up limits have all reset (Unix seconds), going by the last reading; None: none is used up, as far as is
    /// known. `fable`: the limit on that model counts too.
    #[cfg(any(test, feature = "chat"))]
    pub fn spent_until(&self, fable: bool, now_unix: i64) -> Option<i64> {
        let model = self.models.iter().find(|m| fable && m.id() == FABLE);
        let all = [self.five_hour, self.weekly, model.and_then(|m| m.limit)];
        let spent = all.into_iter().flatten().filter(|l| {
            l.used.round() >= f32::from(crate::auto_switch::LIMIT_PCT) && l.resets_at > now_unix
        });
        spent.map(|l| l.resets_at).max()
    }

    /// Claude left `tab`, or it closed: its model and effort go. True when one was known.
    pub fn about_gone(&mut self, tab: &str) -> bool {
        self.abouts
            .remove(tab)
            .is_some_and(|a| a != About::default())
    }

    /// `tab`'s model and effort, while known (rule 1820).
    pub fn about_of(&self, tab: &str) -> Option<&About> {
        self.abouts.get(tab)
    }

    /// Takes one reading from the Claude account at `now_unix` (rule 1411): its limits replace the kept ones like a
    /// status line's, a null one keeps the last. An answer with both limits null is still a reading: the popover says the account was asked then. Always true (the age in
    /// the popover moves).
    pub fn account(&mut self, r: Report, now_unix: i64) -> bool {
        self.take_limits(r, now_unix);
        self.limits_at = Some(now_unix);
        self.limits_from = LimitsFrom::Account;
        true
    }

    fn take_limits(&mut self, r: Report, now_unix: i64) -> bool {
        let mut changed = false;
        if let Some(l) = r.five_hour {
            self.read_at.insert(KEY_FIVE.to_string(), now_unix);
            changed |= self.five_hour.replace(l) != Some(l);
        }
        if let Some(l) = r.weekly {
            self.read_at.insert(KEY_WEEK.to_string(), now_unix);
            changed |= self.weekly.replace(l) != Some(l);
        }
        // The new list replaces the kept one (rule 1419), but a model with no usable numbers keeps its last ones (as a
        // null does, rule 1411), and so does a Fable the answer leaves out.
        if let Some(mut new) = r.models {
            for m in &mut new {
                if m.limit.is_none() {
                    m.limit = self.kept_model(&m.id());
                } else {
                    self.read_at.insert(model_key(&m.id()), now_unix);
                }
            }
            if let Some(old) = self.models.iter().find(|m| m.id() == FABLE)
                && !new.iter().any(|m| m.id() == FABLE)
            {
                new.push(old.clone());
            }
            changed |= self.models != new;
            self.models = new;
        }
        changed
    }

    /// The kept limit of the model `id`, its reset passed or not.
    fn kept_model(&self, id: &str) -> Option<Limit> {
        self.models.iter().find(|m| m.id() == id)?.limit
    }

    /// The 5-hour limit as of `now_unix`: `None` before any reading and once its reset time has passed.
    #[cfg(test)]
    pub fn five_hour(&self, now_unix: i64) -> Option<Limit> {
        live(self.five_hour, now_unix)
    }

    /// The weekly limit as of `now_unix`, like [`UsageState::five_hour`].
    #[cfg(test)]
    pub fn weekly(&self, now_unix: i64) -> Option<Limit> {
        live(self.weekly, now_unix)
    }

    /// The weekly limit of the model `id` as of `now_unix`, like [`UsageState::five_hour`]; only the account sets it,
    /// and a status line reading leaves it as it is.
    #[cfg(test)]
    pub fn model(&self, id: &str, now_unix: i64) -> Option<Limit> {
        live(self.kept_model(id), now_unix)
    }

    /// [`UsageState::model`] of Fable.
    #[cfg(test)]
    pub fn fable(&self, now_unix: i64) -> Option<Limit> {
        self.model(FABLE, now_unix)
    }

    /// When the newest limits reading came (Unix seconds), for the popover's "3 m ago".
    pub fn limits_at(&self) -> Option<i64> {
        self.limits_at
    }

    /// Where the newest limits reading came from (meaningful once [`UsageState::limits_at`] is some).
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the popover no longer names the source (rule 1416); the tests still pin it"
        )
    )]
    pub fn limits_from(&self) -> LimitsFrom {
        self.limits_from
    }

    /// Claude Code's login is gone: its plan is no longer known (rule 1529).
    pub fn claude_signed_out(&mut self) {
        self.claude_plan = None;
    }

    /// Claude's plan (from its login) and credits (from the account's answer); a `None` keeps the last.
    pub fn claude_extras(&mut self, plan: Option<String>, credits: Option<String>) {
        if plan.is_some() {
            self.claude_plan = plan;
        }
        if credits.is_some() {
            self.claude_credits = credits;
        }
    }

    /// One reading of Codex or agy at `now_unix` (a Claude reading goes through [`UsageState::report`] and
    /// [`UsageState::account`]). Its limits replace the AI's kept ones when it has any, and are as old as the reading's
    /// own `at` (a Codex session record's time) or else `now_unix`; a reading older than the kept limits leaves them.
    /// A reading with no limits never makes the kept ones look newer. A missing plan or credits keeps the last (the agy
    /// status line has no credits, `agy usage` no plan). True when the card may change.
    pub fn take(&mut self, ai: AgentKind, u: AiUsage, now_unix: i64) -> bool {
        if ai == AgentKind::Claude {
            return false;
        }
        let kept = self.others.entry(ai).or_default();
        let before = kept.clone();
        let at = u.at.unwrap_or(now_unix);
        let older = kept.at.is_some_and(|k| at < k) && !kept.limits.is_empty();
        if !u.limits.is_empty() && !older {
            // A group whose name this reading lacks (the agy status line gives only ids) keeps the last name.
            let mut limits = u.limits;
            for l in &mut limits {
                if l.group_name.is_empty()
                    && let Some(old) = kept
                        .limits
                        .iter()
                        .find(|o| o.group == l.group && !o.group_name.is_empty())
                {
                    l.group_name = old.group_name.clone();
                }
            }
            order(&mut limits);
            kept.limits = limits;
            kept.at = Some(at);
        } else if kept.at.is_none() {
            // Asked, with no limits to show yet: the card stops saying "Asking".
            kept.at = Some(at);
        }
        if u.plan.is_some() {
            kept.plan = u.plan;
        }
        if u.credits.is_some() {
            kept.credits = u.credits;
        }
        *kept != before
    }

    /// One AI's numbers as of `now_unix`, in the shared shape: Claude's from its own fields (each model as a Model
    /// limit, Fable first), the others' as kept. Never another AI's (rule 1463).
    pub fn ai(&self, ai: AgentKind, now_unix: i64) -> AiUsage {
        match ai {
            AgentKind::Claude => {
                let mut limits = Vec::new();
                let read_at = |key: &str| self.read_at.get(key).copied();
                let mut push = |key: &str, window, name: &str, l: Option<Limit>| {
                    if let Some(l) = live(l, now_unix) {
                        limits.push(NamedLimit {
                            read_at: read_at(key),
                            ..NamedLimit::pct(None, window, name, l.used, Some(l.resets_at))
                        });
                    }
                };
                push(KEY_FIVE, Window::FiveHour, "5-hour", self.five_hour);
                push(KEY_WEEK, Window::Weekly, "Weekly", self.weekly);
                // Claude's Fable row is always there, "–" before the account's first answer (as before the tabs).
                // Every other model the account names follows, in the answer's order (rule 1419).
                let row = |id: &str, name: &str, l: Option<Limit>| {
                    let l = live(l, now_unix);
                    NamedLimit {
                        used: l.map(|l| l.used),
                        resets_at: l.map(|l| l.resets_at),
                        read_at: l.and_then(|_| read_at(&model_key(id))),
                        ..NamedLimit::pct(Some(id), Window::Weekly, name, 0.0, None)
                    }
                };
                limits.push(row(FABLE, "Fable", self.kept_model(FABLE)));
                limits.extend(
                    self.models
                        .iter()
                        .map(|m| (m.id(), m))
                        .filter(|(id, _)| id != FABLE)
                        .map(|(id, m)| row(&id, &m.name, m.limit)),
                );
                AiUsage {
                    limits,
                    plan: self.claude_plan.clone(),
                    credits: self.claude_credits.clone(),
                    at: self.limits_at,
                }
            }
            other => self
                .others
                .get(&other)
                .map(|u| {
                    let mut u = u.live(now_unix);
                    for l in &mut u.limits {
                        l.read_at = u.at;
                    }
                    u
                })
                .unwrap_or_default(),
        }
    }
}

fn live(l: Option<Limit>, now_unix: i64) -> Option<Limit> {
    l.filter(|l| l.resets_at > now_unix)
}

/// The wall clock in Unix seconds (0 if the clock is before 1970).
pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_796_000_000;

    #[test]
    fn a_full_report_is_read_and_clamped() {
        let r = Report::from_params(
            &json!({
                "five_hour": {"used": 62.4, "resets_at": NOW + 7800},
                "weekly": {"used": 130, "resets_at": NOW + 3 * 86400},
                "context": 41,
                "other": "ignored"
            }),
            NOW,
        );
        assert_eq!(
            r.five_hour,
            Some(Limit {
                used: 62.4,
                resets_at: NOW + 7800
            })
        );
        assert_eq!(r.weekly.map(|l| l.used), Some(100.0));
    }

    /// Rules 1418 and 1531: a `context` is never a limits reading (the quick view stays app-wide); it is kept per tab
    /// for the tab menu only.
    #[test]
    fn a_context_is_no_limits_reading() {
        let params = json!({"context": 41});
        let r = Report::from_params(&params, NOW);
        assert!(r.is_empty());
        let mut s = UsageState::default();
        assert!(!s.report(r, NOW));
        assert_eq!(
            s.limits_at(),
            None,
            "a context alone is not a limits reading"
        );
        assert!(s.context("a", ContextNews::from_params(&params)));
        assert_eq!((s.context_of("a"), s.context_of("b")), (Some(41), None));
        assert_eq!(s.limits_at(), None);
    }

    /// Rule 1580: the plugin's context module reports the context alone. That never clears or ages the limits a status
    /// line or the account gave before.
    #[test]
    fn a_context_alone_keeps_the_limits_read_before() {
        let mut s = UsageState::default();
        let full = json!({"five_hour": {"used": 62, "resets_at": NOW + 600}, "context": 41});
        assert!(s.report(Report::from_params(&full, NOW), NOW));
        let before = (s.five_hour(NOW), s.limits_at(), s.limits_from());
        let alone = json!({"context": 14});
        assert!(!s.report(Report::from_params(&alone, NOW + 30), NOW + 30));
        assert!(s.context("a", ContextNews::from_params(&alone)));
        assert_eq!((s.five_hour(NOW), s.limits_at(), s.limits_from()), before);
        assert_eq!(s.context_of("a"), Some(14));
    }

    /// Rule 1531: a number replaces the tab's percent (clamped, rounded), null forgets it (after a compact), no key or
    /// a non-number keeps it.
    #[test]
    fn a_tabs_context_is_kept_until_null_says_forget() {
        let news = |v: serde_json::Value| ContextNews::from_params(&v);
        assert_eq!(news(json!({})), ContextNews::Keep);
        assert_eq!(news(json!({"context": "41"})), ContextNews::Keep);
        assert_eq!(news(json!({"context": null})), ContextNews::Forget);
        assert_eq!(news(json!({"context": 130})), ContextNews::Used(100.0));
        let mut s = UsageState::default();
        assert!(s.context("a", news(json!({"context": 96.4}))));
        assert!(!s.context("a", news(json!({"context": 96.4}))), "the same");
        assert!(!s.context("a", news(json!({}))));
        assert_eq!(s.context_of("a"), Some(96));
        assert!(s.context("a", news(json!({"context": null}))));
        assert_eq!(
            s.context_of("a"),
            None,
            "no stale high percent after a compact"
        );
        assert!(!s.context("a", ContextNews::Forget));
    }

    /// Rule 1820: a tab's model and effort are vetted text and its own; no key or a wrong one keeps them, null forgets
    /// that one, and neither is a limits reading.
    #[test]
    fn a_tabs_model_and_effort_are_kept_until_said_otherwise() {
        let news = |v: serde_json::Value| AboutNews::from_params(&v);
        let mut s = UsageState::default();
        let both = json!({"model": "Opus 5.6", "effort": "high"});
        assert!(Report::from_params(&both, NOW).is_empty());
        assert!(s.about("a", news(both.clone())));
        assert!(!s.about("a", news(both)), "the same");
        assert!(!s.about("a", news(json!({"context": 3}))), "no key");
        assert!(!s.about("a", news(json!({"model": 5, "effort": " "}))));
        let read = |s: &UsageState, tab: &str| {
            let a = s.about_of(tab).cloned().unwrap_or_default();
            (a.model, a.effort)
        };
        let t = |s: &str| Some(s.to_string());
        assert_eq!(read(&s, "a"), (t("Opus 5.6"), t("high")));
        assert_eq!(read(&s, "b"), (None, None), "a's is a's own");
        assert!(s.about("a", news(json!({"model": "Haiku\n4.5", "effort": null}))));
        assert_eq!(read(&s, "a"), (t("Haiku 4.5"), None));
        s.context("a", ContextNews::Forget);
        assert_eq!(read(&s, "a").0, t("Haiku 4.5"), "a compact keeps it");
        assert!(s.about_gone("a"));
        assert!(!s.about_gone("a"));
        assert_eq!(read(&s, "a"), (None, None));
        let WordNews::Is(long) = WordNews::from_params(&json!({"model": "x".repeat(500)}), "model")
        else {
            panic!("a text");
        };
        assert!(long.len() <= 43, "{long}");
    }

    /// Rules 1531, 1536 and 1820: another account in use takes the limits, never a tab's context, model or effort.
    #[test]
    fn another_account_forgets_the_limits_and_keeps_what_is_the_tabs() {
        let mut s = UsageState::default();
        let full = json!({"five_hour": {"used": 62, "resets_at": NOW + 600}});
        assert!(s.report(Report::from_params(&full, NOW), NOW));
        s.context("a", ContextNews::Used(41.0));
        s.about("a", AboutNews::from_params(&json!({"model": "Opus 5.6"})));
        s.forget(AgentKind::Claude);
        let model = s.about_of("a").and_then(|a| a.model.as_deref());
        assert_eq!(model, Some("Opus 5.6"));
        assert_eq!((s.five_hour(NOW), s.limits_at()), (None, None));
        assert_eq!(s.context_of("a"), Some(41));
    }

    #[test]
    fn nonsense_and_far_reset_times_are_dropped() {
        for bad in [
            json!({"five_hour": {"used": "62", "resets_at": NOW + 60}}),
            json!({"five_hour": {"used": 62}}),
            json!({"five_hour": {"used": 62, "resets_at": NOW + RESET_AHEAD_MAX_S + 1}}),
            json!({"five_hour": {"used": 62, "resets_at": NOW - RESET_BEHIND_MAX_S - 1}}),
            json!({"five_hour": null, "weekly": []}),
            json!("not an object"),
        ] {
            assert!(Report::from_params(&bad, NOW).is_empty(), "{bad}");
        }
    }

    #[test]
    fn limits_are_app_wide_and_the_newest_wins() {
        let mut s = UsageState::default();
        let a = Report::from_params(&json!({"weekly": {"used": 40, "resets_at": NOW + 99}}), NOW);
        let b = Report::from_params(&json!({"weekly": {"used": 41, "resets_at": NOW + 99}}), NOW);
        assert!(s.report(a, NOW));
        assert!(s.report(b.clone(), NOW + 5));
        assert_eq!(s.weekly(NOW + 6).map(|l| l.used), Some(41.0));
        assert_eq!(s.limits_at(), Some(NOW + 5));
        // The same reading again changes nothing the card shows.
        assert!(!s.report(b, NOW + 7));
    }

    #[test]
    fn a_null_field_keeps_the_last_reading_until_its_reset_passes() {
        let mut s = UsageState::default();
        let r = Report::from_params(
            &json!({"five_hour": {"used": 62, "resets_at": NOW + 100}}),
            NOW,
        );
        s.report(r, NOW);
        s.report(
            Report::from_params(&json!({"five_hour": null}), NOW + 10),
            NOW + 10,
        );
        assert_eq!(s.five_hour(NOW + 99).map(|l| l.used), Some(62.0));
        assert_eq!(
            s.five_hour(NOW + 100),
            None,
            "a passed reset reads as unknown"
        );
    }

    /// Rule 1411: the newest reading wins whichever source it came from, and a null field from the account keeps the
    /// last reading.
    #[test]
    fn the_newest_reading_wins_whichever_source_it_came_from() {
        let mut s = UsageState::default();
        let line = Report::from_params(
            &json!({"five_hour": {"used": 62, "resets_at": NOW + 99}, "weekly": {"used": 40, "resets_at": NOW + 999}}),
            NOW,
        );
        s.report(line, NOW);
        assert_eq!(s.limits_from(), LimitsFrom::StatusLine);
        let account = Report {
            five_hour: None,
            weekly: Some(Limit {
                used: 41.0,
                resets_at: NOW + 999,
            }),
            models: Some(vec![model("Fable", Some(16.0))]),
        };
        assert!(s.account(account, NOW + 10));
        assert_eq!(s.limits_from(), LimitsFrom::Account);
        assert_eq!(s.limits_at(), Some(NOW + 10));
        assert_eq!(s.weekly(NOW + 11).map(|l| l.used), Some(41.0));
        assert_eq!(
            s.five_hour(NOW + 11).map(|l| l.used),
            Some(62.0),
            "a null field keeps the last reading"
        );
        // A newer status line reading wins again.
        let line = Report::from_params(
            &json!({"weekly": {"used": 42, "resets_at": NOW + 999}}),
            NOW,
        );
        assert!(s.report(line, NOW + 20));
        assert_eq!(s.limits_from(), LimitsFrom::StatusLine);
        assert_eq!(s.weekly(NOW + 21).map(|l| l.used), Some(42.0));
        assert_eq!(
            s.fable(NOW + 21).map(|l| l.used),
            Some(16.0),
            "a status line never blanks the Fable limit (rule 1419)"
        );
        // An account answer with both limits null still counts as a reading of the account.
        s.account(Report::default(), NOW + 30);
        assert_eq!(s.limits_from(), LimitsFrom::Account);
        assert_eq!(s.weekly(NOW + 31).map(|l| l.used), Some(42.0));
    }

    fn model(name: &str, used: Option<f32>) -> ModelLimit {
        ModelLimit {
            name: name.into(),
            limit: used.map(|used| Limit {
                used,
                resets_at: NOW + 999,
            }),
        }
    }

    /// Rule 1419: every model the account names is a row, Fable first and always there; the rest in the answer's order.
    /// A null number keeps the last, a model no longer named goes (Fable stays), a passed reset reads as unknown, a
    /// status line changes none and another account clears all.
    #[test]
    fn every_model_limit_is_a_row_with_fable_first() {
        let rows = |s: &UsageState, now: i64| -> Vec<(String, String, Option<f32>)> {
            s.ai(AgentKind::Claude, now)
                .models()
                .map(|l| {
                    assert_eq!((l.window, l.group_name.as_str()), (Window::Weekly, ""));
                    (l.group.clone().unwrap(), l.name.clone(), l.used)
                })
                .collect()
        };
        let row =
            |id: &str, name: &str, used: Option<f32>| (id.to_string(), name.to_string(), used);
        let says = |models: Vec<ModelLimit>| Report {
            models: Some(models),
            ..Report::default()
        };
        let mut s = UsageState::default();
        assert_eq!(rows(&s, NOW), [row("fable", "Fable", None)]);
        s.account(
            says(vec![
                model("Sonnet", Some(7.0)),
                model("Opus", Some(30.0)),
                model("fable", Some(16.0)),
                model("Haiku", None),
            ]),
            NOW,
        );
        let all = [
            row("fable", "Fable", Some(16.0)),
            row("sonnet", "Sonnet", Some(7.0)),
            row("opus", "Opus", Some(30.0)),
            row("haiku", "Haiku", None),
        ];
        assert_eq!(rows(&s, NOW), all);
        // A status line, and an answer that says nothing of the models, change none.
        let line = json!({"weekly": {"used": 42, "resets_at": NOW + 999}});
        s.report(Report::from_params(&line, NOW), NOW);
        s.account(Report::default(), NOW);
        assert_eq!(rows(&s, NOW), all);
        // Opus has no number now: its last one stays. Sonnet and Haiku are gone, Fable never goes.
        s.account(says(vec![model("Opus", None)]), NOW + 1);
        assert_eq!(
            rows(&s, NOW + 1),
            [
                row("fable", "Fable", Some(16.0)),
                row("opus", "Opus", Some(30.0))
            ]
        );
        assert_eq!(s.model("opus", NOW + 1).map(|l| l.used), Some(30.0));
        assert_eq!(
            rows(&s, NOW + 999),
            [row("fable", "Fable", None), row("opus", "Opus", None)],
            "their resets passed"
        );
        s.forget(AgentKind::Claude);
        assert_eq!(rows(&s, NOW), [row("fable", "Fable", None)]);
    }

    /// A limit is as old as its own last numbers: a status line (which gives no model limits) or a null makes no other
    /// limit look newly read. Another account forgets the times.
    #[test]
    fn a_status_line_never_makes_a_model_limit_look_newly_read() {
        let read = |s: &UsageState, now: i64| -> Vec<(String, Option<i64>)> {
            s.ai(AgentKind::Claude, now)
                .limits
                .into_iter()
                .map(|l| (l.name, l.read_at))
                .collect()
        };
        let row = |name: &str, at: Option<i64>| (name.to_string(), at);
        let line = |v: serde_json::Value, now: i64| Report::from_params(&v, now);
        let mut s = UsageState::default();
        assert_eq!(read(&s, NOW), [row("Fable", None)]);
        let both = json!({
            "five_hour": {"used": 10, "resets_at": NOW + 999},
            "weekly": {"used": 40, "resets_at": NOW + 999}
        });
        s.account(
            Report {
                models: Some(vec![model("Fable", Some(16.0)), model("Opus", Some(30.0))]),
                ..line(both, NOW)
            },
            NOW,
        );
        s.report(
            line(
                json!({"weekly": {"used": 40, "resets_at": NOW + 999}}),
                NOW + 60,
            ),
            NOW + 60,
        );
        assert_eq!(
            read(&s, NOW + 60),
            [
                row("5-hour", Some(NOW)),
                row("Weekly", Some(NOW + 60)),
                row("Fable", Some(NOW)),
                row("Opus", Some(NOW)),
            ]
        );
        // The account names both models but gives numbers for one: the other keeps its old time with its old numbers.
        s.account(
            Report {
                models: Some(vec![model("Fable", None), model("Opus", Some(31.0))]),
                ..Report::default()
            },
            NOW + 90,
        );
        assert_eq!(
            read(&s, NOW + 90)[2..],
            [row("Fable", Some(NOW)), row("Opus", Some(NOW + 90))]
        );
        s.forget(AgentKind::Claude);
        assert_eq!(read(&s, NOW + 90), [row("Fable", None)]);
        // Codex and agy give all their limits in one reading: each is as old as that reading.
        let mut old = codex(50.0);
        old.at = Some(NOW - 600);
        s.take(AgentKind::Codex, old, NOW);
        let c = s.ai(AgentKind::Codex, NOW);
        assert_eq!(
            c.main(Window::Weekly).and_then(|l| l.read_at),
            Some(NOW - 600)
        );
    }

    fn codex(used: f32) -> AiUsage {
        AiUsage {
            limits: vec![NamedLimit::pct(
                None,
                Window::Weekly,
                "Weekly",
                used,
                Some(NOW + 999),
            )],
            plan: Some("Plus".into()),
            credits: None,
            at: None,
        }
    }

    /// Rule 1463: each AI keeps its own numbers; a reading of one never shows on another.
    #[test]
    fn two_ais_never_mix() {
        let mut s = UsageState::default();
        s.report(
            Report::from_params(&json!({"weekly": {"used": 40, "resets_at": NOW + 99}}), NOW),
            NOW,
        );
        assert!(s.take(AgentKind::Codex, codex(33.0), NOW));
        assert!(
            !s.take(AgentKind::Claude, codex(99.0), NOW),
            "Claude never takes another AI's shape"
        );
        let c = s.ai(AgentKind::Codex, NOW);
        assert_eq!(c.main(Window::Weekly).and_then(|l| l.used), Some(33.0));
        assert_eq!(c.plan.as_deref(), Some("Plus"));
        let cl = s.ai(AgentKind::Claude, NOW);
        assert_eq!(cl.main(Window::Weekly).and_then(|l| l.used), Some(40.0));
        assert_eq!(cl.plan, None);
        assert_eq!(
            s.ai(AgentKind::Agy, NOW),
            AiUsage::default(),
            "agy has nothing"
        );
        // Claude's Fable row is there before any reading, as "–".
        let fable: Vec<_> = cl.models().collect();
        assert_eq!((fable.len(), fable[0].used), (1, None));
    }

    /// A missing plan or credits keeps the last; limits with no reset never expire by time; a passed one reads "–".
    #[test]
    fn a_reading_keeps_what_it_lacks_and_a_missing_reset_never_expires() {
        let mut s = UsageState::default();
        let mut first = codex(10.0);
        first.credits = Some("120 left".into());
        first.limits.push(NamedLimit {
            group_name: "Claude and GPT models".into(),
            ..NamedLimit::pct(Some("3p"), Window::FiveHour, "5-hour", 0.0, None)
        });
        s.take(AgentKind::Agy, first, NOW);
        let mut next = codex(20.0);
        next.plan = None;
        next.limits.push(NamedLimit::pct(
            Some("3p"),
            Window::FiveHour,
            "5-hour",
            5.0,
            None,
        ));
        s.take(AgentKind::Agy, next, NOW + 5);
        let a = s.ai(AgentKind::Agy, NOW + 10 * 86_400);
        assert_eq!(a.plan.as_deref(), Some("Plus"));
        assert_eq!(a.credits.as_deref(), Some("120 left"));
        assert_eq!(
            a.main(Window::Weekly).and_then(|l| l.used),
            None,
            "its reset passed"
        );
        let m = a.models().next().unwrap();
        assert_eq!(m.used, Some(5.0), "no reset: never expires");
        assert_eq!(
            m.group_name, "Claude and GPT models",
            "the name is kept from the last reading"
        );
    }

    /// Rule 1462, one order everywhere: main limits first, then each group as it first appears; inside each, 5-hour,
    /// Weekly, then other windows by name. A Codex or agy reading is kept in that order.
    #[test]
    fn one_order_for_every_ai() {
        let l = |g: Option<&str>, w: Window, n: &str| NamedLimit::pct(g, w, n, 1.0, None);
        let mut v = vec![
            l(Some("b"), Window::Other, "Monthly"),
            l(Some("b"), Window::Weekly, "Weekly"),
            l(None, Window::Weekly, "Weekly"),
            l(Some("a"), Window::FiveHour, "5-hour"),
            l(Some("b"), Window::Other, "Daily"),
            l(None, Window::FiveHour, "5-hour"),
            l(Some("b"), Window::FiveHour, "5-hour"),
        ];
        let want = [
            (None, "5-hour"),
            (None, "Weekly"),
            (Some("b"), "5-hour"),
            (Some("b"), "Weekly"),
            (Some("b"), "Daily"),
            (Some("b"), "Monthly"),
            (Some("a"), "5-hour"),
        ];
        let got = |v: &[NamedLimit]| -> Vec<(Option<String>, String)> {
            v.iter()
                .map(|l| (l.group.clone(), l.name.clone()))
                .collect()
        };
        let want: Vec<(Option<String>, String)> = want
            .iter()
            .map(|(g, n)| (g.map(str::to_string), n.to_string()))
            .collect();
        let mut s = UsageState::default();
        s.take(
            AgentKind::Codex,
            AiUsage {
                limits: v.clone(),
                ..AiUsage::default()
            },
            NOW,
        );
        assert_eq!(got(&s.ai(AgentKind::Codex, NOW).limits), want);
        order(&mut v);
        assert_eq!(got(&v), want);
    }

    /// A reading with no limits (a plan-only agy report) never makes the kept limits look newer; a reading's own
    /// time (a Codex session record) is its age, and one older than the kept limits leaves them.
    #[test]
    fn only_new_limits_move_the_time() {
        let mut s = UsageState::default();
        s.take(AgentKind::Agy, codex(10.0), NOW);
        let plan_only = AiUsage {
            plan: Some("Pro".into()),
            ..AiUsage::default()
        };
        assert!(s.take(AgentKind::Agy, plan_only, NOW + 600));
        let a = s.ai(AgentKind::Agy, NOW + 600);
        assert_eq!((a.at, a.plan.as_deref()), (Some(NOW), Some("Pro")));
        // Asked with nothing to show yet: a time, so the card stops asking.
        let mut t = UsageState::default();
        t.take(AgentKind::Agy, AiUsage::default(), NOW);
        assert_eq!(t.ai(AgentKind::Agy, NOW).at, Some(NOW));
        // A session record from 3 days ago is 3 days old, and an older one never replaces newer limits.
        let mut c = UsageState::default();
        let mut old = codex(50.0);
        old.at = Some(NOW - 3 * 86_400);
        c.take(AgentKind::Codex, old, NOW);
        assert_eq!(c.ai(AgentKind::Codex, NOW).at, Some(NOW - 3 * 86_400));
        c.take(AgentKind::Codex, codex(5.0), NOW);
        let mut older = codex(70.0);
        older.at = Some(NOW - 86_400);
        c.take(AgentKind::Codex, older, NOW + 1);
        let u = c.ai(AgentKind::Codex, NOW + 1);
        assert_eq!(
            (u.at, u.main(Window::Weekly).and_then(|l| l.used)),
            (Some(NOW), Some(5.0))
        );
        // With no reset, a limit ends at its expiry.
        let mut e = UsageState::default();
        e.take(
            AgentKind::Codex,
            AiUsage {
                limits: vec![NamedLimit {
                    expires_at: Some(NOW + 50),
                    ..NamedLimit::pct(None, Window::FiveHour, "5-hour", 9.0, None)
                }],
                ..AiUsage::default()
            },
            NOW,
        );
        let live = |t| {
            e.ai(AgentKind::Codex, t)
                .main(Window::FiveHour)
                .and_then(|l| l.used)
        };
        assert_eq!((live(NOW + 49), live(NOW + 50)), (Some(9.0), None));
    }
}
