//! The Appearance page model (M7 Task 20; the Colours section since 2026-12-21).
//! Source: PT `AppearancePage.tsx` (the window section) and the approved mockup
//! `docs/mockups/2026-12-21-colours-builder/simple.html` (the Window colours and Terminal colours cards).

use flare_theme::colour_contrast::AlphaRange;
use flare_theme::look::{ColourOverrides, apply_look};
use flare_theme::named_colours::{ColourRow, colour_in, named_list};

use super::{BlockModel, Button, Control, Opt, PageEnv, PageModel, RowModel};
use crate::kv::PrefStore;
use crate::sidebar::{GhTrouble, git_asks_github};
use crate::window_colours::{
    ACCENT, BACKGROUND, ColourPref, DIM, LINE, SECONDARY, SURFACE, TERM_BG, TERM_BLUE, TERM_CURSOR,
    TERM_CYAN, TERM_FG, TERM_GREEN, TERM_GREY, TERM_MAGENTA, TERM_RED, TERM_YELLOW, TEXT,
    same_colour,
};

/// The Window colours card's section id.
pub const WINDOW_CARD: &str = "window-colours";
/// The Terminal colours card's section id.
pub const TERM_CARD: &str = "term-colours";

/// One row of the Colours section: its row id, the pref it writes, the colour it changes and its card.
#[derive(Debug)]
pub struct ColourRowDef {
    pub id: &'static str,
    pub pref: &'static ColourPref,
    pub row: ColourRow,
    pub card: &'static str,
}

const fn c(
    id: &'static str,
    pref: &'static ColourPref,
    row: ColourRow,
    card: &'static str,
) -> ColourRowDef {
    ColourRowDef {
        id,
        pref,
        row,
        card,
    }
}

/// The one table the Colours section is built from (rule 1807), in the page's order.
pub static COLOUR_ROWS: [ColourRowDef; 17] = [
    c(
        "window-background",
        &BACKGROUND,
        ColourRow::Background,
        WINDOW_CARD,
    ),
    c(
        "window-secondary",
        &SECONDARY,
        ColourRow::Secondary,
        WINDOW_CARD,
    ),
    c("window-surface", &SURFACE, ColourRow::Surface, WINDOW_CARD),
    c("window-accent", &ACCENT, ColourRow::Accent, WINDOW_CARD),
    c("window-text", &TEXT, ColourRow::Text, WINDOW_CARD),
    c("window-dim", &DIM, ColourRow::Dim, WINDOW_CARD),
    c("window-line", &LINE, ColourRow::Line, WINDOW_CARD),
    c("term-bg", &TERM_BG, ColourRow::TermBg, TERM_CARD),
    c("term-fg", &TERM_FG, ColourRow::TermFg, TERM_CARD),
    c("term-cursor", &TERM_CURSOR, ColourRow::Cursor, TERM_CARD),
    c("term-red", &TERM_RED, ColourRow::Red, TERM_CARD),
    c("term-green", &TERM_GREEN, ColourRow::Green, TERM_CARD),
    c("term-yellow", &TERM_YELLOW, ColourRow::Yellow, TERM_CARD),
    c("term-blue", &TERM_BLUE, ColourRow::Blue, TERM_CARD),
    c("term-magenta", &TERM_MAGENTA, ColourRow::Magenta, TERM_CARD),
    c("term-cyan", &TERM_CYAN, ColourRow::Cyan, TERM_CARD),
    c("term-grey", &TERM_GREY, ColourRow::Grey, TERM_CARD),
];

/// The Colours row with this id.
pub fn colour_row_def(id: &str) -> Option<&'static ColourRowDef> {
    COLOUR_ROWS.iter().find(|d| d.id == id)
}

/// The Colours rows of a card (`WINDOW_CARD` or `TERM_CARD`), in order.
pub fn card_rows(card: &str) -> impl Iterator<Item = &'static ColourRowDef> + use<'_> {
    COLOUR_ROWS.iter().filter(move |d| d.card == card)
}

/// The Flare item of a colour menu: Flare's own colour, no pick.
pub const FLARE_ITEM: &str = "flare";
/// Terminal background's first item: no pick, the terminal follows the window Background.
pub const SAME_ITEM: &str = "same";
/// The Custom item: it opens the full picker.
pub const CUSTOM_ID: &str = "custom";
/// The Custom item's name in a colour menu.
pub const CUSTOM_ITEM: &str = "Custom\u{2026}";
/// Each card's heading action.
pub const RESET_ALL: &str = "Reset all";

/// What a colour row's picker may hold: only the accent keeps an alpha (from ten percent), every other colour is
/// opaque.
pub fn colour_range(row: ColourRow) -> AlphaRange {
    if row == ColourRow::Accent {
        AlphaRange {
            alpha_min: 0.1,
            ..AlphaRange::default()
        }
    } else {
        AlphaRange {
            alpha: false,
            ..AlphaRange::default()
        }
    }
}

/// The menu's first item of a row: Flare, or Same as background for the terminal's ground.
pub fn first_item(d: &ColourRowDef) -> (&'static str, &'static str) {
    if d.row == ColourRow::TermBg {
        (SAME_ITEM, "Same as background")
    } else {
        (FLARE_ITEM, "Flare")
    }
}

/// A row's stored pick, None for unset or empty.
pub fn stored(d: &ColourRowDef, prefs: &PrefStore) -> Option<String> {
    d.pref.get(prefs).filter(|v| !v.is_empty())
}

/// What a row paints while nothing is picked, read from the look in force without the row's own pick: Flare's
/// colour, or what the row follows (the terminal's ground the Background, the Cursor a picked Accent, the Sidebar,
/// Cards and texts a picked Background). The Flare item's swatch.
pub fn unpicked_colour(d: &ColourRowDef, prefs: &PrefStore) -> String {
    let mut snap = crate::look::snapshot_of(prefs);
    *override_of(&mut snap.overrides, d.row) = None;
    colour_in(d.row, &apply_look(&snap.as_input()))
}

/// A row's own field of the look's picks.
fn override_of(o: &mut ColourOverrides, row: ColourRow) -> &mut Option<String> {
    match row {
        ColourRow::Background => &mut o.background,
        ColourRow::Secondary => &mut o.secondary,
        ColourRow::Surface => &mut o.surface,
        ColourRow::Accent => &mut o.accent,
        ColourRow::Text => &mut o.text,
        ColourRow::Dim => &mut o.dim,
        ColourRow::Line => &mut o.line,
        ColourRow::TermBg => &mut o.term_bg,
        ColourRow::TermFg => &mut o.term_fg,
        ColourRow::Cursor => &mut o.cursor,
        ColourRow::Red => &mut o.red,
        ColourRow::Green => &mut o.green,
        ColourRow::Yellow => &mut o.yellow,
        ColourRow::Blue => &mut o.blue,
        ColourRow::Magenta => &mut o.magenta,
        ColourRow::Cyan => &mut o.cyan,
        ColourRow::Grey => &mut o.grey,
    }
}

/// The menu id in force: the first item while nothing is picked, a named id while the pick is that name's colour,
/// else Custom. Read from the pref alone.
pub fn menu_pick(d: &ColourRowDef, picked: Option<&str>) -> String {
    let Some(p) = picked.filter(|p| !p.is_empty()) else {
        return first_item(d).0.to_string();
    };
    named_list(d.row)
        .into_iter()
        .find(|n| same_colour(p, &n.hex))
        .map_or_else(|| CUSTOM_ID.to_string(), |n| n.id.to_string())
}

/// The row table entry of an id that is in the table (the tests and this page both rely on it).
fn def(id: &str) -> &'static crate::rows::RowDef {
    crate::rows::row(id).expect("the Appearance page draws only rows of the table")
}

/// A row with its table label and subtext, with a different subtext where the choice in force says more.
fn row_with(id: &str, control: Control) -> RowModel {
    super::plain_row(def(id), control)
}

fn segmented(value: &str, options: Vec<Opt>) -> Control {
    Control::Segmented {
        value: value.to_string(),
        options,
    }
}

fn edge_name(word: &str) -> &'static str {
    match word {
        "none" => "None",
        "faint" => "Faint",
        "hairline" => "Thin",
        _ => "Solid",
    }
}

/// A colour row as a menu (rule 1807): the first item (Flare's colour, no pick), the fixed named colours, then
/// Custom, which opens the full picker. Reset shows only while the row's pref is set.
fn colour_menu_row(d: &ColourRowDef, prefs: &PrefStore) -> RowModel {
    let picked = stored(d, prefs);
    let unpicked = unpicked_colour(d, prefs);
    let pick = menu_pick(d, picked.as_deref());
    let value = picked.clone().unwrap_or_else(|| unpicked.clone());
    let dot = |id: &str, name: &str, swatch: String| Opt {
        id: id.to_string(),
        name: name.to_string(),
        swatch,
        ..Opt::default()
    };
    let (first_id, first_name) = first_item(d);
    let mut options = vec![dot(first_id, first_name, unpicked)];
    options.extend(
        named_list(d.row)
            .into_iter()
            .map(|n| dot(n.id, n.name, n.hex)),
    );
    options.push(Opt {
        short: "Custom".to_string(),
        ..dot(
            CUSTOM_ID,
            CUSTOM_ITEM,
            if pick == CUSTOM_ID {
                value.clone()
            } else {
                "rainbow".to_string()
            },
        )
    });
    RowModel {
        reset: picked.is_some(),
        control: Control::ColourMenu {
            pick,
            value,
            options,
            range: colour_range(d.row),
        },
        ..row_with(d.id, Control::None)
    }
}

/// One card of the Colours section: its rows and a Reset all heading action, lit while any of its rows is picked.
fn colour_card(card: &'static str, prefs: &PrefStore) -> super::SectionModel {
    let mut blocks: Vec<BlockModel> = card_rows(card)
        .map(|d| BlockModel::Row(colour_menu_row(d, prefs)))
        .collect();
    if card == TERM_CARD {
        // The terminal preview (rule 1808): under the terminal's rows, one fixed height whatever tab it shows.
        blocks.push(BlockModel::TermPreview);
    }
    super::SectionModel {
        action: Some(super::HeadingAction {
            label: RESET_ALL.to_string(),
            on: card_rows(card).any(|d| stored(d, prefs).is_some()),
        }),
        ..super::section(card, blocks)
    }
}

/// What the app icon row says under its label: where the pick shows. On a Mac, Finder keeps the original (rule 1231:
/// the signed bundle is never written to); on Windows the Start menu shortcut wears the pick too (rule 1272).
pub const APP_ICON_SUB: &str = if cfg!(target_os = "macos") {
    "The Dock and the app switcher. Finder keeps the original."
} else {
    "Shows on the window and in the taskbar and Start menu."
};

/// The App icon row's buttons on `host`: on Windows one labelled Restart Explorer button (rule 1263), on a Mac none
/// (rule 1264), so the row's right is empty there and the tiles keep their place.
pub fn app_icon_buttons(host: crate::app_icon::ShellHost) -> Vec<Button> {
    use crate::app_icon::{RESTART_BUTTON, restart_label};
    restart_label(host)
        .map(|label| Button {
            id: RESTART_BUTTON,
            label: label.to_string(),
            // The mockup's circular arrow, left of the words. Labelled, so no tooltip (rule 1263).
            icon: "redo",
            ..Button::default()
        })
        .into_iter()
        .collect()
}

/// The app icon picker (rule 1230): the icon in force picked, the original first and named as the default. The row's
/// right holds the Restart Explorer button on Windows, not the picked icon's name (rule 1263), and nothing on a Mac
/// (rule 1264).
fn app_icon_row(env: &PageEnv) -> RowModel {
    use crate::app_icon::{APP_ICONS, ShellHost, app_icon, tile_name};
    let options = APP_ICONS
        .iter()
        .map(|i| Opt {
            id: i.id.to_string(),
            name: tile_name(i),
            face: String::new(),
            vendor: String::new(),
            ..Default::default()
        })
        .collect();
    RowModel {
        sub: APP_ICON_SUB.to_string(),
        buttons: app_icon_buttons(ShellHost::current()),
        ..row_with(
            "app-icon",
            Control::Icons {
                value: app_icon(env.prefs).id.to_string(),
                options,
            },
        )
    }
}

/// The Appearance page: the window section, the sidebar, then the Colours: the Window colours card and the Terminal
/// colours card with the terminal preview under its rows (rule 1807).
pub fn build(env: &PageEnv) -> PageModel {
    use crate::tab_layout::{TabLayout, tab_layout};
    use crate::tab_switch::{TabSwitch, tab_switch};
    use crate::window_colours::window_edges;
    use flare_theme::edges::WINDOW_EDGES;

    let layout_word = match tab_layout(env.prefs) {
        TabLayout::Horizontal => "horizontal",
        TabLayout::Vertical => "vertical",
    };
    let layout = row_with(
        "tab-layout",
        segmented(
            layout_word,
            super::opts(&[("horizontal", "Horizontal"), ("vertical", "Vertical")]),
        ),
    );

    let switching = tab_switch(env.prefs);
    let (switch_word, switch_sub) = match switching {
        TabSwitch::Order => ("order", "The next tab along the strip."),
        TabSwitch::Recent => ("recent", "Back to the tab you used last."),
    };
    let switch = RowModel {
        sub: switch_sub.to_string(),
        ..row_with(
            "tab-switch",
            segmented(
                switch_word,
                super::opts(&[("order", "In order"), ("recent", "Most recent")]),
            ),
        )
    };

    let edges_word = window_edges(env.prefs).word();
    let edge_options: Vec<Opt> = WINDOW_EDGES
        .iter()
        .map(|e| Opt {
            id: e.word().to_string(),
            name: edge_name(e.word()).to_string(),
            face: String::new(),
            vendor: String::new(),
            ..Default::default()
        })
        .collect();
    let edges = row_with("window-edges", segmented(edges_word, edge_options));

    let window = super::section(
        "window",
        vec![
            BlockModel::Row(layout),
            BlockModel::Row(switch),
            BlockModel::Row(edges),
            BlockModel::Row(app_icon_row(env)),
        ],
    );

    PageModel {
        id: "appearance",
        label: "Appearance",
        sections: vec![
            window,
            sidebar_section(env.prefs),
            colour_card(WINDOW_CARD, env.prefs),
            colour_card(TERM_CARD, env.prefs),
        ],
    }
}

/// What each tick's sample shows at its right (the mockup's marks) and its ink: 0 dim, 1 red, 2 purple.
const GIT_SAMPLES: [(&str, i32); 5] = [
    ("\u{2191}2", 0),
    ("\u{2193}3", 0),
    ("#386", 0),
    ("#77", 1),
    ("#19", 2),
];

/// The Sidebar section (rule 1532, the approved mockup 2026-12-12): the Git info switch, OFF by default, and under it
/// the "Show" tick list, every tick on by default and the whole list greyed while the switch is off.
fn sidebar_section(prefs: &PrefStore) -> super::SectionModel {
    use crate::sidebar::{GIT_TICKS, git_on, git_tick};
    let on = git_on(prefs);
    let mut blocks = vec![BlockModel::Row(super::switch_row(def("git-info"), on))];
    for (i, ((id, _, label), (sample, tone))) in GIT_TICKS.iter().zip(GIT_SAMPLES).enumerate() {
        blocks.push(BlockModel::Tick(super::TickRow {
            id,
            label: (*label).to_string(),
            on: git_tick(prefs, id),
            off: !on,
            sample: sample.to_string(),
            tone,
            head: if i == 0 {
                "Show".to_string()
            } else {
                String::new()
            },
        }));
    }
    super::section("sidebar", blocks)
}

/// Says why pull request marks are missing, as a note under the tick list, while the choices in force need GitHub. The
/// Git info row keeps its own words: a subtext never reports state (rules 1262 and 1263).
pub fn say_gh_trouble(model: &mut PageModel, prefs: &PrefStore, trouble: Option<GhTrouble>) {
    let Some(trouble) = trouble.filter(|_| git_asks_github(prefs)) else {
        return;
    };
    if let Some(s) = model.sections.iter_mut().find(|s| s.id == "sidebar") {
        s.blocks.push(BlockModel::Note(trouble.line().to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kv::PrefStore;
    use crate::look::LookStore;
    use crate::page::{BlockModel, Control, DiagInfo, PageEnv, row_of};
    use crate::tab_switch::{TabSwitch, set_tab_switch};
    use crate::verb::VerbState;
    use flare_theme::named_colours::flare_colour;

    fn no_face(_: &str) -> String {
        String::new()
    }

    /// Runs `f` on an environment over the given stores.
    fn with_env<R>(prefs: &PrefStore, look: &LookStore, f: impl FnOnce(&PageEnv<'_>) -> R) -> R {
        let face_of: &dyn Fn(&str) -> String = &no_face;
        let env = PageEnv {
            prefs,
            look,
            shells: None,
            verb: VerbState::Busy,
            home: String::new(),
            version: "0.0.0".to_string(),
            copyright: String::new(),
            diag: DiagInfo {
                verbose: false,
                dir: String::new(),
            },
            diag_marked: false,
            nvidia: false,
            dictation_wired: false,
            agent_colours: [String::new(), String::new(), String::new()],
            face_of,
            mods: None,
            machines: None,
            temp_helper: None,
            accounts: None,
            worktrees: None,
        };
        f(&env)
    }

    fn fresh() -> (PrefStore, LookStore) {
        let p = PrefStore::memory();
        (p.clone(), LookStore::new(p))
    }

    fn page(prefs: &PrefStore, look: &LookStore) -> PageModel {
        with_env(prefs, look, build)
    }

    fn section<'a>(p: &'a PageModel, id: &str) -> &'a crate::page::SectionModel {
        p.sections
            .iter()
            .find(|s| s.id == id)
            .unwrap_or_else(|| panic!("a {id} section"))
    }

    fn row<'a>(p: &'a PageModel, id: &str) -> &'a RowModel {
        row_of(p, id).unwrap_or_else(|| panic!("row {id} is drawn"))
    }

    #[test]
    fn the_window_section_comes_first_then_the_sidebar_then_the_two_colour_cards() {
        let (prefs, look) = fresh();
        let p = page(&prefs, &look);
        let ids: Vec<&str> = p.sections.iter().map(|s| s.id).collect();
        assert_eq!(ids, vec!["window", "sidebar", WINDOW_CARD, TERM_CARD]);
        let window: Vec<&str> = p.sections[0]
            .blocks
            .iter()
            .filter_map(|b| match b {
                BlockModel::Row(r) => Some(r.id),
                _ => None,
            })
            .collect();
        assert_eq!(
            window,
            vec!["tab-layout", "tab-switch", "window-edges", "app-icon"]
        );
    }

    /// Rule 1230: the app icon row offers every icon, the original first and named as the default, and shows the
    /// original picked on a fresh profile, a stored pick once there is one, and the original for an unknown word.
    #[test]
    fn the_app_icon_row_picks_the_original_until_another_is_chosen() {
        use crate::app_icon::{APP_ICONS, KEY};
        let (prefs, look) = fresh();
        let picked = |p: &PageModel| match &row(p, "app-icon").control {
            Control::Icons { value, options } => (value.clone(), options.clone()),
            other => panic!("app-icon is an icon picker, not {other:?}"),
        };
        let (value, options) = picked(&page(&prefs, &look));
        assert_eq!(value, "original");
        let ids: Vec<&str> = options.iter().map(|o| o.id.as_str()).collect();
        let want: Vec<&str> = APP_ICONS.iter().map(|i| i.id).collect();
        assert_eq!(ids, want);
        assert_eq!(options[0].name, "Original (default)");
        assert_eq!(options[1].name, "Liquid Glass");
        let r = row(&page(&prefs, &look), "app-icon").clone();
        assert_eq!(r.label, "App icon");
        assert_eq!(r.sub, APP_ICON_SUB);
        if cfg!(target_os = "macos") {
            assert!(r.sub.contains("Finder keeps the original"));
        } else {
            // Rule 1272: the Start menu shortcut wears the pick too.
            assert_eq!(
                r.sub,
                "Shows on the window and in the taskbar and Start menu."
            );
        }
        let diag = crate::verb::FakeDiag::new("C:/diag", false);
        let ctx = crate::actions::Ctx {
            prefs: &prefs,
            look: &look,
            diag: &diag,
        };
        crate::actions::apply(
            &ctx,
            crate::actions::Event::Choose {
                row: "app-icon".to_string(),
                option: "daybreak".to_string(),
            },
        );
        assert_eq!(picked(&page(&prefs, &look)).0, "daybreak");
        prefs.set(KEY, "neon");
        assert_eq!(picked(&page(&prefs, &look)).0, "original");
    }

    /// Rule 1263: on Windows the App icon row's right is one labelled button that restarts Explorer, with no tooltip.
    /// Rule 1264: a Mac's row has no restart button at all. Both arms are checked on any host.
    #[test]
    fn the_app_icon_row_offers_the_shell_restart_button() {
        use crate::app_icon::{RESTART_BUTTON, ShellHost};
        let win = app_icon_buttons(ShellHost::Windows);
        assert_eq!(win.len(), 1);
        let b = &win[0];
        assert_eq!(b.id, RESTART_BUTTON);
        assert_eq!(b.label, "Restart Explorer");
        assert!(b.tip.is_empty(), "a labelled button has no tooltip");
        assert_eq!(b.icon, "redo");
        assert!(crate::icons::button_icon_path(b.icon).is_some());
        assert!(!b.off);
        assert!(
            app_icon_buttons(ShellHost::Mac).is_empty(),
            "a Mac has no Restart Dock button"
        );
        // The page this host builds wears its own arm.
        let (prefs, look) = fresh();
        let r = row(&page(&prefs, &look), "app-icon").clone();
        assert_eq!(r.buttons, app_icon_buttons(ShellHost::current()));
    }

    #[test]
    fn tab_position_shows_vertical_on_a_fresh_profile_and_a_stored_horizontal() {
        use crate::tab_layout::{TabLayout, set_tab_layout};
        let (prefs, look) = fresh();
        let value = |p: &PageModel| match &row(p, "tab-layout").control {
            Control::Segmented { value, .. } => value.clone(),
            other => panic!("tab-layout is segmented, not {other:?}"),
        };
        assert_eq!(value(&page(&prefs, &look)), "vertical");
        set_tab_layout(&prefs, TabLayout::Horizontal);
        assert_eq!(value(&page(&prefs, &look)), "horizontal");
    }

    #[test]
    fn tab_switching_says_what_the_choice_in_force_does() {
        let (prefs, look) = fresh();
        set_tab_switch(&prefs, TabSwitch::Order);
        let p = page(&prefs, &look);
        assert_eq!(row(&p, "tab-switch").sub, "The next tab along the strip.");
        set_tab_switch(&prefs, TabSwitch::Recent);
        let p = page(&prefs, &look);
        assert_eq!(row(&p, "tab-switch").sub, "Back to the tab you used last.");
    }

    #[test]
    fn edges_are_offered_weakest_to_strongest() {
        let (prefs, look) = fresh();
        let p = page(&prefs, &look);
        let Control::Segmented { options, .. } = &row(&p, "window-edges").control else {
            panic!("the edges row is a segmented control");
        };
        let pairs: Vec<(&str, &str)> = options
            .iter()
            .map(|o| (o.id.as_str(), o.name.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("none", "None"),
                ("faint", "Faint"),
                ("hairline", "Thin"),
                ("solid", "Solid"),
            ]
        );
    }

    fn ticks(p: &PageModel) -> Vec<&crate::page::TickRow> {
        p.sections
            .iter()
            .find(|s| s.id == "sidebar")
            .expect("a sidebar section")
            .blocks
            .iter()
            .filter_map(|b| match b {
                BlockModel::Tick(t) => Some(t),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn git_info_is_off_with_every_tick_on_and_greyed_until_switched_on() {
        let (prefs, look) = fresh();
        let p = page(&prefs, &look);
        let ids: Vec<&str> = p.sections.iter().map(|s| s.id).collect();
        assert_eq!(ids, vec!["window", "sidebar", WINDOW_CARD, TERM_CARD]);
        assert_eq!(p.sections[1].title, "Sidebar");
        let r = row(&p, "git-info");
        assert_eq!(r.control, Control::Switch { on: false });
        assert!(r.tap);
        let t = ticks(&p);
        let labels: Vec<&str> = t.iter().map(|t| t.label.as_str()).collect();
        assert_eq!(
            labels,
            vec![
                "Commits to push",
                "Commits to pull",
                "Open PR number",
                "CI failed (PR number in red)",
                "PR merged (PR number in purple)",
            ]
        );
        assert!(t.iter().all(|t| t.on && t.off));
        assert_eq!(t[0].head, "Show");
        assert!(t[1..].iter().all(|t| t.head.is_empty()));
        let tones: Vec<i32> = t.iter().map(|t| t.tone).collect();
        assert_eq!(tones, vec![0, 0, 0, 1, 2]);

        crate::sidebar::set_git_on(&prefs, true);
        crate::sidebar::set_git_tick(&prefs, "git-pr", false);
        let p = page(&prefs, &look);
        assert_eq!(row(&p, "git-info").control, Control::Switch { on: true });
        let t = ticks(&p);
        assert!(t.iter().all(|t| !t.off));
        let on: Vec<bool> = t.iter().map(|t| t.on).collect();
        assert_eq!(on, vec![true, true, false, true, true]);
    }

    #[test]
    fn a_note_under_the_ticks_says_why_pull_request_marks_are_missing() {
        use crate::copy_rules::{copy_problem, sub_problem, sub_too_long};
        let (prefs, look) = fresh();
        let said = |trouble: Option<GhTrouble>| {
            let plain = page(&prefs, &look);
            let mut p = plain.clone();
            say_gh_trouble(&mut p, &prefs, trouble);
            let blocks = &mut p.sections[1].blocks;
            let note = match blocks.last() {
                Some(BlockModel::Note(t)) => Some(t.clone()),
                _ => None,
            };
            if note.is_some() {
                blocks.pop();
            }
            assert_eq!(p, plain, "nothing else changes");
            note
        };
        assert_eq!(said(Some(GhTrouble::NotFound)), None, "Git info is off");
        crate::sidebar::set_git_on(&prefs, true);
        assert_eq!(said(None), None);
        for (trouble, line) in [
            (
                GhTrouble::NotFound,
                "GitHub CLI not found. PR marks need it.",
            ),
            (
                GhTrouble::SignedOut,
                "GitHub CLI signed out. Run gh auth login.",
            ),
        ] {
            assert_eq!(said(Some(trouble)).as_deref(), Some(line));
            assert_eq!((copy_problem(line), sub_problem(line)), (None, None));
            assert!(!sub_too_long(line), "{line}");
        }
        for id in ["git-pr", "git-fail", "git-merged"] {
            crate::sidebar::set_git_tick(&prefs, id, false);
        }
        assert_eq!(said(Some(GhTrouble::SignedOut)), None, "no PR tick is on");
    }

    fn menu(p: &PageModel, id: &str) -> (String, String, Vec<Opt>, AlphaRange) {
        match &row(p, id).control {
            Control::ColourMenu {
                pick,
                value,
                options,
                range,
            } => (pick.clone(), value.clone(), options.clone(), *range),
            other => panic!("{id} is a colour menu, not {other:?}"),
        }
    }

    fn row_ids(s: &crate::page::SectionModel) -> Vec<&'static str> {
        s.blocks
            .iter()
            .filter_map(|b| match b {
                BlockModel::Row(r) => Some(r.id),
                _ => None,
            })
            .collect()
    }

    /// Rule 1807: the two cards, their headings, their rows in order with the mockup's labels, the preview last.
    #[test]
    fn the_colour_cards_hold_their_rows_in_order_and_the_preview_last() {
        let (prefs, look) = fresh();
        let p = page(&prefs, &look);
        let w = section(&p, WINDOW_CARD);
        let t = section(&p, TERM_CARD);
        assert_eq!(w.title, "Window colours");
        assert_eq!(t.title, "Terminal colours");
        assert_eq!(
            row_ids(w),
            vec![
                "window-background",
                "window-secondary",
                "window-surface",
                "window-accent",
                "window-text",
                "window-dim",
                "window-line",
            ]
        );
        assert_eq!(
            row_ids(t),
            vec![
                "term-bg",
                "term-fg",
                "term-cursor",
                "term-red",
                "term-green",
                "term-yellow",
                "term-blue",
                "term-magenta",
                "term-cyan",
                "term-grey",
            ]
        );
        let labels: Vec<&str> = COLOUR_ROWS
            .iter()
            .map(|d| row(&p, d.id).label.as_str())
            .collect();
        assert_eq!(
            labels,
            vec![
                "Background",
                "Sidebar",
                "Cards",
                "Accent",
                "Text",
                "Dim text",
                "Lines",
                "Terminal background",
                "Terminal text",
                "Cursor",
                "Red",
                "Green",
                "Yellow",
                "Blue",
                "Magenta",
                "Cyan",
                "Grey",
            ]
        );
        // The picker and the focus return find a row by its label, so no two labels on the page are the same.
        let all: Vec<&str> = p
            .sections
            .iter()
            .flat_map(|s| s.blocks.iter())
            .filter_map(|b| match b {
                BlockModel::Row(r) => Some(r.label.as_str()),
                _ => None,
            })
            .collect();
        let distinct: std::collections::BTreeSet<&str> = all.iter().copied().collect();
        assert_eq!(distinct.len(), all.len());
        assert_eq!(t.blocks.last(), Some(&BlockModel::TermPreview));
        assert!(!w.blocks.contains(&BlockModel::TermPreview));
        // The theme menu, Edit all colours and Save changes are gone from the page.
        assert!(row_of(&p, "term-theme").is_none());
        assert!(row_of(&p, "theme-edit").is_none());
        for d in COLOUR_ROWS.iter() {
            let def = crate::rows::row(d.id).expect("in the row table");
            assert_eq!(def.section, d.card, "{}", d.id);
            assert_eq!(def.keys, &[d.pref.key], "{}", d.id);
        }
    }

    /// Rule 1807: each menu is the first item, the row's fixed named colours, then Custom; only the accent has an
    /// alpha.
    #[test]
    fn each_menu_is_flare_the_fixed_names_then_custom() {
        let (prefs, look) = fresh();
        let p = page(&prefs, &look);
        for d in COLOUR_ROWS.iter() {
            let (pick, value, options, range) = menu(&p, d.id);
            let first = if d.id == "term-bg" {
                (SAME_ITEM, "Same as background")
            } else {
                (FLARE_ITEM, "Flare")
            };
            assert_eq!(pick, first.0, "{}", d.id);
            assert_eq!((options[0].id.as_str(), options[0].name.as_str()), first);
            let flare = if d.id == "term-bg" {
                flare_colour(ColourRow::Background)
            } else {
                flare_colour(d.row)
            };
            assert_eq!(options[0].swatch, flare, "{}", d.id);
            assert_eq!(value, flare, "{}", d.id);
            let named: Vec<(String, String)> = named_list(d.row)
                .into_iter()
                .map(|n| (n.id.to_string(), n.hex))
                .collect();
            let middle: Vec<(String, String)> = options[1..options.len() - 1]
                .iter()
                .map(|o| (o.id.clone(), o.swatch.clone()))
                .collect();
            assert_eq!(middle, named, "{}", d.id);
            let last = options.last().expect("Custom");
            assert_eq!(
                (last.id.as_str(), last.name.as_str()),
                (CUSTOM_ID, CUSTOM_ITEM)
            );
            assert_eq!(last.swatch, "rainbow");
            assert_eq!(range.alpha, d.id == "window-accent", "{}", d.id);
        }
    }

    /// Rule 1807: the menu shows the name of a stored named colour, Custom for any other colour, and Reset shows only
    /// on a changed row.
    #[test]
    fn the_pick_is_read_from_the_pref_and_reset_shows_only_on_a_changed_row() {
        let (prefs, look) = fresh();
        let p = page(&prefs, &look);
        assert!(COLOUR_ROWS.iter().all(|d| !row(&p, d.id).reset));
        for d in COLOUR_ROWS.iter() {
            let n = named_list(d.row).remove(1);
            d.pref.set(&prefs, Some(&n.hex.to_uppercase()));
            let p = page(&prefs, &look);
            let (pick, value, _, _) = menu(&p, d.id);
            assert_eq!(pick, n.id, "{}", d.id);
            assert_eq!(value.to_lowercase(), n.hex);
            assert!(row(&p, d.id).reset, "{}", d.id);
            let others = COLOUR_ROWS
                .iter()
                .filter(|o| o.id != d.id)
                .filter(|o| row(&p, o.id).reset)
                .count();
            assert_eq!(others, 0, "only {} shows Reset", d.id);
            d.pref.set(&prefs, Some("#123457"));
            let p = page(&prefs, &look);
            let (pick, value, options, _) = menu(&p, d.id);
            assert_eq!(pick, CUSTOM_ID, "{}", d.id);
            assert_eq!(value, "#123457");
            assert_eq!(options.last().map(|o| o.swatch.as_str()), Some("#123457"));
            d.pref.set(&prefs, None);
        }
    }

    /// Rule 1807: the terminal's ground follows the window Background until it is picked, and its first item shows it.
    #[test]
    fn terminal_background_follows_the_picked_background() {
        let (prefs, look) = fresh();
        let navy = named_list(ColourRow::Background)
            .into_iter()
            .find(|n| n.id == "navy")
            .expect("navy");
        BACKGROUND.set(&prefs, Some(&navy.hex));
        let p = page(&prefs, &look);
        let (pick, value, options, _) = menu(&p, "term-bg");
        assert_eq!(pick, SAME_ITEM);
        assert_eq!(value, navy.hex);
        assert_eq!(options[0].swatch, navy.hex);
        assert!(!row(&p, "term-bg").reset);
    }

    /// Rule 1807: an unpicked row shows what it paints, read from the look in force: with Blue picked for the Accent,
    /// the Cursor's Flare item is the blue the caret wears; with Paper picked for the Background, every window row
    /// shows the light look's colour, never Flare's dark one.
    #[test]
    fn an_unpicked_row_shows_the_colour_it_follows() {
        let (prefs, look) = fresh();
        let blue = named_list(ColourRow::Accent)
            .into_iter()
            .find(|n| n.id == "blue")
            .expect("blue");
        ACCENT.set(&prefs, Some(&blue.hex));
        let p = page(&prefs, &look);
        let (pick, value, options, _) = menu(&p, "term-cursor");
        assert_eq!(pick, FLARE_ITEM);
        let caret = look.look().caret.fill;
        assert!(same_colour(&value, &caret), "{value} is the caret {caret}");
        assert_eq!(options[0].swatch, value);
        assert_ne!(value, flare_colour(ColourRow::Cursor));
        ACCENT.set(&prefs, None);
        let paper = named_list(ColourRow::Background)
            .into_iter()
            .find(|n| n.id == "paper")
            .expect("paper");
        BACKGROUND.set(&prefs, Some(&paper.hex));
        let applied = look.look();
        let p = page(&prefs, &look);
        for d in card_rows(WINDOW_CARD).filter(|d| d.row != ColourRow::Background) {
            let (_, value, options, _) = menu(&p, d.id);
            assert_eq!(value, colour_in(d.row, &applied), "{}", d.id);
            assert_eq!(options[0].swatch, value, "{}", d.id);
        }
    }

    /// Rule 1807: each card's heading action is Reset all, on only while one of its own rows is picked.
    #[test]
    fn reset_all_is_on_only_while_its_card_has_a_pick() {
        let (prefs, look) = fresh();
        let on = |p: &PageModel, card: &str| {
            let a = section(p, card).action.clone().expect("Reset all");
            assert_eq!(a.label, RESET_ALL);
            a.on
        };
        let p = page(&prefs, &look);
        assert!(!on(&p, WINDOW_CARD) && !on(&p, TERM_CARD));
        crate::window_colours::TERM_CYAN.set(&prefs, Some("#00aaaa"));
        let p = page(&prefs, &look);
        assert!(!on(&p, WINDOW_CARD) && on(&p, TERM_CARD));
        crate::window_colours::TERM_CYAN.set(&prefs, None);
        crate::window_colours::LINE.set(&prefs, Some("#aa0000"));
        let p = page(&prefs, &look);
        assert!(on(&p, WINDOW_CARD) && !on(&p, TERM_CARD));
        // The other sections have no heading action.
        for s in p
            .sections
            .iter()
            .filter(|s| s.id != WINDOW_CARD && s.id != TERM_CARD)
        {
            assert_eq!(s.action, None, "{}", s.id);
        }
    }

    #[test]
    fn same_colour_ignores_case_short_form_and_an_opaque_alpha() {
        assert!(same_colour("#000000", "#000"));
        assert!(same_colour("#AABBCC", "#aabbcc"));
        assert!(same_colour("#aabbccff", "#aabbcc"));
        assert!(same_colour("#abc", "#aabbccff"));
        assert!(!same_colour("#aabbcc80", "#aabbcc"));
        assert!(!same_colour("#aabbcc", "#aabbcd"));
        assert!(!same_colour("junk", "junk"));
    }
}
