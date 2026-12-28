//! Find a setting: the index and its search (M7 Task 11).
//!
//! Source: Prism Terminal v0.55.6's `core/renderer/settings/layout/search.ts` (the search),
//! `coreIndex.ts` and `components/settings/settingsIndex.ts` (the index), and their tests.
//! Every word of the query must match the START of a word of the entry's label, subtext,
//! section, page name or hidden keywords, case and accents folded. An entry whose LABEL holds
//! every word comes first, an exact label before all; the rest keep the index order.

use crate::pages::{PAGES, page_of_section};
use crate::rows::{ROW_ORDER, RowDef, row};
use crate::sections::section_title;
use unicode_normalization::UnicodeNormalization;

/// One row the index offers. `section` is the heading the result shows ("" when the section
/// has none); `section_id` is the section the flash falls back to.
#[derive(Clone, Debug, PartialEq)]
pub struct IndexEntry {
    pub id: String,
    pub page: String,
    pub view: Option<String>,
    pub section: String,
    pub section_id: Option<String>,
    pub label: String,
    pub sub: String,
    pub icon: String,
    pub keywords: Option<String>,
}

/// The page NAMES, by page id (the index knows a page only by its id).
pub type PageNames = std::collections::HashMap<String, String>;

/// What this PC draws: the GPU row needs an NVIDIA card, every dictation row needs the
/// Dictation page to be wired (decision D6; M8 sets both), and the Mark colours rows need the Bar
/// indicator (rule 1140: Ring hides the section, so Find must not lead to it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexEnv {
    pub nvidia: bool,
    pub dictation_wired: bool,
    /// The Tabs page draws its Mark colours section (`page::tabs::mark_colours_drawn`).
    pub mark_colours: bool,
}

/// Lower case, accents gone: NFD, then the combining marks U+0300 to U+036F removed, then
/// lower case (the same range the TypeScript regex removes).
pub fn fold(text: &str) -> String {
    text.nfd()
        .filter(|c| !('\u{0300}'..='\u{036F}').contains(c))
        .collect::<String>()
        .to_lowercase()
}

/// The words of a text: folded, split on every run of characters that are not letters or digits,
/// empties dropped. A letter with no decomposition (`ø`, `æ`, `ß`) stays inside its word: PT split on
/// `a` to `z` only, which broke "søk" into "s" and "k".
pub fn words(text: &str) -> Vec<String> {
    let folded = fold(text);
    folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// The page names of the rail, by id, as the results show them.
pub fn page_names() -> PageNames {
    PAGES
        .iter()
        .map(|page| (page.id.to_string(), page.label.to_string()))
        .collect()
}

/// The entries that match `query`, best first. A blank query finds nothing.
pub fn search_settings<'a>(
    index: &'a [IndexEntry],
    query: &str,
    pages: &PageNames,
) -> Vec<&'a IndexEntry> {
    let q = words(query);
    if q.is_empty() {
        return Vec::new();
    }
    let wanted = fold(query).split_whitespace().collect::<Vec<_>>().join(" ");
    let mut scored: Vec<(u8, usize, &'a IndexEntry)> = Vec::new();
    for (i, e) in index.iter().enumerate() {
        let page = pages
            .get(&e.page)
            .map(String::as_str)
            .unwrap_or(e.page.as_str());
        let hay = words(
            &[
                e.label.as_str(),
                e.sub.as_str(),
                e.section.as_str(),
                page,
                e.keywords.as_deref().unwrap_or(""),
            ]
            .join(" "),
        );
        if !q
            .iter()
            .all(|w| hay.iter().any(|h| h.starts_with(w.as_str())))
        {
            continue;
        }
        let label = words(&e.label);
        let in_label = q
            .iter()
            .all(|w| label.iter().any(|h| h.starts_with(w.as_str())));
        let exact = fold(&e.label).trim() == wanted;
        let rank = if exact {
            0
        } else if in_label {
            1
        } else {
            2
        };
        scored.push((rank, i, e));
    }
    scored.sort_by_key(|(rank, i, _)| (*rank, *i));
    scored.into_iter().map(|(_, _, e)| e).collect()
}

/// Whether a row is drawn on this PC: the GPU row only with NVIDIA, the dictation rows only on
/// a wired Dictation page (decision D6), the Mark colours rows only with the Bar indicator.
fn drawn(row: &RowDef, env: &IndexEnv) -> bool {
    if row.only_nvidia && !env.nvidia {
        return false;
    }
    if row.section == "colours" && !env.mark_colours {
        return false;
    }
    if row.id.starts_with("dictation-") && !env.dictation_wired {
        return false;
    }
    // The device panel's row is drawn on macOS only, the Explorer menu's on Windows only.
    if !crate::page::agents::row_drawn_on_this_os(row.id) {
        return false;
    }
    true
}

fn entry_of(row: &RowDef) -> IndexEntry {
    IndexEntry {
        id: row.id.to_string(),
        page: page_of_section(row.section).unwrap_or(row.page).to_string(),
        view: None,
        section: section_title(row.section).unwrap_or("").to_string(),
        section_id: Some(row.section.to_string()),
        label: row.label.to_string(),
        sub: row.sub.to_string(),
        icon: row.icon.to_string(),
        keywords: Some(row.keywords.to_string()),
    }
}

/// The index of every row drawn on this PC, in `ROW_ORDER`.
pub fn settings_index(env: &IndexEnv) -> Vec<IndexEntry> {
    ROW_ORDER
        .iter()
        .filter_map(|id| row(id))
        .filter(|r| drawn(r, env))
        .map(entry_of)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, label: &str, sub: &str) -> IndexEntry {
        IndexEntry {
            id: id.to_string(),
            page: "appearance".to_string(),
            view: None,
            section: "Theme".to_string(),
            section_id: None,
            label: label.to_string(),
            sub: sub.to_string(),
            icon: "brush".to_string(),
            keywords: None,
        }
    }

    fn with(mut e: IndexEntry, page: &str, section: &str, keywords: Option<&str>) -> IndexEntry {
        e.page = page.to_string();
        e.section = section.to_string();
        e.keywords = keywords.map(str::to_string);
        e
    }

    /// PT's six-entry test index (search.test.ts), verbatim.
    fn test_index() -> Vec<IndexEntry> {
        vec![
            with(
                entry(
                    "term-theme",
                    "Terminal theme",
                    "Colours of the terminal and the window.",
                ),
                "appearance",
                "Theme",
                Some("palette scheme"),
            ),
            entry(
                "window-background",
                "Background colour",
                "Behind the text in window and terminal.",
            ),
            entry(
                "window-accent",
                "Accent colour",
                "Highlights, the active tab and selection.",
            ),
            with(
                entry(
                    "term-font",
                    "Terminal text size",
                    "Text size for every terminal.",
                ),
                "terminal",
                "Text",
                None,
            ),
            with(
                entry("agent-color", "Agent working colour", "Follows the accent."),
                "agents",
                "Mark colours",
                None,
            ),
            with(
                entry(
                    "dictation-language",
                    "Spoken language",
                    "The language you speak.",
                ),
                "dictation",
                "Listening",
                Some("norwegian"),
            ),
        ]
    }

    fn names() -> PageNames {
        [("appearance", "Appearance"), ("agents", "Agents")]
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn ids(query: &str) -> Vec<String> {
        let index = test_index();
        search_settings(&index, query, &names())
            .iter()
            .map(|r| r.id.clone())
            .collect()
    }

    fn s(list: &[&str]) -> Vec<String> {
        list.iter().map(|x| x.to_string()).collect()
    }

    /// Rule 1744: a letter with no decomposition stays inside its word; accents still fold away.
    #[test]
    fn a_letter_outside_a_to_z_stays_in_its_word() {
        assert_eq!(words("Søk på språk"), vec!["søk", "pa", "sprak"]);
        assert_eq!(words("Æble, Straße!"), vec!["æble", "straße"]);
        assert_eq!(words("Tab-width 2"), vec!["tab", "width", "2"]);
    }

    #[test]
    fn the_index_has_46_rows_without_nvidia() {
        // 38 rows outside dictation (Computer sharing, Add a machine, the app icon, Git info, the two caret rows,
        // the account switch at the limit and Surface among them),
        // 8 dictation rows and From any app (the GPU row needs NVIDIA). The See-through row went on 2026-11-28,
        // the four tab mark switches and Exact status from Claude Code on 2026-12-04.
        let n = settings_index(&IndexEnv {
            nvidia: false,
            dictation_wired: true,
            mark_colours: true,
        })
        .len();
        // The device panel's row is drawn on macOS only, the Explorer menu's on Windows only.
        // Rule 1470 added the two recent folder rows. Rule 1807 (2026-12-21) put the 17 Colours rows where the Theme
        // menu, four window colours and Edit all colours were. Rule 1819 added the second line, rule 296 the keep-awake
        // switch; the three ways an agent stops came with it. 2026-12-25 added Open web links in, Git worktrees
        // and Add a word. The two automatic messages came the same day, and Tab position went with the tab bar (issue #355).
        assert_eq!(
            n,
            76 + usize::from(crate::page::agents::device_section_drawn())
                + usize::from(cfg!(windows))
                // The two Chat rows are there only in a build with the chat.
                + 2 * usize::from(crate::chat_prefs::rows_drawn())
        );
        assert!(
            settings_index(&IndexEnv {
                nvidia: false,
                dictation_wired: true,
                mark_colours: true,
            })
            .iter()
            .any(|e| e.id == "dictation-anywhere" && e.section == "From any app")
        );
    }

    fn index_all() -> Vec<IndexEntry> {
        settings_index(&IndexEnv {
            nvidia: true,
            dictation_wired: true,
            mark_colours: true,
        })
    }

    /// The language and the models have one row now: the old words still find it, and it is the only one.
    #[test]
    fn the_language_and_the_models_are_found_by_their_old_words() {
        let index = index_all();
        let names = page_names();
        for q in [
            "spoken language",
            "language",
            "norwegian",
            "swedish",
            "auto detect",
            "speech model",
            "voice models",
            "whisper",
            "parakeet",
        ] {
            let ids: Vec<&str> = search_settings(&index, q, &names)
                .iter()
                .filter(|e| e.page == "dictation")
                .map(|e| e.id.as_str())
                .collect();
            assert!(ids.contains(&"dictation-model"), "{q}: {ids:?}");
        }
        assert!(index.iter().all(|e| e.id != "dictation-language"));
    }

    /// Rule 1470: both recent folder rows are found by their words, on the Terminal page.
    #[test]
    fn the_recent_folder_rows_are_found() {
        let index = index_all();
        let names = page_names();
        for (q, id) in [
            ("recent folders", "recent-shown"),
            ("how many folders", "recent-shown"),
            ("hide open folders", "recent-hide-open"),
            ("folders open in a tab", "recent-hide-open"),
        ] {
            let found = search_settings(&index, q, &names);
            assert!(
                found.iter().any(|e| e.id == id && e.page == "terminal"),
                "{q} finds {id}"
            );
        }
        let both: Vec<&str> = search_settings(&index, "recent folders", &names)
            .iter()
            .map(|e| e.id.as_str())
            .collect();
        assert!(both.contains(&"recent-shown") && both.contains(&"recent-hide-open"));
    }

    #[test]
    fn the_machines_page_is_found_by_ssh_mac_and_its_add_row() {
        let index = index_all();
        let names = page_names();
        for q in ["ssh", "add a machine", "remote mac"] {
            let found = search_settings(&index, q, &names);
            let first = found.first().unwrap_or_else(|| panic!("{q} found nothing"));
            assert_eq!(first.id, "machines-add", "{q}");
            assert_eq!(first.page, "machines");
            assert_eq!(first.section, "Linked machines");
        }
        // The page's name finds both its rows, in the page's order.
        let ids: Vec<&str> = search_settings(&index, "machines", &names)
            .iter()
            .map(|e| e.id.as_str())
            .collect();
        assert_eq!(ids, ["machines-sharing", "machines-add"]);
    }

    /// Rule 1252: the Computer sharing switch is found by its words, under This computer.
    #[test]
    fn computer_sharing_is_found_by_sharing_and_the_ssh_server() {
        let index = index_all();
        let names = page_names();
        for q in ["computer sharing", "sharing", "share", "pairing", "openssh"] {
            let found = search_settings(&index, q, &names);
            let first = found.first().unwrap_or_else(|| panic!("{q} found nothing"));
            assert_eq!(first.id, "machines-sharing", "{q}");
            assert_eq!(first.page, "machines");
            assert_eq!(first.section, "This computer");
        }
    }

    /// Rule 1319: the device panel's shutdown switch is found by its words on macOS, under Device panel on the Agents
    /// page; elsewhere it is not drawn, so Find never leads to it.
    #[test]
    fn find_device_shutdown_row() {
        let index = index_all();
        let names = page_names();
        for q in ["simulator", "iphone", "device", "shut down simulators"] {
            let found = search_settings(&index, q, &names);
            if cfg!(target_os = "macos") {
                let first = found.first().unwrap_or_else(|| panic!("{q} found nothing"));
                assert_eq!(first.id, "device-shutdown", "{q}");
                assert_eq!(first.page, "agents");
                assert_eq!(first.section, "Device panel");
            } else {
                assert!(found.iter().all(|e| e.id != "device-shutdown"), "{q}");
            }
        }
    }

    /// Rule 1807: Flare has no themes, but people still look for one. "theme", "scheme" and "palette" lead to the
    /// Colours rows on Appearance.
    #[test]
    fn find_theme_leads_to_the_colour_rows() {
        let index = index_all();
        let names = page_names();
        for q in ["theme", "scheme", "palette"] {
            let found = search_settings(&index, q, &names);
            for id in ["window-background", "window-accent", "term-fg"] {
                let hit = found
                    .iter()
                    .find(|e| e.id == id)
                    .unwrap_or_else(|| panic!("{q} misses {id}"));
                assert_eq!(hit.page, "appearance", "{q} {id}");
            }
        }
    }

    /// Rule 1404: "Usage in the sidebar" is found by the words people use for it, under Claude Code on Agents.
    #[test]
    fn find_the_quick_view_switch() {
        let index = index_all();
        let names = page_names();
        for q in ["usage", "quick view", "limits"] {
            let found = search_settings(&index, q, &names);
            let hit = found
                .iter()
                .find(|e| e.id == "quickview-on")
                .unwrap_or_else(|| panic!("{q} misses the quick view row"));
            assert_eq!(hit.page, "agents", "{q}");
            assert_eq!(hit.section, "Quick view", "{q}");
        }
    }

    /// Rule 296: the keep-awake switch is found by the words people use for it, under Sleep on Agents.
    #[test]
    fn find_the_keep_awake_switch() {
        let index = index_all();
        let names = page_names();
        for q in ["sleep", "awake", "standby", "laptop"] {
            let found = search_settings(&index, q, &names);
            let first = found.first().unwrap_or_else(|| panic!("{q} found nothing"));
            assert_eq!(first.id, "keep-awake", "{q}");
            assert_eq!(first.page, "agents", "{q}");
            assert_eq!(first.section, "Sleep", "{q}");
        }
    }

    /// Each notification switch is found by the words for what it tells, on Agents.
    #[test]
    fn find_the_notification_switches() {
        let index = index_all();
        let names = page_names();
        for (q, id) in [
            ("notification finished", "notify-done"),
            ("agent failed", "notify-failed"),
            ("agent error", "notify-failed"),
            ("limit notification", "notify-limit"),
        ] {
            let found = search_settings(&index, q, &names);
            let first = found.first().unwrap_or_else(|| panic!("{q} found nothing"));
            assert_eq!(first.id, id, "{q}");
            assert_eq!(first.page, "agents", "{q}");
            assert_eq!(first.section, "Notifications", "{q}");
        }
        let all: Vec<&str> = search_settings(&index, "notify me", &names)
            .iter()
            .map(|e| e.id.as_str())
            .collect();
        assert_eq!(
            all,
            ["notify-ask", "notify-done", "notify-failed", "notify-limit"]
        );
    }

    #[test]
    fn empty_or_blank_query_finds_nothing() {
        assert!(ids("").is_empty());
        assert!(ids("   ").is_empty());
    }

    #[test]
    fn every_word_must_match() {
        assert_eq!(ids("accent colour"), s(&["window-accent", "agent-color"]));
        assert!(ids("accent spoken").is_empty());
    }

    #[test]
    fn matches_the_start_of_a_word_not_the_middle() {
        assert!(ids("col").contains(&"window-background".to_string()));
        assert!(ids("olour").is_empty());
    }

    #[test]
    fn folds_case_and_accents() {
        assert_eq!(fold("Àccént"), "accent");
        assert_eq!(ids("ACCÉNT"), s(&["window-accent", "agent-color"]));
    }

    #[test]
    fn a_label_match_comes_first_an_exact_label_first_of_all() {
        // "terminal" is in the theme's label and in the background's subtext.
        assert_eq!(
            ids("terminal"),
            s(&["term-theme", "term-font", "window-background"])
        );
        assert_eq!(ids("terminal text size")[0], "term-font");
        assert_eq!(ids("Agent working colour")[0], "agent-color");
    }

    #[test]
    fn reads_hidden_keywords_the_section_and_the_page() {
        assert_eq!(ids("palette"), s(&["term-theme"]));
        assert_eq!(ids("norwegian"), s(&["dictation-language"]));
        assert_eq!(ids("mark colours"), s(&["agent-color"]));
        assert_eq!(ids("agents"), s(&["agent-color"]));
    }

    #[test]
    fn nothing_found_is_an_empty_list() {
        assert!(ids("zebra").is_empty());
    }

    #[test]
    fn the_index_orders_every_row_once_core_and_own() {
        let ids: Vec<String> = index_all().into_iter().map(|e| e.id).collect();
        let order: Vec<String> = ROW_ORDER
            .iter()
            .filter(|id| crate::page::agents::row_drawn_on_this_os(id))
            .map(|id| id.to_string())
            .collect();
        assert_eq!(ids, order);
    }

    #[test]
    fn the_gpu_row_is_indexed_only_with_nvidia() {
        let ids: Vec<String> = settings_index(&IndexEnv {
            nvidia: false,
            dictation_wired: true,
            mark_colours: true,
        })
        .into_iter()
        .map(|e| e.id)
        .collect();
        let expect: Vec<String> = ROW_ORDER
            .iter()
            .filter(|id| **id != "dictation-gpu")
            .filter(|id| crate::page::agents::row_drawn_on_this_os(id))
            .map(|id| id.to_string())
            .collect();
        assert_eq!(ids, expect);
    }

    /// Rule 1140: the Mark colours section is hidden with Ring, so its rows leave the index.
    #[test]
    fn the_mark_colour_rows_are_indexed_only_for_bar() {
        let colours = ["agent-color", "agent-done-color", "agent-question-color"];
        let ids = |mark_colours: bool| -> Vec<String> {
            settings_index(&IndexEnv {
                nvidia: false,
                dictation_wired: true,
                mark_colours,
            })
            .into_iter()
            .map(|e| e.id)
            .collect()
        };
        let bar = ids(true);
        let ring = ids(false);
        for id in colours {
            assert!(bar.iter().any(|i| i == id), "{id} is indexed with Bar");
            assert!(
                !ring.iter().any(|i| i == id),
                "{id} is not indexed with Ring"
            );
        }
        assert_eq!(bar.len(), ring.len() + 3);
        let ring_index = settings_index(&IndexEnv {
            nvidia: false,
            dictation_wired: true,
            mark_colours: false,
        });
        for query in ["mark colours", "agent working colour", "question colour"] {
            let hits: Vec<&str> = search_settings(&ring_index, query, &page_names())
                .iter()
                .map(|e| e.id.as_str())
                .collect();
            assert!(
                !hits.iter().any(|id| colours.contains(id)),
                "{query}: no hidden row in {hits:?}"
            );
        }
    }

    #[test]
    fn dictation_rows_are_indexed_only_when_the_page_is_wired() {
        let count = |nvidia: bool, wired: bool| {
            settings_index(&IndexEnv {
                nvidia,
                dictation_wired: wired,
                mark_colours: true,
            })
            .iter()
            .filter(|e| e.id.starts_with("dictation-"))
            .count()
        };
        assert_eq!(count(true, false), 0);
        assert_eq!(count(false, false), 0);
        // Nine dictation rows (the look since 2026-12-17, Add a word since 2026-12-25), From any app (N12, N31), and the GPU row with NVIDIA.
        assert_eq!(count(false, true), 10);
        assert_eq!(count(true, true), 11);
    }

    #[test]
    fn the_word_list_is_found_by_what_it_is_for() {
        let index = index_all();
        for q in ["your words", "vocabulary", "spelling", "add a word"] {
            let found = search_settings(&index, q, &page_names());
            let hit = found.iter().find(|e| e.id == "dictation-words");
            assert_eq!(hit.map(|e| e.page.as_str()), Some("dictation"), "{q}");
        }
    }

    #[test]
    fn rows_say_where_they_live() {
        let index = index_all();
        let at = |id: &str| {
            let e = index
                .iter()
                .find(|e| e.id == id)
                .unwrap_or_else(|| panic!("{id} not indexed"));
            format!("{}/{}", e.page, e.section)
        };
        assert_eq!(at("window-accent"), "appearance/Window colours");
        assert_eq!(at("term-red"), "appearance/Terminal colours");
        assert_eq!(at("term-shell"), "terminal/Shell");
        assert_eq!(at("taskbar-badge"), "tabs/Tab marks");
        assert_eq!(at("dictation-enabled"), "dictation/");
        assert_eq!(at("app-version"), "about/");
        assert_eq!(at("diag-verbose"), "diagnostics/");
    }

    #[test]
    fn there_is_no_tab_style_row_and_no_mark_switch_rows() {
        let ids: Vec<String> = index_all().into_iter().map(|e| e.id).collect();
        for gone in [
            "tab-style",
            "agent-done-on",
            "agent-rainbow",
            "agent-question-on",
            "agent-failed-on",
            "agent-hooks",
        ] {
            assert!(!ids.contains(&gone.to_string()), "{gone} must not be a row");
        }
    }

    #[test]
    fn tab_switching_is_found_by_what_it_does() {
        let index = index_all();
        assert_eq!(index[0].id, "tab-switch", "the Window section's first row");
        let row = &index[0];
        assert_eq!(format!("{}/{}", row.page, row.section), "appearance/Window");
        let kw = row.keywords.clone().unwrap_or_default();
        for word in ["recent", "ctrl", "mru", "order"] {
            assert!(kw.contains(word), "tab-switch keywords lack {word}");
        }
    }

    /// Issue #355: the tab bar along the top is gone, so Find never offers its row.
    #[test]
    fn no_search_finds_a_tab_position_row() {
        let index = index_all();
        for query in ["tab position", "vertical", "horizontal", "sidebar", "tabs"] {
            let hits = search_settings(&index, query, &page_names());
            assert!(
                hits.iter()
                    .all(|r| r.id != "tab-layout" && r.label != "Tab position"),
                "{query}"
            );
        }
    }

    #[test]
    fn every_indexed_label_finds_its_own_row_first() {
        let index = index_all();
        let pages = page_names();
        for e in &index {
            let found = search_settings(&index, &e.label, &pages);
            assert_eq!(
                found.first().map(|r| r.id.as_str()),
                Some(e.id.as_str()),
                "label {:?} does not find its own row first",
                e.label
            );
        }
    }

    #[test]
    fn the_agent_animations_are_found_by_what_they_do() {
        let index = index_all();
        let found = search_settings(&index, "animation", &page_names());
        assert_eq!(found.first().map(|r| r.id.as_str()), Some("agent-moves"));
    }

    #[test]
    fn the_second_line_is_found_by_what_it_can_show() {
        let index = index_all();
        for word in ["context", "model", "effort", "branch", "second line"] {
            let found = search_settings(&index, word, &page_names());
            let hit = found.iter().find(|r| r.id == "tab-line");
            assert_eq!(hit.map(|r| r.page.as_str()), Some("tabs"), "{word}");
        }
    }

    #[test]
    fn the_automatic_messages_are_found_by_what_they_do() {
        let index = index_all();
        for (query, id) in [
            ("continue", "agent-continue-limit"),
            ("resume", "agent-continue-limit"),
            ("pull request", "agent-tell-pr"),
            ("conflict", "agent-tell-pr"),
        ] {
            let found = search_settings(&index, query, &page_names());
            let hit = found.first().map(|r| (r.id.as_str(), r.section.as_str()));
            assert_eq!(hit, Some((id, "Automatic messages")), "{query}");
        }
    }

    #[test]
    fn the_worktrees_are_found_by_their_name_and_what_can_be_done() {
        let index = index_all();
        let names = page_names();
        for q in ["worktree", "git worktrees", "remove worktree"] {
            let found = search_settings(&index, q, &names);
            let first = found.first().unwrap_or_else(|| panic!("{q} found nothing"));
            assert_eq!(first.id, "worktrees-list", "{q}");
            assert_eq!(first.page, "tabs", "{q}");
            assert_eq!(first.section, "Worktrees", "{q}");
        }
    }

    #[test]
    fn page_names_are_the_rail_labels() {
        let pages = page_names();
        assert_eq!(pages.get("agents").map(String::as_str), Some("Agents"));
        assert_eq!(pages.len(), PAGES.len());
    }
}
