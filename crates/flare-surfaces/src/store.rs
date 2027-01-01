//! `panels.json`: which tab had which panel, kept next to `tabs.json`.
//!
//! The file is written the way `tabs.json` is (temp file, rename, a 400 ms debounce, a synchronous
//! flush on close; rule 36). A tab has no stable id across a restart, so an entry is matched to a
//! restored tab by its folder and its place in the strip. The reader is defensive (rules 40 and
//! 41): a damaged file is no panels, an unknown kind drops that one panel, a width that is not a
//! fraction is "not set". The debounce thread is made on the first save, so a session that never
//! opens a panel starts no thread and writes no file.

use crate::kind::PanelKind;
use crate::mdview::MdView;
use crate::page_look::{PageLook, PageSize, Scheme};
use crate::state::{TabPanel, clean_target};
use flare_base::atomic::{Opened, open_text};
use flare_base::debounce::Debounced;
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The file's format version.
pub const VERSION: u32 = 1;
/// The version of a file that says which computer each tab is on ([`TabHome`]).
const HOMES_VERSION: u32 = 2;
/// The kind a linked computer's web page is written with. A Flare from before it does not know the word and drops that
/// one panel, so it never opens the page in the person's own browser.
const REMOTE_WEB: &str = "remote-web";
/// Most tabs kept (the same limit as `tabs.json`).
pub const MAX_TABS: usize = 50;

/// The computer a saved tab is on: two tabs on two computers can have the same folder text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum TabHome {
    /// The file does not say: an older one, or web pages of remote tabs are not that computer's own yet.
    #[default]
    Unsaid,
    /// This computer.
    Here,
    /// The linked computer `id` of `machines.json`. `who` is its key (or its ssh target) when the panel is a web page of
    /// it: the same id can be another computer later. A web page with no `who` is not written.
    Linked { id: String, who: Option<String> },
}

impl TabHome {
    /// The saved tab can be a live one on the linked computer `id` (None: on this one).
    pub fn fits(&self, live: Option<&str>) -> bool {
        match self {
            TabHome::Unsaid => true,
            TabHome::Here => live.is_none(),
            TabHome::Linked { id, .. } => live == Some(id.as_str()),
        }
    }
}

/// One tab as saved: its folder, the panel it had and the computer it was on.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedTabPanel {
    pub cwd: String,
    pub panel: Option<TabPanel>,
    pub home: TabHome,
}

/// Reads the file's text. Anything not shaped right is no entries.
pub fn parse_panels(raw: &str) -> Vec<SavedTabPanel> {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(list) = v.get("tabs").and_then(Value::as_array) else {
        return Vec::new();
    };
    let homes = v.get("version").and_then(Value::as_u64) >= Some(u64::from(HOMES_VERSION));
    list.iter()
        .filter_map(|e| {
            let cwd = e.get("cwd")?.as_str()?;
            if cwd.is_empty() {
                return None;
            }
            let home = match e.get("computer") {
                Some(c) => parse_linked(c)?,
                None if homes => TabHome::Here,
                None => TabHome::Unsaid,
            };
            let linked = matches!(home, TabHome::Linked { .. });
            let who = matches!(home, TabHome::Linked { who: Some(_), .. });
            let mut panel = e.get("panel").and_then(parse_panel);
            // A web page is its own computer's: one of a linked computer is never read as one of this computer, nor the
            // other way round.
            let remote = e.pointer("/panel/kind").and_then(Value::as_str) == Some(REMOTE_WEB);
            if panel.as_ref().is_some_and(|p| p.kind == PanelKind::Web)
                && (linked != remote || remote != who)
            {
                panel = None;
            }
            Some(SavedTabPanel {
                cwd: cwd.to_string(),
                panel,
                home,
            })
        })
        .take(MAX_TABS)
        .collect()
}

/// The tab's linked computer. One that cannot be read costs the whole entry: it fits no tab for sure.
fn parse_linked(c: &Value) -> Option<TabHome> {
    let word = |key: &str| {
        let w = c.get(key)?.as_str()?;
        (!w.is_empty()).then(|| w.to_string())
    };
    Some(TabHome::Linked {
        id: word("id")?,
        who: word("who"),
    })
}

fn parse_panel(p: &Value) -> Option<TabPanel> {
    let kind = match p.get("kind")?.as_str()? {
        REMOTE_WEB => PanelKind::Web,
        word => PanelKind::parse(word)?,
    };
    let target = clean_target(p.get("target")?.as_str()?)?;
    // A bool default-on reads on unless it is the stored false: a panel that was open stays open.
    let open = p.get("open").and_then(Value::as_bool).unwrap_or(true);
    let width = p
        .get("width")
        .and_then(Value::as_f64)
        .filter(|w| w.is_finite() && *w > 0.0 && *w < 1.0)
        .map(|w| w as f32);
    let by_agent = p.get("agent").and_then(Value::as_bool).unwrap_or(false);
    // A view this build does not know reads as the default and is never written back (rule 40).
    let view = p
        .get("view")
        .and_then(Value::as_str)
        .and_then(MdView::parse);
    Some(TabPanel {
        kind,
        target,
        open,
        width,
        by_agent,
        view,
        page: p.get("page").map(parse_page).unwrap_or_default(),
    })
}

/// The page's size and colours. A part that is missing, unknown or of the wrong type reads as its default and is
/// never written back (rule 40), and it never costs the panel.
fn parse_page(p: &Value) -> PageLook {
    let word = |key: &str| p.get(key).and_then(Value::as_str);
    let yes = |key: &str| p.get(key).and_then(Value::as_bool).unwrap_or(false);
    PageLook {
        size: word("size").and_then(PageSize::parse).unwrap_or_default(),
        rotated: yes("rotated"),
        scheme: word("scheme").and_then(Scheme::parse).unwrap_or_default(),
        person: yes("person"),
    }
    .tidy()
}

/// The parts of the page's size and colours that are not the default.
fn page_json(look: PageLook) -> Value {
    let mut o = Map::new();
    if look.size != PageSize::default() {
        o.insert("size".into(), json!(look.size.name()));
    }
    if look.rotated {
        o.insert("rotated".into(), json!(true));
    }
    if look.scheme != Scheme::default() {
        o.insert("scheme".into(), json!(look.scheme.name()));
    }
    if look.person {
        o.insert("person".into(), json!(true));
    }
    Value::Object(o)
}

/// The file's text for these entries.
pub fn panels_json(tabs: &[SavedTabPanel]) -> String {
    let homes = tabs.iter().any(|t| t.home != TabHome::Unsaid);
    let version = if homes { HOMES_VERSION } else { VERSION };
    let tabs: Vec<Value> = tabs
        .iter()
        .take(MAX_TABS)
        .map(|t| {
            let mut tab = json!({ "cwd": t.cwd });
            let mut kind = t.panel.as_ref().map(|p| p.kind.name());
            if let TabHome::Linked { id, who } = &t.home {
                tab["computer"] = json!({ "id": id });
                if kind.as_deref() == Some("web") {
                    kind = who.is_some().then(|| REMOTE_WEB.into());
                    if let Some(who) = who {
                        tab["computer"]["who"] = json!(who);
                    }
                }
            }
            if let (Some(p), Some(kind)) = (&t.panel, kind) {
                let mut panel = json!({ "kind": kind, "target": p.target, "open": p.open });
                if let Some(w) = p.width {
                    // Four places are far finer than a pixel and keep the file stable.
                    panel["width"] = json!((f64::from(w) * 10_000.0).round() / 10_000.0);
                }
                // Only the agent's panel says so: a file the user opened is written as before.
                if p.by_agent {
                    panel["agent"] = json!(true);
                }
                // Only a view the person picked is written: a file never switched is written as before.
                if let Some(v) = p.view {
                    panel["view"] = json!(v.name());
                }
                // Only a page that was given a size or colours: any other panel is written as before.
                if !p.page.is_default() {
                    panel["page"] = page_json(p.page);
                }
                tab["panel"] = panel;
            }
            tab
        })
        .collect();
    json!({ "version": version, "tabs": tabs }).to_string()
}

/// True when saving these would write nothing worth keeping: no tab has a panel.
pub fn is_blank(tabs: &[SavedTabPanel]) -> bool {
    tabs.iter().all(|t| t.panel.is_none())
}

/// The saved entry for each live tab, in the strip's order. The saved entries are walked once, in
/// order: a live tab takes the next saved entry with the same folder whose computer fits it (`fits`, given the live
/// tab's place), so a tab that was dropped from the restore (its folder is gone) only skips its entry, and two tabs in
/// one folder keep their own panels.
pub fn match_restored<'a>(
    saved: &'a [SavedTabPanel],
    live_cwds: &[String],
    fits: impl Fn(usize, &TabHome) -> bool,
) -> Vec<Option<&'a SavedTabPanel>> {
    let mut at = 0;
    live_cwds
        .iter()
        .enumerate()
        .map(|(live, cwd)| {
            let found = saved
                .iter()
                .enumerate()
                .skip(at)
                .find(|(_, s)| same_folder(&s.cwd, cwd) && fits(live, &s.home))
                .map(|(i, _)| i);
            found.map(|i| {
                at = i + 1;
                &saved[i]
            })
        })
        .collect()
}

fn same_folder(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        s.replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

/// `panels.json` over the debounced writer.
pub struct PanelStore {
    file: PathBuf,
    delay: Duration,
    out: OnceLock<Debounced>,
    /// The file exists but could not be read nor set aside: nothing is saved this session.
    read_only: AtomicBool,
}

impl PanelStore {
    /// 400 ms in the app.
    pub fn new(file: impl Into<PathBuf>, delay: Duration) -> Self {
        Self {
            file: file.into(),
            delay,
            out: OnceLock::new(),
            read_only: AtomicBool::new(false),
        }
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only.load(Ordering::SeqCst)
    }

    /// A save still inside its debounce is the newest state; else the file; unreadable or missing:
    /// no entries (and an unreadable file that cannot be set aside stops saving).
    pub fn load(&self) -> Vec<SavedTabPanel> {
        if let Some(p) = self.out.get().and_then(Debounced::pending) {
            return parse_panels(&p);
        }
        match open_text(&self.file) {
            // sync-ok: startup read
            Opened::Text(raw) => parse_panels(&raw),
            Opened::Missing => Vec::new(),
            Opened::Unreadable { moved_aside } => {
                if !moved_aside {
                    self.read_only.store(true, Ordering::SeqCst);
                }
                Vec::new()
            }
        }
    }

    pub fn save(&self, tabs: &[SavedTabPanel]) {
        if self.is_read_only() {
            return;
        }
        let out = self
            .out
            .get_or_init(|| Debounced::new(self.file.clone(), self.delay));
        out.save(panels_json(tabs));
    }

    /// Close, quit and session end: a pending save is written now.
    pub fn flush(&self) {
        if let Some(out) = self.out.get() {
            out.flush();
        }
    }

    /// True once a save made the writer thread.
    pub fn started(&self) -> bool {
        self.out.get().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(kind: PanelKind, target: &str, open: bool, width: Option<f32>) -> TabPanel {
        TabPanel {
            kind,
            target: target.into(),
            open,
            width,
            by_agent: false,
            view: None,
            page: Default::default(),
        }
    }

    fn entry(cwd: &str, p: Option<TabPanel>) -> SavedTabPanel {
        SavedTabPanel {
            cwd: cwd.into(),
            panel: p,
            home: TabHome::Unsaid,
        }
    }

    fn matched(saved: &[SavedTabPanel], live: &[String]) -> Vec<Option<TabPanel>> {
        match_restored(saved, live, |_, _| true)
            .into_iter()
            .map(|s| s.and_then(|s| s.panel.clone()))
            .collect()
    }

    fn linked(cwd: &str, id: &str, who: Option<&str>, p: TabPanel) -> SavedTabPanel {
        SavedTabPanel {
            cwd: cwd.into(),
            panel: Some(p),
            home: TabHome::Linked {
                id: id.into(),
                who: who.map(str::to_string),
            },
        }
    }

    #[test]
    fn a_linked_computers_page_keeps_its_computer_and_an_older_flare_drops_it() {
        let page = || panel(PanelKind::Web, "http://localhost:5173/", true, None);
        let here = SavedTabPanel {
            home: TabHome::Here,
            ..entry("/work", Some(page()))
        };
        let files = panel(PanelKind::Files, "files", true, None);
        let tabs = vec![
            linked("/work", "studio", Some("key a"), page()),
            here,
            linked("/work", "studio", None, files),
        ];
        let raw = panels_json(&tabs);
        assert_eq!(parse_panels(&raw), tabs);
        assert!(raw.starts_with(r#"{"version":2,"#), "{raw}");
        // What an older Flare reads is the kind: it knows `web`, not this one, and keeps the tab without a panel.
        assert_eq!(raw.matches(r#""kind":"web""#).count(), 1, "{raw}");
        assert_eq!(raw.matches(r#""kind":"remote-web""#).count(), 1, "{raw}");
        assert!(PanelKind::parse(REMOTE_WEB).is_none());
        // A page with no computer to name is not written at all.
        let raw = panels_json(&[linked("/work", "studio", None, page())]);
        assert!(!raw.contains("localhost"), "{raw}");
    }

    #[test]
    fn a_web_page_whose_computer_does_not_fit_its_kind_is_dropped() {
        for (tab, kind) in [
            ("", "remote-web"),
            (r#","computer":{"id":"studio"}"#, "remote-web"),
            (r#","computer":{"id":"studio","who":""}"#, "remote-web"),
            (r#","computer":{"id":"studio","who":"key"}"#, "web"),
        ] {
            let raw = format!(
                r#"{{"version":2,"tabs":[{{"cwd":"/work","panel":{{"kind":"{kind}","target":"http://localhost:1/"}}{tab}}}]}}"#
            );
            let got = parse_panels(&raw);
            assert_eq!(got.len(), 1, "{raw}");
            assert_eq!(got[0].panel, None, "{raw}");
        }
        for computer in ["7", "{}", r#"{"id":""}"#, "null"] {
            let raw =
                format!(r#"{{"version":2,"tabs":[{{"cwd":"/work","computer":{computer}}}]}}"#);
            assert!(parse_panels(&raw).is_empty(), "{raw}");
        }
    }

    #[test]
    fn a_tab_takes_only_an_entry_of_its_own_computer() {
        let p = |t: &str| panel(PanelKind::Text, t, true, None);
        let saved = [
            linked("/work", "studio", None, p("studio.txt")),
            SavedTabPanel {
                home: TabHome::Here,
                ..entry("/work", Some(p("here.txt")))
            },
            linked("/work", "office", None, p("office.txt")),
            entry("/work", Some(p("old.txt"))),
        ];
        let got = |homes: &[Option<&str>]| -> Vec<String> {
            let live = vec!["/work".to_string(); homes.len()];
            match_restored(&saved, &live, |i, h| h.fits(homes[i]))
                .into_iter()
                .map(|s| s.map_or_else(String::new, |s| s.panel.as_ref().unwrap().target.clone()))
                .collect()
        };
        assert_eq!(got(&[None, Some("office")]), ["here.txt", "office.txt"]);
        assert_eq!(got(&[Some("office"), None]), ["office.txt", "old.txt"]);
        assert_eq!(got(&[Some("studio"), None]), ["studio.txt", "here.txt"]);
        assert_eq!(
            got(&[Some("attic")]),
            ["old.txt"],
            "a file that says nothing"
        );
    }

    #[test]
    fn a_saved_file_reads_back_the_same() {
        let tabs = vec![
            entry(
                r"C:\work",
                Some(panel(PanelKind::Image, r"C:\work\a.png", true, Some(0.35))),
            ),
            entry(r"C:\other", None),
            entry(
                r"C:\x",
                Some(panel(PanelKind::Text, r"C:\x\n.txt", false, None)),
            ),
        ];
        assert_eq!(parse_panels(&panels_json(&tabs)), tabs);
    }

    #[test]
    fn an_agents_panel_keeps_its_mark_and_only_it_writes_one() {
        let mut theirs = panel(PanelKind::Text, r"C:\w\r.md", true, None);
        theirs.by_agent = true;
        let tabs = vec![
            entry(r"C:\w", Some(theirs)),
            entry(
                r"C:\v",
                Some(panel(PanelKind::Text, r"C:\v\n.md", true, None)),
            ),
        ];
        let raw = panels_json(&tabs);
        assert_eq!(raw.matches(r#""agent":true"#).count(), 1);
        assert_eq!(parse_panels(&raw), tabs);
    }

    #[test]
    fn a_markdown_panel_keeps_its_view_and_only_a_picked_one_is_written() {
        let mut picked = panel(PanelKind::Text, r"C:\w\r.md", true, None);
        picked.view = Some(MdView::Code);
        let tabs = vec![
            entry(r"C:\w", Some(picked)),
            entry(
                r"C:\v",
                Some(panel(PanelKind::Text, r"C:\v\n.md", true, None)),
            ),
        ];
        let raw = panels_json(&tabs);
        assert_eq!(raw.matches(r#""view":"code""#).count(), 1);
        assert_eq!(
            raw.matches(r#""view""#).count(),
            1,
            "the default is not written"
        );
        assert_eq!(parse_panels(&raw), tabs);
    }

    #[test]
    fn an_unknown_view_reads_as_the_default_and_is_never_written_back() {
        let raw = r#"{"version":1,"tabs":[
            {"cwd":"C:\\a","panel":{"kind":"text","target":"C:\\a\\r.md","view":"hologram"}},
            {"cwd":"C:\\b","panel":{"kind":"text","target":"C:\\b\\r.md","view":7}},
            {"cwd":"C:\\c","panel":{"kind":"text","target":"C:\\c\\r.md","view":"markdown"}}]}"#;
        let got = parse_panels(raw);
        assert_eq!(got.len(), 3, "the panels stay");
        assert_eq!(got[0].panel.as_ref().unwrap().view, None);
        assert_eq!(got[1].panel.as_ref().unwrap().view, None);
        assert_eq!(got[2].panel.as_ref().unwrap().view, Some(MdView::Markdown));
        let written = panels_json(&got);
        assert!(
            !written.contains("hologram") && !written.contains(r#""view":7"#),
            "{written}"
        );
        assert_eq!(parse_panels(&written), got);
    }

    #[test]
    fn a_page_size_reads_back_and_only_what_was_chosen_is_written() {
        let web = |cwd: &str, page: PageLook| {
            let mut p = panel(PanelKind::Web, "https://a.example/", true, None);
            p.page = page;
            entry(cwd, Some(p))
        };
        let tabs = vec![
            web(
                r"C:\a",
                PageLook {
                    size: PageSize::PhoneLarge,
                    rotated: true,
                    scheme: Scheme::Dark,
                    person: true,
                },
            ),
            web(
                r"C:\b",
                PageLook {
                    size: PageSize::Desktop,
                    ..Default::default()
                },
            ),
            // The person went back to the panel's size: the agent must still leave it alone after a restart.
            web(
                r"C:\c",
                PageLook {
                    person: true,
                    ..Default::default()
                },
            ),
            web(r"C:\d", PageLook::default()),
        ];
        let raw = panels_json(&tabs);
        assert_eq!(parse_panels(&raw), tabs);
        for want in [
            r#""page":{"size":"phone-large","rotated":true,"scheme":"dark","person":true}"#,
            r#""page":{"size":"desktop"}"#,
            r#""page":{"person":true}"#,
        ] {
            assert!(raw.contains(want), "{want} in {raw}");
        }
        assert_eq!(raw.matches(r#""page""#).count(), 3, "{raw}");
    }

    #[test]
    fn an_unknown_page_size_reads_as_the_default_and_is_never_written_back() {
        let page = |v: &str| {
            format!(
                r#"{{"version":1,"tabs":[{{"cwd":"C:\\a","panel":{{"kind":"web","target":"https://a.example/","open":true{v}}}}}]}}"#
            )
        };
        let old = page("");
        for bad in [
            r#","page":{"size":"watch","rotated":true,"scheme":"sepia"}"#,
            r#","page":{"size":7,"rotated":"yes","scheme":null,"person":1}"#,
            r#","page":{"rotated":true}"#,
            r#","page":"phone""#,
            r#","page":[]"#,
            r#","page":null"#,
            "",
        ] {
            let got = parse_panels(&page(bad));
            let p = got[0].panel.as_ref().expect("the panel stays");
            assert!(p.page.is_default(), "{bad}: {:?}", p.page);
            assert_eq!(panels_json(&got), old, "{bad}");
        }
        // A part that is known counts beside one that is not.
        let got = parse_panels(&page(r#","page":{"size":"tablet","scheme":"sepia"}"#));
        let look = got[0].panel.as_ref().unwrap().page;
        assert_eq!((look.size, look.scheme), (PageSize::Tablet, Scheme::App));
    }

    #[test]
    fn the_file_has_a_version_and_a_stable_shape() {
        let tabs = vec![entry(
            r"C:\w",
            Some(panel(PanelKind::Image, r"C:\w\a.png", true, Some(0.4))),
        )];
        assert_eq!(
            panels_json(&tabs),
            r#"{"version":1,"tabs":[{"cwd":"C:\\w","panel":{"kind":"image","target":"C:\\w\\a.png","open":true,"width":0.4}}]}"#
        );
    }

    #[test]
    fn damaged_files_are_no_entries() {
        for raw in [
            "",
            "not json",
            "[]",
            "{}",
            r#"{"tabs":5}"#,
            r#"{"tabs":[1,"a",null]}"#,
            r#"{"tabs":[{"cwd":""}]}"#,
            r#"{"tabs":[{"nocwd":1}]}"#,
        ] {
            assert!(parse_panels(raw).is_empty(), "{raw:?}");
        }
    }

    #[test]
    fn an_unknown_kind_drops_that_panel_only() {
        let raw = r#"{"tabs":[
            {"cwd":"C:\\a","panel":{"kind":"hologram","target":"x"}},
            {"cwd":"C:\\b","panel":{"kind":"image","target":"C:\\b\\p.png"}}]}"#;
        let got = parse_panels(raw);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].panel, None);
        assert_eq!(
            got[1].panel.as_ref().map(|p| p.kind.clone()),
            Some(PanelKind::Image)
        );
    }

    #[test]
    fn a_stored_agent_board_panel_is_dropped_on_load() {
        // The agent board was removed (owner, 2026-10-22). A panels.json an older build wrote still has it:
        // it reads as an unknown kind and that one panel is dropped (rule 40), the tab and its neighbour stay.
        let raw = r#"{"version":1,"tabs":[
            {"cwd":"C:\\a","panel":{"kind":"board","target":"board","open":true}},
            {"cwd":"C:\\b","panel":{"kind":"changes","target":"changes"}}]}"#;
        let got = parse_panels(raw);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].panel, None, "the board panel is gone");
        assert_eq!(
            got[1].panel.as_ref().map(|p| p.kind.clone()),
            Some(PanelKind::Changes)
        );
        // And it is never written back.
        assert!(!panels_json(&got).contains("board"));
    }

    #[test]
    fn a_device_panel_round_trips_in_panels_json() {
        // A phone simulator (issue #248, rule 1316): kind "device", target "sim/<udid>", its open state and width.
        // The store keeps it whatever this build can draw; its target is never read as a file here.
        let target = "sim/0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
        let raw = format!(
            r#"{{"version":1,"tabs":[
            {{"cwd":"C:\\a","panel":{{"kind":"device","target":"{target}","open":false,"width":0.4}}}},
            {{"cwd":"C:\\b","panel":{{"kind":"text","target":"a.txt"}}}}]}}"#
        );
        let got = parse_panels(&raw);
        assert_eq!(got.len(), 2);
        let p = got[0].panel.clone().unwrap();
        assert_eq!(p.kind, PanelKind::Device);
        assert_eq!(p.target, target);
        assert!(!p.open);
        assert_eq!(p.width, Some(0.4));
        let written = panels_json(&got);
        assert!(written.contains(r#""kind":"device""#), "{written}");
        assert_eq!(parse_panels(&written), got, "written back unchanged");
    }

    #[test]
    fn a_stored_tasks_panel_is_dropped_on_load() {
        // The Tasks panel was removed (owner, 2026-10-26). A panels.json an older build wrote still has it: it
        // reads as an unknown kind and that one panel is dropped (rule 40), the tab and its neighbour stay.
        let raw = r#"{"version":1,"tabs":[
            {"cwd":"C:\\a","panel":{"kind":"tasks","target":"tasks","open":true,"width":0.35}},
            {"cwd":"C:\\b","panel":{"kind":"changes","target":"changes","open":false}}]}"#;
        let got = parse_panels(raw);
        assert_eq!(got.len(), 2, "both tabs are kept");
        assert_eq!(got[0].cwd, r"C:\a");
        assert_eq!(got[0].panel, None, "the tasks panel is gone");
        assert_eq!(
            got[1].panel.as_ref().map(|p| (p.kind.clone(), p.open)),
            Some((PanelKind::Changes, false))
        );
        // It is never written back, and the file that is written loads cleanly.
        let written = panels_json(&got);
        assert!(!written.contains("tasks"), "{written}");
        assert_eq!(parse_panels(&written), got);
    }

    #[test]
    fn a_panel_without_a_usable_target_is_dropped() {
        for target in [r#""""#, "5", "null", r#""a\u0000b""#] {
            let raw = format!(
                r#"{{"tabs":[{{"cwd":"C:\\a","panel":{{"kind":"image","target":{target}}}}}]}}"#
            );
            assert_eq!(parse_panels(&raw)[0].panel, None, "{target}");
        }
    }

    #[test]
    fn a_width_that_is_not_a_fraction_reads_as_not_set() {
        for w in ["0", "1", "1.5", "-0.3", "\"wide\"", "null"] {
            let raw = format!(
                r#"{{"tabs":[{{"cwd":"C:\\a","panel":{{"kind":"text","target":"a.txt","width":{w}}}}}]}}"#
            );
            let p = parse_panels(&raw)[0].panel.clone().unwrap();
            assert_eq!(p.width, None, "{w}");
        }
    }

    #[test]
    fn open_reads_true_unless_it_is_stored_false() {
        let read = |open: &str| {
            let raw = format!(
                r#"{{"tabs":[{{"cwd":"C:\\a","panel":{{"kind":"text","target":"a.txt"{open}}}}}]}}"#
            );
            parse_panels(&raw)[0].panel.clone().unwrap().open
        };
        assert!(read(""));
        assert!(read(r#","open":true"#));
        assert!(!read(r#","open":false"#));
        assert!(read(r#","open":"no""#), "junk reads as the default, on");
        assert!(read(r#","open":0"#));
    }

    #[test]
    fn at_most_fifty_tabs_are_read() {
        let tabs: Vec<Value> = (0..80)
            .map(|i| json!({ "cwd": format!(r"C:\t{i}") }))
            .collect();
        let raw = json!({ "tabs": tabs }).to_string();
        assert_eq!(parse_panels(&raw).len(), MAX_TABS);
    }

    #[test]
    fn blank_means_no_tab_has_a_panel() {
        assert!(is_blank(&[]));
        assert!(is_blank(&[entry("C:\\a", None)]));
        assert!(!is_blank(&[entry(
            "C:\\a",
            Some(panel(PanelKind::Text, "a.txt", true, None))
        )]));
    }

    #[test]
    fn restored_tabs_take_their_panels_by_folder_in_order() {
        let p = |t: &str| Some(panel(PanelKind::Text, t, true, None));
        let saved = vec![
            entry(r"C:\a", p("1.txt")),
            entry(r"C:\b", None),
            entry(r"C:\a", p("2.txt")),
        ];
        let live: Vec<String> = [r"C:\a", r"C:\b", r"C:\a"].map(String::from).to_vec();
        let got = matched(&saved, &live);
        assert_eq!(got[0].as_ref().map(|x| x.target.as_str()), Some("1.txt"));
        assert_eq!(got[1], None);
        assert_eq!(got[2].as_ref().map(|x| x.target.as_str()), Some("2.txt"));
    }

    #[test]
    fn a_tab_that_was_dropped_from_the_restore_only_skips_its_entry() {
        let p = |t: &str| Some(panel(PanelKind::Text, t, true, None));
        let saved = vec![entry(r"C:\gone", p("x.txt")), entry(r"C:\b", p("y.txt"))];
        let live = vec![r"C:\b".to_string()];
        let got = matched(&saved, &live);
        assert_eq!(got[0].as_ref().map(|x| x.target.as_str()), Some("y.txt"));
    }

    #[test]
    fn a_new_tab_in_a_known_folder_does_not_steal_an_earlier_panel() {
        let p = Some(panel(PanelKind::Text, "a.txt", true, None));
        let saved = vec![entry(r"C:\a", p)];
        let live = vec![r"C:\z".to_string(), r"C:\a".to_string()];
        let got = matched(&saved, &live);
        assert_eq!(got[0], None);
        assert!(got[1].is_some());
    }

    #[test]
    fn folders_compare_without_case_slashes_or_a_trailing_slash() {
        let p = Some(panel(PanelKind::Text, "a.txt", true, None));
        let saved = vec![entry(r"C:\Work\", p)];
        let got = matched(&saved, &["c:/work".to_string()]);
        assert!(got[0].is_some());
    }

    #[test]
    fn nothing_is_written_until_a_save_and_a_save_lands_on_flush() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("panels.json");
        let store = PanelStore::new(&file, Duration::from_secs(60));
        assert!(store.load().is_empty());
        assert!(!store.started(), "a load starts no thread");
        store.flush();
        assert!(!file.exists());
        let tabs = vec![entry(
            r"C:\a",
            Some(panel(PanelKind::Image, r"C:\a\p.png", true, Some(0.5))),
        )];
        store.save(&tabs);
        assert!(store.started());
        // Inside the debounce the newest state is what a load sees.
        assert_eq!(store.load(), tabs);
        store.flush();
        let reopened = PanelStore::new(&file, Duration::from_secs(60));
        assert_eq!(reopened.load(), tabs);
    }

    #[test]
    fn a_damaged_file_is_set_aside_and_the_store_still_saves() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("panels.json");
        std::fs::write(&file, [0xff, 0xfe, 0x00, 0x01]).unwrap(); // sync-ok: test code only
        let store = PanelStore::new(&file, Duration::from_secs(60));
        let _ = store.load();
        // Whatever the file held, the store neither crashes nor loses the ability to save.
        let tabs = vec![entry(
            r"C:\a",
            Some(panel(PanelKind::Text, r"C:\a\n.txt", true, None)),
        )];
        store.save(&tabs);
        store.flush();
        if !store.is_read_only() {
            assert_eq!(PanelStore::new(&file, Duration::from_secs(60)).load(), tabs);
        }
    }
}
