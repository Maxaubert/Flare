//! The Appearance page model (M7 Task 20).
//! Source: PT `AppearancePage.tsx` (the window section, the theme section and its window colours),
//! `TerminalThemeSection.tsx` (the wall, the Save changes row), `opts.ts` and `fields.tsx` (`SaveButton`).

use flare_theme::colour_contrast::AlphaRange;

use super::{BlockModel, Button, Control, Opt, PageEnv, PageModel, RowModel, ThemeColours};
use crate::kv::PrefStore;
use crate::look::LookStore;

/// The Save changes title while something differs from what Custom keeps.
pub const SAVE_TITLE: &str = "Saves the theme and agent colours as Custom";
/// The Save changes title while nothing differs.
pub const SAVE_CLEAN: &str = "Nothing to save yet";

/// The colours the theme in force gives the window, computed the way the window computes them (PT
/// `themeColours`): the accent is measured against the picked Background when there is one. The
/// caller stores the result in `PageEnv::theme_colours`.
pub fn theme_colours(look: &LookStore, prefs: &PrefStore) -> ThemeColours {
    use crate::window_colours::{BACKGROUND, window_edges};
    use flare_theme::chrome::chrome_tokens;
    use flare_theme::resolve::{preset_accent, resolve_saved_theme};

    let id = look.theme_id();
    let custom = look.custom().map(|c| c.palette);
    let theme = resolve_saved_theme(&id, custom.as_ref(), None);
    let wanted = preset_accent(&id, &id, custom.as_ref(), None);
    let edges = window_edges(prefs);

    let mut picked = theme.clone();
    if let Some(bg) = BACKGROUND.get(prefs).filter(|b| !b.is_empty()) {
        picked.background = bg;
    }
    let with_pick = chrome_tokens(&picked, wanted.as_deref(), edges, None, None).vars;
    let own = chrome_tokens(&theme, wanted.as_deref(), edges, None, None).vars;
    let take = |vars: &std::collections::BTreeMap<&'static str, String>, key: &str| {
        vars.get(key).cloned().unwrap_or_default()
    };
    // The surface is measured on the picked Background, as the window measures it.
    let surface = chrome_tokens(&picked, wanted.as_deref(), edges, None, None).extra;
    ThemeColours {
        accent: take(&with_pick, "--p-accent"),
        background: take(&own, "--p-bg-solid"),
        secondary: take(&own, "--p-secondary"),
        surface: surface.get("--f-surface").cloned().unwrap_or_default(),
    }
}

/// The theme's own colour of each window colour row, as the rows show it.
fn own_colours(c: &ThemeColours) -> crate::window_colours::WindowColours {
    crate::window_colours::WindowColours {
        background: Some(c.background.clone()),
        accent: Some(c.accent.clone()),
        secondary: Some(c.secondary.clone()),
        surface: Some(c.surface.clone()),
        ..crate::window_colours::NO_COLOURS
    }
}

/// Whether the window colours in force differ from what Custom keeps (PT `coloursDiffer`). Outside Custom,
/// nothing is kept, so any picked colour counts, except one that is the theme's own colour: it paints nothing
/// new, so it is no change (on both sides, so Custom keeping such a colour and nothing picked agree too).
pub fn extra_dirty(prefs: &PrefStore, look: &LookStore) -> bool {
    use crate::window_colours::{
        NO_COLOURS, colours_differ, custom_window_colours, read_window_colours, without_theme_equal,
    };

    let own = own_colours(&theme_colours(look, prefs));
    let now = without_theme_equal(&read_window_colours(prefs), &own);
    let kept = if look.theme_id() == "custom" {
        without_theme_equal(&custom_window_colours(prefs), &own)
    } else {
        NO_COLOURS
    };
    colours_differ(&now, &kept)
}

/// Save changes lights when the terminal setup or the window colours deviate from what is kept.
pub fn save_dirty(prefs: &PrefStore, look: &LookStore) -> bool {
    look.setup_state().dirty || extra_dirty(prefs, look)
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

/// The theme's own colour of a window colour row.
pub fn own_of<'a>(row: &str, c: &'a ThemeColours) -> Option<&'a str> {
    Some(match row {
        "window-background" => &c.background,
        "window-secondary" => &c.secondary,
        "window-accent" => &c.accent,
        "window-surface" => &c.surface,
        _ => return None,
    })
}

/// The named colours slot of a window colour row (theme menus, rule 1750).
pub fn slot_of(row: &str) -> Option<flare_theme::named_colours::Slot> {
    use flare_theme::named_colours::Slot;
    Some(match row {
        "window-background" => Slot::Background,
        "window-secondary" => Slot::Secondary,
        "window-accent" => Slot::Accent,
        "window-surface" => Slot::Surface,
        _ => return None,
    })
}

/// What the named colours are worked out against: the theme's own background, the background and accent in force
/// (the picked ones, else the theme's) and the theme's text.
#[derive(Clone, Debug, PartialEq)]
pub struct NamedGround {
    pub theme_bg: String,
    pub bg: String,
    pub text: String,
    pub accent: String,
}

impl NamedGround {
    fn ground(&self) -> flare_theme::named_colours::Ground<'_> {
        flare_theme::named_colours::Ground {
            theme_bg: &self.theme_bg,
            bg: &self.bg,
            text: &self.text,
            accent: &self.accent,
        }
    }
}

/// The ground of the named colours, from the theme in force and the picks in `prefs`. `own` is the theme's own
/// window colours (`theme_colours`).
pub fn named_ground(look: &LookStore, prefs: &PrefStore, own: &ThemeColours) -> NamedGround {
    use crate::window_colours::{ACCENT, BACKGROUND};
    use flare_theme::resolve::resolve_saved_theme;
    let id = look.theme_id();
    let custom = look.custom().map(|c| c.palette);
    let text = resolve_saved_theme(&id, custom.as_ref(), None).foreground;
    let picked = |c: Option<String>| c.filter(|v| !v.is_empty());
    NamedGround {
        theme_bg: own.background.clone(),
        bg: picked(BACKGROUND.get(prefs)).unwrap_or_else(|| own.background.clone()),
        text,
        accent: picked(ACCENT.get(prefs)).unwrap_or_else(|| own.accent.clone()),
    }
}

/// The colour a named choice of `row` paints now, or None for an id the row does not offer.
pub fn named_value(row: &str, id: &str, ground: &NamedGround) -> Option<String> {
    flare_theme::named_colours::named_colour(slot_of(row)?, id, &ground.ground())
}

/// The menu id of a row's colour: `theme` while nothing is picked or the pick is the theme's own colour, a named id
/// while the pick is that name's colour, else `custom`.
pub fn colour_pick(row: &str, picked: Option<&str>, own: &str, ground: &NamedGround) -> String {
    use crate::window_colours::same_colour;
    let Some(p) = picked.filter(|p| !p.is_empty() && !same_colour(p, own)) else {
        return "theme".to_string();
    };
    slot_of(row)
        .into_iter()
        .flat_map(flare_theme::named_colours::choices)
        .find(|c| named_value(row, c.id, ground).is_some_and(|v| same_colour(p, &v)))
        .map_or_else(|| "custom".to_string(), |c| c.id.to_string())
}

/// The Custom item's name in a colour menu: it opens the full picker.
pub const CUSTOM_ITEM: &str = "Custom\u{2026}";

/// A window colour row as a menu of named colours: Theme first (the theme's own colour, no pick), the named colours,
/// then Custom, which opens the full picker. Reset is kept on the model for the picker's sake (it says whether a
/// colour is stored); the menu's Theme item is the row's reset.
fn colour_row(
    id: &str,
    picked: Option<String>,
    from_theme: &str,
    range: AlphaRange,
    ground: &NamedGround,
) -> RowModel {
    let picked = picked.filter(|p| !p.is_empty());
    let reset = picked
        .as_deref()
        .is_some_and(|p| !crate::window_colours::same_colour(p, from_theme));
    let pick = colour_pick(id, picked.as_deref(), from_theme, ground);
    let value = picked.unwrap_or_else(|| from_theme.to_string());
    let dot = |id: &str, name: &str, swatch: String| Opt {
        id: id.to_string(),
        name: name.to_string(),
        swatch,
        ..Opt::default()
    };
    let mut options = vec![dot("theme", "Theme", from_theme.to_string())];
    if let Some(slot) = slot_of(id) {
        options.extend(
            flare_theme::named_colours::choices(slot)
                .iter()
                .filter_map(|c| named_value(id, c.id, ground).map(|v| dot(c.id, c.name, v))),
        );
    }
    options.push(Opt {
        short: "Custom".to_string(),
        ..dot(
            "custom",
            CUSTOM_ITEM,
            if pick == "custom" {
                value.clone()
            } else {
                "rainbow".to_string()
            },
        )
    });
    RowModel {
        reset,
        control: Control::ColourMenu {
            pick,
            value,
            options,
            range,
        },
        ..row_with(id, Control::None)
    }
}

/// One theme of the Theme menu: its name and a dot of its ground and accent.
fn theme_option(id: &str, name: &str, look: &LookStore) -> Opt {
    use flare_theme::resolve::{preset_accent, resolve_saved_theme};
    let custom = look.custom().map(|c| c.palette);
    let t = resolve_saved_theme(id, custom.as_ref(), None);
    let accent = preset_accent(id, id, custom.as_ref(), None).unwrap_or_else(|| t.cursor.clone());
    Opt {
        id: id.to_string(),
        name: name.to_string(),
        swatch: t.background,
        swatch_b: accent,
        ..Opt::default()
    }
}

/// The theme the Theme menu shows as picked: the theme that paints. An id no preset knows, or Custom with none saved,
/// paints Flare (`resolve_saved_theme`), so the menu says Flare and never shows a blank pick (rule 1757).
pub fn menu_theme_id(look: &LookStore) -> String {
    let id = look.theme_id();
    let known = if id == "custom" {
        look.custom().is_some()
    } else {
        flare_theme::preset::find_preset(&id).is_some()
    };
    if known {
        id
    } else {
        flare_theme::preset::HOST_DEFAULT_THEME.to_string()
    }
}

/// The Theme menu (rule 1751): the eight listed themes, then the theme in force when the list leaves it out (a
/// profile that wears a theme the list dropped keeps it, and the menu never lies about it), then Custom once one is
/// saved.
pub fn theme_options(look: &LookStore) -> Vec<Opt> {
    use flare_theme::listed::{LISTED_THEMES, is_listed};
    use flare_theme::preset::find_preset;
    let mut out: Vec<Opt> = LISTED_THEMES
        .iter()
        .filter_map(|id| find_preset(id))
        .map(|p| theme_option(p.id, p.name, look))
        .collect();
    let current = menu_theme_id(look);
    if current != "custom"
        && !is_listed(&current)
        && let Some(p) = find_preset(&current)
    {
        out.push(theme_option(p.id, p.name, look));
    }
    if look.custom().is_some() {
        out.push(theme_option("custom", "Custom", look));
    }
    out
}

/// The Edit all colours row (rule 1752): one labelled button that opens the full editor on the theme in force.
pub const EDIT_BUTTON: &str = "edit";
/// The Edit all colours row's id: the keys come back to its button when the editor closes (rule 1763).
pub const EDIT_ROW: &str = "theme-edit";

fn edit_row() -> RowModel {
    RowModel {
        buttons: vec![Button {
            id: EDIT_BUTTON,
            label: "Edit".to_string(),
            ..Button::default()
        }],
        ..row_with(EDIT_ROW, Control::None)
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

/// The Appearance page: the window section, then the theme section (the wall under the theme row, the
/// window's own colours under the wall).
pub fn build(env: &PageEnv) -> PageModel {
    use crate::tab_layout::{TabLayout, tab_layout};
    use crate::tab_switch::{TabSwitch, tab_switch};
    use crate::window_colours::{ACCENT, BACKGROUND, SECONDARY, SURFACE, window_edges};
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

    let dirty = save_dirty(env.prefs, env.look);
    let title = if dirty { SAVE_TITLE } else { SAVE_CLEAN };
    // The theme menu (rule 1751). Save changes sits in the section's heading, as Mark colours' does.
    let theme_row = row_with(
        "term-theme",
        Control::Select {
            value: menu_theme_id(env.look),
            options: theme_options(env.look),
        },
    );

    let wide = AlphaRange {
        alpha: false,
        ..AlphaRange::default()
    };
    let accent_range = AlphaRange {
        alpha_min: 0.1,
        ..AlphaRange::default()
    };
    let ground = named_ground(env.look, env.prefs, &env.theme_colours);
    let theme = super::SectionModel {
        action: Some(super::HeadingAction {
            dirty,
            title: title.to_string(),
        }),
        ..super::section(
            "theme",
            vec![
                BlockModel::Row(theme_row),
                BlockModel::Row(colour_row(
                    "window-background",
                    BACKGROUND.get(env.prefs),
                    &env.theme_colours.background,
                    wide,
                    &ground,
                )),
                BlockModel::Row(colour_row(
                    "window-secondary",
                    SECONDARY.get(env.prefs),
                    &env.theme_colours.secondary,
                    wide,
                    &ground,
                )),
                BlockModel::Row(colour_row(
                    "window-accent",
                    ACCENT.get(env.prefs),
                    &env.theme_colours.accent,
                    accent_range,
                    &ground,
                )),
                BlockModel::Row(colour_row(
                    "window-surface",
                    SURFACE.get(env.prefs),
                    &env.theme_colours.surface,
                    wide,
                    &ground,
                )),
                BlockModel::Row(edit_row()),
            ],
        )
    };

    PageModel {
        id: "appearance",
        label: "Appearance",
        sections: vec![window, sidebar_section(env.prefs), theme],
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::Effect;
    use crate::custom_theme::parse_custom;
    use crate::kv::PrefStore;
    use crate::look::{AgentColourState, LookStore};
    use crate::page::{BlockModel, Control, DiagInfo, PageEnv, ThemeColours, row_of};
    use crate::tab_switch::{TabSwitch, set_tab_switch};
    use crate::verb::VerbState;
    use crate::window_colours::{
        ACCENT, BACKGROUND, SECONDARY, SURFACE, WindowColours, set_custom_window_colours,
    };

    const CUSTOM_JSON: &str = r##"{"bg":"#111111","fg":"#eeeeee","cursor":"#ffffff","ansi":{}}"##;

    fn no_face(_: &str) -> String {
        String::new()
    }

    fn colours() -> ThemeColours {
        ThemeColours {
            accent: "#fe8f34".to_string(),
            background: "#171717".to_string(),
            secondary: "#0d0d0d".to_string(),
            surface: "#1d1d1c".to_string(),
        }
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
            theme_colours: colours(),
            agent_colours: [String::new(), String::new(), String::new()],
            face_of,
            mods: None,
            machines: None,
            temp_helper: None,
            accounts: None,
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

    fn theme_blocks(p: &PageModel) -> &[BlockModel] {
        &p.sections
            .iter()
            .find(|s| s.id == "theme")
            .expect("a theme section")
            .blocks
    }

    fn row<'a>(p: &'a PageModel, id: &str) -> &'a RowModel {
        row_of(p, id).unwrap_or_else(|| panic!("row {id} is drawn"))
    }

    #[test]
    fn the_window_section_comes_first_then_the_sidebar_then_the_theme_section() {
        let (prefs, look) = fresh();
        let p = page(&prefs, &look);
        let ids: Vec<&str> = p.sections.iter().map(|s| s.id).collect();
        assert_eq!(ids, vec!["window", "sidebar", "theme"]);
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
        let pending = std::cell::RefCell::new(None);
        let ctx = crate::actions::Ctx {
            prefs: &prefs,
            look: &look,
            diag: &diag,
            pending_pick: &pending,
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
        assert_eq!(ids, vec!["window", "sidebar", "theme"]);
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
    fn the_theme_menu_leads_then_the_colour_menus_then_edit_all_colours() {
        let (prefs, look) = fresh();
        let p = page(&prefs, &look);
        let ids: Vec<&str> = theme_blocks(&p)
            .iter()
            .map(|b| match b {
                BlockModel::Row(r) => r.id,
                _ => "not a row",
            })
            .collect();
        assert_eq!(
            ids,
            vec![
                "term-theme",
                "window-background",
                "window-secondary",
                "window-accent",
                "window-surface",
                "theme-edit",
            ]
        );
        let r = row(&p, "term-theme");
        assert_eq!(r.label, "Theme");
        assert_eq!(r.sub, "The base look of the window and terminal.");
        assert!(matches!(&r.control, Control::Select { value, .. } if value == "pt-default"));
    }

    fn menu(p: &PageModel, id: &str) -> (String, String, Vec<Opt>) {
        match &row(p, id).control {
            Control::ColourMenu {
                pick,
                value,
                options,
                ..
            } => (pick.clone(), value.clone(), options.clone()),
            other => panic!("{id} is a colour menu, not {other:?}"),
        }
    }

    #[test]
    fn reset_shows_only_while_a_colour_is_picked_and_the_swatch_shows_the_themes_until_then() {
        let (prefs, look) = fresh();
        let p = page(&prefs, &look);
        assert!(!row(&p, "window-accent").reset);
        let (pick, value, _) = menu(&p, "window-accent");
        assert_eq!((pick.as_str(), value.as_str()), ("theme", "#fe8f34"));
        ACCENT.set(&prefs, Some("#112233"));
        let p = page(&prefs, &look);
        assert!(row(&p, "window-accent").reset);
        let (pick, value, _) = menu(&p, "window-accent");
        assert_eq!((pick.as_str(), value.as_str()), ("custom", "#112233"));
    }

    #[test]
    fn ranges_are_background_and_secondary_opaque_accent_from_ten_percent() {
        let (prefs, look) = fresh();
        let p = page(&prefs, &look);
        let range_of = |id: &str| match &row(&p, id).control {
            Control::ColourMenu { range, .. } => *range,
            other => panic!("{id} is a colour menu, got {other:?}"),
        };
        assert!(!range_of("window-background").alpha);
        assert!(!range_of("window-secondary").alpha);
        assert!(!range_of("window-surface").alpha);
        let accent = range_of("window-accent");
        assert!(accent.alpha);
        assert_eq!(accent.alpha_min, 0.1);
    }

    #[test]
    fn save_lights_only_when_the_setup_deviates_from_the_themes_stock() {
        let (prefs, look) = fresh();
        assert!(!save_dirty(&prefs, &look));
        look.set_agent_colour(AgentColourState::Working, "#123456");
        assert!(save_dirty(&prefs, &look));
        look.set_agent_colour(AgentColourState::Working, "");
        assert!(!save_dirty(&prefs, &look));
        // A picked Background is a window colour, not part of the terminal setup.
        BACKGROUND.set(&prefs, Some("#222222"));
        assert!(!look.setup_state().dirty);
    }

    #[test]
    fn a_picked_window_colour_lights_save_and_custom_keeps_it() {
        let (prefs, look) = fresh();
        let custom = parse_custom(CUSTOM_JSON).expect("the fixture parses");
        look.save_custom(&custom);
        look.set_theme_id("custom");
        BACKGROUND.set(&prefs, Some("#222222"));
        set_custom_window_colours(
            &prefs,
            Some(&WindowColours {
                background: Some("#222222".to_string()),
                accent: None,
                secondary: None,
                surface: None,
                ..crate::window_colours::NO_COLOURS
            }),
        );
        assert!(!extra_dirty(&prefs, &look));
        ACCENT.set(&prefs, Some("#445566"));
        assert!(extra_dirty(&prefs, &look));
        assert!(save_dirty(&prefs, &look));
    }

    /// Save changes moved from the theme row to the section's heading when the row became a menu (rule 1751).
    #[test]
    fn save_title_is_the_sentence_when_dirty_and_nothing_to_save_when_clean() {
        let action = |p: &PageModel| {
            p.sections
                .iter()
                .find(|s| s.id == "theme")
                .and_then(|s| s.action.clone())
                .expect("the theme section's heading has Save changes")
        };
        let (prefs, look) = fresh();
        let clean = action(&page(&prefs, &look));
        assert!(!clean.dirty);
        assert_eq!(clean.title, "Nothing to save yet");
        look.set_agent_colour(AgentColourState::Working, "#123456");
        let dirty = action(&page(&prefs, &look));
        assert!(dirty.dirty);
        assert_eq!(dirty.title, "Saves the theme and agent colours as Custom");
    }

    #[test]
    fn the_swatch_colour_of_the_theme_is_computed_not_read_back() {
        let (prefs, look) = fresh();
        let c = theme_colours(&look, &prefs);
        assert_eq!(c.accent, "#fe8f34");
        assert_eq!(c.background, "#171717");
        assert_eq!(c.secondary, "#0d0d0d");
        // A picked Background changes the accent only through the chrome rule.
        BACKGROUND.set(&prefs, Some("#ffffff"));
        let picked = theme_colours(&look, &prefs);
        assert_eq!(picked.background, "#171717");
        assert_ne!(picked.accent, c.accent);
    }

    /// Rule 1700 (Max's screenshot, 2026-12-17): picking the theme's own colour again shows no Reset.
    #[test]
    fn reset_hides_when_the_pick_is_the_themes_own_colour() {
        let (prefs, look) = fresh();
        for (id, pref, own) in [
            ("window-background", &BACKGROUND, "#171717"),
            ("window-secondary", &SECONDARY, "#0d0d0d"),
            ("window-accent", &ACCENT, "#fe8f34"),
            ("window-surface", &SURFACE, "#1d1d1c"),
        ] {
            pref.set(&prefs, Some(&own.to_ascii_uppercase()));
            let p = page(&prefs, &look);
            assert!(!row(&p, id).reset, "{id}: the theme's own colour");
            pref.set(&prefs, Some(&format!("{own}ff")));
            assert!(
                !row(&page(&prefs, &look), id).reset,
                "{id}: with an ff alpha"
            );
            pref.set(&prefs, Some("#123457"));
            assert!(row(&page(&prefs, &look), id).reset, "{id}: another colour");
            pref.set(&prefs, None);
            assert!(!row(&page(&prefs, &look), id).reset, "{id}: nothing picked");
        }
    }

    #[test]
    fn same_colour_ignores_case_short_form_and_an_opaque_alpha() {
        use crate::window_colours::same_colour;
        assert!(same_colour("#000000", "#000"));
        assert!(same_colour("#AABBCC", "#aabbcc"));
        assert!(same_colour("#aabbccff", "#aabbcc"));
        assert!(same_colour("#abc", "#aabbccff"));
        assert!(!same_colour("#aabbcc80", "#aabbcc"));
        assert!(!same_colour("#aabbcc", "#aabbcd"));
        assert!(!same_colour("junk", "junk"));
    }

    /// Rule 1701: a pick equal to the theme's own colour is no change to save, outside Custom and inside it.
    #[test]
    fn a_pick_equal_to_the_themes_own_colour_does_not_light_save() {
        let (prefs, look) = fresh();
        let own = theme_colours(&look, &prefs);
        BACKGROUND.set(&prefs, Some(&own.background.to_ascii_uppercase()));
        SECONDARY.set(&prefs, Some(&own.secondary));
        SURFACE.set(&prefs, Some(&own.surface));
        ACCENT.set(&prefs, Some(&own.accent));
        assert!(!extra_dirty(&prefs, &look));
        assert!(!save_dirty(&prefs, &look));
        SURFACE.set(&prefs, Some("#5a1f6b"));
        assert!(extra_dirty(&prefs, &look));

        // Inside Custom: Custom keeping the theme's own colour and nothing picked agree, both ways.
        let (prefs, look) = fresh();
        look.save_custom(&parse_custom(CUSTOM_JSON).expect("the fixture parses"));
        look.set_theme_id("custom");
        let own = theme_colours(&look, &prefs);
        set_custom_window_colours(
            &prefs,
            Some(&WindowColours {
                surface: Some(own.surface.clone()),
                ..WindowColours::default()
            }),
        );
        assert!(!extra_dirty(&prefs, &look));
        SURFACE.set(&prefs, Some(&own.surface));
        assert!(!extra_dirty(&prefs, &look));
        SURFACE.set(&prefs, Some("#5a1f6b"));
        assert!(extra_dirty(&prefs, &look));
    }

    /// Rule 1702: the Surface row is the last window colour, opaque like Background and Secondary, and shows the
    /// theme's own surface until one is picked.
    #[test]
    fn the_surface_row_is_last_opaque_and_shows_the_themes_surface() {
        let (prefs, look) = fresh();
        let p = page(&prefs, &look);
        let r = row(&p, "window-surface");
        assert_eq!(r.label, "Surface colour");
        assert_eq!(r.sub, "Paints tab cards and settings cards.");
        assert!(!r.reset);
        let (pick, value, _) = menu(&p, "window-surface");
        assert_eq!((pick.as_str(), value.as_str()), ("theme", "#1d1d1c"));
        SURFACE.set(&prefs, Some("#5A1F6B"));
        let p = page(&prefs, &look);
        assert!(row(&p, "window-surface").reset);
        assert_eq!(menu(&p, "window-surface").1, "#5a1f6b");
        // The theme's own surface is the text at 3.6 percent on the ground, measured on the picked Background.
        let own = theme_colours(&look, &prefs);
        assert_eq!(
            own.surface,
            flare_theme::chrome::own_surface("#171717", "#dedacf")
        );
        BACKGROUND.set(&prefs, Some("#303030"));
        assert_ne!(theme_colours(&look, &prefs).surface, own.surface);
    }

    // ---- theme menus (rules 1750 to 1756) ----------------------------------------------------------------------

    fn names(opts: &[Opt]) -> Vec<&str> {
        opts.iter().map(|o| o.name.as_str()).collect()
    }

    fn theme_menu(p: &PageModel) -> (String, Vec<Opt>) {
        match &row(p, "term-theme").control {
            Control::Select { value, options } => (value.clone(), options.clone()),
            other => panic!("the theme row is a menu, not {other:?}"),
        }
    }

    fn choose(prefs: &PrefStore, look: &LookStore, row: &str, option: &str) -> Vec<Effect> {
        let diag = crate::verb::FakeDiag::new("C:/diag", false);
        let pending = std::cell::RefCell::new(None);
        let ctx = crate::actions::Ctx {
            prefs,
            look,
            diag: &diag,
            pending_pick: &pending,
        };
        crate::actions::apply(
            &ctx,
            crate::actions::Event::Choose {
                row: row.to_string(),
                option: option.to_string(),
            },
        )
    }

    /// Rule 1751: the Theme menu lists exactly the eight kept themes, Flare and Catppuccin by their new names, each
    /// with a dot of its ground and accent.
    #[test]
    fn the_theme_menu_lists_exactly_the_eight_themes() {
        let (prefs, look) = fresh();
        let (value, opts) = theme_menu(&page(&prefs, &look));
        assert_eq!(value, "pt-default");
        assert_eq!(
            names(&opts),
            vec![
                "Flare",
                "Pitch",
                "Graphite",
                "Cinder",
                "Tokyo Night",
                "Catppuccin",
                "Paper",
                "Mist"
            ]
        );
        let ids: Vec<&str> = opts.iter().map(|o| o.id.as_str()).collect();
        assert_eq!(ids, flare_theme::listed::LISTED_THEMES.to_vec());
        assert_eq!(opts[0].swatch, "#171717");
        assert_eq!(opts[0].swatch_b, "#fe8f34");
        // A saved Custom comes last.
        look.save_custom(&parse_custom(CUSTOM_JSON).expect("the fixture parses"));
        let (_, opts) = theme_menu(&page(&prefs, &look));
        assert_eq!(opts.len(), 9);
        assert_eq!(opts[8].id, "custom");
        assert_eq!(opts[8].name, "Custom");
    }

    /// Rule 1753: a profile that wears a theme the list dropped keeps it, and the menu shows it as the current item.
    #[test]
    fn a_hidden_saved_theme_still_loads_and_the_menu_shows_it() {
        use flare_theme::preset::find_preset;
        let (prefs, look) = fresh();
        look.set_theme_id("rosewood");
        assert_eq!(look.theme_id(), "rosewood");
        let p = page(&prefs, &look);
        let (value, opts) = theme_menu(&p);
        assert_eq!(value, "rosewood");
        assert_eq!(opts.len(), 9);
        assert_eq!(opts[8].id, "rosewood");
        assert_eq!(opts[8].name, "Rosewood");
        let rosewood = find_preset("rosewood").expect("rosewood is still a preset");
        assert_eq!(theme_colours(&look, &prefs).background, rosewood.bg);
        // Once another theme is picked, the hidden one leaves the menu.
        choose(&prefs, &look, "term-theme", "paper");
        let (value, opts) = theme_menu(&page(&prefs, &look));
        assert_eq!(value, "paper");
        assert_eq!(opts.len(), 8);
    }

    /// Rule 1753: a retired id saved by an older build still loads (on its replacement) and the menu says which.
    #[test]
    fn a_retired_saved_theme_still_loads() {
        let (prefs, look) = fresh();
        prefs.set("flare.term.theme", "espresso");
        assert_eq!(look.theme_id(), "umber");
        let (value, opts) = theme_menu(&page(&prefs, &look));
        assert_eq!(value, "umber");
        assert!(opts.iter().any(|o| o.id == "umber" && o.name == "Umber"));
    }

    /// Rule 1754: each colour menu is Theme, the named colours, then Custom; a dot shows each colour.
    #[test]
    fn each_colour_menu_is_theme_the_names_then_custom() {
        let (prefs, look) = fresh();
        let p = page(&prefs, &look);
        let (_, _, accent) = menu(&p, "window-accent");
        assert_eq!(
            names(&accent),
            vec![
                "Theme",
                "Ember",
                "Amber",
                "Red",
                "Rose",
                "Plum",
                "Indigo",
                "Blue",
                "Teal",
                "Green",
                "Grey",
                CUSTOM_ITEM
            ]
        );
        assert_eq!(accent[0].swatch, "#fe8f34");
        assert_eq!(accent[7].swatch, "#4a9ff5");
        let custom = accent.last().expect("a Custom item");
        assert_eq!(
            (custom.id.as_str(), custom.swatch.as_str()),
            ("custom", "rainbow")
        );
        assert_eq!(custom.short, "Custom");
        let (_, _, bg) = menu(&p, "window-background");
        assert_eq!(
            names(&bg),
            vec![
                "Theme",
                "Neutral",
                "Deeper",
                "Lighter",
                "Warm",
                "Rose",
                "Plum",
                "Navy",
                "Teal",
                "Moss",
                CUSTOM_ITEM
            ]
        );
        let (_, _, surface) = menu(&p, "window-surface");
        assert_eq!(
            names(&surface),
            vec![
                "Theme",
                "Flat",
                "Soft",
                "Raised",
                "Strong",
                "Accent tint",
                CUSTOM_ITEM
            ]
        );
        let (_, _, side) = menu(&p, "window-secondary");
        assert_eq!(
            names(&side),
            vec![
                "Theme",
                "Same as background",
                "Deeper",
                "Lighter",
                "Accent tint",
                CUSTOM_ITEM
            ]
        );
    }

    /// Rule 1754: picking a named colour stores the colour it paints, and the menu reads the name back.
    #[test]
    fn picking_a_named_colour_stores_and_paints_it() {
        let (prefs, look) = fresh();
        assert!(choose(&prefs, &look, "window-accent", "blue").is_empty());
        assert_eq!(ACCENT.get(&prefs).as_deref(), Some("#4a9ff5"));
        let p = page(&prefs, &look);
        let (pick, value, _) = menu(&p, "window-accent");
        assert_eq!((pick.as_str(), value.as_str()), ("blue", "#4a9ff5"));
        assert!(row(&p, "window-accent").reset);
        assert!(save_dirty(&prefs, &look));

        // A tint follows the theme's lightness: dark on Flare.
        choose(&prefs, &look, "window-background", "navy");
        let navy = BACKGROUND.get(&prefs).expect("navy is stored");
        assert!(
            !flare_theme::named_colours::is_light(&navy),
            "navy on Flare: {navy}"
        );
        assert_eq!(menu(&page(&prefs, &look), "window-background").0, "navy");

        // Surface and Secondary are measured on the Background in force.
        choose(&prefs, &look, "window-surface", "raised");
        let raised = SURFACE.get(&prefs).expect("raised is stored");
        assert_eq!(raised, flare_theme::ansi::mix_hex(&navy, "#dedacf", 0.10));
        assert_eq!(menu(&page(&prefs, &look), "window-surface").0, "raised");
        choose(&prefs, &look, "window-secondary", "same");
        assert_eq!(SECONDARY.get(&prefs), Some(navy.clone()));
        assert_eq!(menu(&page(&prefs, &look), "window-secondary").0, "same");
    }

    /// Rule 1755: Theme in a colour menu clears the row's pick, the way Reset did.
    #[test]
    fn theme_clears_the_pick() {
        let (prefs, look) = fresh();
        choose(&prefs, &look, "window-accent", "teal");
        assert!(ACCENT.get(&prefs).is_some());
        choose(&prefs, &look, "window-accent", "theme");
        assert_eq!(ACCENT.get(&prefs), None);
        let p = page(&prefs, &look);
        assert_eq!(menu(&p, "window-accent").0, "theme");
        assert!(!row(&p, "window-accent").reset);
        assert!(!save_dirty(&prefs, &look));
    }

    /// Rule 1755: a named colour equal to the theme's own reads as Theme and is no change to save.
    #[test]
    fn ember_on_flare_reads_theme_and_does_not_light_save() {
        let (prefs, look) = fresh();
        choose(&prefs, &look, "window-accent", "ember");
        let p = page(&prefs, &look);
        assert_eq!(menu(&p, "window-accent").0, "theme");
        assert!(!row(&p, "window-accent").reset);
        assert!(!save_dirty(&prefs, &look));
    }

    /// Rule 1756: Custom stores nothing and asks the host for the full picker on that row.
    #[test]
    fn custom_opens_the_picker() {
        let (prefs, look) = fresh();
        let fx = choose(&prefs, &look, "window-surface", "custom");
        assert_eq!(
            fx,
            vec![Effect::OpenColourPicker {
                row: "window-surface".to_string()
            }]
        );
        assert_eq!(SURFACE.get(&prefs), None);
        // A colour no name paints reads as Custom, and the Custom dot shows it.
        SURFACE.set(&prefs, Some("#5a1f6b"));
        let (pick, _, opts) = menu(&page(&prefs, &look), "window-surface");
        assert_eq!(pick, "custom");
        assert_eq!(opts.last().map(|o| o.swatch.as_str()), Some("#5a1f6b"));
    }

    /// Rule 1752: Edit all colours opens the full editor on the theme in force.
    #[test]
    fn edit_all_colours_opens_the_editor_on_the_theme_in_force() {
        let (prefs, look) = fresh();
        let r = row(&page(&prefs, &look), "theme-edit").clone();
        assert_eq!(r.label, "Edit all colours");
        assert_eq!(r.buttons.len(), 1);
        assert_eq!(r.buttons[0].id, EDIT_BUTTON);
        assert_eq!(r.buttons[0].label, "Edit");
        assert!(
            r.buttons[0].tip.is_empty(),
            "a labelled button has no tooltip"
        );
        assert!(look.draft().is_none());
        let diag = crate::verb::FakeDiag::new("C:/diag", false);
        let pending = std::cell::RefCell::new(None);
        let ctx = crate::actions::Ctx {
            prefs: &prefs,
            look: &look,
            diag: &diag,
            pending_pick: &pending,
        };
        crate::actions::apply(
            &ctx,
            crate::actions::Event::Button {
                row: "theme-edit".to_string(),
                button: EDIT_BUTTON.to_string(),
            },
        );
        let draft = look.draft().expect("the editor is open");
        assert_eq!(draft.bg.get(..7), Some("#171717"));
    }

    /// Rule 1757: a named Secondary or Surface follows a new Background or Accent, so Raised stays raised and the
    /// menu keeps its name. A Custom pick stays as typed.
    #[test]
    fn named_secondary_and_surface_follow_a_new_background_and_accent() {
        let (prefs, look) = fresh();
        choose(&prefs, &look, "window-surface", "raised");
        choose(&prefs, &look, "window-secondary", "accent-tint");
        choose(&prefs, &look, "window-background", "navy");
        let navy = BACKGROUND.get(&prefs).expect("navy is stored");
        assert_eq!(
            SURFACE.get(&prefs),
            Some(flare_theme::ansi::mix_hex(&navy, "#dedacf", 0.10))
        );
        let p = page(&prefs, &look);
        assert_eq!(menu(&p, "window-surface").0, "raised");
        assert_eq!(menu(&p, "window-secondary").0, "accent-tint");
        // The picker's path (a typed or dragged code) moves the ground too.
        crate::actions::apply(
            &crate::actions::Ctx {
                prefs: &prefs,
                look: &look,
                diag: &crate::verb::FakeDiag::new("C:/diag", false),
                pending_pick: &std::cell::RefCell::new(None),
            },
            crate::actions::Event::ColourCommit {
                row: "window-accent".to_string(),
                stored: "#4a9ff5".to_string(),
            },
        );
        assert_eq!(
            SECONDARY.get(&prefs),
            Some(flare_theme::ansi::mix_hex(&navy, "#4a9ff5", 0.12))
        );
        let p = page(&prefs, &look);
        assert_eq!(menu(&p, "window-secondary").0, "accent-tint");
        assert_eq!(menu(&p, "window-surface").0, "raised");
        // A Custom pick is the user's own colour: it stays.
        SURFACE.set(&prefs, Some("#5a1f6b"));
        choose(&prefs, &look, "window-background", "moss");
        assert_eq!(SURFACE.get(&prefs).as_deref(), Some("#5a1f6b"));
        // Back to the theme's Background: Raised is measured on it again.
        choose(&prefs, &look, "window-surface", "raised");
        choose(&prefs, &look, "window-background", "theme");
        assert_eq!(BACKGROUND.get(&prefs), None);
        assert_eq!(menu(&page(&prefs, &look), "window-surface").0, "raised");
    }

    /// Rule 1757: a theme id no preset knows, or Custom with none saved, paints Flare, and the menu says so.
    #[test]
    fn the_theme_menu_never_shows_a_blank_pick() {
        for id in ["no-such-theme", "custom", "style", ""] {
            let (prefs, look) = fresh();
            prefs.set("flare.term.theme", id);
            let (value, opts) = theme_menu(&page(&prefs, &look));
            assert_eq!(value, "pt-default", "{id:?} shows Flare");
            assert_eq!(opts.len(), 8, "{id:?} adds no item");
        }
    }

    /// Rule 1753: every saved theme, kept, hidden or retired, loads its own colours and the menu shows it picked.
    #[test]
    fn every_saved_theme_loads_and_the_menu_shows_it() {
        use flare_theme::preset::{find_preset, presets};
        use flare_theme::presets_data::RETIRED;
        let saved = presets()
            .iter()
            .map(|p| (p.id, p.id))
            .chain(RETIRED.iter().map(|(old, new)| (*old, *new)));
        for (stored, lands) in saved {
            let (prefs, look) = fresh();
            prefs.set("flare.term.theme", stored);
            let want = find_preset(lands).expect("a preset");
            assert_eq!(theme_colours(&look, &prefs).background, want.bg, "{stored}");
            let (value, opts) = theme_menu(&page(&prefs, &look));
            assert_eq!(value, lands, "{stored}");
            assert!(
                opts.iter().any(|o| o.id == lands && o.name == want.name),
                "{stored}: the menu lists {lands}"
            );
        }
    }

    /// Rule 1751: picking a theme over unsaved mark colours asks first, as the wall did. Rule 1775: unsaved window
    /// colour picks ask nothing, and the menu still reads them by name on the new theme.
    #[test]
    fn the_theme_menu_asks_only_over_unsaved_mark_colours() {
        let (prefs, look) = fresh();
        choose(&prefs, &look, "window-accent", "plum");
        assert!(choose(&prefs, &look, "term-theme", "paper").is_empty());
        assert_eq!(look.theme_id(), "paper");
        let own = theme_colours(&look, &prefs);
        let ground = named_ground(&look, &prefs, &own);
        let picked = crate::window_colours::ACCENT.get(&prefs);
        assert_eq!(
            colour_pick("window-accent", picked.as_deref(), &own.accent, &ground),
            "plum"
        );
        look.set_agent_colour(crate::look::AgentColourState::Working, "#123456");
        let fx = choose(&prefs, &look, "term-theme", "pt-default");
        assert_eq!(
            fx,
            vec![Effect::AskThemeSwitch {
                to: "pt-default".to_string()
            }]
        );
        assert_eq!(look.theme_id(), "paper");
    }
}
