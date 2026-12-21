//! SettingsCtl: pages into the window, events into the stores (M7 Task 41).
//!
//! Everything with a rule lives in `flare_settings` (page models, layout, the find machine, the
//! actions); this file only moves data. A page is built from the stores, laid out in device-pixel
//! snapped logical px, mapped to the Slint structs and written into `SettingsBridge`; every bridge
//! callback becomes an `actions::Event` (or a find / overlay step) and the `Effect`s that
//! come back are carried out here. The colour picker and the eyedropper are Task 42's: the places
//! it hooks in are marked `// picker:`.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use flare_settings::actions::{self, AskAnswer, Ctx, Effect, Event, SaveFrom};
use flare_settings::app_icon::ShellRestart;
use flare_settings::colour_format::{COLOUR_FORMAT_KEY, colour_format};
use flare_settings::custom_theme::CUSTOM_KEY;
use flare_settings::find::{IndexEnv, page_names, settings_index};
use flare_settings::find_state::{
    FLASH_MS, FieldOut, FindState, FlashStep, FlashWatch, Key, ListOut, POLL_MS, centre_scroll,
    flash_alpha, rail_key,
};
use flare_settings::help_prefs::HELP_KEYS;
use flare_settings::icons::icon_path;
use flare_settings::kv::{PrefStore, Subscription};
use flare_settings::layout::{
    self, BlockKind as LayoutBlock, PageLayout, SectionLayout, about_y, layout_page,
    layout_results, place_menu_at, rail_layout, rail_width, scroll_target,
};
use flare_settings::look::LookStore;
use flare_settings::page::dictation::{GpuRow, ModelRow, ModelState, Vendor};
use flare_settings::page::{
    BlockModel, Control, DiagInfo, DictationPage, PageEnv, PageModel, RowModel, SectionModel,
    ThemeColours, build_page,
};
use flare_settings::pages::{DEFAULT_PAGE, PAGES};
use flare_settings::picker::{CodeField, Rect};
use flare_settings::rows::all_rows;
use flare_settings::verb::{DiagControlApi, ExplorerVerb, VerbState};
use flare_settings::window_colours::{CUSTOM_COLOURS_KEY, EDGES_KEY};
use flare_tabs::keymap::KeyOs;
use flare_theme::ansi::ANSI_KEYS;
use flare_theme::colour::{ColourFormat, Rgba, parse_colour};
use flare_theme::look::card_ansi;
use flare_theme::resolve::resolve_custom_theme;
use flare_win::eyedrop::PickResult;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::appctl::{Post, UiMsg};
use crate::picker_ctl::{PickerCtl, PickerCtx, RowColour};
use crate::{
    AppWindow, BlockKind as SlintBlock, EditorWell, KeySheetRow, RailItem, SetButton, SetHit,
    SetKind, SetOption, SetRow, SetSection, SettingsBridge, WallCard,
};

/// How long the Mark button says Marked.
const MARKED_MS: u64 = 1200;
/// The Select menu is never taller than this.
/// 352 holds the Accent menu whole: Theme, ten names and Custom (theme menus, rule 1754).
const MENU_MAX_H: f64 = 352.0;
/// One option of the Select menu, and the menu's own padding top and bottom.
const OPTION_H: f64 = 28.0;
const MENU_PAD: f64 = 8.0;
/// The add menu's choices (rule 1537).
const ADD_CLAUDE: &str = "add:claude";
const ADD_CODEX: &str = "add:codex";

/// The slint badge's height when the view has not said otherwise.
const BADGE_H: f64 = 112.0;
/// The size used when the window has not been laid out yet.
const FALLBACK_FRAME: (f64, f64) = (1000.0, 604.0);

/// What a worker or a store subscription says to the controller (carried by `UiMsg::Settings`).
#[derive(Debug)]
pub enum SettingsMsg {
    /// The shells detection found.
    ShellList(Vec<(String, String)>),
    /// The Explorer verb's state, asked or set.
    Verb(VerbState),
    /// The folder the picker returned.
    Picked(Option<PathBuf>),
    /// The screen pick's answer (Task 42).
    #[allow(dead_code)]
    Dropper(PickResult),
    /// A setting changed: rebuild once.
    Changed,
    /// The mods Flare knows changed (a scan, a switch): the Mods page draws them again.
    Mods,
    /// A worker of the Machines page answered (remote sessions PR 7).
    Machines(crate::machines_page::MachinesMsg),
    /// The shell restart of the App icon row finished (rule 1263): Ok, or a short reason.
    ShellRestarted(Result<(), String>),
}

/// The Mods page's door to the mods (Surfaces stage 8). The window's controller of mods implements it; a run with
/// no mods leaves it unset and the page is empty.
pub trait ModsPort {
    /// What the page shows now.
    fn info(&self) -> flare_settings::page::mods::ModsInfo;
    /// The page opened: look at the folder again (on a worker).
    fn page_shown(&self);
    /// The person turned a mod on or off. `shown` is what the details sheet listed: permission words, author and
    /// homepage (what turning it on approves); empty for a switch off, or a mod that asks for nothing.
    fn set_enabled(&self, id: &str, on: bool, shown: flare_mods::hub::Shown);
    /// The person asked for the mod's panel (its details sheet's "Open" button).
    /// The plugins folder, the one folder for every plugin (the scan worker makes it, at start and when the page
    /// opens).
    fn dir(&self) -> PathBuf;
    /// The person asked to install a plugin from a `.zip` file (a file picker opens).
    fn install_file(&self);
    /// The person asked to install a plugin from the address typed in the field.
    fn install_url(&self, url: &str);
    /// The person asked to update the plugin (from where it came, or a file).
    fn update(&self, id: &str);
    /// The person asked to remove the plugin.
    fn remove(&self, id: &str);
    /// What the plugin's details sheet shows now; None when it is gone.
    fn sheet(&self, id: &str) -> Option<crate::plugin_look::Sheet>;
    /// The person set a permission of the plugin on its details sheet: `key` a permission's name, `value` `on`, `off`
    /// or a level's id.
    fn set_choice(&self, id: &str, key: &str, value: &str);
}

/// The picker answers on a worker, so its callback is `Send`.
pub type PickAnswer = Arc<dyn Fn(Option<PathBuf>) + Send + Sync>;
pub type PickFolder = Rc<dyn Fn(Option<PathBuf>, PickAnswer)>;

pub struct SettingsDeps {
    pub prefs: PrefStore,
    pub look: LookStore,
    pub diag: Rc<dyn DiagControlApi>,
    pub verb: Arc<dyn ExplorerVerb>,
    /// The App icon row's Restart Explorer button (rule 1263; none on a Mac, rule 1264). Tests and --e2e give a
    /// fake, so nothing outside the test restarts.
    pub shell_restart: Arc<dyn ShellRestart>,
    pub dictation: Rc<dyn DictationPage>,
    pub pick_folder: PickFolder,
    pub open_path: Rc<dyn Fn(&Path)>,
    /// Read by the Command help panel (Task 43).
    #[allow(dead_code)]
    pub clipboard: Rc<dyn Fn(&str)>,
    pub shell_list: Arc<dyn Fn() -> Vec<(String, String)> + Send + Sync>,
    pub face_of: Rc<dyn Fn(&str) -> String>,
    pub theme_colours: Rc<dyn Fn() -> ThemeColours>,
    pub agent_colours: Rc<dyn Fn() -> [String; 3]>,
    pub post: Post,
    pub version: String,
    pub copyright: String,
    /// Under --e2e the glue wires stand-in ports (Task 44 reads this).
    #[allow(dead_code)]
    pub e2e: bool,
    pub clock: Rc<dyn Fn() -> u64>,
    pub still: Rc<dyn Fn() -> bool>,
}

/// What the last build produced: the model, its layout and the frame it was laid out in.
struct Built {
    model: PageModel,
    layout: PageLayout,
    scale: f64,
}

/// The flash in flight: the row (or the section, when the row never came) and its start.
struct FlashRun {
    row: Option<String>,
    section: Option<String>,
    start_ms: u64,
}

pub struct SettingsCtl {
    weak: slint::Weak<AppWindow>,
    me: Weak<RefCell<SettingsCtl>>,
    deps: SettingsDeps,
    find: FindState,
    /// What the find index was built for; a change (the indicator) rebuilds it.
    index_env: IndexEnv,
    page: &'static str,
    shells: Option<Vec<(String, String)>>,
    verb_state: VerbState,
    flash: Option<FlashRun>,
    watch: Option<FlashWatch>,
    marked_until: Option<u64>,
    /// The diagnostics flag as `diag.json` held it when Settings last showed (or the switch last
    /// wrote it). A rebuild runs per slider step, so it never reads the file.
    diag_verbose: Cell<Option<bool>>,
    /// What each mod's card listed when the Mods page was last drawn (a switch approves exactly this).

    /// The address typed in the Plugins page's install field (kept while the field is edited, never saved).
    plugin_url: String,
    /// The plugin whose details sheet is open, and what it lists now (what its "Turn on" approves).
    sheet: Option<String>,
    sheet_shown: Option<flare_mods::hub::Shown>,
    /// The Flare hotkeys sheet is open (rule 1262).
    keys_open: bool,
    pending_pick: RefCell<Option<String>>,
    /// The colour popover, the typed codes of the colour rows and the dropper.
    picker: PickerCtl,
    picker_timer: slint::Timer,
    /// Typed codes of the theme editor's wells, by key.
    well_drafts: HashMap<String, CodeField>,
    built: Option<Built>,
    frame: Option<(f64, f64)>,
    visible: bool,
    stale: bool,
    ask_open: bool,
    select_row: String,
    /// Where the open Select menu's trigger sits: a colour menu's Custom opens the picker there (rule 1756).
    select_anchor: [f64; 4],
    /// The open row action menu (Settings > Machines' ⋯ menu, rule 1281): its row and each menu row's choice.
    row_menu: Option<(String, Vec<&'static str>)>,
    home: String,
    dirty: Arc<AtomicBool>,
    _subs: Vec<Subscription>,
    flash_timer: slint::Timer,
    poll_timer: slint::Timer,
    mark_timer: slint::Timer,
    verb_q: VerbQueue,
    /// How many full rebuilds ran (the tests count them).
    pub rebuilds: u32,
    /// The Mods page's door to the mods (Surfaces stage 8); none until the window hands it over.
    mods: Option<Rc<dyn ModsPort>>,
    /// The Machines page (remote sessions PR 7); none until the window hands it over.
    machines: Option<crate::machines_page::MachinesPage>,
    /// The CPU temperature helper (rule 1485), shared with the window; none until the window hands it over.
    temp: Option<Rc<RefCell<crate::temp_helper::TempHelper>>>,
    /// Settings > Accounts (rules 1533 to 1541): shared with the quick view, which switches the account in use.
    accounts: Option<crate::accounts_page::Hub>,
    /// The App icon row's shell restart (rule 1263): one runs on a worker now (the button is off).
    restarting: bool,
    /// The settings notice's one plain line while it is open (rule 1263: a failed shell restart). A row's subtext
    /// never changes to report state, so a failure is told here.
    notice: Option<String>,
}

// ---- the pure mappers ------------------------------------------------------------------------------

/// The Recent folders shown row (rule 1470): its field's typed text comes through `row-text`.
const RECENT_SHOWN_ROW: &str = "recent-shown";

/// The Slint control kind of a model control.
pub fn control_kind(c: &Control) -> SetKind {
    match c {
        Control::None => SetKind::None,
        Control::Pill(_) => SetKind::Pill,
        Control::Switch { .. } => SetKind::Switch,
        Control::Segmented { .. } => SetKind::Segmented,
        Control::Select { .. } => SetKind::Select,
        Control::Slider { .. } => SetKind::Slider,
        Control::Stepper { .. } => SetKind::Stepper,
        Control::Colour { .. } => SetKind::Colour,
        Control::Save { .. } => SetKind::Save,
        Control::Key { .. } => SetKind::Key,
        Control::Mic { .. } => SetKind::Mic,
        Control::Text { .. } => SetKind::Text,
        Control::Icons { .. } => SetKind::Icons,
        Control::ColourMenu { .. } => SetKind::ColourMenu,
    }
}

/// What a row needs besides its model to be drawn.
pub struct RowCtx<'a> {
    pub format: ColourFormat,
    pub drafts: &'a HashMap<String, CodeField>,
    /// The device-pixel hairline in logical px (the view adds it below the panel's border).
    pub hair: f64,
    /// The row that is flashing, the section that is flashing instead, and the flash's strength.
    pub flash_row: Option<&'a str>,
    pub flash_section: Option<&'a str>,
    pub flash: f64,
}

fn colour_of(s: &str) -> slint::Color {
    match parse_colour(s) {
        Some(c) => rgba_colour(&c),
        None => slint::Color::from_argb_u8(0, 0, 0, 0),
    }
}

fn rgba_colour(c: &Rgba) -> slint::Color {
    let b = |v: f64| v.round().clamp(0.0, 255.0) as u8;
    slint::Color::from_argb_u8(b(c.a * 255.0), b(c.r), b(c.g), b(c.b))
}

/// The option `dir` (-1 or 1) from `value` in `opts` (rule 1804): `None` past either end or when `value` is not
/// there. `skip_custom` steps over the Custom item of a window colour menu.
fn step_option(
    opts: &[flare_settings::page::Opt],
    value: &str,
    dir: i32,
    skip_custom: bool,
) -> Option<String> {
    let usable: Vec<&flare_settings::page::Opt> = opts
        .iter()
        .filter(|o| !(skip_custom && o.id == "custom"))
        .collect();
    let at = usable.iter().position(|o| o.id == value)?;
    let next = if dir < 0 { at.checked_sub(1)? } else { at + 1 };
    usable.get(next).map(|o| o.id.clone())
}

fn options_of(opts: &[flare_settings::page::Opt]) -> ModelRc<SetOption> {
    ModelRc::new(VecModel::from(
        opts.iter()
            .map(|o| {
                // Theme menus (rule 1750): the dot before the name.
                let dot = match (o.swatch.as_str(), o.swatch_b.is_empty()) {
                    ("", _) => 0,
                    ("rainbow", _) => 3,
                    (_, true) => 1,
                    (_, false) => 2,
                };
                SetOption {
                    id: o.id.as_str().into(),
                    name: o.name.as_str().into(),
                    face: o.face.as_str().into(),
                    vendor: o.vendor.as_str().into(),
                    dot,
                    swatch: if dot == 3 {
                        no_colour()
                    } else {
                        colour_of(&o.swatch)
                    },
                    swatch_b: colour_of(&o.swatch_b),
                    short: o.short.as_str().into(),
                }
            })
            .collect::<Vec<_>>(),
    ))
}

fn no_colour() -> slint::Color {
    slint::Color::from_argb_u8(0, 0, 0, 0)
}

/// The Flare hotkeys sheet's lines for a search (rule 1262): each group's name over the rows of it the search keeps,
/// every other row of a group striped from its first; a group with none kept is left out.
pub fn keys_sheet_rows(os: KeyOs, query: &str) -> ModelRc<KeySheetRow> {
    use flare_tabs::hotkeys::{filter_rows, hotkey_rows};
    let mut out = Vec::new();
    let mut group = "";
    let mut n = 0;
    for r in filter_rows(&hotkey_rows(os), query) {
        if r.group != group {
            group = r.group;
            n = 0;
            out.push(KeySheetRow {
                heading: true,
                text: group.into(),
                keys: SharedString::new(),
                stripe: false,
            });
        }
        out.push(KeySheetRow {
            heading: false,
            text: r.action.into(),
            keys: r.keys.as_str().into(),
            stripe: n % 2 == 0,
        });
        n += 1;
    }
    ModelRc::new(VecModel::from(out))
}

/// Draws the hotkeys sheet's lines for a search, and the list's height: 29 px a group name, 32 a row, 6 under the last.
fn show_keys(b: &SettingsBridge<'_>, query: &str) {
    use slint::Model;
    let rows = keys_sheet_rows(KeyOs::HOST, query);
    let h: f32 = rows
        .iter()
        .map(|r| if r.heading { 29.0 } else { 32.0 })
        .sum();
    b.set_keys_list_h(if h > 0.0 { h + 6.0 } else { 0.0 });
    b.set_keys_rows(rows);
}

/// A row's buttons drawn before its control (`lead`) or after it.
fn row_buttons(buttons: &[flare_settings::page::Button], lead: bool) -> ModelRc<SetButton> {
    ModelRc::new(VecModel::from(
        buttons
            .iter()
            .filter(|b| b.lead == lead)
            .map(|b| SetButton {
                id: b.id.into(),
                label: b.label.as_str().into(),
                label_alt: b.alt.clone().unwrap_or_default().into(),
                off: b.off,
                alt: b.alt.is_some(),
                icon: flare_settings::icons::button_icon_path(b.icon)
                    .unwrap_or("")
                    .into(),
                tip: b.tip.as_str().into(),
                warn: b.warn,
            })
            .collect::<Vec<_>>(),
    ))
}

/// One row (`y` inside the panel, below its border) as the view draws it.
pub fn to_slint_row(r: &RowModel, y: f64, h: f64, ctx: &RowCtx<'_>) -> SetRow {
    let mut out = SetRow {
        id: r.id.into(),
        icon: icon_path(r.icon).unwrap_or("").into(),
        label: r.label.as_str().into(),
        sub: r.sub.as_str().into(),
        sub_tip: r.sub.as_str().into(),
        row_tip: r.row_tip.as_str().into(),
        warn: r.warn,
        off: r.off,
        tap: r.tap,
        block: SlintBlock::Row,
        kind: control_kind(&r.control),
        reset: r.reset,
        colour: no_colour(),
        y: y as f32,
        h: h as f32,
        flash: if ctx.flash_row == Some(r.id) {
            ctx.flash as f32
        } else {
            0.0
        },
        buttons: row_buttons(&r.buttons, false),
        lead_buttons: row_buttons(&r.buttons, true),
        ..Default::default()
    };
    if let Some(l) = &r.logo {
        out.logo = l.path.as_str().into();
        out.logo_fill = crate::plugin_look::brand_colours(&l.color).0;
    }
    match &r.control {
        Control::None => {}
        Control::Pill(text) => out.value = text.as_str().into(),
        Control::Switch { on } => out.on = *on,
        Control::Segmented { value, options } | Control::Select { value, options } => {
            out.value = value.as_str().into();
            out.options = options_of(options);
        }
        // The app icon picker (rule 1230): each tile's picture. The row's right holds the Restart Explorer button, not
        // the picked icon's name (rule 1263), so `badge` stays empty.
        Control::Icons { value, options } => {
            out.value = value.as_str().into();
            out.options = options_of(options);
            out.art = ModelRc::new(VecModel::from(
                options
                    .iter()
                    .map(|o| crate::app_icon::tile_image(&o.id))
                    .collect::<Vec<_>>(),
            ));
        }
        Control::Slider {
            value,
            max,
            text,
            disabled,
        } => {
            out.num = *value as i32;
            out.num_max = *max as i32;
            out.num_text = text.as_str().into();
            out.off = out.off || *disabled;
        }
        Control::Stepper { value, min, max } => {
            out.num = i32::try_from(*value).unwrap_or(i32::MAX);
            out.num_min = i32::try_from(*min).unwrap_or(0);
            out.num_max = i32::try_from(*max).unwrap_or(i32::MAX);
        }
        // A window colour menu (rule 1750): the pick is the menu's value, the colour in force its dot.
        Control::ColourMenu {
            pick,
            value,
            options,
            range,
        } => {
            out.value = pick.as_str().into();
            out.options = options_of(options);
            out.colour = colour_of(value);
            // While Custom is picked the row also shows the code field, so a code can still be typed (rule 1756).
            let code = match ctx.drafts.get(r.id) {
                Some(f) => f.shown(value, range, ctx.format),
                None => CodeField::default().shown(value, range, ctx.format),
            };
            out.code = code.into();
            out.code_wide = ctx.format != ColourFormat::Hex;
            // The menu's Theme item is the row's reset: no Reset link beside it.
            out.reset = false;
        }
        Control::Colour { value, range, .. } => {
            out.colour = colour_of(value);
            let code = match ctx.drafts.get(r.id) {
                Some(f) => f.shown(value, range, ctx.format),
                None => CodeField::default().shown(value, range, ctx.format),
            };
            out.code = code.into();
            out.code_wide = ctx.format != ColourFormat::Hex;
        }
        Control::Save { dirty, title } => {
            out.save_dirty = *dirty;
            out.save_title = title.as_str().into();
        }
        Control::Text { value, placeholder } => {
            out.value = value.as_str().into();
            out.placeholder = placeholder.as_str().into();
        }
        Control::Key { text, capturing } => {
            out.value = text.as_str().into();
            out.capturing = *capturing;
            // PT HotkeyField: Reset only while the key is not the default and none is awaited.
            out.reset = r.reset
                || (!*capturing
                    && *text
                        != flare_dictation::hotkey::format_hotkey_here(
                            &flare_dictation::hotkey::default_hotkey(),
                        ));
        }
        Control::Mic {
            value,
            options,
            testing,
            problem,
            ..
        } => {
            out.value = value.as_str().into();
            out.options = options_of(options);
            out.testing = *testing;
            // The microphone says its problem in the row's own subtext (PT MicField `onProblem`).
            if let Some(p) = problem {
                out.sub = p.as_str().into();
                out.sub_tip = p.as_str().into();
            }
        }
    }
    // The language picker of a model that picks its own language: disabled, with the globe that says why.
    out.limited = r.id == "dictation-language"
        && !r.row_tip.is_empty()
        && matches!(r.control, Control::Select { .. });
    out
}

/// A model row's or the pack's buttons as the view draws them. A download that failed offers Retry in place of
/// Download or Enable (PT ModelRow); the failure itself is already the row's note.
fn model_buttons(buttons: &[flare_settings::page::Button], failed: bool) -> ModelRc<SetButton> {
    ModelRc::new(VecModel::from(
        buttons
            .iter()
            .map(|b| SetButton {
                id: b.id.into(),
                label: if failed && matches!(b.id, "download" | "enable") {
                    "Retry".into()
                } else {
                    b.label.as_str().into()
                },
                // Never the tooltip: SetRowButton sizes itself by the wider of label and label_alt, and the
                // tip (GPU_OFF_TITLE) is a sentence. It reaches the view through `button_title`.
                label_alt: SharedString::new(),
                off: b.off,
                alt: false,
                ..Default::default()
            })
            .collect::<Vec<_>>(),
    ))
}

fn model_state(s: &ModelState) -> (&'static str, i32) {
    match s {
        ModelState::Absent => ("absent", 0),
        ModelState::Downloading { pct } => ("downloading", i32::try_from(*pct).unwrap_or(0)),
        ModelState::Installed => ("installed", 0),
        ModelState::Active => ("active", 0),
    }
}

/// One speech model of the Speech models card.
pub fn to_slint_model(m: &ModelRow, y: f64, h: f64) -> SetRow {
    let (state, pct) = model_state(&m.state);
    SetRow {
        id: m.id.into(),
        label: m.name.into(),
        sub: m.sub.as_str().into(),
        warn: m.warn,
        off: false,
        block: SlintBlock::Model,
        kind: SetKind::None,
        colour: no_colour(),
        y: y as f32,
        h: h as f32,
        vendor: match m.vendor {
            Vendor::Openai => "openai",
            Vendor::Nvidia => "nvidia",
        }
        .into(),
        size_text: m.size_text.as_str().into(),
        recommended: m.recommended,
        badge: m.badge.unwrap_or_default().into(),
        state: state.into(),
        num: pct,
        button_title: m.uninstall_title.as_str().into(),
        buttons: model_buttons(&m.buttons, m.failure.is_some()),
        ..Default::default()
    }
}

/// The NVIDIA GPU pack's row.
pub fn to_slint_gpu(g: &GpuRow, y: f64, h: f64) -> SetRow {
    let (state, pct) = model_state(&g.state);
    let pack = flare_dictation::catalog::GPU_PACK;
    SetRow {
        id: pack.id.into(),
        label: pack.name.into(),
        // A failure, or the fall-back note, replaces the note (PT: `failed || note`).
        sub: g
            .failure
            .clone()
            .unwrap_or_else(|| pack.note.to_string())
            .into(),
        off: false,
        block: SlintBlock::Model,
        kind: SetKind::None,
        colour: no_colour(),
        y: y as f32,
        h: h as f32,
        vendor: "nvidia".into(),
        size_text: flare_dictation::catalog::size_text(pack.bytes).into(),
        badge: g.badge.unwrap_or_default().into(),
        state: state.into(),
        num: pct,
        button_title: g.title.as_str().into(),
        buttons: model_buttons(&g.buttons, g.failure.is_some()),
        ..Default::default()
    }
}

/// One section with its blocks placed by `l`.
pub fn to_slint_section(s: &SectionModel, l: &SectionLayout, ctx: &RowCtx<'_>) -> SetSection {
    let rows: Vec<SetRow> = s
        .blocks
        .iter()
        .zip(&l.rows)
        .map(|(b, rl)| {
            let y = rl.y - l.panel_y - ctx.hair;
            let section_flash = if ctx.flash_section == Some(s.id) {
                ctx.flash as f32
            } else {
                0.0
            };
            let mut row = match b {
                // The app icon row's tiles a line, from the layout that set its height (rule 1263).
                BlockModel::Row(r) => SetRow {
                    cols: i32::try_from(rl.cols).unwrap_or(i32::MAX),
                    ..to_slint_row(r, y, rl.h, ctx)
                },
                BlockModel::AboutCard {
                    name,
                    line_one,
                    line_two,
                } => SetRow {
                    label: name.as_str().into(),
                    sub: line_one.as_str().into(),
                    note: line_two.as_str().into(),
                    ..block_row("about", SlintBlock::About, y, rl.h)
                },
                BlockModel::SlintBadge => block_row("slint", SlintBlock::Slint, y, rl.h),
                BlockModel::Model(m) => to_slint_model(m, y, rl.h),
                BlockModel::Gpu(g) => to_slint_gpu(g, y, rl.h),
                BlockModel::Note(text) => SetRow {
                    note: text.as_str().into(),
                    ..block_row("note", SlintBlock::Note, y, rl.h)
                },
                BlockModel::MachineHead => {
                    block_row("machine-head", SlintBlock::MachineHead, y, rl.h)
                }
                BlockModel::Machine(m) => to_slint_machine(m, y, rl.h),
                BlockModel::Tick(t) => SetRow {
                    label: t.label.as_str().into(),
                    note: t.head.as_str().into(),
                    on: t.on,
                    off: t.off,
                    value: t.sample.as_str().into(),
                    num: t.tone,
                    ..block_row(t.id, SlintBlock::Tick, y, rl.h)
                },
                BlockModel::AccountHead => {
                    block_row("account-head", SlintBlock::AccountHead, y, rl.h)
                }
                BlockModel::Account(a) => to_slint_account(a, y, rl.h),
            };
            if section_flash > 0.0 {
                row.flash = section_flash;
            }
            row
        })
        .collect();
    let action = s.action.as_ref();
    SetSection {
        id: s.id.into(),
        title: s.title.as_str().into(),
        tag: s.tag.clone().unwrap_or_default().into(),
        action_save: action.is_some(),
        action_dirty: action.is_some_and(|a| a.dirty),
        action_title: action.map(|a| a.title.clone()).unwrap_or_default().into(),
        title_y: l.title_y as f32,
        panel_y: l.panel_y as f32,
        panel_h: l.panel_h as f32,
        rows: ModelRc::new(VecModel::from(rows)),
    }
}

/// The logo word a machine's system draws by (`mac`, `pc`, `linux`, "" for none known).
fn os_word(os: Option<flare_settings::page::machines::MachineOs>) -> &'static str {
    os.map(flare_settings::page::machines::MachineOs::word)
        .unwrap_or("")
}

/// The logo word of a drop-down row with no logo in a drop-down where another row has one (rule 1278): the row keeps
/// the logo's space empty, so every name starts at the same place (`select.slint`).
pub const LOGO_SPACE: &str = "blank";

/// One linked machine's table row (remote sessions PR 7): its name, its address (or SSH host), the Flare version it
/// said, its status (the word it draws by in `state`, the words it shows in `badge`) and, in `sub`, the one line of a
/// failed check drawn under the row. The status has no tooltip (owner rule 2026-11-13: a control with words has none).
pub fn to_slint_machine(m: &flare_settings::page::machines::MachineRow, y: f64, h: f64) -> SetRow {
    use flare_settings::page::machines::MACHINE_PREFIX;
    SetRow {
        label: m.name.as_str().into(),
        value: m.address.as_str().into(),
        note: m.version.as_str().into(),
        state: m.status.word().into(),
        badge: m.status.text().into(),
        sub: m.sub_line().into(),
        vendor: os_word(m.os).into(),
        ..block_row(
            &format!("{MACHINE_PREFIX}{}", m.id),
            SlintBlock::Machine,
            y,
            h,
        )
    }
}

/// One account's table row (rules 1533 and 1536): `label` the email (or "New account"), `value` the plan, `note` the
/// AI's name, `vendor` its id (the logo), `state` and `badge` the status, `sub` "Checked N min ago", `button-title`
/// the status's button, `on` in use, `code` the default avatar's letter, `art` the account's own picture, `testing`
/// the inline remove question, `placeholder` and `num-text` its words and its red button's, `sub-tip` the line under
/// the row, `off` no account of the AI left.
pub fn to_slint_account(a: &flare_settings::page::accounts::AccountRow, y: f64, h: f64) -> SetRow {
    // The account's own picture: a 128 px PNG Flare made (rule 1541), kept until a picture changes.
    let art: Vec<slint::Image> = a
        .avatar
        .as_deref()
        .and_then(crate::accounts_page::avatar_image)
        .into_iter()
        .collect();
    SetRow {
        label: a.shown_email().into(),
        value: a.plan.as_str().into(),
        note: ai_name(a.ai).into(),
        vendor: a.ai.into(),
        state: a.status.word().into(),
        badge: a.status.text().into(),
        sub: a.checked.as_str().into(),
        button_title: a.sign_in_button().into(),
        on: a.in_use,
        code: a.initial.as_str().into(),
        art: ModelRc::new(VecModel::from(art)),
        testing: a.confirm,
        placeholder: a.question().into(),
        num_text: a.remove_button().into(),
        sub_tip: a.note().into(),
        off: a.empty,
        ..block_row(&a.row_id(), SlintBlock::Account, y, h)
    }
}

/// An AI's name as the accounts show it.
pub fn ai_name(ai: &str) -> &'static str {
    match ai {
        "claude" => "Claude",
        "codex" => "Codex",
        "agy" => "Antigravity",
        _ => "",
    }
}

/// The Machine drop-down's choices as the Select menu draws them: the SSH hosts in `mono` (the code font), the others
/// in the UI font (machine pairing PR 1, rule 1251); the nearby computers first, each with its system's logo (PR 3), and
/// an SSH host with the logo of the system found for it (rule 1278). Once any row has a logo, the rows with none keep
/// its space ([`LOGO_SPACE`]), so every name lines up.
pub fn machine_choice_opts(
    nearby: &[flare_settings::page::machines::NearbyChoice],
    hosts: &[flare_settings::page::machines::SshHost],
    mono: &str,
) -> Vec<flare_settings::page::Opt> {
    let choices = flare_settings::page::machines::machine_choices(nearby, hosts);
    let any_logo = choices.iter().any(|c| c.os.is_some());
    choices
        .into_iter()
        .map(|c| flare_settings::page::Opt {
            id: c.id,
            name: c.label,
            face: if c.mono {
                mono.to_string()
            } else {
                String::new()
            },
            vendor: match os_word(c.os) {
                "" if any_logo => LOGO_SPACE.to_string(),
                w => w.to_string(),
            },
            ..Default::default()
        })
        .collect()
}

/// The host's code dialog's look (machine pairing PR 3, rule 1257): "<name> wants to connect", the code, and "Enter
/// this code on <name>".
pub fn pair_code_look(p: &crate::pairing::Prompt) -> crate::PairCodeLook {
    let w = crate::pairing::prompt_words(p);
    crate::PairCodeLook {
        title: w.title.as_str().into(),
        code: w.code.as_str().into(),
        line: w.line.as_str().into(),
    }
}

/// The Add a machine dialog's look (machine pairing PR 1, rule 1251): the pick and the choices, the typed address and
/// user, the red line, `busy` while the machine is checked, and whether Add can be pressed.
pub fn machine_add_look(
    form: &flare_settings::page::machines::AddForm,
    opts: &[flare_settings::page::Opt],
) -> crate::MachineAddLook {
    crate::MachineAddLook {
        pick: form.pick.as_str().into(),
        options: options_of(opts),
        typing: form.typing(),
        address: form.address.as_str().into(),
        user: form.user.as_str().into(),
        error: form.error.clone().unwrap_or_default().into(),
        busy: form.busy,
        can_add: form.can_add(),
        code_for: form.code_for.as_str().into(),
        code: form.code.as_str().into(),
    }
}

/// The sharing dialog's look (rules 1254 and 1255): its title, its line (a spinner before it while Flare waits for
/// Remote Login), and its buttons ("" leaves the left one out).
pub fn sharing_ask_look(ask: &crate::sharing::SharingAsk) -> crate::SharingAskLook {
    let w = crate::sharing::ask_words(ask);
    crate::SharingAskLook {
        title: w.title.into(),
        line: w.line.as_str().into(),
        spin: w.spin,
        cancel: w.cancel.into(),
        primary: w.primary.into(),
    }
}

fn block_row(id: &str, block: SlintBlock, y: f64, h: f64) -> SetRow {
    SetRow {
        id: id.into(),
        block,
        kind: SetKind::None,
        colour: no_colour(),
        y: y as f32,
        h: h as f32,
        ..Default::default()
    }
}

/// The page id a rail id names (the `&'static str` of the table).
fn page_static(id: &str) -> &'static str {
    PAGES
        .iter()
        .find(|p| p.id == id)
        .map_or(DEFAULT_PAGE, |p| p.id)
}

fn key_of(word: &str) -> Option<Key> {
    Some(match word {
        "Down" => Key::Down,
        "Up" => Key::Up,
        "Left" => Key::Left,
        "Right" => Key::Right,
        "Home" => Key::Home,
        "End" => Key::End,
        "Enter" => Key::Enter,
        "Space" => Key::Space,
        "Escape" => Key::Escape,
        "Tab" => Key::Tab,
        _ => return None,
    })
}

/// What a well of the theme editor shows for ANSI colour `i` when the draft has not set it: the colour the terminal
/// draws for that slot (`chrome_apply::palette_of` fills it from pt-default, decision D10), never a stand-in grey
/// (rule 1743).
fn unset_ansi(drawn: &flare_theme::resolve::TermTheme, i: usize) -> String {
    let c = crate::chrome_apply::palette_of(drawn).ansi[i];
    format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
}

/// Runs `f` on a named worker; a failure to start is logged and nothing is posted.
fn spawn_worker(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
        log::warn!("could not start {name}: {e}");
    }
}

/// One serial worker for the Explorer verb: every status read and every toggle runs here in the
/// order asked, so the last request wins and the marker follows the registry. The thread starts on
/// first use and ends when the queue is dropped.
#[derive(Default)]
struct VerbQueue {
    tx: std::sync::Mutex<Option<std::sync::mpsc::Sender<VerbJob>>>,
}

type VerbJob = Box<dyn FnOnce() + Send>;

impl VerbQueue {
    fn run(&self, job: impl FnOnce() + Send + 'static) {
        let mut slot = self
            .tx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.is_none() {
            let (tx, rx) = std::sync::mpsc::channel::<VerbJob>();
            let started = std::thread::Builder::new()
                .name("flare-verb".into())
                .spawn(move || {
                    // sync-ok: the verb worker thread
                    while let Ok(job) = rx.recv() {
                        job();
                    }
                });
            match started {
                Ok(_) => *slot = Some(tx),
                Err(e) => {
                    log::warn!("could not start flare-verb: {e}");
                    return;
                }
            }
        }
        if let Some(tx) = slot.as_ref()
            && tx.send(Box::new(job)).is_err()
        {
            *slot = None;
        }
    }
}

/// What the find index offers on this PC now: no GPU row (the GPU card is offered on its page
/// only), the dictation rows when the page is wired, the Mark colours only for the Bar indicator.
fn index_env_of(look: &flare_settings::look::LookStore) -> IndexEnv {
    IndexEnv {
        nvidia: false,
        dictation_wired: crate::dictation_ctl::wired(),
        mark_colours: flare_settings::page::agents::mark_colours_drawn(look.agent_indicator()),
    }
}

/// Binds one callback of `SettingsBridge` to a method of the controller.
macro_rules! on {
    ($app:expr, $rc:expr, $reg:ident, |$c:ident $(, $a:ident : $t:ty)*| $body:expr) => {{
        let weak = Rc::downgrade($rc);
        $app.global::<SettingsBridge>().$reg(move |$($a: $t),*| {
            if let Some(rc) = weak.upgrade()
                && let Ok(mut $c) = rc.try_borrow_mut()
            {
                crate::diag_ctl::timed(stringify!($reg), || {
                    $body;
                });
            }
        });
    }};
}

impl SettingsCtl {
    /// Binds every `SettingsBridge` callback, subscribes to the stores, starts the shell-list
    /// worker, sets the two fonts and builds the first page.
    pub fn new(app: &AppWindow, deps: SettingsDeps) -> Rc<RefCell<SettingsCtl>> {
        let dirty = Arc::new(AtomicBool::new(false));
        let subs = Self::subscribe(&deps, &dirty);
        let index_env = index_env_of(&deps.look);
        let find = FindState::new(settings_index(&index_env), page_names());
        Self::set_fonts(app, &deps);
        let ctl = SettingsCtl {
            weak: app.as_weak(),
            me: Weak::new(),
            find,
            index_env,
            page: DEFAULT_PAGE,
            shells: None,
            verb_state: VerbState::Busy,
            flash: None,
            watch: None,
            marked_until: None,
            diag_verbose: Cell::new(None),

            plugin_url: String::new(),
            sheet: None,
            sheet_shown: None,
            keys_open: false,
            pending_pick: RefCell::new(None),
            picker: PickerCtl::default(),
            picker_timer: slint::Timer::default(),
            well_drafts: HashMap::new(),
            built: None,
            frame: None,
            visible: false,
            stale: true,
            ask_open: false,
            select_row: String::new(),
            select_anchor: [0.0; 4],
            row_menu: None,
            home: crate::app_facts::home().to_string(),
            dirty,
            _subs: subs,
            flash_timer: slint::Timer::default(),
            poll_timer: slint::Timer::default(),
            mark_timer: slint::Timer::default(),
            verb_q: VerbQueue::default(),
            rebuilds: 0,
            mods: None,
            machines: None,
            temp: None,
            accounts: None,
            restarting: false,
            notice: None,
            deps,
        };
        let rc = Rc::new(RefCell::new(ctl));
        rc.borrow_mut().me = Rc::downgrade(&rc);
        Self::bind_callbacks(app, &rc);
        // The Dictation page's own state (a waiting key field, a download, the meter) rebuilds the page or moves
        // the meter without going through a Settings event.
        {
            let weak = Rc::downgrade(&rc);
            let app_weak = app.as_weak();
            let prefs = rc.borrow().deps.prefs.clone();
            crate::dictation_ctl::register_page(
                prefs,
                Rc::new(move || {
                    if let Some(rc) = weak.upgrade()
                        && let Ok(mut c) = rc.try_borrow_mut()
                        && c.page == "dictation"
                    {
                        c.refresh_if_visible();
                    }
                }),
                Rc::new(move |level| {
                    if let Some(app) = app_weak.upgrade() {
                        app.global::<SettingsBridge>().set_dict_level(level);
                    }
                }),
            );
        }
        {
            let c = rc.borrow();
            c.start_shell_list();
            c.ask_verb();
        }
        rc.borrow_mut().rebuild();
        rc
    }

    /// The two fonts of the page: Segoe UI Variable when installed, else Segoe UI.
    #[cfg(windows)]
    fn set_fonts(app: &AppWindow, deps: &SettingsDeps) {
        let pick = |family: &str| {
            if (deps.face_of)(family) == family {
                family.to_string()
            } else {
                "Segoe UI".to_string()
            }
        };
        let g = app.global::<crate::SettingsFixed>();
        g.set_font_text(pick("Segoe UI Variable Text").into());
        g.set_font_display(pick("Segoe UI Variable Display").into());
    }

    /// macOS: the page's two fonts are the bundled Flare Selawik (rule 1232), always there, so the defaults
    /// of `ui/platform_fonts.slint` stay (setting them here would only cut their binding).
    #[cfg(not(windows))]
    fn set_fonts(_app: &AppWindow, _deps: &SettingsDeps) {}

    /// Any change of a key a row, the look or the help panel stores asks for ONE rebuild: the
    /// first change posts a message, later ones find the flag set until the rebuild clears it.
    fn subscribe(deps: &SettingsDeps, dirty: &Arc<AtomicBool>) -> Vec<Subscription> {
        let notify = {
            let dirty = Arc::clone(dirty);
            let post = Arc::clone(&deps.post);
            move || {
                if !dirty.swap(true, Ordering::SeqCst) {
                    post(UiMsg::Settings(SettingsMsg::Changed));
                }
            }
        };
        let mut keys: BTreeSet<&str> = BTreeSet::new();
        for r in all_rows() {
            keys.extend(r.keys.iter().copied());
        }
        keys.extend(HELP_KEYS);
        keys.extend([CUSTOM_KEY, COLOUR_FORMAT_KEY, CUSTOM_COLOURS_KEY, EDGES_KEY]);
        let mut subs: Vec<Subscription> = keys
            .into_iter()
            .map(|k| deps.prefs.on_change(k, notify.clone()))
            .collect();
        // The look keys, the window colours and the editor's draft.
        subs.push(deps.look.on_look_change(notify));
        subs
    }

    fn bind_callbacks(app: &AppWindow, rc: &Rc<RefCell<SettingsCtl>>) {
        on!(app, rc, on_page_chosen, |c, id: SharedString| c
            .page_chosen(&id));
        on!(app, rc, on_find_edited, |c, t: SharedString| c
            .find_edited(&t));
        on!(app, rc, on_find_key, |c, k: SharedString, _s: bool| c
            .find_key(&k));
        on!(app, rc, on_hit_chosen, |c, i: i32| c
            .choose(usize::try_from(i).unwrap_or(usize::MAX)));
        on!(app, rc, on_hit_key, |c, k: SharedString| c.hit_key(&k));
        on!(app, rc, on_rail_key, |c, k: SharedString, i: i32| c
            .rail_key(&k, i));
        on!(app, rc, on_row_switch, |c, id: SharedString, on: bool| c
            .event(Event::Switch {
                row: id.to_string(),
                on
            }));
        on!(
            app,
            rc,
            on_row_choose,
            |c, id: SharedString, opt: SharedString| c.event(Event::Choose {
                row: id.to_string(),
                option: opt.to_string()
            })
        );
        on!(app, rc, on_row_slide, |c, id: SharedString, v: i32| c
            .event(Event::Slide {
                row: id.to_string(),
                value: u32::try_from(v).unwrap_or(0)
            }));
        on!(
            app,
            rc,
            on_row_button,
            |c, id: SharedString, b: SharedString| c.row_button(&id, &b)
        );
        on!(
            app,
            rc,
            on_row_text,
            |c, id: SharedString, t: SharedString| c.row_text(&id, &t)
        );
        on!(app, rc, on_row_reset, |c, id: SharedString| c.event(
            Event::Reset {
                row: id.to_string()
            }
        ));
        on!(
            app,
            rc,
            on_colour_edited,
            |c, id: SharedString, t: SharedString| c.colour_edited(&id, &t)
        );
        on!(app, rc, on_colour_committed, |c, id: SharedString| c
            .colour_committed(&id));
        on!(app, rc, on_colour_escape, |c, id: SharedString| c
            .colour_escape(&id));
        on!(
            app,
            rc,
            on_select_open_request,
            |c, id: SharedString, x: f32, y: f32, w: f32, h: f32| c
                .select_open(&id, [x, y, w, h].map(f64::from))
        );
        on!(app, rc, on_select_chosen, |c, id: SharedString| c
            .select_chosen(&id));
        on!(app, rc, on_select_dismissed, |c| c.close_select());
        on!(app, rc, on_select_step, |c, id: SharedString, d: i32| c
            .select_step(&id, d));
        on!(
            app,
            rc,
            on_row_menu_request,
            |c, id: SharedString, x: f32, y: f32, w: f32, h: f32| c
                .row_menu_open(&id, [x, y, w, h].map(f64::from))
        );
        on!(app, rc, on_row_menu_picked, |c, i: i32| c
            .row_menu_picked(i));
        on!(app, rc, on_row_menu_dismissed, |c| c.close_row_menu());
        on!(app, rc, on_select_key, |c, k: SharedString| {
            if k == "Escape" {
                c.close_select();
            }
        });
        on!(app, rc, on_save_clicked, |c, id: SharedString| c
            .save_clicked(&id));
        on!(
            app,
            rc,
            on_editor_well_edited,
            |c, k: SharedString, t: SharedString| c.well_edited(&k, &t)
        );
        on!(app, rc, on_editor_well_committed, |c, k: SharedString| c
            .well_committed(&k));
        on!(app, rc, on_editor_save, |c| c.event(Event::EditorSave));
        on!(app, rc, on_editor_cancel, |c| c.event(Event::EditorCancel));
        on!(app, rc, on_ask_answered, |c, n: i32| c.ask_answered(n));
        on!(app, rc, on_dict_ask_answered, |c, n: i32| c
            .dict_ask_answered(n));
        on!(app, rc, on_notice_closed, |c| c.close_notice());
        on!(app, rc, on_sheet_close, |c| c.close_sheet());
        on!(app, rc, on_sheet_toggle, |c, k: SharedString, on: bool| c
            .sheet_choice(&k, if on { "on" } else { "off" }));
        on!(
            app,
            rc,
            on_sheet_choose,
            |c, k: SharedString, v: SharedString| c.sheet_choice(&k, &v)
        );
        on!(app, rc, on_sheet_turn_on, |c| c.sheet_turn_on());
        on!(app, rc, on_keys_close, |c| c.close_keys());
        on!(app, rc, on_keys_query_edited, |c, q: SharedString| c
            .keys_query(&q));
        on!(app, rc, on_frame_resized, |c, w: f32, h: f32| c
            .frame_resized(f64::from(w), f64::from(h)));
        on!(app, rc, on_scale_changed, |c| c.scale_changed());
        on!(app, rc, on_escape_unhandled, |c| {
            c.escape();
        });
        on!(
            app,
            rc,
            on_colour_swatch,
            |c, id: SharedString, x: f32, y: f32, w: f32, h: f32| c.picker_open(
                &id,
                false,
                [x, y, w, h].map(f64::from)
            )
        );
        on!(
            app,
            rc,
            on_editor_well_swatch,
            |c, k: SharedString, x: f32, y: f32, w: f32, h: f32| c.picker_open(
                &k,
                true,
                [x, y, w, h].map(f64::from)
            )
        );
        on!(app, rc, on_picker_sv, |c, x: f32, y: f32, k: bool| c
            .picker_do(|p, _| p.on_sv(f64::from(x), f64::from(y), k)));
        on!(app, rc, on_picker_hue_moved, |c, x: f32, k: bool| c
            .picker_do(|p, _| p.on_hue(f64::from(x), k)));
        on!(app, rc, on_picker_alpha_moved, |c, x: f32, k: bool| c
            .picker_do(|p, _| p.on_alpha(f64::from(x), k)));
        on!(
            app,
            rc,
            on_picker_key,
            |c, w: i32, k: SharedString, s: bool| c.picker_do(|p, _| p.on_key(w, &k, s))
        );
        on!(app, rc, on_picker_format_clicked, |c| c
            .picker_do(|p, ctx| p.format_clicked(ctx)));
        on!(app, rc, on_picker_dropper, |c| c
            .picker_do(|p, ctx| p.dropper(ctx)));
        on!(app, rc, on_picker_escape, |c| c.picker_do(|p, _| {
            p.escape();
        }));
        on!(app, rc, on_picker_outside, |c| c
            .picker_do(|p, _| p.outside()));
        on!(app, rc, on_picker_focus_left, |c| c
            .picker_do(|p, _| p.focus_left()));
    }

    // ---- the window's calls -------------------------------------------------------------------------

    /// Settings came to the front: rebuild, recall a kept picker, focus nothing.
    pub fn show(&mut self) {
        self.visible = true;
        crate::diag_ctl::crumb(
            "settings-page",
            &[("page", crate::diag_ctl::txt(self.page))],
        );
        self.diag_verbose.set(None);
        self.ask_verb();
        if self.page == "dictation" {
            crate::dictation_ctl::page_shown();
        }
        self.mods_page_shown();
        self.temp_helper_look();
        self.rebuild();
        self.picker_do(|p, ctx| p.recall(ctx));
    }

    /// Another tab came to the front: keep the page, close the overlays.
    pub fn hide(&mut self) {
        self.visible = false;
        // A key field that waits, a microphone test and an open question end with the page.
        crate::dictation_ctl::page_left();
        self.close_select();
        self.close_row_menu();
        self.close_sheet();
        self.close_keys();
        self.picker_do(|p, _| p.hide_for_tab_switch());
        self.drop_pencil_wait();
        // The Add a machine dialog closes with the page (a check that runs still saves what answered).
        if let Some(m) = self.machines.as_mut() {
            m.cancel_form();
        }
        if let Some(app) = self.weak.upgrade() {
            let b = app.global::<SettingsBridge>();
            b.set_picker_open(false);
            b.set_machine_add_open(false);
            b.set_sharing_ask_open(false);
        }
    }

    /// The Settings tab was opened or closed. Closed: the page resets to Appearance (never saved).
    pub fn on_settings_tab(&mut self, open: bool) {
        if open {
            return;
        }
        crate::dictation_ctl::page_left();
        self.page = DEFAULT_PAGE;
        // The Add a machine dialog ends with the tab (a check that runs keeps its form until it answers), and so does
        // the sharing dialog (Cancel, Keep it, OK).
        if let Some(m) = self.machines.as_mut() {
            m.cancel_form();
            m.sharing_dismiss();
        }
        self.find.set_query("");
        self.finish_watch();
        self.flash = None;
        self.ask_open = false;
        self.stale = true;
        self.close_sheet();
        self.close_keys();
        self.close_notice();
        self.close_row_menu();
        self.picker_do(|p, _| p.outside());
        if let Some(app) = self.weak.upgrade() {
            let b = app.global::<SettingsBridge>();
            b.set_find_text("".into());
            b.set_scroll_y(0.0);
            b.set_select_open(false);
            b.set_picker_open(false);
            b.set_ask_open(false);
        }
        if self.visible {
            self.rebuild();
        }
    }

    /// A worker's answer, or the coalesced store change.
    pub fn on_msg(&mut self, m: SettingsMsg) {
        match m {
            SettingsMsg::ShellList(list) => {
                self.shells = Some(list);
                self.refresh_if_visible();
            }
            SettingsMsg::Verb(state) => {
                self.verb_state = state;
                self.refresh_if_visible();
            }
            SettingsMsg::Picked(dir) => {
                actions::folder_picked(&self.deps.prefs, dir);
                self.refresh_if_visible();
            }
            SettingsMsg::Dropper(r) => {
                self.picker_do(|p, _| p.dropper_done(r));
            }
            SettingsMsg::Changed => {
                if self.dirty.swap(false, Ordering::SeqCst) {
                    self.refresh_if_visible();
                }
            }
            SettingsMsg::Mods => {
                if self.page == "mods" {
                    self.refresh_if_visible();
                }
                self.refresh_sheet();
            }
            SettingsMsg::Machines(m) => {
                if let Some(p) = self.machines.as_mut()
                    && p.on_msg(m)
                    && self.page == "machines"
                {
                    self.refresh_if_visible();
                }
                // The host's code dialog draws over any tab, Settings open or not (machine pairing PR 3).
                if let Some(app) = self.weak.upgrade() {
                    self.push_pair_code(&app);
                }
            }
            SettingsMsg::ShellRestarted(r) => {
                self.restarting = false;
                // The reason is a short word or two with no path in it (rule 1263).
                crate::diag_ctl::crumb(
                    "shell-restart",
                    &[
                        ("ok", serde_json::Value::Bool(r.is_ok())),
                        (
                            "why",
                            crate::diag_ctl::txt(r.as_ref().err().map_or("", String::as_str)),
                        ),
                    ],
                );
                if let Err(e) = &r {
                    log::warn!("shell restart failed: {e}");
                }
                self.refresh_if_visible();
                // A failure is a notice, one plain line and OK; the row's subtext stays as it is.
                if r.is_err() {
                    self.show_notice(flare_settings::app_icon::RESTART_FAILED);
                }
            }
        }
    }

    /// Opens the settings notice with one plain line (rule 1263).
    fn show_notice(&mut self, line: &str) {
        self.notice = Some(line.to_string());
        if let Some(app) = self.weak.upgrade() {
            let b = app.global::<SettingsBridge>();
            b.set_notice_text(line.into());
            b.set_notice_open(true);
        }
    }

    /// OK, Enter, Escape or a press outside closed the notice.
    fn close_notice(&mut self) {
        self.notice = None;
        if let Some(app) = self.weak.upgrade() {
            app.global::<SettingsBridge>().set_notice_open(false);
        }
    }

    /// The App icon row's Restart Explorer button (rule 1263): the restart runs on a worker through the
    /// `ShellRestart` seam and answers with `ShellRestarted`. A press while one runs does nothing. A Mac has no such
    /// button and never restarts anything, even when asked by id (rule 1264).
    fn restart_shell(&mut self) {
        use flare_settings::app_icon::{ShellHost, restart_label};
        if self.restarting || restart_label(ShellHost::current()).is_none() {
            return;
        }
        self.restarting = true;
        crate::diag_ctl::crumb("shell-restart-asked", &[]);
        let restarter = Arc::clone(&self.deps.shell_restart);
        let post = Arc::clone(&self.deps.post);
        spawn_worker("flare-shell-restart", move || {
            let r = restarter.restart();
            post(UiMsg::Settings(SettingsMsg::ShellRestarted(r)));
        });
        self.refresh_if_visible();
    }

    /// The App icon row as the restart leaves it (rule 1263): its button off while a restart runs. Its subtext never
    /// changes; a failure is the settings notice (`show_notice`).
    fn mark_restart(&self, model: &mut PageModel) {
        use flare_settings::app_icon::RESTART_BUTTON;
        for s in &mut model.sections {
            for b in &mut s.blocks {
                if let BlockModel::Row(r) = b
                    && r.id == "app-icon"
                {
                    for btn in &mut r.buttons {
                        if btn.id == RESTART_BUTTON {
                            btn.off = self.restarting;
                        }
                    }
                }
            }
        }
    }

    /// The window hands over the Machines page's door to the disk and the links (startup). Its Computer sharing switch
    /// keeps its state in the settings (rule 1252: on after a restart when it was on).
    pub fn set_machines(&mut self, mut page: crate::machines_page::MachinesPage) {
        page.use_prefs(self.deps.prefs.clone());
        self.machines = Some(page);
    }

    /// The window hands over the CPU temperature helper (startup): its row on the Agents page.
    pub fn set_temp_helper(&mut self, t: Rc<RefCell<crate::temp_helper::TempHelper>>) {
        self.temp = Some(t);
    }

    /// The Agents page shows: the helper is looked at again on a worker (one registry read and one pipe read), so its
    /// row is current; the answer comes to the window, which rebuilds the row.
    fn temp_helper_look(&self) {
        if self.page == "agents"
            && let Some(t) = &self.temp
            && let Ok(t) = t.try_borrow()
        {
            t.refresh();
        }
    }

    /// The helper's state changed: the Agents page's row follows (now when it shows, else at the next show).
    pub fn temp_helper_changed(&mut self) {
        if self.page == "agents" {
            self.refresh_if_visible();
        }
    }

    /// The window hands over the accounts (startup), the quick view's own.
    pub fn set_accounts(&mut self, hub: crate::accounts_page::Hub) {
        self.accounts = Some(hub);
    }

    /// The accounts changed (a worker answered, the quick view switched): the page draws them again.
    pub fn accounts_changed(&mut self) {
        if self.page == "accounts" {
            self.refresh_if_visible();
        }
    }

    /// A press in an account's row, the Add account row, or its question (rules 1537, 1538 and 1541).
    fn accounts_button(&mut self, row: &str, button: &str) -> bool {
        use flare_settings::page::accounts::{
            ADD_ROW, AVATAR_BUTTON, CANCEL_BUTTON, REMOVE_BUTTON, SIGN_IN_BUTTON, parse_empty_row,
            parse_row_id,
        };
        let Some(hub) = self.accounts.clone() else {
            return false;
        };
        if row == ADD_ROW {
            // The menu opens from the row's own press (it knows where the row is): nothing here.
            return true;
        }
        // The "No account" row's one button (rule 1601).
        if let Some(ai) = parse_empty_row(row) {
            let e = hub.borrow_mut().add(ai);
            self.accounts_effect(e);
            return true;
        }
        let Some((ai, id)) = parse_row_id(row) else {
            return false;
        };
        let (ai, id) = (ai.to_string(), id.to_string());
        let effect = {
            let mut h = hub.borrow_mut();
            match button {
                AVATAR_BUTTON => {
                    h.pick_avatar(&ai, &id);
                    crate::accounts_page::Effect::Nothing
                }
                SIGN_IN_BUTTON => {
                    h.forget_status(&ai, &id);
                    crate::accounts_page::Effect::Nothing
                }
                CANCEL_BUTTON => {
                    h.cancel_remove();
                    crate::accounts_page::Effect::Redraw
                }
                REMOVE_BUTTON => h.remove(&ai, &id),
                _ => crate::accounts_page::Effect::Nothing,
            }
        };
        if button == SIGN_IN_BUTTON {
            self.accounts_sign_in(&ai, &id);
        }
        self.accounts_effect(effect);
        true
    }

    /// Asks the window for an account's sign-in tab (rule 1537).
    fn accounts_sign_in(&self, ai: &str, id: &str) {
        if let Some(ai) = crate::accounts::AIS.iter().copied().find(|a| *a == ai) {
            (self.deps.post)(UiMsg::Accounts(crate::accounts_page::AccountsMsg::SignIn {
                ai,
                id: id.to_string(),
            }));
        }
    }

    /// What the page does after the hub changed: draw again; a switch or a sign-in goes to the window.
    fn accounts_effect(&mut self, e: crate::accounts_page::Effect) {
        use crate::accounts_page::Effect;
        match e {
            Effect::Nothing => {}
            Effect::Redraw => self.rebuild(),
            Effect::Removed(ai, in_use) => {
                (self.deps.post)(UiMsg::AccountRemoved(ai, in_use));
                self.rebuild();
            }
            Effect::SignIn(ai, id) => {
                self.accounts_sign_in(ai, &id);
            }
            // Only the window reads the store at start, picks an account and hears a sign-in tab end.
            Effect::Loaded
            | Effect::Added(_)
            | Effect::Switched(_)
            | Effect::Listed(_)
            | Effect::LiveSwitched { .. }
            | Effect::LiveFailed { .. }
            | Effect::LiveRestored
            | Effect::AllAtLimit => {
                self.rebuild();
            }
        }
    }

    /// "+ Add account…" (rule 1537): which AI, in the row menu under the row.
    fn accounts_add_menu(&mut self, anchor: [f64; 4]) {
        let Some(app) = self.weak.upgrade() else {
            return;
        };
        self.close_select();
        let choices: [(&'static str, &str); 2] = [(ADD_CLAUDE, "Claude"), (ADD_CODEX, "Codex")];
        let model: Vec<crate::MenuRow> = choices
            .iter()
            .map(|(_, name)| crate::appctl::menu_row(&crate::menus_ui::MenuRowData::plain(name)))
            .collect();
        let b = app.global::<SettingsBridge>();
        b.set_row_menu_rows(slint::ModelRc::new(slint::VecModel::from(model)));
        b.set_row_menu_row(flare_settings::page::accounts::ADD_ROW.into());
        // The menu's left edge at the words (the row menu is placed by its right edge: 160 px is its usual width).
        b.set_row_menu_x((anchor[0] + 160.0) as f32);
        b.set_row_menu_y(anchor[1] as f32);
        b.set_row_menu_foot((anchor[1] + anchor[3]) as f32);
        b.set_row_menu_open(true);
        self.row_menu = Some((
            flare_settings::page::accounts::ADD_ROW.to_string(),
            choices.iter().map(|(c, _)| *c).collect(),
        ));
    }

    /// A pick in an account's ⋯ menu or the add menu: true when it was one.
    fn accounts_chosen(&mut self, row: &str, choice: &str) -> bool {
        use crate::accounts_page::Effect;
        use flare_settings::page::accounts::{
            ADD_ROW, CHANGE_AVATAR, DEFAULT_AVATAR, KEEP_LOGIN, OPEN_FOLDER, REMOVE, SIGN_IN,
            parse_row_id,
        };
        let Some(hub) = self.accounts.clone() else {
            return false;
        };
        if row == ADD_ROW {
            let ai = match choice {
                ADD_CLAUDE => "claude",
                ADD_CODEX => "codex",
                _ => return true,
            };
            let e = hub.borrow_mut().add(ai);
            self.accounts_effect(e);
            return true;
        }
        let Some((ai, id)) = parse_row_id(row) else {
            return false;
        };
        let (ai, id) = (ai.to_string(), id.to_string());
        let e = match choice {
            CHANGE_AVATAR => {
                hub.borrow().pick_avatar(&ai, &id);
                Effect::Nothing
            }
            DEFAULT_AVATAR => hub.borrow_mut().default_avatar(&ai, &id),
            SIGN_IN => {
                hub.borrow_mut().forget_status(&ai, &id);
                self.accounts_sign_in(&ai, &id);
                Effect::Nothing
            }
            KEEP_LOGIN => hub.borrow_mut().keep_login(&ai, &id),
            OPEN_FOLDER => {
                if let Some(dir) = hub.borrow().folder(&ai, &id) {
                    (self.deps.open_path)(&dir);
                }
                Effect::Nothing
            }
            REMOVE => {
                hub.borrow_mut().ask_remove(&ai, &id);
                Effect::Redraw
            }
            _ => Effect::Nothing,
        };
        self.accounts_effect(e);
        true
    }

    /// The window hands over the door to the mods (startup).
    pub fn set_mods(&mut self, port: Rc<dyn ModsPort>) {
        self.mods = Some(port);
    }

    /// Opens the details sheet of the plugin `id` (its card's info button).
    fn open_sheet(&mut self, id: &str) {
        self.sheet = Some(id.to_string());
        self.refresh_sheet();
    }

    /// Draws the open sheet again from the plugin's state now (a choice applied, a scan); a plugin that is gone closes
    /// it.
    fn refresh_sheet(&mut self) {
        let Some(id) = self.sheet.clone() else {
            return;
        };
        let sheet = self.mods.as_ref().and_then(|m| m.sheet(&id));
        if sheet.is_none() {
            self.sheet = None;
        }
        self.sheet_shown = sheet.as_ref().map(|s| s.shown.clone());
        if let Some(app) = self.weak.upgrade() {
            crate::plugin_look::show_sheet(&app.global::<SettingsBridge>(), sheet.as_ref());
        }
    }

    fn close_sheet(&mut self) {
        self.sheet_shown = None;
        if self.sheet.take().is_some()
            && let Some(app) = self.weak.upgrade()
        {
            crate::plugin_look::show_sheet(&app.global::<SettingsBridge>(), None);
        }
    }

    /// A tile of the open sheet changed. The change goes to the window, which applies it and redraws the sheet.
    fn sheet_choice(&mut self, key: &str, value: &str) {
        if let (Some(id), Some(m)) = (&self.sheet, &self.mods) {
            m.set_choice(id, key, value);
        }
    }

    /// The sheet's "Turn on": the plugin goes on with what the sheet lists now as the approval. A sheet drawn before
    /// the manifest changed carries the old list, and the hub refuses it.
    fn sheet_turn_on(&mut self) {
        if let (Some(id), Some(shown), Some(m)) = (&self.sheet, &self.sheet_shown, &self.mods) {
            m.set_enabled(id, true, shown.clone());
        }
    }

    /// The Flare hotkeys sheet (rule 1262): opens with an empty search and every hotkey of this system.
    fn open_keys(&mut self) {
        self.keys_open = true;
        if let Some(app) = self.weak.upgrade() {
            let b = app.global::<SettingsBridge>();
            b.set_keys_query(SharedString::new());
            show_keys(&b, "");
            b.set_keys_open(true);
        }
    }

    /// What is typed in the sheet's search: the rows it keeps, an empty group left out.
    fn keys_query(&mut self, query: &str) {
        if let Some(app) = self.weak.upgrade() {
            show_keys(&app.global::<SettingsBridge>(), query);
        }
    }

    fn close_keys(&mut self) {
        self.keys_open = false;
        if let Some(app) = self.weak.upgrade() {
            app.global::<SettingsBridge>().set_keys_open(false);
        }
    }

    /// The plugin whose details sheet is open (the tests and the e2e read it).
    #[allow(dead_code)]
    pub fn sheet_of(&self) -> Option<&str> {
        self.sheet.as_deref()
    }

    /// The Mods page is in front: the folder is looked at again. The Machines page in front: the machines and the
    /// ssh hosts are read again, and the ones not checked in this run are checked (remote sessions PR 7).
    fn mods_page_shown(&mut self) {
        if self.page == "mods"
            && let Some(m) = &self.mods
        {
            m.page_shown();
        }
        if self.page == "machines"
            && let Some(m) = self.machines.as_mut()
        {
            m.page_shown();
        }
        // Rule 1536: the accounts are read and checked while their page shows, never in the background.
        if self.page == "accounts"
            && let Some(h) = self.accounts.clone()
        {
            h.borrow_mut().page_shown();
        }
    }

    fn refresh_if_visible(&mut self) {
        if self.visible {
            self.rebuild();
        } else {
            self.stale = true;
        }
    }

    #[allow(dead_code)] // the tests and the e2e seam read it
    pub fn current_page(&self) -> &'static str {
        self.page
    }

    /// Escape reaches here only when no Slint control took it: closes one overlay (ask, editor,
    /// picker, select, in that order), else false (the host's).
    pub fn escape(&mut self) -> bool {
        let Some(app) = self.weak.upgrade() else {
            return false;
        };
        let b = app.global::<SettingsBridge>();
        if self.notice.is_some() {
            self.close_notice();
            return true;
        }
        if self.sheet.is_some() {
            self.close_sheet();
            return true;
        }
        if self.keys_open {
            self.close_keys();
            return true;
        }
        if crate::dictation_ctl::page_snap().ask.is_some() {
            self.dict_ask_answered(0);
            return true;
        }
        if self.ask_open {
            self.event(Event::Ask {
                answer: AskAnswer::Cancel,
            });
            self.ask_open = false;
            b.set_ask_open(false);
            return true;
        }
        if self.deps.look.draft().is_some() {
            self.event(Event::EditorCancel);
            return true;
        }
        if self.picker.is_open() {
            // The picker reverts what it wrote, then closes.
            self.picker_do(|p, _| {
                p.escape();
            });
            return true;
        }
        if b.get_select_open() {
            self.close_select();
            return true;
        }
        if b.get_row_menu_open() {
            self.close_row_menu();
            return true;
        }
        if b.get_machine_add_open() {
            self.machines_button(flare_settings::page::machines::CANCEL_BUTTON);
            return true;
        }
        if b.get_sharing_ask_open() {
            if let Some(m) = self.machines.as_mut() {
                m.sharing_dismiss();
            }
            self.rebuild();
            return true;
        }
        false
    }

    /// Decline (or Escape, which the dialog takes itself) in the host's code dialog: the request ends and it closes.
    fn pair_decline(&mut self) {
        if let Some(m) = self.machines.as_mut() {
            m.decline();
        }
        if let Some(app) = self.weak.upgrade() {
            self.push_pair_code(&app);
        }
    }

    /// The host's code dialog into the bridge (rule 1257): open while a request shows its code, over whatever tab is
    /// in front (the person may be anywhere in Flare), whether Settings is open or not.
    fn push_pair_code(&self, app: &AppWindow) {
        let b = app.global::<SettingsBridge>();
        let prompt = self
            .machines
            .as_ref()
            .and_then(|m| m.pairing().prompt().cloned());
        let was = b.get_pair_code_open();
        match prompt {
            Some(p) => {
                b.set_pair_code(pair_code_look(&p));
                b.set_pair_code_open(true);
            }
            None => {
                b.set_pair_code_open(false);
                // The keys go back to the terminal when the dialog closed over it.
                if was && !self.visible {
                    app.invoke_focus_terminal();
                }
            }
        }
    }

    // ---- building -------------------------------------------------------------------------------------

    fn marked(&self) -> bool {
        self.marked_until
            .is_some_and(|until| (self.deps.clock)() < until)
    }

    fn page_model(&self) -> PageModel {
        let verbose = self.diag_verbose.get().unwrap_or_else(|| {
            let v = self.deps.diag.verbose();
            self.diag_verbose.set(Some(v));
            v
        });
        let diag = DiagInfo {
            verbose,
            dir: self.deps.diag.dir().to_string_lossy().into_owned(),
        };
        let mods_info = (self.page == "mods")
            .then(|| self.mods.as_ref().map(|m| m.info()))
            .flatten()
            .map(|mut i| {
                i.url = self.plugin_url.clone();
                i
            });
        let machines_info = (self.page == "machines")
            .then(|| self.machines.as_ref().map(|m| m.info()))
            .flatten();
        let accounts_info = (self.page == "accounts")
            .then(|| self.accounts.as_ref().map(|h| h.borrow().info()))
            .flatten();

        let env = PageEnv {
            prefs: &self.deps.prefs,
            look: &self.deps.look,
            shells: self.shells.clone(),
            verb: self.verb_state,
            home: self.home.clone(),
            version: self.deps.version.clone(),
            copyright: self.deps.copyright.clone(),
            diag,
            diag_marked: self.marked(),
            // The GPU card is offered only where it can work: the pack is NVIDIA's (answered once per process).
            nvidia: self.page == "dictation" && flare_dictation::gpu::has_nvidia(),
            dictation_wired: crate::dictation_ctl::wired(),
            theme_colours: (self.deps.theme_colours)(),
            agent_colours: (self.deps.agent_colours)(),
            face_of: &*self.deps.face_of,
            mods: mods_info.as_ref(),
            machines: machines_info.as_ref(),
            temp_helper: (self.page == "agents")
                .then(|| self.temp.as_ref().and_then(|t| t.try_borrow().ok()?.row()))
                .flatten()
                .map(|r| flare_settings::page::agents::TempHelperRow {
                    sub: r.sub,
                    button: r.button,
                    warn: r.warn,
                }),
            accounts: accounts_info.as_ref(),
        };
        let mut model = build_page(self.page, &env, &*self.deps.dictation);
        self.mark_restart(&mut model);
        model
    }

    /// The frame (rail included) in logical px, from the last report or the bridge.
    fn frame_size(&self, app: &AppWindow) -> (f64, f64) {
        if let Some(f) = self.frame {
            return f;
        }
        let b = app.global::<SettingsBridge>();
        let (pane_w, pane_h) = (f64::from(b.get_pane_w()), f64::from(b.get_pane_h()));
        if pane_w > 0.0 && pane_h > 0.0 {
            let wide = pane_w + layout::rail_width(1000.0);
            let w = if layout::is_narrow(wide) {
                pane_w + rail_width(0.0)
            } else {
                wide
            };
            return (w, pane_h);
        }
        FALLBACK_FRAME
    }

    fn scale_of(app: &AppWindow) -> f64 {
        let s = f64::from(app.get_scale());
        if s.is_finite() && s > 0.0 { s } else { 1.0 }
    }

    /// Rebuilds the find index when what it was built for changed (rule 1140: the Mark colours
    /// rows leave Find with Ring and come back with Bar), so Find never leads to a hidden section.
    fn sync_index(&mut self) {
        let env = index_env_of(&self.deps.look);
        if env != self.index_env {
            self.index_env = env;
            self.find.set_index(settings_index(&env));
        }
    }

    /// Builds the page, lays it out and writes it into the bridge.
    pub fn rebuild(&mut self) {
        let Some(app) = self.weak.upgrade() else {
            return;
        };
        self.dirty.store(false, Ordering::SeqCst);
        self.stale = false;
        self.rebuilds += 1;
        self.sync_index();
        let (frame_w, _) = self.frame_size(&app);
        let scale = Self::scale_of(&app);
        let model = self.page_model();
        let badge_h = f64::from(app.global::<SettingsBridge>().get_about_badge_h());
        let badge_h = if badge_h > 0.0 { badge_h } else { BADGE_H };
        let layout = layout_page(&model, frame_w, scale, badge_h);
        self.built = Some(Built {
            model,
            layout,
            scale,
        });
        self.push(&app);
    }

    /// The flash strength now.
    fn flash_strength(&self) -> f64 {
        match &self.flash {
            Some(f) => flash_alpha(
                (self.deps.clock)().saturating_sub(f.start_ms),
                (self.deps.still)(),
            ),
            None => 0.0,
        }
    }

    /// Writes the built page, the rail, the find state and the overlays into the bridge.
    fn push(&mut self, app: &AppWindow) {
        let Some(built) = self.built.as_ref() else {
            return;
        };
        let b = app.global::<SettingsBridge>();
        let (frame_w, frame_h) = self.frame_size(app);
        let scale = built.scale;
        let hair = 1.0_f64.max(scale.floor()) / scale;
        let format = colour_format(&self.deps.prefs);
        let flash = self.flash_strength();
        let ctx = RowCtx {
            format,
            drafts: self.picker.fields(),
            hair,
            flash_row: self.flash.as_ref().and_then(|f| f.row.as_deref()),
            flash_section: self.flash.as_ref().and_then(|f| f.section.as_deref()),
            flash,
        };
        let page_label = PAGES
            .iter()
            .find(|p| p.id == self.page)
            .map_or("", |p| p.label);
        let searching = self.find.searching();

        // The rail.
        let rl = rail_layout(frame_w, scale, PAGES.len());
        let end_y = about_y(&rl, frame_h);
        let rail: Vec<RailItem> = PAGES
            .iter()
            .enumerate()
            .map(|(i, p)| RailItem {
                id: p.id.into(),
                label: p.label.into(),
                icon: icon_path(p.icon).unwrap_or("").into(),
                end: p.end,
                chosen: !searching && p.id == self.page,
                y: (if p.end { end_y } else { rl.items[i].0 }) as f32,
            })
            .collect();
        b.set_rail(ModelRc::new(VecModel::from(rail)));
        b.set_narrow(rl.narrow);
        b.set_page_title(page_label.into());

        // The find state.
        b.set_searching(searching);
        // sync-ok: the find machine's status line, text only, no process
        b.set_status_text(self.find.status().unwrap_or_default().into());
        let nothing = self.find.nothing_text();
        b.set_nothing_text(nothing.clone().unwrap_or_default().into());
        let query = self.find_query_trimmed();
        if nothing.is_some() && !query.is_empty() {
            b.set_nothing_pre("Nothing matches ".into());
            b.set_nothing_query(query.as_str().into());
            b.set_nothing_post(". Try a shorter word.".into());
        } else {
            b.set_nothing_pre("".into());
            b.set_nothing_query("".into());
            b.set_nothing_post("".into());
        }
        b.set_hit_cursor(self.find.cursor().map_or(-1, |c| c as i32));
        let names = page_names();
        if searching {
            let res = layout_results(self.find.hits().len(), frame_w, scale);
            let cursor = self.find.cursor();
            let hits: Vec<SetHit> = self
                .find
                .hits()
                .iter()
                .zip(&res.section.rows)
                .enumerate()
                .map(|(i, (h, rl))| SetHit {
                    id: h.id.as_str().into(),
                    icon: icon_path(&h.icon).unwrap_or("").into(),
                    label: h.label.as_str().into(),
                    sub: h.sub.as_str().into(),
                    r#where: [
                        names.get(&h.page).map_or(h.page.as_str(), String::as_str),
                        h.section.as_str(),
                    ]
                    .iter()
                    .filter(|s| !s.is_empty())
                    .copied()
                    .collect::<Vec<_>>()
                    .join(", ")
                    .into(),
                    selected: cursor == Some(i),
                    y: (rl.y - res.section.panel_y - hair) as f32,
                })
                .collect();
            b.set_hits(ModelRc::new(VecModel::from(hits)));
            b.set_hits_h(res.section.panel_h as f32);
            b.set_content_h(res.content_h as f32);
        } else {
            b.set_hits(ModelRc::new(VecModel::from(Vec::<SetHit>::new())));
            b.set_hits_h(0.0);
            b.set_content_h(built.layout.content_h as f32);
        }

        // The page.
        let sections: Vec<SetSection> = built
            .model
            .sections
            .iter()
            .zip(&built.layout.sections)
            .map(|(s, l)| to_slint_section(s, l, &ctx))
            .collect();
        b.set_sections(ModelRc::new(VecModel::from(sections)));

        // The overlays.
        b.set_ask_open(self.ask_open);
        b.set_dict_ask_open(crate::dictation_ctl::page_snap().ask.is_some());
        b.set_dict_ask_text(flare_dictation::catalog::LIMITED_LANGUAGES_TEXT.into());
        self.push_machine_add(app);
        self.push_sharing_ask(app);
        self.push_pair_code(app);
        b.set_notice_open(self.notice.is_some());
        b.set_notice_text(self.notice.as_deref().unwrap_or_default().into());
        self.push_editor(app, format);
    }

    /// The sharing dialog into the bridge (rules 1254 and 1255): open while the switch asks something, drawn only over
    /// the Machines page while Settings is in front (a question asked while Settings was hidden waits for it).
    fn push_sharing_ask(&self, app: &AppWindow) {
        let b = app.global::<SettingsBridge>();
        let ask = self
            .machines
            .as_ref()
            .and_then(|m| m.sharing().ask().cloned());
        let Some(ask) = ask else {
            b.set_sharing_ask_open(false);
            return;
        };
        b.set_sharing_ask(sharing_ask_look(&ask));
        b.set_sharing_ask_open(self.visible && self.page == "machines");
    }

    /// The Add a machine dialog into the bridge (machine pairing PR 1, rule 1251): open while the page's form is, and
    /// what it shows. A keystroke in its fields pushes only this, so the field keeps its caret. It draws only over the
    /// Machines page while Settings is in front: a form left open by a check that still ran when Settings was hidden
    /// or left never comes back over another page.
    fn push_machine_add(&self, app: &AppWindow) {
        let b = app.global::<SettingsBridge>();
        let Some(m) = self.machines.as_ref() else {
            b.set_machine_add_open(false);
            return;
        };
        let info = m.info();
        let mono = app.global::<crate::SettingsFixed>().get_font_mono();
        b.set_machine_add(machine_add_look(
            &info.add,
            &machine_choice_opts(&info.nearby, &info.ssh_hosts, &mono),
        ));
        b.set_machine_add_open(info.add.open && self.visible && self.page == "machines");
    }

    fn find_query_trimmed(&self) -> String {
        // The query is what the field shows; the machine keeps it private, the bridge has it.
        self.weak
            .upgrade()
            .map(|a| {
                a.global::<SettingsBridge>()
                    .get_find_text()
                    .trim()
                    .to_string()
            })
            .unwrap_or_default()
    }

    /// The theme editor: the draft as twenty wells and the preview card.
    fn push_editor(&self, app: &AppWindow, format: ColourFormat) {
        let b = app.global::<SettingsBridge>();
        let Some(draft) = self.deps.look.draft() else {
            b.set_editor_open(false);
            b.set_editor_wells(ModelRc::new(VecModel::from(Vec::<EditorWell>::new())));
            return;
        };
        let drawn = resolve_custom_theme(&draft, None);
        let mut entries: Vec<(String, String, String, f64)> = vec![
            ("bg".into(), "Background".into(), draft.bg.clone(), 1.0),
            ("fg".into(), "Foreground".into(), draft.fg.clone(), 1.0),
            ("cursor".into(), "Cursor".into(), draft.cursor.clone(), 1.0),
            (
                "selection".into(),
                "Selection".into(),
                draft
                    .selection
                    .clone()
                    .unwrap_or_else(|| drawn.selection_background.clone()),
                254.0 / 255.0,
            ),
        ];
        for (i, k) in ANSI_KEYS.iter().enumerate() {
            entries.push((
                (*k).to_string(),
                (*k).to_string(),
                draft.ansi[i]
                    .clone()
                    .unwrap_or_else(|| unset_ansi(&drawn, i)),
                1.0,
            ));
        }
        let wells: Vec<EditorWell> = entries
            .into_iter()
            .map(|(key, label, value, alpha_max)| {
                let range = Self::well_info(&self.deps.look, &key).map_or(
                    flare_theme::colour_contrast::AlphaRange {
                        alpha: true,
                        alpha_min: 0.0,
                        alpha_max,
                    },
                    |i| i.range,
                );
                let text = match self.well_drafts.get(&key) {
                    Some(f) => f.shown(&value, &range, format),
                    None => CodeField::default().shown(&value, &range, format),
                };
                EditorWell {
                    colour: colour_of(&value),
                    text: text.into(),
                    wide: format != ColourFormat::Hex,
                    open: self.picker.is_open_for(&key, true),
                    label: label.into(),
                    key: key.into(),
                }
            })
            .collect();
        let ca = card_ansi(&drawn);
        let preview = WallCard {
            id: "custom-preview".into(),
            name: "Custom".into(),
            on: true,
            edit: false,
            edit_name: "".into(),
            bg: colour_of(&drawn.background),
            fg: colour_of(&drawn.foreground),
            cursor: colour_of(&drawn.cursor),
            green: colour_of(&ca.green),
            yellow: colour_of(&ca.yellow),
            blue: colour_of(&ca.blue),
            cyan: colour_of(&ca.cyan),
            red: colour_of(&ca.red),
            x: 0.0,
            y: 0.0,
            w: 0.0,
        };
        b.set_editor_wells(ModelRc::new(VecModel::from(wells)));
        b.set_editor_preview(preview);
        b.set_editor_open(true);
    }

    // ---- events ---------------------------------------------------------------------------------------

    /// The window's scale moved while the logical size stayed: every row, hairline and card edge was
    /// snapped for the old scale, so the page is laid out again at the new one (rule 81).
    fn scale_changed(&mut self) {
        let Some(app) = self.weak.upgrade() else {
            return;
        };
        let now = Self::scale_of(&app);
        let stale = self
            .built
            .as_ref()
            .is_some_and(|b| (b.scale - now).abs() > f64::EPSILON);
        if stale && self.visible {
            self.rebuild();
        }
    }

    fn frame_resized(&mut self, w: f64, h: f64) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let changed = self.frame != Some((w, h));
        self.frame = Some((w, h));
        if changed && self.visible {
            self.rebuild();
        }
    }

    fn page_chosen(&mut self, id: &str) {
        self.page = page_static(id);
        if self.page != "machines"
            && let Some(m) = self.machines.as_mut()
        {
            m.cancel_form();
        }
        if self.page == "dictation" {
            // The microphones are listed again, on a worker (the page never opens one).
            crate::dictation_ctl::page_shown();
        } else {
            crate::dictation_ctl::page_left();
        }
        self.mods_page_shown();
        self.temp_helper_look();
        crate::diag_ctl::crumb(
            "settings-page",
            &[("page", crate::diag_ctl::txt(self.page))],
        );
        self.finish_watch();
        if let Some(app) = self.weak.upgrade() {
            app.global::<SettingsBridge>().set_scroll_y(0.0);
        }
        self.rebuild();
    }

    /// Carries out one control event: the store writes, then the effects.
    pub fn event(&mut self, ev: Event) {
        // The Computer sharing switch (rule 1252) is the Machines page's: it runs the OS setup, and the switch is saved
        // only once that finished.
        if let Event::Switch { row, on } = &ev
            && row == flare_settings::page::machines::SHARING_ROW
        {
            if let Some(m) = self.machines.as_mut() {
                m.sharing_switch(*on);
            }
            self.rebuild();
            return;
        }
        // The Dictation page's controls are dictation's: its stored keys, its store, its microphone.
        let dictated = match &ev {
            Event::Switch { row, on } if crate::dictation_ctl::owns_row(row) => {
                Some(crate::dictation_ctl::page_switch(row, *on))
            }
            Event::Choose { row, option } if crate::dictation_ctl::owns_row(row) => {
                Some(crate::dictation_ctl::page_choose(row, option))
            }
            _ => None,
        };
        if let Some(changed) = dictated {
            if changed {
                self.refresh_if_visible();
            }
            return;
        }
        // A mod's switch is the mods controller's: it turns the mod on or off in memory at once, saves the
        // switch on a worker and tells the page to draw again. The switch alone turns a plugin on, with what its
        // details sheet lists now (its permissions, its maker and homepage) as the approval, the same record the
        // sheet's "Turn on" makes; no sheet opens (Max, 2026-11-12: "when you turn on plugins have it just be
        // flipping the switch"). The card's Details button opens the sheet for whoever wants to look first.
        if let Event::Switch { row, on } = &ev
            && let Some(id) = row.strip_prefix(flare_settings::page::mods::SWITCH_PREFIX)
        {
            let Some(m) = self.mods.clone() else {
                return;
            };
            let shown = if *on {
                m.sheet(id).map(|s| s.shown).unwrap_or_default()
            } else {
                flare_mods::hub::Shown::default()
            };
            m.set_enabled(id, *on, shown);
            return;
        }
        if matches!(&ev, Event::Switch { row, .. } if row == "diag-verbose") {
            // The switch writes the file; the rebuild that follows shows what it now holds.
            self.diag_verbose.set(None);
        }
        let effects = {
            let ctx = Ctx {
                prefs: &self.deps.prefs,
                look: &self.deps.look,
                diag: &*self.deps.diag,
                pending_pick: &self.pending_pick,
            };
            actions::apply(&ctx, ev)
        };
        for e in effects {
            self.effect(e);
        }
    }

    fn effect(&mut self, e: Effect) {
        match e {
            Effect::AskThemeSwitch { .. } => {
                self.ask_open = true;
                if let Some(app) = self.weak.upgrade() {
                    app.global::<SettingsBridge>().set_ask_open(true);
                }
            }
            Effect::PickFolder => {
                let post = Arc::clone(&self.deps.post);
                (self.deps.pick_folder)(
                    None,
                    Arc::new(move |p| post(UiMsg::Settings(SettingsMsg::Picked(p)))),
                );
            }
            Effect::OpenDiagFolder => (self.deps.open_path)(&self.deps.diag.dir()),
            Effect::SetVerb(on) => {
                let verb = Arc::clone(&self.deps.verb);
                let post = Arc::clone(&self.deps.post);
                self.verb_q.run(move || {
                    post(UiMsg::Settings(SettingsMsg::Verb(verb.set(on))));
                });
            }
            Effect::Marked => {
                self.marked_until = Some((self.deps.clock)() + MARKED_MS);
                let me = self.me.clone();
                self.mark_timer.start(
                    slint::TimerMode::SingleShot,
                    Duration::from_millis(MARKED_MS),
                    move || {
                        if let Some(rc) = me.upgrade()
                            && let Ok(mut c) = rc.try_borrow_mut()
                        {
                            c.marked_until = None;
                            c.refresh_if_visible();
                        }
                    },
                );
                self.rebuild();
            }
            Effect::Rebuild => self.rebuild(),
            // Custom in a window colour menu (rule 1756): the full picker under the menu's trigger.
            Effect::OpenColourPicker { row } => {
                let anchor = self.select_anchor;
                self.picker_open(&row, false, anchor);
            }
        }
    }

    /// What is typed in a text field. The Plugins page's address is kept here, with no rebuild (a rebuild would
    /// make the field again under the caret); the page reads it when it is next drawn.
    fn row_text(&mut self, row: &str, text: &str) {
        // The Recent folders shown field commits what was typed (rule 1470): a number is clamped to 1..=30 and
        // stored; anything else is refused, and the field has already gone back to the number in force.
        if row == RECENT_SHOWN_ROW {
            if let Some(value) = flare_settings::new_tab::parse_recent_shown(text) {
                self.event(Event::Slide {
                    row: row.to_string(),
                    value,
                });
            }
            return;
        }
        if row == flare_settings::page::mods::URL_ROW {
            self.plugin_url = text.to_string();
        }
        // The Add a machine dialog's fields (rule 1251): "machines-add:address" and "machines-add:user".
        if let Some(field) = row
            .strip_prefix(flare_settings::page::machines::ADD_ROW)
            .and_then(|r| r.strip_prefix(':'))
            && let Some(m) = self.machines.as_mut()
        {
            use flare_settings::page::machines::{ADDRESS_FIELD, CODE_FIELD, USER_FIELD};
            match field {
                CODE_FIELD => m.set_code(text),
                ADDRESS_FIELD => m.set_address(text),
                USER_FIELD => m.set_user(text),
                _ => return,
            }
            if let Some(app) = self.weak.upgrade() {
                self.push_machine_add(&app);
            }
        }
    }

    fn row_button(&mut self, row: &str, button: &str) {
        use flare_settings::page::mods::{INSTALL_ROW, SWITCH_PREFIX, URL_ROW};
        if (row == flare_settings::page::accounts::ADD_ROW
            || row.starts_with(flare_settings::page::accounts::ACCOUNT_PREFIX)
            || row.starts_with(flare_settings::page::accounts::EMPTY_PREFIX))
            && self.accounts_button(row, button)
        {
            return;
        }
        // Edit all colours opens the theme editor: the keys come back to this button when it closes (rule 1763).
        use flare_settings::page::appearance::{EDIT_BUTTON, EDIT_ROW};
        if row == EDIT_ROW
            && button == EDIT_BUTTON
            && let Some(app) = self.weak.upgrade()
        {
            let b = app.global::<SettingsBridge>();
            b.set_pencil_id(row.into());
            b.set_pencil_pending(false);
        }
        if row == flare_settings::page::machines::ADD_ROW {
            self.machines_button(button);
            return;
        }
        // The host's code dialog's Decline (machine pairing PR 3, rule 1257).
        if row == flare_settings::page::machines::PAIR_ROW {
            if button == flare_settings::page::machines::DECLINE_BUTTON {
                self.pair_decline();
            }
            return;
        }
        // The sharing dialog's buttons (rules 1254 and 1255).
        if row == flare_settings::page::machines::SHARING_ROW {
            if let Some(m) = self.machines.as_mut() {
                m.sharing_button(button);
            }
            self.rebuild();
            return;
        }
        // The CPU temperature helper's Install, Update helper or Remove (rule 1485): the window opens its sheet.
        if row == flare_settings::page::agents::TEMP_HELPER_ROW {
            (self.deps.post)(crate::appctl::UiMsg::TempHelper(
                crate::temp_helper::TempMsg::Button(button.to_string()),
            ));
            return;
        }
        if row == flare_settings::page::mods::FOLDER_ROW && button == "open" {
            if let Some(m) = &self.mods {
                (self.deps.open_path)(&m.dir());
            }
            return;
        }
        if row == INSTALL_ROW && button == "file" {
            if let Some(m) = &self.mods {
                m.install_file();
            }
            return;
        }
        if row == URL_ROW && matches!(button, "url" | "submit") {
            if let Some(m) = &self.mods {
                m.install_url(self.plugin_url.trim());
            }
            return;
        }
        if row == "agent-keys" && button == flare_settings::page::terminal::HOTKEYS_BUTTON {
            self.open_keys();
            return;
        }
        if let Some(id) = row.strip_prefix(SWITCH_PREFIX) {
            if button == flare_settings::page::mods::INFO_BUTTON {
                self.open_sheet(id);
                return;
            }
            if let Some(m) = &self.mods {
                match button {
                    "update" => m.update(id),
                    "remove" => m.remove(id),
                    _ => {}
                }
            }
            return;
        }
        if crate::dictation_ctl::owns_row(row) {
            if crate::dictation_ctl::page_button(row, button) {
                self.refresh_if_visible();
            }
            return;
        }
        if row == "app-icon" && button == flare_settings::app_icon::RESTART_BUTTON {
            self.restart_shell();
            return;
        }
        if row == "slint" {
            if flare_term::web_url::is_web_url(button) {
                (self.deps.open_path)(Path::new(button));
            }
            return;
        }
        self.event(Event::Button {
            row: row.to_string(),
            button: button.to_string(),
        });
    }

    /// The Machines page's add row and its dialog (machine pairing PR 1, rule 1251): a press on the row opens the
    /// dialog, Cancel closes it, Add checks the machine and saves it once it answered.
    fn machines_button(&mut self, button: &str) {
        use flare_settings::page::machines::{ADD_BUTTON, CANCEL_BUTTON, OPEN_BUTTON};
        let Some(m) = self.machines.as_mut() else {
            return;
        };
        match button {
            OPEN_BUTTON => m.open_form(),
            CANCEL_BUTTON => m.cancel_form(),
            ADD_BUTTON | "submit" => m.submit(),
            _ => return,
        }
        self.rebuild();
    }

    /// What the Select menu offers for the Machines page's dialog: its Machine drop-down (the SSH hosts in the code font,
    /// then "Type an address"). None for any other row (a machine's ⋯ menu is a row action menu, rule 1281).
    fn machines_select(&self, row: &str) -> Option<(String, Vec<flare_settings::page::Opt>)> {
        use flare_settings::page::machines::ADD_ROW;
        let m = self.machines.as_ref()?;
        if row != ADD_ROW {
            return None;
        }
        let info = m.info();
        let mono = self
            .weak
            .upgrade()
            .map(|a| {
                a.global::<crate::SettingsFixed>()
                    .get_font_mono()
                    .to_string()
            })
            .unwrap_or_default();
        Some((
            info.add.pick.clone(),
            machine_choice_opts(&info.nearby, &info.ssh_hosts, &mono),
        ))
    }

    // ---- a row's action menu (rule 1281) ---------------------------------------------------------------

    /// Opens a machine's ⋯ menu: the shared ContextMenu dropped from the button (`anchor`: its x, y, width and
    /// height), its right edge on the button's, Test then Remove; a computer that reaches this one has no link to test
    /// from here, so Remove alone (rule 1260). Any other row opens nothing.
    fn row_menu_open(&mut self, row: &str, anchor: [f64; 4]) {
        use flare_settings::page::machines::{INCOMING_PREFIX, MACHINE_PREFIX};
        if row.starts_with(flare_settings::page::accounts::ACCOUNT_PREFIX) {
            self.account_menu_open(row, anchor);
            return;
        }
        if row == flare_settings::page::accounts::ADD_ROW {
            self.accounts_add_menu(anchor);
            return;
        }
        let Some(id) = row.strip_prefix(MACHINE_PREFIX) else {
            return;
        };
        if self.machines.is_none() {
            return;
        }
        let Some(app) = self.weak.upgrade() else {
            return;
        };
        self.close_select();
        let rows = crate::menus_ui::machine_action_rows(id.starts_with(INCOMING_PREFIX));
        let b = app.global::<SettingsBridge>();
        let model: Vec<crate::MenuRow> = crate::appctl::menu_model(&rows);
        b.set_row_menu_rows(slint::ModelRc::new(slint::VecModel::from(model)));
        b.set_row_menu_row(row.into());
        b.set_row_menu_x((anchor[0] + anchor[2]) as f32);
        b.set_row_menu_y(anchor[1] as f32);
        b.set_row_menu_foot((anchor[1] + anchor[3]) as f32);
        b.set_row_menu_open(true);
        self.row_menu = Some((row.to_string(), rows.into_iter().map(|(_, c)| c).collect()));
    }

    /// A pick in a row's action menu: the choice of the row picked, handed to the Machines page.
    fn row_menu_picked(&mut self, index: i32) {
        let Some((row, choices)) = self.row_menu.take() else {
            return;
        };
        self.close_row_menu();
        if let Some(choice) = usize::try_from(index).ok().and_then(|i| choices.get(i))
            && !self.accounts_chosen(&row, choice)
        {
            self.machines_chosen(&row, choice);
        }
    }

    /// An account's ⋯ menu (rule 1540): words only, a rule before a red "Remove account".
    fn account_menu_open(&mut self, row: &str, anchor: [f64; 4]) {
        use flare_settings::page::accounts::{REMOVE, choice_label, parse_row_id};
        let Some(hub) = self.accounts.clone() else {
            return;
        };
        let Some((ai, id)) = parse_row_id(row) else {
            return;
        };
        let Some(r) = hub
            .borrow()
            .info()
            .rows
            .into_iter()
            .find(|r| r.ai == ai && r.id == id)
        else {
            return;
        };
        let Some(app) = self.weak.upgrade() else {
            return;
        };
        self.close_select();
        let choices = r.menu();
        let model: Vec<crate::MenuRow> = choices
            .iter()
            .map(|c| crate::MenuRow {
                group: *c == REMOVE,
                danger: *c == REMOVE,
                ..crate::appctl::menu_row(&crate::menus_ui::MenuRowData::plain(choice_label(c)))
            })
            .collect();
        let b = app.global::<SettingsBridge>();
        b.set_row_menu_rows(slint::ModelRc::new(slint::VecModel::from(model)));
        b.set_row_menu_row(row.into());
        b.set_row_menu_x((anchor[0] + anchor[2]) as f32);
        b.set_row_menu_y(anchor[1] as f32);
        b.set_row_menu_foot((anchor[1] + anchor[3]) as f32);
        b.set_row_menu_open(true);
        self.row_menu = Some((row.to_string(), choices));
    }

    fn close_row_menu(&mut self) {
        self.row_menu = None;
        if let Some(app) = self.weak.upgrade() {
            let b = app.global::<SettingsBridge>();
            b.set_row_menu_open(false);
            b.set_row_menu_row("".into());
        }
    }

    /// A pick in the Machines page's Select menu or a machine's ⋯ menu: true when it was one.
    fn machines_chosen(&mut self, row: &str, id: &str) -> bool {
        use flare_settings::page::machines::{ADD_ROW, MACHINE_PREFIX, REMOVE_CHOICE, TEST_CHOICE};
        let Some(m) = self.machines.as_mut() else {
            return false;
        };
        if row == ADD_ROW {
            m.set_pick(id);
        } else if let Some(machine) = row.strip_prefix(MACHINE_PREFIX) {
            match id {
                TEST_CHOICE => m.test(machine),
                REMOVE_CHOICE => m.remove(machine),
                _ => {}
            }
        } else {
            return false;
        }
        self.rebuild();
        true
    }

    fn save_clicked(&mut self, id: &str) {
        // The theme section's heading holds its Save changes since the theme row became a menu (rule 1751).
        let from = if id == "term-theme" || id == "theme" {
            SaveFrom::Theme
        } else {
            SaveFrom::MarkColours
        };
        self.event(Event::SaveChanges { from });
    }

    /// The Dictation page's one-line question: 0 Cancel, 1 Download.
    fn dict_ask_answered(&mut self, n: i32) {
        if crate::dictation_ctl::page_ask_answer(n == 1) {
            self.refresh_if_visible();
        }
    }

    fn ask_answered(&mut self, n: i32) {
        let answer = match n {
            1 => AskAnswer::Discard,
            2 => AskAnswer::SaveAsCustom,
            _ => AskAnswer::Cancel,
        };
        self.ask_open = false;
        if let Some(app) = self.weak.upgrade() {
            app.global::<SettingsBridge>().set_ask_open(false);
        }
        self.event(Event::Ask { answer });
        self.rebuild();
    }

    // ---- colour codes, the popover and the dropper (PickerCtl owns the session) ------------------------

    /// What the colour row (or editor well) `id` holds now.
    fn colour_info(
        built: Option<&Built>,
        look: &LookStore,
        id: &str,
        in_editor: bool,
    ) -> Option<RowColour> {
        if in_editor {
            return Self::well_info(look, id);
        }
        let row = flare_settings::page::row_of(&built?.model, id)?;
        match &row.control {
            Control::Colour {
                value,
                range,
                alpha_disabled,
            } => Some(RowColour {
                label: row.label.clone(),
                value: value.clone(),
                stored: row.reset.then(|| value.clone()),
                range: *range,
                alpha_disabled: *alpha_disabled,
            }),
            // A window colour menu's Custom (rule 1756): the same session over the colour in force.
            Control::ColourMenu { value, range, .. } => Some(RowColour {
                label: row.label.clone(),
                value: value.clone(),
                stored: row.reset.then(|| value.clone()),
                range: *range,
                alpha_disabled: false,
            }),
            _ => None,
        }
    }

    /// A well of the theme editor: its colour in force and what the draft stores.
    fn well_info(look: &LookStore, key: &str) -> Option<RowColour> {
        let draft = look.draft()?;
        let drawn = resolve_custom_theme(&draft, None);
        let (label, value, stored, alpha_max) = match key {
            "bg" => (
                "Background".to_string(),
                draft.bg.clone(),
                Some(draft.bg.clone()),
                1.0,
            ),
            "fg" => (
                "Foreground".to_string(),
                draft.fg.clone(),
                Some(draft.fg.clone()),
                1.0,
            ),
            "cursor" => (
                "Cursor".to_string(),
                draft.cursor.clone(),
                Some(draft.cursor.clone()),
                1.0,
            ),
            "selection" => (
                "Selection".to_string(),
                draft
                    .selection
                    .clone()
                    .unwrap_or_else(|| drawn.selection_background.clone()),
                draft.selection.clone(),
                254.0 / 255.0,
            ),
            k => {
                let i = ANSI_KEYS.iter().position(|a| *a == k)?;
                (
                    k.to_string(),
                    draft.ansi[i]
                        .clone()
                        .unwrap_or_else(|| unset_ansi(&drawn, i)),
                    draft.ansi[i].clone(),
                    1.0,
                )
            }
        };
        Some(RowColour {
            label,
            value,
            stored,
            // The theme's Background is a colour only (owner, 2026-10-13: a colour never makes the window
            // see-through; the window is solid), so its popover has no Alpha bar.
            range: flare_theme::colour_contrast::AlphaRange {
                alpha: key != "bg",
                alpha_min: 0.0,
                alpha_max,
            },
            alpha_disabled: key == "bg",
        })
    }

    /// Runs `f` against the picker with its world, applies the events it produced, redraws the
    /// popover and keeps the 16 ms frame timer running only while a write is queued.
    fn picker_do<R>(&mut self, f: impl FnOnce(&mut PickerCtl, &PickerCtx) -> R) -> Option<R> {
        let app = self.weak.upgrade()?;
        let scale = Self::scale_of(&app);
        let size = app.window().size();
        let window = (
            f64::from(size.width) / scale,
            f64::from(size.height) / scale,
        );
        let built = &self.built;
        let look = &self.deps.look;
        let lookup =
            |id: &str, in_editor: bool| Self::colour_info(built.as_ref(), look, id, in_editor);
        let ctx = PickerCtx {
            prefs: &self.deps.prefs,
            window,
            scale,
            lookup: &lookup,
            seam: crate::e2e::global().dialog_seam(
                &["FLARE_E2E", "_PICK_COLOUR"].concat(),
                "cancel",
                |v| flare_win::eyedrop::pick_seam(Some(v)).is_some(),
            ),
            post: &self.deps.post,
        };
        let r = f(&mut self.picker, &ctx);
        let events = self.picker.take_events();
        let editor = events.iter().any(|e| matches!(e, Event::EditorSet { .. }));
        for e in events {
            self.event(e);
        }
        if editor {
            self.rebuild();
        }
        self.push_picker(&app);
        self.picker_frames();
        Some(r)
    }

    fn picker_frames(&mut self) {
        if !self.picker.needs_frame() {
            self.picker_timer.stop();
            return;
        }
        if self.picker_timer.running() {
            return;
        }
        let me = self.me.clone();
        self.picker_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(16),
            move || {
                if let Some(rc) = me.upgrade()
                    && let Ok(mut c) = rc.try_borrow_mut()
                {
                    c.picker_do(|p, _| p.frame());
                }
            },
        );
    }

    fn picker_open(&mut self, id: &str, in_editor: bool, anchor: [f64; 4]) {
        let rect = Rect {
            x: anchor[0],
            y: anchor[1],
            w: anchor[2],
            h: anchor[3],
        };
        // A swatch that moved under its open popover reports the same way, marked so it is not a press.
        if let Some(app) = self.weak.upgrade()
            && app.global::<crate::PickerOpening>().get_reanchor()
        {
            self.picker_do(|p, ctx| p.reanchor(id, in_editor, rect, ctx));
            return;
        }
        self.close_select();
        self.close_row_menu();
        // The keys are the popover's now: the pencil stops waiting for them (rule 1195).
        self.drop_pencil_wait();
        self.picker_do(|p, ctx| p.open(id, in_editor, rect, ctx));
    }

    /// The button that opened the theme editor (Edit all colours) asks for the keys for 600 ms after the editor
    /// closes (`pencil-pending`, app.slint), and a button made in that time takes them from its `init` (rule 1763).
    /// A picker opened or a tab switch in that time ends the wait, or the page the return rebuilds took the keys
    /// from the picker that came back with it, and the popover shut on `focus-left` (rule 1195).
    fn drop_pencil_wait(&self) {
        if let Some(app) = self.weak.upgrade() {
            app.global::<SettingsBridge>().set_pencil_pending(false);
        }
    }

    /// The popover's properties on the bridge, and the editor wells' open marks.
    fn push_picker(&self, app: &AppWindow) {
        let b = app.global::<SettingsBridge>();
        let Some(v) = self.picker.view(&self.deps.prefs) else {
            b.set_picker_open(false);
            return;
        };
        b.set_picker_x(v.x as f32);
        b.set_picker_y(v.y as f32);
        b.set_picker_label(v.label.as_str().into());
        b.set_picker_hue(v.hue as f32);
        b.set_picker_sat(v.sat as f32);
        b.set_picker_val(v.val as f32);
        b.set_picker_alpha(v.alpha as f32);
        b.set_picker_solid(rgba_colour(&v.solid));
        b.set_picker_start(rgba_colour(&v.start));
        b.set_picker_now(rgba_colour(&v.now));
        b.set_picker_hue_colour(rgba_colour(&v.hue_colour));
        b.set_picker_alpha_on(v.alpha_on);
        b.set_picker_alpha_disabled(v.alpha_disabled);
        b.set_picker_dropper_on(v.dropper_on);
        b.set_picker_format(v.format.into());
        b.set_picker_sv_text(v.sv_text.as_str().into());
        b.set_picker_hue_text(v.hue_text.as_str().into());
        b.set_picker_alpha_text(v.alpha_text.as_str().into());
        b.set_picker_sv_now(v.sv_now);
        b.set_picker_hue_now(v.hue_now);
        b.set_picker_alpha_now(v.alpha_now);
        b.set_picker_open(true);
    }

    fn colour_edited(&mut self, id: &str, text: &str) {
        self.picker.field_edited(id, text);
    }

    fn colour_committed(&mut self, id: &str) {
        self.picker_do(|p, ctx| p.field_committed(id, ctx));
        self.rebuild();
    }

    fn colour_escape(&mut self, id: &str) {
        if self.picker.field_escape(id) {
            self.rebuild();
        }
    }

    fn well_edited(&mut self, key: &str, text: &str) {
        self.well_drafts
            .entry(key.to_string())
            .or_default()
            .edit(text);
    }

    fn well_committed(&mut self, key: &str) {
        // The same value and alpha range as the popover's: the Background takes no alpha, the
        // Selection stops at 254/255, and an unset Selection is compared with the colour drawn.
        let Some(info) = Self::well_info(&self.deps.look, key) else {
            return;
        };
        let (value, range) = (info.value, info.range);
        let stored = self
            .well_drafts
            .remove(key)
            .and_then(|mut f| f.commit(&value, &range));
        if let Some(stored) = stored {
            self.event(Event::EditorSet {
                key: key.to_string(),
                value: Some(stored),
            });
        }
        self.rebuild();
    }

    // ---- the Select menu -------------------------------------------------------------------------------

    fn select_open(&mut self, row: &str, anchor: [f64; 4]) {
        let Some(app) = self.weak.upgrade() else {
            return;
        };
        self.close_row_menu();
        let mine = self.machines_select(row);
        let Some(built) = self.built.as_ref() else {
            return;
        };
        let (value, options) = if let Some((v, o)) = &mine {
            (v, o)
        } else {
            let Some(r) = flare_settings::page::row_of(&built.model, row) else {
                return;
            };
            // The language picker, the microphone's picker and the window colour menus open the same menu.
            let (Control::Select { value, options }
            | Control::Mic { value, options, .. }
            | Control::ColourMenu {
                pick: value,
                options,
                ..
            }) = &r.control
            else {
                return;
            };
            (value, options)
        };
        let scale = Self::scale_of(&app);
        let size = app.window().size();
        let window = (
            f64::from(size.width) / scale,
            f64::from(size.height) / scale,
        );
        let content = options.len() as f64 * OPTION_H + MENU_PAD;
        let (x, y, h) = place_menu_at(
            Rect {
                x: anchor[0],
                y: anchor[1],
                w: anchor[2],
                h: anchor[3],
            },
            anchor[2],
            content,
            window,
            MENU_MAX_H,
            scale,
        );
        let b = app.global::<SettingsBridge>();
        b.set_select_options(options_of(options));
        b.set_select_value(value.as_str().into());
        b.set_select_row(row.into());
        b.set_select_x(x as f32);
        b.set_select_y(y as f32);
        b.set_select_w(anchor[2] as f32);
        b.set_select_h(h as f32);
        b.set_select_open(true);
        self.select_row = row.to_string();
        self.select_anchor = anchor;
    }

    fn select_chosen(&mut self, id: &str) {
        let row = std::mem::take(&mut self.select_row);
        self.close_select();
        if self.machines_chosen(&row, id) {
            return;
        }
        if !row.is_empty() {
            self.event(Event::Choose {
                row: row.clone(),
                option: id.to_string(),
            });
            self.keys_back_to(&row);
        }
    }

    /// Up or Down (`dir` -1 or 1) on a closed select (rule 1804): the option before or after the pick is chosen,
    /// as a pick in its menu would be. Nothing past either end, and a window colour menu steps over Custom (it opens
    /// the full picker).
    fn select_step(&mut self, row: &str, dir: i32) {
        let Some(next) = self.built.as_ref().and_then(|built| {
            let r = flare_settings::page::row_of(&built.model, row)?;
            let (value, options, custom) = match &r.control {
                Control::Select { value, options } | Control::Mic { value, options, .. } => {
                    (value, options, false)
                }
                Control::ColourMenu { pick, options, .. } => (pick, options, true),
                _ => return None,
            };
            step_option(options, value, dir, custom)
        }) else {
            return;
        };
        self.event(Event::Choose {
            row: row.to_string(),
            option: next,
        });
        self.keys_back_to(row);
    }

    /// The row a pick or a step rebuilt takes the keys back, so Up and Down go on from it (rule 1804). Not while
    /// the pick opened something that has the keys itself: the colour picker or a question.
    fn keys_back_to(&mut self, row: &str) {
        if let Some(app) = self.weak.upgrade() {
            let b = app.global::<SettingsBridge>();
            if !b.get_picker_open() && !b.get_ask_open() {
                b.set_keys_row(row.into());
            }
        }
    }

    fn close_select(&mut self) {
        self.select_row.clear();
        if let Some(app) = self.weak.upgrade() {
            let b = app.global::<SettingsBridge>();
            b.set_select_open(false);
            b.set_select_row("".into());
        }
    }

    // ---- Find a setting --------------------------------------------------------------------------------

    fn find_edited(&mut self, text: &str) {
        self.find.set_query(text);
        self.rebuild();
    }

    fn find_key(&mut self, word: &str) {
        let Some(key) = key_of(word) else { return };
        match self.find.field_key(key) {
            FieldOut::Consumed => {
                if let Some(app) = self.weak.upgrade() {
                    app.global::<SettingsBridge>().set_find_text("".into());
                }
                self.rebuild();
            }
            FieldOut::PassThrough => {}
            FieldOut::Mark(_) => {
                self.rebuild();
                if let Some(app) = self.weak.upgrade() {
                    app.invoke_settings_focus_list();
                }
            }
            FieldOut::Choose(i) => self.choose(i),
        }
    }

    fn hit_key(&mut self, word: &str) {
        let Some(key) = key_of(word) else { return };
        match self.find.list_key(key) {
            ListOut::Consumed => {}
            ListOut::Mark(_) => self.rebuild(),
            ListOut::ToField => {
                self.rebuild();
                if let Some(app) = self.weak.upgrade() {
                    app.invoke_settings_focus_find();
                }
            }
            ListOut::Choose(i) => self.choose(i),
            ListOut::Clear => {
                if let Some(app) = self.weak.upgrade() {
                    app.global::<SettingsBridge>().set_find_text("".into());
                    app.invoke_settings_focus_find();
                }
                self.rebuild();
            }
        }
    }

    /// An arrow on the rail: the walk goes from the item that has the keys (t), which is not
    /// always the chosen page: Down Down from the first item reaches the third before Enter chooses.
    fn rail_key(&mut self, word: &str, at: i32) {
        let Some(key) = key_of(word) else { return };
        let cur = usize::try_from(at).unwrap_or(0);
        if let Some(next) = rail_key(cur, PAGES.len(), key)
            && let Some(app) = self.weak.upgrade()
        {
            app.invoke_settings_focus_rail(next as i32);
            // The rail item clears the request itself once it has taken the focus.
        }
    }

    /// Chooses result `i`: switch page, clear the query, rebuild, then scroll to the row and flash it.
    fn choose(&mut self, i: usize) {
        let Some(chosen) = self.find.choose(i) else {
            return;
        };
        self.page = page_static(&chosen.page);
        if let Some(app) = self.weak.upgrade() {
            let b = app.global::<SettingsBridge>();
            b.set_find_text("".into());
            b.set_scroll_y(0.0);
        }
        self.rebuild();
        self.watch = Some(FlashWatch::new(
            (self.deps.clock)(),
            &chosen.id,
            chosen.section_id.as_deref(),
        ));
        self.poll_watch();
    }

    /// One look for the chosen row. The row may be drawn late (the shell list), so it is polled.
    fn poll_watch(&mut self) {
        let now = (self.deps.clock)();
        if self.built.is_none() || self.watch.is_none() {
            // Nothing left to look for: the repeating timer must not outlive its watch.
            self.poll_timer.stop();
            return;
        }
        let Some(built) = self.built.as_ref() else {
            return;
        };
        let Some(watch) = self.watch.as_mut() else {
            return;
        };
        let id = watch.id().to_string();
        let row_exists = built
            .layout
            .sections
            .iter()
            .flat_map(|s| s.rows.iter())
            .any(|r| r.block == LayoutBlock::Row && r.id == id);
        let section = watch.section_id().map(str::to_string);
        let section_exists = section
            .as_deref()
            .is_some_and(|s| built.layout.sections.iter().any(|x| x.id == s));
        match watch.poll(now, row_exists, section_exists) {
            FlashStep::Found => {
                self.finish_watch();
                self.scroll_to_row(&id);
                self.start_flash(Some(id.clone()), None);
                if let Some(app) = self.weak.upgrade() {
                    app.global::<SettingsBridge>().set_focus_id(id.into());
                }
            }
            FlashStep::Retry { .. } => {
                let me = self.me.clone();
                if !self.poll_timer.running() {
                    self.poll_timer.start(
                        slint::TimerMode::Repeated,
                        Duration::from_millis(POLL_MS),
                        move || {
                            if let Some(rc) = me.upgrade()
                                && let Ok(mut c) = rc.try_borrow_mut()
                            {
                                c.poll_watch();
                            }
                        },
                    );
                }
            }
            FlashStep::Section => {
                self.finish_watch();
                if let Some(s) = section {
                    self.scroll_to_section(&s);
                    self.start_flash(None, Some(s));
                }
            }
            FlashStep::GiveUp => self.finish_watch(),
        }
    }

    fn finish_watch(&mut self) {
        self.watch = None;
        self.poll_timer.stop();
    }

    fn scroll_to_row(&mut self, id: &str) {
        let Some(app) = self.weak.upgrade() else {
            return;
        };
        let Some(built) = self.built.as_ref() else {
            return;
        };
        let (_, frame_h) = self.frame_size(&app);
        if let Some(y) = scroll_target(&built.layout, id, frame_h) {
            app.global::<SettingsBridge>().set_scroll_y(y as f32);
        }
    }

    fn scroll_to_section(&mut self, id: &str) {
        let Some(app) = self.weak.upgrade() else {
            return;
        };
        let Some(built) = self.built.as_ref() else {
            return;
        };
        let (_, frame_h) = self.frame_size(&app);
        if let Some(s) = built.layout.sections.iter().find(|s| s.id == id) {
            let y = centre_scroll(s.panel_y, s.panel_h, frame_h, built.layout.content_h);
            app.global::<SettingsBridge>().set_scroll_y(y as f32);
        }
    }

    /// Starts the flash: 1.0 held, then eased out over `FLASH_MS`. Under reduced motion there is none.
    fn start_flash(&mut self, row: Option<String>, section: Option<String>) {
        self.flash = Some(FlashRun {
            row,
            section,
            start_ms: (self.deps.clock)(),
        });
        if (self.deps.still)() {
            self.flash = None;
            self.flash_timer.stop();
            self.repaint_rows();
            return;
        }
        self.repaint_rows();
        let me = self.me.clone();
        self.flash_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(16),
            move || {
                if let Some(rc) = me.upgrade()
                    && let Ok(mut c) = rc.try_borrow_mut()
                {
                    c.tick_flash();
                }
            },
        );
    }

    fn tick_flash(&mut self) {
        let done = self
            .flash
            .as_ref()
            .is_none_or(|f| (self.deps.clock)().saturating_sub(f.start_ms) >= FLASH_MS);
        self.repaint_rows();
        if done {
            self.flash = None;
            self.flash_timer.stop();
            self.repaint_rows();
        }
    }

    /// Writes the sections again with the flash as it is now (no page rebuild).
    fn repaint_rows(&mut self) {
        if let Some(app) = self.weak.upgrade() {
            self.push(&app);
        }
    }

    // ---- workers ---------------------------------------------------------------------------------------

    fn start_shell_list(&self) {
        let list = Arc::clone(&self.deps.shell_list);
        let post = Arc::clone(&self.deps.post);
        spawn_worker("flare-shell-list", move || {
            post(UiMsg::Settings(SettingsMsg::ShellList(list())));
        });
    }

    fn ask_verb(&self) {
        let verb = Arc::clone(&self.deps.verb);
        let post = Arc::clone(&self.deps.post);
        self.verb_q.run(move || {
            // sync-ok: runs on this worker thread, never on the UI thread
            post(UiMsg::Settings(SettingsMsg::Verb(verb.status())));
        });
    }
}

/// The three attention colours in force (working, finished, question): the theme's own unless a
/// pick overrides it. The same reading `appctl::compute_marks` makes.
pub fn agent_colours_in_force(prefs: &PrefStore) -> [String; 3] {
    use flare_settings::look::AgentColourState;
    use flare_theme::agent_colours::theme_agent_colours;
    use flare_theme::look::apply_look;
    use flare_theme::resolve::preset_accent;
    let look = LookStore::new(prefs.clone());
    let snap = look.input_snapshot();
    let applied = apply_look(&snap.as_input());
    let accent = preset_accent(
        &applied.theme_id,
        &applied.theme_id,
        snap.custom.as_ref(),
        snap.draft.as_ref(),
    );
    let themed = theme_agent_colours(
        &applied.term,
        accent.as_deref(),
        snap.background.as_deref(),
        snap.accent.as_deref(),
    );
    let pick = |state: AgentColourState, themed: &str| {
        let chosen = look.agent_colour_choice(state);
        if chosen.is_empty() {
            themed.to_string()
        } else {
            chosen
        }
    };
    [
        pick(AgentColourState::Working, &themed.working),
        pick(AgentColourState::Finished, &themed.finished),
        pick(AgentColourState::Question, &themed.question),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_harness::{Harness, SCALES};
    use flare_settings::kv::{Backend, MemoryBackend};
    use flare_settings::new_tab::new_tab_folder;
    use flare_settings::page::{Button, Opt};
    use flare_settings::verb::{FakeDiag, FakeVerb, PendingVerb};
    use flare_settings::window_colours::ACCENT;
    use slint::Model;
    use std::cell::Cell;
    use std::collections::{BTreeSet, VecDeque};
    use std::sync::Mutex;

    /// Rule 1743: an ANSI slot the draft never set shows the colour the terminal draws for it (pt-default's,
    /// through `palette_of`), and stays unset; a set slot shows itself.
    #[test]
    fn an_unset_ansi_well_shows_the_colour_the_terminal_draws() {
        let look = LookStore::new(flare_settings::kv::PrefStore::memory());
        let mut ansi: flare_theme::ansi::PartialAnsi = Default::default();
        ansi[2] = Some("#00aa00".to_string());
        let draft = flare_theme::resolve::CustomPalette {
            bg: "#101010".to_string(),
            fg: "#e0e0e0".to_string(),
            cursor: "#ffcc00".to_string(),
            selection: None,
            ansi,
            accent: None,
        };
        look.set_draft(Some(draft.clone()));
        let drawn = crate::chrome_apply::palette_of(&resolve_custom_theme(&draft, None)).ansi[1];
        let red = SettingsCtl::well_info(&look, ANSI_KEYS[1]).expect("the red well");
        assert_eq!(
            red.value,
            format!("#{:02x}{:02x}{:02x}", drawn.r, drawn.g, drawn.b)
        );
        assert_eq!(red.stored, None, "it stays unset");
        let green = SettingsCtl::well_info(&look, ANSI_KEYS[2]).expect("the green well");
        assert_eq!(green.stored.as_deref(), Some("#00aa00"));
    }

    /// A store that remembers every key written to it.
    struct RecBackend {
        inner: MemoryBackend,
        keys: Mutex<BTreeSet<String>>,
    }

    impl Backend for RecBackend {
        fn get(&self, key: &str) -> Option<String> {
            self.inner.get(key)
        }
        fn set(&self, key: &str, value: &str) {
            self.keys
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(key.to_string());
            self.inner.set(key, value);
        }
        fn remove(&self, key: &str) {
            self.keys
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(key.to_string());
            self.inner.remove(key);
        }
    }

    type Queue = Arc<Mutex<VecDeque<UiMsg>>>;

    struct Fx {
        h: Harness<AppWindow>,
        ctl: Rc<RefCell<SettingsCtl>>,
        prefs: PrefStore,
        look: LookStore,
        diag: Rc<FakeDiag>,
        q: Queue,
        clock: Rc<std::cell::Cell<u64>>,
        pick_answer: Rc<RefCell<Option<PathBuf>>>,
        opened: Rc<RefCell<Vec<PathBuf>>>,
        written: Arc<RecBackend>,
    }

    fn fx_with(scale: f32, verb: Arc<dyn ExplorerVerb>) -> Fx {
        fx_with_dictation(
            scale,
            verb,
            Rc::new(crate::dictation_page::DictationPageProvider),
        )
    }

    fn fx_with_dictation(
        scale: f32,
        verb: Arc<dyn ExplorerVerb>,
        dictation: Rc<dyn DictationPage>,
    ) -> Fx {
        let written = Arc::new(RecBackend {
            inner: MemoryBackend::new(),
            keys: Mutex::new(BTreeSet::new()),
        });
        let prefs = PrefStore::new(written.clone());
        let look = LookStore::new(prefs.clone());
        let q: Queue = Arc::default();
        let post: Post = {
            let q = Arc::clone(&q);
            Arc::new(move |m| {
                q.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push_back(m);
            })
        };
        let diag = Rc::new(FakeDiag::new("C:/logs", false));
        let clock = Rc::new(Cell::new(1_000_u64));
        let pick_answer: Rc<RefCell<Option<PathBuf>>> = Rc::default();
        let opened: Rc<RefCell<Vec<PathBuf>>> = Rc::default();
        let h = Harness::new(scale, 1000, 640, || AppWindow::new().unwrap());
        h.comp.set_front_kind(1);
        h.advance(0);
        let deps = SettingsDeps {
            prefs: prefs.clone(),
            look: LookStore::new(prefs.clone()),
            diag: diag.clone(),
            verb,
            shell_restart: Arc::new(flare_settings::app_icon::FakeShellRestart::new()),
            dictation,
            pick_folder: {
                let answer = Rc::clone(&pick_answer);
                Rc::new(move |_, done| done(answer.borrow().clone()))
            },
            open_path: {
                let opened = Rc::clone(&opened);
                Rc::new(move |p: &Path| opened.borrow_mut().push(p.to_path_buf()))
            },
            clipboard: Rc::new(|_: &str| {}),
            shell_list: Arc::new(|| vec![("pwsh".to_string(), "PowerShell".to_string())]),
            face_of: Rc::new(|_: &str| String::new()),
            theme_colours: Rc::new(|| ThemeColours {
                accent: "#fe8f34".into(),
                background: "#101010".into(),
                secondary: "#181818".into(),
                surface: "#181818".into(),
            }),
            agent_colours: Rc::new(|| ["#111111".into(), "#222222".into(), "#333333".into()]),
            post,
            version: "1.2.3".to_string(),
            copyright: "Copyright 2026".to_string(),
            e2e: true,
            clock: {
                let c = Rc::clone(&clock);
                Rc::new(move || c.get())
            },
            still: Rc::new(|| false),
        };
        let ctl = SettingsCtl::new(&h.comp, deps);
        ctl.borrow_mut().show();
        Fx {
            h,
            ctl,
            prefs,
            look,
            diag,
            q,
            clock,
            pick_answer,
            opened,
            written,
        }
    }

    fn fx() -> Fx {
        fx_with(1.0, Arc::new(FakeVerb::new(VerbState::Off)))
    }

    impl Fx {
        fn b(&self) -> SettingsBridge<'_> {
            self.h.comp.global::<SettingsBridge>()
        }

        /// Hands every queued message to the controller, as the window's pump does.
        fn pump(&self) -> usize {
            let msgs: Vec<UiMsg> = self
                .q
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .drain(..)
                .collect();
            let n = msgs.len();
            for m in msgs {
                if let UiMsg::Settings(m) = m {
                    self.ctl.borrow_mut().on_msg(m);
                }
            }
            n
        }

        /// Waits (up to 3 s) for the workers' two answers, then pumps them.
        fn settle_workers(&self) {
            let start = std::time::Instant::now();
            let mut got = 0;
            while got < 2 && start.elapsed() < Duration::from_secs(3) {
                got += self.pump();
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn tick(&self, ms: u64) {
            self.clock.set(self.clock.get() + ms);
            self.h.advance(ms);
        }

        fn page(&self, id: &str) {
            self.b().invoke_page_chosen(id.into());
        }

        fn sections(&self) -> Vec<SetSection> {
            self.b().get_sections().iter().collect()
        }

        fn row(&self, id: &str) -> Option<SetRow> {
            self.sections()
                .iter()
                .flat_map(|s| s.rows.iter())
                .find(|r| r.id == id)
        }
    }

    // ---- the pure mappers ------------------------------------------------------------------------

    fn model_row(control: Control) -> RowModel {
        RowModel {
            id: "tab-layout",
            icon: "layout",
            label: "Label".to_string(),
            sub: "Sub".to_string(),
            warn: false,
            off: false,
            tap: false,
            row_tip: "Tip".to_string(),
            control,
            reset: true,
            buttons: vec![Button {
                id: "mark",
                label: "Mark".to_string(),
                alt: Some("Marked".to_string()),
                off: false,
                ..Button::default()
            }],
            logo: None,
        }
    }

    #[test]
    fn to_slint_maps_every_control_kind() {
        let drafts = HashMap::new();
        let ctx = RowCtx {
            format: ColourFormat::Hex,
            drafts: &drafts,
            hair: 1.0,
            flash_row: None,
            flash_section: None,
            flash: 0.0,
        };
        let opts = vec![Opt {
            id: "a".into(),
            name: "A".into(),
            face: "Cascadia Mono".into(),
            vendor: String::new(),
            ..Default::default()
        }];
        let range = flare_theme::colour_contrast::AlphaRange::default();
        let cases: Vec<(Control, SetKind)> = vec![
            (Control::None, SetKind::None),
            (Control::Pill("claude".into()), SetKind::Pill),
            (Control::Switch { on: true }, SetKind::Switch),
            (
                Control::Segmented {
                    value: "a".into(),
                    options: opts.clone(),
                },
                SetKind::Segmented,
            ),
            (
                Control::Select {
                    value: "a".into(),
                    options: opts.clone(),
                },
                SetKind::Select,
            ),
            (
                Control::Slider {
                    value: 30,
                    max: 70,
                    text: "30%".into(),
                    disabled: true,
                },
                SetKind::Slider,
            ),
            (
                Control::Stepper {
                    value: 5,
                    min: 1,
                    max: 30,
                },
                SetKind::Stepper,
            ),
            (
                Control::Colour {
                    value: "#fe8f34".into(),
                    range,
                    alpha_disabled: false,
                },
                SetKind::Colour,
            ),
            (
                Control::Save {
                    dirty: true,
                    title: "Save changes".into(),
                },
                SetKind::Save,
            ),
        ];
        for (control, kind) in cases {
            let row = to_slint_row(&model_row(control.clone()), 58.0, 58.0, &ctx);
            assert_eq!(row.kind, kind, "{control:?}");
            assert_eq!(control_kind(&control), kind);
            assert_eq!(row.id, "tab-layout");
            assert_eq!(row.label, "Label");
            assert_eq!(row.sub_tip, "Sub");
            assert_eq!(row.row_tip, "Tip");
            assert!(row.reset);
            assert_eq!(row.buttons.row_count(), 1);
            let b = row.buttons.row_data(0).unwrap();
            assert!(b.alt);
            assert_eq!(b.label_alt, "Marked");
        }
        let r = to_slint_row(&model_row(Control::Switch { on: true }), 0.0, 58.0, &ctx);
        assert!(r.on);
        let r = to_slint_row(&model_row(Control::Pill("claude".into())), 0.0, 58.0, &ctx);
        assert_eq!(r.value, "claude");
        let r = to_slint_row(
            &model_row(Control::Select {
                value: "a".into(),
                options: opts,
            }),
            0.0,
            58.0,
            &ctx,
        );
        assert_eq!(r.value, "a");
        assert_eq!(r.options.row_data(0).unwrap().face, "Cascadia Mono");
        let r = to_slint_row(
            &model_row(Control::Slider {
                value: 30,
                max: 70,
                text: "30%".into(),
                disabled: true,
            }),
            0.0,
            58.0,
            &ctx,
        );
        assert_eq!((r.num, r.num_max), (30, 70));
        assert_eq!(r.num_text, "30%");
        assert!(r.off, "a disabled slider is an off row");
        let r = to_slint_row(
            &model_row(Control::Colour {
                value: "#fe8f34".into(),
                range,
                alpha_disabled: false,
            }),
            0.0,
            58.0,
            &ctx,
        );
        assert_eq!(r.code, "#fe8f34");
        assert_eq!(r.colour, slint::Color::from_rgb_u8(0xfe, 0x8f, 0x34));
        assert!(!r.code_wide);
        let r = to_slint_row(
            &model_row(Control::Save {
                dirty: true,
                title: "Save changes".into(),
            }),
            0.0,
            58.0,
            &ctx,
        );
        assert!(r.save_dirty);
        assert_eq!(r.save_title, "Save changes");
    }

    #[test]
    fn a_colour_code_follows_the_format() {
        let drafts = HashMap::new();
        let ctx = RowCtx {
            format: ColourFormat::Rgba,
            drafts: &drafts,
            hair: 1.0,
            flash_row: None,
            flash_section: None,
            flash: 0.0,
        };
        let r = to_slint_row(
            &model_row(Control::Colour {
                value: "#fe8f34".into(),
                range: flare_theme::colour_contrast::AlphaRange::default(),
                alpha_disabled: false,
            }),
            0.0,
            58.0,
            &ctx,
        );
        assert_eq!(r.code, "rgba(254, 143, 52, 1)");
        assert!(r.code_wide);
    }

    // ---- pages and the store ---------------------------------------------------------------------

    #[test]
    fn the_page_resets_to_appearance_only_when_the_settings_tab_is_closed() {
        let f = fx();
        f.page("agents");
        assert_eq!(f.ctl.borrow().current_page(), "agents");
        f.ctl.borrow_mut().hide();
        f.ctl.borrow_mut().show();
        assert_eq!(f.ctl.borrow().current_page(), "agents");
        f.ctl.borrow_mut().on_settings_tab(false);
        f.ctl.borrow_mut().show();
        assert_eq!(f.ctl.borrow().current_page(), "appearance");
        assert_eq!(f.b().get_page_title(), "Appearance");
    }

    #[test]
    fn the_page_is_not_saved() {
        let f = fx();
        f.page("agents");
        f.page("about");
        f.ctl.borrow_mut().on_settings_tab(false);
        let keys = f.written.keys.lock().unwrap().clone();
        assert!(keys.iter().all(|k| !k.to_lowercase().contains("page")));
        assert!(keys.is_empty(), "choosing pages stored {keys:?}");
    }

    /// Rule 1532: the Git info switch ungreys its tick list, and a tick's press (a row id outside the row table) writes
    /// its own key and redraws the line.
    #[test]
    fn the_git_info_switch_and_a_tick_write_their_keys_and_redraw() {
        let f = fx();
        f.page("appearance");
        let tick = f.row("git-pr").expect("the tick list is drawn");
        assert!(
            tick.on && tick.off,
            "ticked and greyed while the switch is off"
        );
        // A greyed tick takes no press.
        f.b().invoke_row_switch("git-pr".into(), false);
        assert_eq!(f.prefs.get("flare.sidebar.git.pr"), None);
        f.b().invoke_row_switch("git-info".into(), true);
        assert_eq!(f.prefs.get("flare.sidebar.git").as_deref(), Some("1"));
        // The stored key posts the page's redraw.
        f.pump();
        assert!(!f.row("git-pr").unwrap().off);
        f.b().invoke_row_switch("git-pr".into(), false);
        assert_eq!(f.prefs.get("flare.sidebar.git.pr").as_deref(), Some("0"));
        f.pump();
        let tick = f.row("git-pr").unwrap();
        assert!(!tick.on);
        assert_eq!(tick.block, crate::BlockKind::Tick);
        assert!(f.row("git-push").unwrap().on);
    }

    #[test]
    fn a_switch_event_writes_through_the_owning_module() {
        let f = fx();
        f.page("terminal");
        f.b().invoke_row_switch("agent-guard".into(), false);
        assert_eq!(f.prefs.get("flare.window.agentGuard").as_deref(), Some("0"));
    }

    #[test]
    fn a_theme_pick_while_dirty_opens_the_question_and_cancel_changes_nothing() {
        let f = fx();
        // An unsaved mark colour asks; a window colour pick alone would not (rule 1775).
        ACCENT.set(&f.prefs, Some("#112233"));
        f.look
            .set_agent_colour(flare_settings::look::AgentColourState::Working, "#123456");
        let before = f.look.theme_id();
        let target = flare_theme::listed::LISTED_THEMES
            .iter()
            .map(|id| id.to_string())
            .find(|id| *id != before)
            .unwrap();
        let pick = |id: &str| {
            f.b()
                .invoke_select_open_request("term-theme".into(), 600.0, 200.0, 200.0, 32.0);
            f.b().invoke_select_chosen(id.into());
        };
        pick(&target);
        assert!(f.b().get_ask_open(), "the question opens");
        assert_eq!(f.look.theme_id(), before, "nothing changed yet");
        f.b().invoke_ask_answered(0);
        assert!(!f.b().get_ask_open());
        assert_eq!(f.look.theme_id(), before, "Cancel changes nothing");
        // Discard lands the pick, and the window colour pick stays.
        pick(&target);
        f.b().invoke_ask_answered(1);
        assert_eq!(f.look.theme_id(), target);
        assert_eq!(ACCENT.get(&f.prefs).as_deref(), Some("#112233"));
    }

    #[test]
    fn the_shell_section_appears_when_the_list_arrives() {
        let f = fx();
        f.page("terminal");
        assert!(f.row("term-shell").is_none(), "no list yet");
        f.settle_workers();
        assert!(f.row("term-shell").is_some(), "the Shell section is drawn");
    }

    #[test]
    fn choose_folder_uses_the_picker_seam_and_stores_the_answer() {
        let f = fx();
        f.page("terminal");
        *f.pick_answer.borrow_mut() = Some(PathBuf::from("C:/Work"));
        f.b()
            .invoke_row_button("newtab-mode".into(), "choose-folder".into());
        f.pump();
        assert!(new_tab_folder(&f.prefs).contains("Work"));
    }

    #[test]
    fn a_cancelled_folder_pick_stores_nothing() {
        let f = fx();
        f.page("terminal");
        *f.pick_answer.borrow_mut() = None;
        f.b()
            .invoke_row_button("newtab-mode".into(), "choose-folder".into());
        f.pump();
        assert!(f.written.keys.lock().unwrap().is_empty());
    }

    #[test]
    fn the_verb_row_is_checking_with_windows_with_the_pending_backend() {
        let f = fx_with(1.0, Arc::new(PendingVerb));
        f.page("terminal");
        f.settle_workers();
        let r = f.row("explorer-verb").expect("the row is drawn");
        assert_eq!(r.sub, "Checking with Windows.");
        assert!(r.off);
    }

    #[test]
    fn the_verb_switch_asks_a_worker_and_the_answer_redraws_the_row() {
        let f = fx_with(1.0, Arc::new(FakeVerb::new(VerbState::Off)));
        f.page("terminal");
        f.settle_workers();
        assert!(!f.row("explorer-verb").unwrap().on);
        f.b().invoke_row_switch("explorer-verb".into(), true);
        f.settle_workers();
        assert!(f.row("explorer-verb").unwrap().on);
    }

    /// A verb whose "on" is slow, so an unserialised second request overtakes the first.
    struct SlowOnVerb {
        state: Mutex<VerbState>,
    }

    impl ExplorerVerb for SlowOnVerb {
        fn status(&self) -> VerbState {
            *self.state.lock().unwrap()
        }
        fn set(&self, on: bool) -> VerbState {
            if on {
                std::thread::sleep(Duration::from_millis(150));
            }
            let next = if on { VerbState::On } else { VerbState::Off };
            *self.state.lock().unwrap() = next;
            next
        }
    }

    #[test]
    fn two_quick_verb_toggles_run_in_order_so_the_last_request_wins() {
        let verb = Arc::new(SlowOnVerb {
            state: Mutex::new(VerbState::Off),
        });
        let f = fx_with(1.0, verb.clone());
        f.page("terminal");
        f.settle_workers();
        f.b().invoke_row_switch("explorer-verb".into(), true);
        f.b().invoke_row_switch("explorer-verb".into(), false);
        let start = std::time::Instant::now();
        let mut got = 0;
        while got < 2 && start.elapsed() < Duration::from_secs(5) {
            got += f.pump();
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(300));
        f.pump();
        assert_eq!(
            verb.status(),
            VerbState::Off,
            "the registry follows the last request"
        );
        assert!(
            !f.row("explorer-verb").unwrap().on,
            "the marker follows the registry"
        );
    }

    #[test]
    fn mark_says_marked_for_1200_ms() {
        let f = fx();
        f.page("diagnostics");
        let alt = |f: &Fx| f.row("diag-mark").unwrap().buttons.row_data(0).unwrap().alt;
        assert!(!alt(&f));
        f.b().invoke_row_button("diag-mark".into(), "mark".into());
        assert_eq!(f.diag.marks(), 1);
        assert!(alt(&f), "Marked");
        f.tick(1199);
        f.h.advance(0);
        f.tick(1);
        assert!(!alt(&f), "back to Mark after 1200 ms");
    }

    #[test]
    fn the_open_folder_button_opens_the_log_folder() {
        let f = fx();
        f.page("diagnostics");
        f.b().invoke_row_button("diag-folder".into(), "open".into());
        assert_eq!(f.opened.borrow().as_slice(), &[PathBuf::from("C:/logs")]);
    }

    #[test]
    fn the_diagnostics_flag_file_is_read_when_settings_shows_not_on_every_rebuild() {
        let f = fx();
        let at_show = f.diag.reads();
        // A slider rebuilds per step: no file read.
        for _ in 0..10 {
            f.ctl.borrow_mut().rebuild();
        }
        assert_eq!(f.diag.reads(), at_show, "a rebuild reads no file");
        f.page("diagnostics");
        assert!(!f.row("diag-verbose").unwrap().on);
        f.b().invoke_row_switch("diag-verbose".into(), true);
        assert!(
            f.row("diag-verbose").unwrap().on,
            "the switch shows what was stored"
        );
        let after_switch = f.diag.reads();
        f.ctl.borrow_mut().rebuild();
        assert_eq!(f.diag.reads(), after_switch);
        f.ctl.borrow_mut().hide();
        f.ctl.borrow_mut().show();
        assert_eq!(
            f.diag.reads(),
            after_switch + 1,
            "showing Settings reads it again"
        );
    }

    // ---- Find a setting --------------------------------------------------------------------------

    fn first_hit_row(f: &Fx, query: &str) -> String {
        f.b().invoke_find_edited(query.into());
        assert!(f.b().get_searching());
        let hit = f.b().get_hits().row_data(0).expect("a result");
        hit.id.to_string()
    }

    #[test]
    fn a_chosen_result_switches_page_scrolls_to_the_row_and_flashes_it() {
        let f = fx();
        let id = first_hit_row(&f, "face");
        let page = flare_settings::rows::row(&id).unwrap().page;
        f.b().invoke_hit_chosen(0);
        assert_eq!(f.ctl.borrow().current_page(), page);
        assert!(!f.b().get_searching() || f.b().get_find_text().is_empty());
        let expected = {
            let c = f.ctl.borrow();
            let (_, h) = c.frame_size(&f.h.comp);
            scroll_target(&c.built.as_ref().unwrap().layout, &id, h).unwrap_or(0.0) as f32
        };
        assert!((f.b().get_scroll_y() - expected).abs() < 0.01);
        let r = f.row(&id).expect("the row is drawn");
        assert!((r.flash - 1.0).abs() < 1e-6, "the flash starts at full");
        f.tick(1400);
        let r = f.row(&id).unwrap();
        assert!(r.flash.abs() < 1e-6, "the flash is over after 1400 ms");
    }

    #[test]
    fn a_late_row_is_polled_then_the_section_flashes() {
        let f = fx();
        f.page("terminal");
        // The Shell section is not drawn until the list arrives: its row is polled for.
        f.b().invoke_find_edited("shell".into());
        let idx = (0..f.b().get_hits().row_count())
            .find(|i| f.b().get_hits().row_data(*i).unwrap().id == "term-shell")
            .expect("the shell row is found");
        f.b().invoke_hit_chosen(idx as i32);
        assert!(f.ctl.borrow().watch.is_some(), "still looking");
        f.settle_workers();
        f.tick(60);
        assert!(f.ctl.borrow().watch.is_none(), "found once drawn");
        assert!(f.row("term-shell").unwrap().flash > 0.0);
        // A row that never comes: the section flashes instead.
        f.tick(1500);
        f.page("appearance");
        {
            let mut c = f.ctl.borrow_mut();
            let now = (c.deps.clock)();
            c.watch = Some(FlashWatch::new(now, "no-such-row", Some("window")));
            c.poll_watch();
        }
        f.tick(3100);
        let rows: Vec<SetRow> = f
            .sections()
            .iter()
            .find(|s| s.id == "window")
            .unwrap()
            .rows
            .iter()
            .collect();
        assert!(rows.iter().all(|r| r.flash > 0.0), "the section flashes");
    }

    #[test]
    fn leaving_the_page_stops_the_poll_of_a_late_row() {
        let f = fx();
        f.page("terminal");
        f.b().invoke_find_edited("shell".into());
        let idx = (0..f.b().get_hits().row_count())
            .find(|i| f.b().get_hits().row_data(*i).unwrap().id == "term-shell")
            .expect("the shell row is found");
        f.b().invoke_hit_chosen(idx as i32);
        assert!(f.ctl.borrow().watch.is_some(), "still looking");
        assert!(f.ctl.borrow().poll_timer.running(), "the poll runs");
        // The user goes to another page before the row is drawn.
        f.page("appearance");
        assert!(f.ctl.borrow().watch.is_none());
        assert!(
            !f.ctl.borrow().poll_timer.running(),
            "the poll timer outlived its watch"
        );
        // Closing the Settings tab stops a watch the same way.
        f.page("terminal");
        f.ctl.borrow_mut().watch = Some(FlashWatch::new(1_000, "no-such-row", None));
        f.ctl.borrow_mut().poll_watch();
        assert!(f.ctl.borrow().poll_timer.running());
        f.ctl.borrow_mut().on_settings_tab(false);
        assert!(!f.ctl.borrow().poll_timer.running());
    }

    #[test]
    fn typing_in_a_code_field_is_not_clobbered_by_a_rebuild() {
        // The Appearance page's colours are menus now (rule 1754): the Agents page keeps code fields.
        let f = fx();
        f.ctl
            .borrow()
            .deps
            .look
            .set_agent_indicator(flare_settings::look::AgentIndicator::Minimal);
        f.page("agents");
        f.b()
            .invoke_colour_edited("agent-color".into(), "#12".into());
        f.ctl.borrow_mut().rebuild();
        assert_eq!(f.row("agent-color").unwrap().code, "#12");
        // Escape drops the draft and shows the colour again.
        f.b().invoke_colour_escape("agent-color".into());
        assert_ne!(f.row("agent-color").unwrap().code, "#12");
    }

    #[test]
    fn a_typed_colour_commits_on_enter() {
        let f = fx();
        f.b()
            .invoke_colour_edited("window-accent".into(), "#112233".into());
        f.b().invoke_colour_committed("window-accent".into());
        assert_eq!(ACCENT.get(&f.prefs).as_deref(), Some("#112233"));
    }

    #[test]
    fn escape_closes_overlays_in_order() {
        let f = fx();
        let b = f.b();
        // Everything open at once.
        f.ctl.borrow_mut().ask_open = true;
        b.set_ask_open(true);
        let id = f.look.theme_id();
        f.ctl.borrow_mut().event(Event::WallEdit { id });
        b.invoke_colour_swatch("window-accent".into(), 300.0, 100.0, 36.0, 24.0);
        assert!(b.get_picker_open());
        b.set_select_open(true);
        assert!(f.ctl.borrow_mut().escape(), "the question first");
        assert!(!b.get_ask_open());
        let drafted = |f: &Fx| f.ctl.borrow().deps.look.draft().is_some();
        assert!(drafted(&f), "the editor is still open");
        assert!(f.ctl.borrow_mut().escape(), "then the editor");
        assert!(!drafted(&f));
        assert!(b.get_picker_open());
        assert!(f.ctl.borrow_mut().escape(), "then the picker");
        assert!(!b.get_picker_open());
        assert!(b.get_select_open());
        assert!(f.ctl.borrow_mut().escape(), "then the select");
        assert!(!b.get_select_open());
        assert!(!f.ctl.borrow_mut().escape(), "nothing left: the host's");
    }

    #[test]
    fn the_swatch_opens_the_popover_and_escape_puts_the_theme_back() {
        let f = fx();
        let b = f.b();
        b.invoke_colour_swatch("window-accent".into(), 300.0, 100.0, 36.0, 24.0);
        assert!(b.get_picker_open());
        assert_eq!(b.get_picker_label().as_str(), "Accent colour");
        b.invoke_picker_hue_moved(0.7, false);
        f.ctl.borrow_mut().picker_do(|p, _| p.frame());
        assert!(ACCENT.get(&f.prefs).is_some(), "the drag was written");
        b.invoke_picker_escape();
        assert!(!b.get_picker_open());
        assert_eq!(ACCENT.get(&f.prefs), None, "back to following the theme");
    }

    #[test]
    fn a_typed_code_follows_the_popovers_alpha_rules() {
        let f = fx();
        let id = f.look.theme_id();
        f.ctl.borrow_mut().event(Event::WallEdit { id });
        let draft = || f.ctl.borrow().deps.look.draft().expect("an open draft");
        // Background takes no alpha: a half-clear code does not make the draft see-through.
        f.ctl.borrow_mut().well_edited("bg", "#ff000080");
        f.ctl.borrow_mut().well_committed("bg");
        let bg = draft().bg;
        assert!(
            bg.eq_ignore_ascii_case("#ff0000") || bg.eq_ignore_ascii_case("#ff0000ff"),
            "background kept alpha: {bg}"
        );
        // Selection stops at 254/255.
        f.ctl.borrow_mut().well_edited("selection", "#ffffffff");
        f.ctl.borrow_mut().well_committed("selection");
        let sel = draft().selection.expect("a stored selection");
        assert!(
            sel.to_lowercase().ends_with("fe"),
            "selection alpha above the cap: {sel}"
        );
    }

    #[test]
    fn retyping_the_drawn_selection_does_not_pin_it() {
        let f = fx();
        let id = f.look.theme_id();
        f.ctl.borrow_mut().event(Event::WallEdit { id });
        let info = SettingsCtl::well_info(&f.look, "selection").expect("a well");
        if f.look.draft().unwrap().selection.is_some() {
            return; // this theme pins a selection already: nothing to follow
        }
        f.ctl.borrow_mut().well_edited("selection", &info.value);
        f.ctl.borrow_mut().well_committed("selection");
        assert!(
            f.look.draft().unwrap().selection.is_none(),
            "the shown colour was retyped: it still follows the theme"
        );
    }

    #[test]
    fn a_scale_change_at_the_same_logical_size_lays_the_page_out_again() {
        let mut f = fx();
        assert_eq!(f.ctl.borrow().built.as_ref().map(|b| b.scale), Some(1.0));
        let before = f.ctl.borrow().rebuilds;
        // A move to a 150% monitor: the logical size stays, only the scale moves.
        f.h.rescale(1.5);
        f.h.advance(0);
        assert!(f.ctl.borrow().rebuilds > before, "the page was not rebuilt");
        assert_eq!(f.ctl.borrow().built.as_ref().map(|b| b.scale), Some(1.5));
    }

    #[test]
    fn only_one_rebuild_per_turn_for_many_store_changes() {
        let f = fx();
        f.settle_workers();
        let before = f.ctl.borrow().rebuilds;
        for on in [false, true, false, true, false] {
            flare_settings::agent_prefs::set_agent_guard(&f.prefs, on);
        }
        f.look.set_font_pct(110);
        f.look.set_font_pct(120);
        // Only the store's Changed posts are counted: a worker's late answer (the shell list, the verb
        // status) can still land in the queue on a slow runner, and it is not a rebuild request.
        let changed = |f: &Fx| {
            f.q.lock()
                .unwrap()
                .iter()
                .filter(|m| matches!(m, UiMsg::Settings(SettingsMsg::Changed)))
                .count()
        };
        assert_eq!(changed(&f), 1, "one message for seven changes");
        f.pump();
        assert_eq!(f.ctl.borrow().rebuilds, before + 1);
        // After the rebuild the next change posts again.
        f.look.set_font_pct(130);
        assert_eq!(changed(&f), 1);
    }

    #[test]
    fn settings_never_writes_a_key_the_pages_do_not_name() {
        let f = fx();
        f.settle_workers();
        *f.pick_answer.borrow_mut() = Some(PathBuf::from("C:/Work"));
        for page in ["appearance", "terminal", "agents", "diagnostics", "about"] {
            f.page(page);
            let rows: Vec<SetRow> = f.sections().iter().flat_map(|s| s.rows.iter()).collect();
            for r in rows {
                let id = r.id.to_string();
                match r.kind {
                    SetKind::Switch => {
                        f.b().invoke_row_switch(id.as_str().into(), true);
                        f.b().invoke_row_switch(id.as_str().into(), false);
                    }
                    SetKind::Segmented | SetKind::Select => {
                        for o in r.options.iter() {
                            f.b().invoke_row_choose(id.as_str().into(), o.id.clone());
                        }
                    }
                    SetKind::Slider => f.b().invoke_row_slide(id.as_str().into(), 20),
                    SetKind::Stepper => {
                        f.b().invoke_row_slide(id.as_str().into(), 20);
                        f.b().invoke_row_text(id.as_str().into(), "7".into());
                    }
                    SetKind::Colour => {
                        f.b()
                            .invoke_colour_edited(id.as_str().into(), "#336699".into());
                        f.b().invoke_colour_committed(id.as_str().into());
                        f.b().invoke_row_reset(id.as_str().into());
                    }
                    SetKind::Save => f.b().invoke_save_clicked(id.as_str().into()),
                    _ => {}
                }
                for b in r.buttons.iter() {
                    f.b().invoke_row_button(id.as_str().into(), b.id.clone());
                }
            }
            for s in f.sections() {
                if s.action_save {
                    f.b().invoke_save_clicked(s.id.clone());
                }
            }
        }
        let allowed: BTreeSet<String> = all_rows()
            .flat_map(|r| r.keys.iter().map(|k| (*k).to_string()))
            .chain(HELP_KEYS.iter().map(|k| (*k).to_string()))
            .chain([CUSTOM_KEY.to_string(), CUSTOM_COLOURS_KEY.to_string()])
            .collect();
        let written = f.written.keys.lock().unwrap().clone();
        let stray: Vec<&String> = written.iter().filter(|k| !allowed.contains(*k)).collect();
        assert!(stray.is_empty(), "keys no row names: {stray:?}");
        assert!(!written.is_empty(), "the tour wrote something");
    }

    // ---- the Dictation page's controls (M8 Task 25) -------------------------------------------------

    use crate::dictation_ctl::fixture::{fake_store, install_store, model_now, pump_until};

    /// The Settings tab on the Dictation page, over the real provider, a fake store and no microphone.
    /// Returns what must outlive the page: the store's temp folder and the fetch count.
    fn fx_dict(
        scale: f32,
        urls: [&str; 3],
    ) -> (Fx, tempfile::TempDir, Arc<std::sync::atomic::AtomicUsize>) {
        let (store, dir, calls) = fake_store(urls);
        install_store(store);
        let f = fx_with_dictation(
            scale,
            Arc::new(FakeVerb::new(VerbState::Off)),
            Rc::new(crate::dictation_page::DictationPageProvider),
        );
        f.page("dictation");
        (f, dir, calls)
    }

    fn switch_dictation_on(f: &Fx) {
        f.b().invoke_row_switch("dictation-enabled".into(), true);
    }

    #[test]
    fn the_dictation_page_draws_every_card_and_every_control_at_every_scale() {
        for scale in SCALES {
            let (f, _dir, _calls) = fx_dict(scale, ["a", "b", "c"]);
            let sections = f.sections();
            let ids: Vec<String> = sections.iter().map(|s| s.id.to_string()).collect();
            for want in ["dictation", "listening", "while", "models", "anywhere"] {
                assert!(
                    ids.iter().any(|i| i == want),
                    "scale {scale}: no {want} card in {ids:?}"
                );
            }
            let models = sections
                .iter()
                .find(|s| s.id == "models")
                .expect("the models card");
            let kinds: Vec<SetRow> = models.rows.iter().collect();
            assert_eq!(
                kinds.len(),
                flare_dictation::catalog::visible_models().len(),
                "scale {scale}: one block per model"
            );
            for r in &kinds {
                assert_eq!(r.block, SlintBlock::Model);
                assert!(
                    r.h >= 64.0 - 1e-3,
                    "scale {scale}: {} is {} high",
                    r.id,
                    r.h
                );
                for v in [r.y, r.h] {
                    let d = v * scale;
                    assert!(
                        (d - d.round()).abs() < 1e-3,
                        "scale {scale}: {} edge {v}",
                        r.id
                    );
                }
                assert!(!r.vendor.is_empty() && !r.size_text.is_empty(), "{}", r.id);
            }
            let key = f.row("dictation-hotkey").expect("the key row");
            assert_eq!(key.kind, SetKind::Key);
            // The system's own words: "Ctrl+Win" on Windows, Control+Command in the Mac's symbols.
            let default_text = if cfg!(target_os = "macos") {
                "\u{2303}\u{2318}"
            } else {
                "Ctrl+Win"
            };
            assert_eq!(key.value, default_text);
            assert!(!key.reset && !key.capturing);
            let mic = f.row("dictation-mic").expect("the microphone row");
            assert_eq!(mic.kind, SetKind::Mic);
            assert_eq!(
                mic.options.row_data(0).expect("System default first").name,
                "System default"
            );
            let lang = f.row("dictation-language").expect("the language row");
            assert_eq!(lang.kind, SetKind::Select);
            assert!(!lang.limited);
        }
    }

    #[test]
    fn a_key_captured_from_the_page_is_stored_and_drawn() {
        let (f, _dir, _calls) = fx_dict(1.0, ["a", "b", "c"]);
        switch_dictation_on(&f);
        f.b()
            .invoke_row_button("dictation-hotkey".into(), "capture".into());
        let row = f.row("dictation-hotkey").unwrap();
        assert!(
            row.capturing && !row.reset,
            "the field waits and offers no Reset meanwhile"
        );
        // The window's key path takes the next keys; a lone Right Alt is taken on its release.
        let ev = |pressed: bool| {
            let e = flare_term::keys::KeyEvent::new("Alt", "AltRight")
                .ctrl()
                .alt();
            if pressed { e } else { e.released() }
        };
        let keys = crate::dictation_ctl::DictationKeys;
        assert!(keys.feed_key(&ev(true), false, &|| None));
        assert!(keys.feed_key(&ev(false), true, &|| None));
        let row = f.row("dictation-hotkey").unwrap();
        let right_alt = if cfg!(target_os = "macos") {
            "Right Option"
        } else {
            "Right Alt"
        };
        assert_eq!(row.value, right_alt, "the page shows the new key");
        assert!(!row.capturing);
        assert!(row.reset, "a key that is not the default offers Reset");
        assert!(
            f.written
                .keys
                .lock()
                .unwrap()
                .contains("flare.dictation.hotkey")
        );
        // Reset puts the default back.
        f.b()
            .invoke_row_button("dictation-hotkey".into(), "reset".into());
        let row = f.row("dictation-hotkey").unwrap();
        let default_text = if cfg!(target_os = "macos") {
            "\u{2303}\u{2318}"
        } else {
            "Ctrl+Win"
        };
        assert_eq!((row.value.as_str(), row.reset), (default_text, false));
    }

    #[test]
    fn the_switch_and_the_choices_of_the_page_write_and_undim_the_rows() {
        let (f, _dir, _calls) = fx_dict(1.0, ["a", "b", "c"]);
        assert!(
            f.row("dictation-mic").unwrap().off,
            "off dims every row under the switch"
        );
        switch_dictation_on(&f);
        assert_eq!(f.prefs.get("flare.dictation.enabled").as_deref(), Some("1"));
        assert!(!f.row("dictation-mic").unwrap().off);
        f.b()
            .invoke_row_choose("dictation-mode".into(), "toggle".into());
        assert_eq!(
            f.prefs.get("flare.dictation.mode").as_deref(),
            Some("toggle")
        );
        assert_eq!(f.row("dictation-mode").unwrap().value, "toggle");
        f.b()
            .invoke_row_choose("dictation-language".into(), "no".into());
        assert_eq!(f.row("dictation-language").unwrap().value, "no");
        // The microphone picker opens the one menu and its choice writes.
        crate::dictation_ctl::fixture::set_mics(&[("mic-1", "Headset")]);
        f.b().invoke_page_chosen("terminal".into());
        f.page("dictation");
        let mic = f.row("dictation-mic").unwrap();
        assert_eq!(mic.options.row_count(), 2);
        f.b()
            .invoke_select_open_request("dictation-mic".into(), 300.0, 200.0, 168.0, 32.0);
        assert!(f.b().get_select_open());
        assert_eq!(f.b().get_select_options().row_count(), 2);
        f.b().invoke_select_chosen("mic-1".into());
        assert_eq!(f.prefs.get("flare.dictation.mic").as_deref(), Some("mic-1"));
        assert_eq!(f.row("dictation-mic").unwrap().value, "mic-1");
    }

    #[test]
    fn a_limited_model_makes_the_language_row_limited_and_keeps_the_stored_language() {
        let (f, _dir, _calls) = fx_dict(1.0, ["a", "b", "c"]);
        switch_dictation_on(&f);
        f.b()
            .invoke_row_choose("dictation-language".into(), "no".into());
        f.prefs.set("flare.dictation.model", "parakeet-v3");
        f.pump();
        let lang = f.row("dictation-language").unwrap();
        assert!(lang.limited, "the model picks its own language");
        assert_eq!(lang.value, "auto");
        assert_eq!(
            lang.row_tip,
            flare_dictation::catalog::LIMITED_LANGUAGES_TEXT
        );
        assert_eq!(
            f.prefs.get("flare.dictation.language").as_deref(),
            Some("no"),
            "the stored language is untouched"
        );
        f.prefs.set("flare.dictation.model", "base");
        f.pump();
        let lang = f.row("dictation-language").unwrap();
        assert!(!lang.limited);
        assert_eq!(lang.value, "no", "and comes back on a Whisper model");
    }

    #[test]
    fn a_download_of_a_limited_model_asks_in_one_line_and_the_answer_decides() {
        let (f, _dir, calls) = fx_dict(1.0, ["a", "b", "c"]);
        switch_dictation_on(&f);
        let n = || calls.load(std::sync::atomic::Ordering::SeqCst);
        f.b()
            .invoke_row_button("parakeet-v3".into(), "download".into());
        assert!(f.b().get_dict_ask_open(), "Download on Parakeet asks first");
        assert_eq!(
            f.b().get_dict_ask_text(),
            flare_dictation::catalog::LIMITED_LANGUAGES_TEXT
        );
        assert_eq!(n(), 0, "nothing downloads while it asks");
        assert_eq!(f.row("parakeet-v3").unwrap().state, "absent");
        f.b().invoke_dict_ask_answered(0);
        assert!(!f.b().get_dict_ask_open());
        assert_eq!(n(), 0);
        // Escape, with no Slint control holding it, is Cancel too.
        f.b()
            .invoke_row_button("parakeet-v3".into(), "download".into());
        assert!(f.b().get_dict_ask_open());
        assert!(f.ctl.borrow_mut().escape());
        assert!(!f.b().get_dict_ask_open());
        // Download starts it; the first model anyone downloads becomes the one in use.
        f.b()
            .invoke_row_button("parakeet-v3".into(), "download".into());
        f.b().invoke_dict_ask_answered(1);
        assert!(!f.b().get_dict_ask_open());
        pump_until("the download", || model_now() == "parakeet-v3");
        let row = f.row("parakeet-v3").unwrap();
        assert_eq!(row.state, "active");
        assert_eq!(row.badge, "Active");
        assert_eq!(row.buttons.row_count(), 1);
        assert_eq!(row.buttons.row_data(0).unwrap().id, "uninstall");
        assert_eq!(row.button_title, "Delete Parakeet v3 from this PC.");
        // A Whisper model asks nothing.
        f.b().invoke_row_button("base".into(), "download".into());
        assert!(!f.b().get_dict_ask_open());
        pump_until("whisper", || f.row("base").unwrap().state == "installed");
        // Uninstall removes the active model and clears the stored id.
        f.b()
            .invoke_row_button("parakeet-v3".into(), "uninstall".into());
        pump_until("the removal", || model_now().is_empty());
        assert_eq!(f.row("parakeet-v3").unwrap().state, "absent");
    }

    #[test]
    fn the_gpu_disable_button_is_as_wide_as_its_word_and_the_tip_is_a_title() {
        use flare_settings::page::Button;
        use flare_settings::page::dictation::{GpuRow, ModelState};
        let tip = "Turns GPU acceleration off and frees 675 MB of disk space.";
        let g = GpuRow {
            state: ModelState::Installed,
            failure: None,
            badge: Some("Enabled"),
            sub: String::new(),
            buttons: vec![Button {
                id: "disable",
                label: "Disable".to_string(),
                alt: Some(tip.to_string()),
                off: false,
                ..Button::default()
            }],
            title: tip.to_string(),
        };
        let row = to_slint_gpu(&g, 0.0, 64.0);
        let b = row.buttons.row_data(0).unwrap();
        assert_eq!(b.label, "Disable");
        assert_eq!(
            b.label_alt, "",
            "a sentence in label_alt would size the button"
        );
        assert_eq!(row.button_title, tip, "the tip still arrives as the title");
    }

    #[test]
    fn a_failed_download_says_why_and_offers_retry() {
        let (f, _dir, _calls) = fx_dict(1.0, ["fail", "b", "c"]);
        switch_dictation_on(&f);
        f.b().invoke_row_button("base".into(), "download".into());
        pump_until("the failure", || {
            f.row("base").unwrap().sub == "The download failed."
        });
        let row = f.row("base").unwrap();
        assert_eq!(row.state, "absent");
        assert_eq!(row.buttons.row_data(0).unwrap().label, "Retry");
        assert_eq!(
            f.row("small").unwrap().buttons.row_data(0).unwrap().label,
            "Download"
        );
    }

    #[test]
    fn the_test_button_runs_the_meter_and_leaving_the_page_ends_it() {
        let (f, dir, _calls) = fx_dict(1.0, ["a", "b", "c"]);
        crate::dictation_ctl::fixture::silent_mic(dir.path());
        switch_dictation_on(&f);
        let before = flare_dictation::mic::opens_on_this_thread();
        assert_eq!(f.b().get_dict_level(), 0.0);
        f.b()
            .invoke_row_button("dictation-mic".into(), "test".into());
        assert!(f.row("dictation-mic").unwrap().testing);
        assert_eq!(flare_dictation::mic::opens_on_this_thread(), before + 1);
        // Leaving the page lets the microphone go.
        f.b().invoke_page_chosen("terminal".into());
        f.page("dictation");
        assert!(!f.row("dictation-mic").unwrap().testing);
        assert!(!crate::timer_registry::running("dictation.mic-test"));
        assert_eq!(f.b().get_dict_level(), 0.0);
    }

    #[test]
    fn building_and_showing_the_page_opens_no_microphone() {
        let (f, dir, _calls) = fx_dict(1.0, ["a", "b", "c"]);
        crate::dictation_ctl::fixture::silent_mic(dir.path());
        let before = flare_dictation::mic::opens_on_this_thread();
        // The whole page, built with dictation off and on, listed, shown, left and shown again.
        switch_dictation_on(&f);
        let _ = crate::dictation_ctl::page_mics();
        crate::dictation_ctl::page_shown();
        f.b().invoke_page_chosen("terminal".into());
        f.page("dictation");
        crate::dictation_ctl::page_shown();
        assert!(f.row("dictation-mic").is_some());
        assert_eq!(
            flare_dictation::mic::opens_on_this_thread(),
            before,
            "page_data, page_shown and page_mics open nothing"
        );
        // Only the Test button does, once.
        f.b()
            .invoke_row_button("dictation-mic".into(), "test".into());
        assert_eq!(flare_dictation::mic::opens_on_this_thread(), before + 1);
    }

    #[test]
    fn the_models_card_and_the_buttons_follow_the_store_not_the_page() {
        // With dictation off the models card is live: it reads the one store, and nothing is dimmed (F2).
        let (f, _dir, calls) = fx_dict(1.0, ["a", "b", "c"]);
        for r in f
            .sections()
            .iter()
            .filter(|s| s.id == "models")
            .flat_map(|s| s.rows.iter())
        {
            assert_eq!(r.state, "absent", "{}", r.id);
            assert!(!r.off, "{} is live while dictation is off (F2)", r.id);
        }
        let _ = calls;
    }

    // ---- the theme menus (rules 1750 to 1756) ------------------------------------------------------

    /// Rule 1751: the Theme menu opens with the eight themes, each with its dot, Flare picked.
    #[test]
    fn the_theme_menu_opens_with_the_eight_themes() {
        let f = fx();
        let row = f.row("term-theme").expect("the theme row");
        assert_eq!(row.kind, SetKind::Select);
        assert_eq!(row.value, "pt-default");
        f.b()
            .invoke_select_open_request("term-theme".into(), 600.0, 200.0, 200.0, 32.0);
        assert!(f.b().get_select_open());
        let opts = f.b().get_select_options();
        let names: Vec<String> = (0..opts.row_count())
            .filter_map(|i| opts.row_data(i))
            .map(|o| o.name.to_string())
            .collect();
        assert_eq!(
            names,
            [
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
        assert!((0..opts.row_count()).all(|i| opts.row_data(i).is_some_and(|o| o.dot == 2)));
        // A pick lands (over unsaved mark colours it would ask first, and Discard lands it).
        f.b().invoke_select_chosen("paper".into());
        assert!(!f.b().get_select_open());
        if f.b().get_ask_open() {
            f.b().invoke_ask_answered(1);
        }
        f.pump();
        assert_eq!(f.ctl.borrow().deps.look.theme_id(), "paper");
        assert_eq!(f.row("term-theme").expect("the theme row").value, "paper");
    }

    /// Rule 1804: Up and Down on the closed Theme menu step through the themes and stop at either end, and the row
    /// the rebuild drew takes the keys back, after a step and after a pick in the menu.
    #[test]
    fn up_and_down_on_a_closed_select_step_through_its_options() {
        let f = fx();
        let theme = |f: &Fx| {
            f.row("term-theme")
                .expect("the theme row")
                .value
                .to_string()
        };
        let step = |f: &Fx, d: i32| {
            f.b().set_keys_row("".into());
            f.b().invoke_select_step("term-theme".into(), d);
            if f.b().get_ask_open() {
                f.b().invoke_ask_answered(1);
            }
            f.pump();
        };
        assert_eq!(theme(&f), "pt-default");
        step(&f, -1);
        assert_eq!(theme(&f), "pt-default", "nothing before the first");
        step(&f, 1);
        assert_eq!(theme(&f), "pitch");
        assert_eq!(
            f.ctl.borrow().deps.look.theme_id(),
            "pitch",
            "a step lands like a pick"
        );
        assert_eq!(
            f.b().get_keys_row().as_str(),
            "term-theme",
            "the row takes the keys back"
        );
        step(&f, 1);
        assert_eq!(theme(&f), "graphite");
        step(&f, -1);
        assert_eq!(theme(&f), "pitch");
        for _ in 0..10 {
            step(&f, 1);
        }
        assert_eq!(theme(&f), "mist", "nothing past the last");
        f.b().set_keys_row("".into());
        f.b()
            .invoke_select_open_request("term-theme".into(), 600.0, 200.0, 200.0, 32.0);
        f.b().invoke_select_chosen("paper".into());
        if f.b().get_ask_open() {
            f.b().invoke_ask_answered(1);
        }
        f.pump();
        assert_eq!(theme(&f), "paper");
        assert_eq!(
            f.b().get_keys_row().as_str(),
            "term-theme",
            "a pick hands the keys back too"
        );
    }

    #[test]
    fn a_step_skips_custom_and_stops_at_the_ends() {
        let o = |id: &str| flare_settings::page::Opt {
            id: id.into(),
            ..Default::default()
        };
        let opts = [o("a"), o("custom"), o("b")];
        assert_eq!(step_option(&opts, "a", 1, true).as_deref(), Some("b"));
        assert_eq!(step_option(&opts, "a", 1, false).as_deref(), Some("custom"));
        assert_eq!(step_option(&opts, "a", -1, true), None);
        assert_eq!(step_option(&opts, "b", 1, true), None);
        assert_eq!(
            step_option(&opts, "custom", 1, true),
            None,
            "Custom itself does not step"
        );
        assert_eq!(step_option(&opts, "gone", 1, false), None);
    }

    /// Rule 1754: a named colour picked in the menu is stored and painted: the row's dot is its colour.
    #[test]
    fn a_named_colour_from_the_menu_is_stored_and_painted() {
        let f = fx();
        let row = f.row("window-accent").expect("the accent row");
        assert_eq!(row.kind, SetKind::ColourMenu);
        assert_eq!(row.value, "theme");
        f.b()
            .invoke_select_open_request("window-accent".into(), 600.0, 300.0, 200.0, 32.0);
        let opts = f.b().get_select_options();
        assert_eq!(opts.row_count(), 12, "Theme, ten names and Custom");
        assert_eq!(
            opts.row_data(11).map(|o| o.dot),
            Some(3),
            "Custom's rainbow"
        );
        f.b().invoke_select_chosen("blue".into());
        f.pump();
        assert_eq!(
            flare_settings::window_colours::ACCENT
                .get(&f.ctl.borrow().deps.prefs)
                .as_deref(),
            Some("#4a9ff5")
        );
        let row = f.row("window-accent").expect("the accent row");
        assert_eq!(row.value, "blue");
        assert_eq!(row.colour, colour_of("#4a9ff5"));
        assert!(!row.reset, "the menu's Theme item is the reset");
        // Theme clears it again.
        f.b()
            .invoke_select_open_request("window-accent".into(), 600.0, 300.0, 200.0, 32.0);
        f.b().invoke_select_chosen("theme".into());
        f.pump();
        assert_eq!(
            flare_settings::window_colours::ACCENT.get(&f.ctl.borrow().deps.prefs),
            None
        );
        assert_eq!(
            f.row("window-accent").expect("the accent row").value,
            "theme"
        );
    }

    /// Rule 1756: Custom closes the menu and opens the full picker under it, on that row's colour; the picker stays
    /// open once the menu has gone.
    #[test]
    fn custom_in_a_colour_menu_opens_the_picker_under_the_menu() {
        let f = fx();
        f.b()
            .invoke_select_open_request("window-surface".into(), 600.0, 300.0, 200.0, 32.0);
        f.b().invoke_select_chosen("custom".into());
        assert!(!f.b().get_select_open());
        assert!(f.b().get_picker_open(), "the picker opened");
        assert_eq!(f.b().get_picker_label(), "Surface colour");
        f.tick(50);
        f.pump();
        assert!(f.b().get_picker_open(), "the picker stays open");
        assert!(f.b().get_picker_y() >= 300.0, "under the menu's trigger");
    }

    /// Rule 1756: a code typed for a window colour is stored, and its row then shows Custom with the code field.
    #[test]
    fn a_code_typed_for_a_window_colour_is_stored_and_reads_custom() {
        let f = fx();
        f.b()
            .invoke_colour_edited("window-surface".into(), "#5a1f6b".into());
        f.b().invoke_colour_committed("window-surface".into());
        f.pump();
        assert_eq!(
            flare_settings::window_colours::SURFACE
                .get(&f.ctl.borrow().deps.prefs)
                .as_deref(),
            Some("#5a1f6b")
        );
        let row = f.row("window-surface").expect("the surface row");
        assert_eq!(row.value, "custom");
        assert!(row.code.eq_ignore_ascii_case("#5a1f6b"), "{}", row.code);
    }

    // ---- the select menu and every scaling -----------------------------------------------

    #[test]
    fn a_select_opens_where_the_rules_put_it_and_a_choice_writes() {
        let f = fx();
        f.page("terminal");
        f.b()
            .invoke_select_open_request("term-font-family".into(), 600.0, 200.0, 168.0, 32.0);
        assert!(f.b().get_select_open());
        assert_eq!(f.b().get_select_row(), "term-font-family");
        assert!(f.b().get_select_options().row_count() > 1);
        let pick = f.b().get_select_options().row_data(1).unwrap().id;
        f.b().invoke_select_chosen(pick.clone());
        assert!(!f.b().get_select_open());
        assert_eq!(f.look.font_id(), pick.as_str());
    }

    #[test]
    fn every_row_edge_is_a_whole_device_pixel_at_every_scaling() {
        for scale in SCALES {
            let f = fx_with(scale, Arc::new(FakeVerb::new(VerbState::Off)));
            let hair = f64::from(1.0_f32.max(scale.floor()) / scale);
            for page in ["appearance", "terminal", "agents", "diagnostics", "about"] {
                f.page(page);
                for s in f.sections() {
                    let whole = |v: f64| {
                        ((v * f64::from(scale)).round() - v * f64::from(scale)).abs() < 0.03
                    };
                    assert!(whole(f64::from(s.panel_y)), "panel y, {page} at {scale}");
                    assert!(whole(f64::from(s.panel_h)), "panel h, {page} at {scale}");
                    for r in s.rows.iter() {
                        let top = f64::from(s.panel_y) + hair + f64::from(r.y);
                        assert!(whole(top), "row top {} {page} at {scale}", r.id);
                        assert!(whole(f64::from(r.h)), "row h {} {page} at {scale}", r.id);
                    }
                }
            }
        }
    }
}
