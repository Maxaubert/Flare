//! The dictation widget window: the second window that shows for dictate-from-any-app (M8 Task 26).
//!
//! PT's widget (`overlay.ts`, `overlay.css`, `dictateAnywhere.ts` ensure/show/heightFor) is a frameless, transparent,
//! never-focusable window above every window. Flare's is a second Slint window (`ui/dictation_widget.slint`) with the
//! same rules (N18, N19, N20, N23, N32):
//!
//! - Created on first use, never before; shown with `SW_SHOWNOACTIVATE` at the work area's bottom centre on the
//!   monitor under the pointer, at THAT monitor's scale, sized to each face (`widget_size`, 2026-12-15 spec section 7):
//!   the chip's bottom edge always 22 css px above the work area's foot; hidden with `SW_HIDE` (never closed, so the
//!   event loop never sees its last window go).
//! - Never takes focus: the winit attributes ask for an inactive, undecorated, taskbar-less, always-on-top window parked
//!   off every monitor, and the first thing done with the handle (which only exists once the event loop has made the real window, so it is fetched lazily) is `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW |
//!   WS_EX_TOPMOST` (and no `WS_EX_APPWINDOW`). Clicks pass through it (`WS_EX_TRANSPARENT | WS_EX_LAYERED`, set here and not through winit's `set_cursor_hittest`,
//!   whose style rewrite drops `WS_EX_NOACTIVATE` and `WS_EX_TOOLWINDOW`) except while it is picking or offers to try
//!   a failed recording again.
//! - Under `--e2e` it is parked like the main window (M10 D4): it never leaves -32000,-32000, but the bounds it WOULD
//!   have are computed and readable through [`snapshot`].
//! - The faces wear the inks the main window hands over at each outside start (N32), not a theme of their own.
//! - The faces are the Tape chip (tape_chip.slint) and, to pick a tab, picker 09: the chip's box grows into it and
//!   folds back. The window takes the larger size before a grow and the smaller after a fold, so no resize is seen.
//!
//! macOS (rule 1139): the same Slint card in the same winit window, made a floating panel by `win` (through
//! `flare_win::float_panel`): the status-window level on every Space and over full-screen apps, shown with
//! `orderFrontRegardless`, and AppKit's non-activating-panel switch so a click on a row never brings Flare forward
//! (should a system lack it and the click activate Flare, the app that was in front gets the focus back). Digits 1
//! to 9 and Esc pick and cancel through the hook's Carbon hot keys, so the picker never needs the keyboard focus; a
//! click in another app cancels it like Esc. Placed in points at the bottom centre of the visible frame of the
//! screen under the pointer.
//!
//! **[seam]** The plan names `Pick(id)`; the click reaches the controller through `dictation_ctl::widget_pick`.
//! "Visible on every virtual desktop" (PT `setVisibleOnAllWorkspaces`) is a no-op in Electron on Windows too, and
//! Windows offers no documented way to pin a window to all desktops, so it is not done here (listed in the report).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use flare_dictation::route::OverlayRow;
use flare_dictation::service::{OverlayState, Tone};
use flare_dictation::tape::{self, BlobLevel, BlobLook, ChipFace};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::{ChipBlob, DictationWidget, Motion, WidgetItem};

// ---------------------------------------------------------------------------------------------------------------------
// The words and numbers of the widget
// ---------------------------------------------------------------------------------------------------------------------

/// The faces' words: the chip's accessible label and the snapshot's title (`dict.widget` reads them).
pub mod texts {
    pub const LISTENING: &str = "Listening";
    pub const TRANSCRIBING: &str = "Transcribing";
    pub const PICK_TITLE: &str = "Send to";
    /// The label while listening with the engine still starting.
    pub const STARTING: &str = "Starting the speech engine";
    /// The button that sends a failed recording again, here and in the window's toast.
    pub const TRY_AGAIN: &str = "Try again";
}

/// The chip's slot (its bottom edge) sits this many css px above the work area's foot (Part A's widget window),
/// whatever the face, so the chip never moves when the window changes size. The blob's centre is 14 px above it.
pub const ANCHOR: u32 = 22;
/// The blob's window (Max's pick, 2026-12-16): sized once for the largest blob and its glow, so the level never resizes
/// it. The slot's foot is 22 css px above the window's (the window's foot on the work area's), so the glow has 36 px
/// below the centre, and 36 above it; 80 wide.
pub const CHIP_W: u32 = 80;
pub const CHIP_H: u32 = 72;
pub const CHIP_FOOT: u32 = 22;
/// On a flat surface (no alpha) the window is the blob's own square ground: 52 x 52, the slot's foot 11 px up, so the
/// largest blob (24 px of radius and its hairline) fits.
pub const FLAT_W: u32 = 52;
pub const FLAT_H: u32 = 52;
pub const FLAT_FOOT: u32 = 11;
/// A toast's bottom edge sits 8 px above the largest blob (`tape::REACH` above the slot's foot), with 14 px above it
/// for its shadow.
pub const TOAST_GAP: u32 = 8;
pub const TOAST_TOP: u32 = 14;
/// The picker: 256 css px wide, with 28 px each side and above for its shadow, and 22 below (down to the foot).
pub const PICKER_W: u32 = 256;
pub const PICKER_SIDE: u32 = 28;
pub const PICKER_FOOT: u32 = 22;
/// A row is 30 css px, a group line 20; the box adds a 6 px padding and a hairline each side.
pub const ROW_H: u32 = 30;
pub const GROUP_H: u32 = 20;
/// The widest the window grows for a long toast.
pub const MAX_W: u32 = 480;
/// The picker grows out of the chip and folds back in this long; a picked row keeps the picked look before.
pub const MORPH_MS: u64 = 350;
pub const PICKED_MS: u64 = 120;

/// The level meter as the probe reports it, 0.04 to 1 (`max(0.04, min(1, level * 3))`, N19).
pub fn bar_scale(level: f32) -> f32 {
    if !level.is_finite() {
        return 0.04;
    }
    (level * 3.0).clamp(0.04, 1.0)
}

/// One line of the picker, as the card draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// A group's header (its name is in `label`), not a tab.
    pub header: bool,
    pub id: String,
    pub n: u8,
    /// The tab's name as the strip shows it.
    pub label: String,
    /// The tab's folder (the snapshot keeps it; the picker does not draw it).
    pub folder: String,
    /// The AgentIcon kind: 1 Claude, 2 Codex, 3 agy.
    pub agent: u8,
}

/// The AgentIcon kind of a row's agent word (Claude when unknown: PR 1 lists Claude tabs only).
pub fn agent_kind(agent: Option<&str>) -> u8 {
    match agent {
        Some("codex") => 2,
        Some("agy") => 3,
        _ => 1,
    }
}

/// The rows of a picker with a header before each new group (PT: `if (r.group && r.group !== group)`).
pub fn items_of(rows: &[OverlayRow]) -> Vec<Item> {
    let mut out = Vec::with_capacity(rows.len() + 2);
    let mut group: Option<&str> = None;
    for r in rows {
        if let Some(g) = r.group.as_deref()
            && group != Some(g)
        {
            out.push(Item {
                header: true,
                id: String::new(),
                n: 0,
                label: g.to_string(),
                folder: String::new(),
                agent: 0,
            });
        }
        group = r.group.as_deref();
        out.push(Item {
            header: false,
            id: r.id.clone(),
            n: r.n,
            label: r.label.clone(),
            folder: r.folder.clone(),
            agent: agent_kind(r.agent.as_deref()),
        });
    }
    out
}

/// A face, as the card is set to draw it.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    /// 1 listening, 2 transcribing, 3 pick, 4 sending, 5 sent, 6 note (the probe's numbers).
    pub phase: i32,
    /// The face's words: the chip's accessible label ("Listening", "Sent to alpha", a note).
    pub title: String,
    pub starting: bool,
    /// The live words (listening) or the heard words (pick). Never drawn: the chip's description.
    pub text: String,
    /// The meter, 0 to 1.
    pub level: f32,
    pub warn: bool,
    pub items: Vec<Item>,
    /// The chip's face.
    pub chip: ChipFace,
    /// The toast above the chip ("" for none).
    pub toast: String,
    /// The toast has its "Try again" and close buttons, so the window catches clicks.
    pub retry: bool,
}

/// The face of a service state.
pub fn face_of(state: &OverlayState) -> Face {
    let mut f = Face {
        phase: 0,
        title: String::new(),
        starting: false,
        text: String::new(),
        level: 0.0,
        warn: false,
        items: Vec::new(),
        chip: ChipFace::None,
        toast: String::new(),
        retry: false,
    };
    match state {
        OverlayState::Listening {
            text,
            level,
            starting,
        } => {
            f.phase = 1;
            f.title = if *starting {
                texts::STARTING
            } else {
                texts::LISTENING
            }
            .into();
            f.text = text.clone();
            f.level = if level.is_finite() { *level } else { 0.0 };
            f.starting = *starting;
            f.chip = ChipFace::Listening;
        }
        OverlayState::Transcribing => {
            f.phase = 2;
            f.title = texts::TRANSCRIBING.into();
            f.chip = ChipFace::Working;
        }
        OverlayState::Pick { text, rows } => {
            f.phase = 3;
            f.title = texts::PICK_TITLE.into();
            f.text = text.clone();
            f.items = items_of(rows);
            f.chip = ChipFace::Working;
        }
        OverlayState::Sending { to } => {
            f.phase = 4;
            f.title = format!("Sending to {to}");
            f.chip = ChipFace::Working;
        }
        OverlayState::Sent { to } => {
            f.phase = 5;
            f.title = format!("Sent to {to}");
            f.chip = ChipFace::Done;
        }
        OverlayState::Note { message, tone } => {
            f.phase = 6;
            f.title = message.clone();
            f.warn = *tone == Tone::Warn;
            f.chip = ChipFace::of_end(tape::end_of_note(message, f.warn));
            f.toast = tape::toast_of_note(message, f.warn).unwrap_or_default();
        }
        // Drawn like a warning, with the buttons.
        OverlayState::Failed { message } => {
            f.phase = 6;
            f.title = message.clone();
            f.warn = true;
            f.chip = ChipFace::Error;
            f.toast = message.clone();
            f.retry = true;
        }
    }
    f
}

/// Whether showing `next` hands the card the inks of the theme in front (N32): at each outside start, which is the
/// first listening face after anything else, and whenever the card was hidden.
pub fn wants_inks(was_shown: bool, prev: Option<&Face>, next: &Face) -> bool {
    !was_shown || (next.phase == 1 && prev.is_none_or(|p| p.phase != 1))
}

/// The picker box's height in css px: two hairlines and 12 px of padding (counted as 14), 30 per row, 20 per group
/// line. Nine rows of one copy: 284.
pub fn picker_h(items: &[Item]) -> u32 {
    let rows = items.iter().filter(|i| !i.header).count() as u32;
    let groups = items.iter().filter(|i| i.header).count() as u32;
    2 + 12 + ROW_H * rows + GROUP_H * groups
}

/// The window for a face (2026-12-15 spec, section 7), in css px, and the chip's anchor above the window's foot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WidgetSize {
    pub w: u32,
    pub h: u32,
    /// The chip's (or the picker's) bottom edge this far above the window's bottom.
    pub foot: u32,
}

/// A look's own chip window (rule 1690): its size, the slot's foot above the window's (and above the work area's,
/// the anchor), and the reach of its largest body above the slot's foot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChipBox {
    pub w: u32,
    pub h: u32,
    pub foot: u32,
    pub reach: u32,
}

/// The chip's window for a look, see-through or `flat`: the blob's 80 x 72 (52 x 52 flat); a form's square, twice
/// its `ChipLook::cap` (Lava and the Living pill: 192 x 192, the slot's foot 82 px up so the centre has 96 px all
/// round; the round 5 looks 224 x 224 with the foot 98 px up), or twice its `ChipLook::flat_cap` when flat (160 x 160
/// with the foot 66 px up for Lava and the pill).
pub fn chip_box(look: tape::ChipLook, flat: bool) -> ChipBox {
    let reach = look.reach() as u32;
    let half_slot = tape::SLOT as u32 / 2;
    match (look.is_form(), flat) {
        (false, false) => ChipBox {
            w: CHIP_W,
            h: CHIP_H,
            foot: CHIP_FOOT,
            reach,
        },
        (false, true) => ChipBox {
            w: FLAT_W,
            h: FLAT_H,
            foot: FLAT_FOOT,
            reach,
        },
        (true, flat) => {
            let cap = if flat { look.flat_cap() } else { look.cap() } as u32;
            ChipBox {
                w: 2 * cap,
                h: 2 * cap,
                foot: cap - half_slot,
                reach,
            }
        }
    }
}

/// The slot's foot above the work area's foot for a look (rule 1395, per look): 22 px for the blob, so its window's
/// foot is the work area's; a form's window stands on the work area's foot too.
pub fn anchor_of(look: tape::ChipLook) -> u32 {
    if look.is_form() {
        chip_box(look, false).foot
    } else {
        ANCHOR
    }
}

/// The window's size for a face in the blob's look ([`widget_size_for`]).
pub fn widget_size(picker: Option<u32>, toast: Option<(u32, u32)>, flat: bool) -> WidgetSize {
    widget_size_for(tape::ChipLook::Blob, picker, toast, flat)
}

/// The window's size for a face: the look's chip box (the blob's 80 x 72), the box with its toast (`max(box, toast_w +
/// 36)` wide, the toast 8 px above the largest body, at most 480 wide), or the picker (`256 + 56` x `picker_h + 28 +
/// 22`). A flat surface (no alpha) has no room for shadows: the boxes alone.
pub fn widget_size_for(
    look: tape::ChipLook,
    picker: Option<u32>,
    toast: Option<(u32, u32)>,
    flat: bool,
) -> WidgetSize {
    let cb = chip_box(look, flat);
    match (picker, flat) {
        (Some(ph), false) => WidgetSize {
            w: PICKER_W + 2 * PICKER_SIDE,
            h: ph + PICKER_SIDE + PICKER_FOOT,
            foot: PICKER_FOOT,
        },
        (Some(ph), true) => WidgetSize {
            w: PICKER_W,
            h: ph,
            foot: 0,
        },
        (None, false) => match toast {
            Some((tw, th)) => WidgetSize {
                w: (tw + 36).clamp(cb.w, MAX_W),
                h: (cb.foot + cb.reach + TOAST_GAP + th + TOAST_TOP).max(cb.h),
                foot: cb.foot,
            },
            None => WidgetSize {
                w: cb.w,
                h: cb.h,
                foot: cb.foot,
            },
        },
        (None, true) => match toast {
            Some((tw, th)) => WidgetSize {
                w: tw.clamp(cb.w, MAX_W),
                h: (cb.foot + cb.reach + TOAST_GAP + th).max(cb.h),
                foot: cb.foot,
            },
            None => WidgetSize {
                w: cb.w,
                h: cb.h,
                foot: cb.foot,
            },
        },
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Where it sits
// ---------------------------------------------------------------------------------------------------------------------

/// A rectangle in device pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// The widget's rectangle on a monitor: `work` is the monitor's work area, `scale` its scaling, `size` the face's
/// window. Every face shares one anchor on the monitor, in whole device pixels (rule 1395): the chip's centre on
/// `work.x + work.w / 2` and its bottom edge `round(anchor * scale)` above the work area's foot. The window is an even
/// number of device pixels wide, so its centre (where the card centres the chip, the toast and the picker) is a whole
/// pixel, and its foot sits `round(foot * scale)` under the anchor ([`foot_css`] hands the card the same rounding). A
/// window taller than the work area is capped to it and its top kept on the monitor (the pick list then scrolls, rule
/// 1344).
///
/// `anchor` is the look's own (`anchor_of`): the slot's foot in css px above the work area's.
pub fn bounds_at(work: Bounds, scale: f64, size: WidgetSize, anchor: u32) -> Bounds {
    let w = (f64::from(size.w) * scale).round() as i32;
    let w = w + (w & 1);
    let h = ((f64::from(size.h) * scale).round() as i32).min(work.h.max(0));
    let anchor = (f64::from(anchor) * scale).round() as i32;
    let foot = (f64::from(size.foot) * scale).round() as i32;
    let x = work.x + work.w.div_euclid(2) - w / 2;
    let y = (work.y + work.h - anchor + foot - h).max(work.y);
    Bounds { x, y, w, h }
}

/// The face's foot as the card draws it, in css px: `size.foot` rounded to whole device pixels the way
/// [`bounds_at`] rounds it, so the chip's bottom edge lands on the anchor's pixel at every scale.
pub fn foot_css(scale: f64, size: WidgetSize) -> f32 {
    if scale <= 0.0 {
        return size.foot as f32;
    }
    ((f64::from(size.foot) * scale).round() / scale) as f32
}

/// The monitor under the pointer: its work area and scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Display {
    pub work: Bounds,
    pub scale: f64,
}

// ---------------------------------------------------------------------------------------------------------------------
// The inks
// ---------------------------------------------------------------------------------------------------------------------

/// The theme in front, as the chip and the picker wear it (2026-12-15 spec, section 7): every colour a theme token,
/// the failed agent colour for the error face, and whether the theme is light (the shadows and the flame's tone).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Inks {
    pub surface: slint::Color,
    pub divider: slint::Color,
    pub line: slint::Color,
    pub text: slint::Color,
    pub text_soft: slint::Color,
    pub dim: slint::Color,
    pub icon: slint::Color,
    pub accent: slint::Color,
    pub accent_hi: slint::Color,
    pub accent_ink: slint::Color,
    pub failed: slint::Color,
    pub light: bool,
}

/// Dresses the card in a theme's inks.
pub fn apply_inks(c: &DictationWidget, i: Inks) {
    c.set_surface(i.surface);
    c.set_divider(i.divider);
    c.set_line(i.line);
    c.set_ink(i.text);
    c.set_text_soft(i.text_soft);
    c.set_dim(i.dim);
    c.set_icon_ink(i.icon);
    c.set_accent(i.accent);
    c.set_accent_hi(i.accent_hi);
    c.set_accent_ink(i.accent_ink);
    c.set_failed(i.failed);
    c.set_light(i.light);
}

/// The inks of the main window's theme now.
pub fn inks_of(app: &crate::AppWindow) -> Inks {
    let t = app.global::<crate::Theme>();
    Inks {
        surface: t.get_side_flat(),
        divider: t.get_divider(),
        line: t.get_line(),
        text: t.get_text(),
        text_soft: t.get_text_soft(),
        dim: t.get_dim(),
        icon: t.get_icon(),
        accent: t.get_accent(),
        accent_hi: t.get_accent_hi(),
        accent_ink: t.get_accent_ink(),
        failed: app.get_dict_failed(),
        light: t.get_light(),
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The window
// ---------------------------------------------------------------------------------------------------------------------

/// True while the widget's window is being made, so the one attributes hook knows whose attributes it is given.
static CREATING: AtomicBool = AtomicBool::new(false);
/// Whether the window surface can carry per-pixel alpha (the alpha plan, `backend.rs`): else the card sits on a flat ground.
static ALPHA_SURFACE: AtomicBool = AtomicBool::new(false);

/// `backend.rs` tells the widget whether the surface the renderer makes has alpha.
pub fn set_alpha_surface(on: bool) {
    ALPHA_SURFACE.store(on, Ordering::Relaxed);
}

/// Whether the window being created is the widget (the attributes hook asks).
pub fn creating() -> bool {
    CREATING.load(Ordering::Relaxed)
}

/// The widget's winit attributes: undecorated, transparent, inactive, off the taskbar, always on top, born parked.
pub fn attributes(
    a: slint::winit_030::winit::window::WindowAttributes,
) -> slint::winit_030::winit::window::WindowAttributes {
    #[cfg(windows)]
    use slint::winit_030::winit::platform::windows::WindowAttributesExtWindows;
    use slint::winit_030::winit::window::WindowLevel;
    let (x, y) = flare_win::window_park::parked_origin();
    let a = a
        .with_decorations(false)
        .with_transparent(true)
        .with_active(false);
    // Off the taskbar and with no shadow: Windows-only attributes (a Mac panel is never in the Dock or the
    // window cycle: `win::prepare`).
    #[cfg(windows)]
    let a = a.with_skip_taskbar(true);
    let a = a.with_resizable(false);
    #[cfg(windows)]
    let a = a.with_undecorated_shadow(false);
    // macOS (rule 1139): no shadow either; the panel's level, Spaces and never-activate switch are set on the
    // NSWindow itself once it exists (`win::prepare`).
    #[cfg(target_os = "macos")]
    let a = {
        use slint::winit_030::winit::platform::macos::WindowAttributesExtMacOS;
        a.with_has_shadow(false)
    };
    a.with_window_level(WindowLevel::AlwaysOnTop)
        .with_position(slint::winit_030::winit::dpi::PhysicalPosition::new(x, y))
}

/// The Win32 half: styles, places and shows a window without ever activating it.
#[cfg(windows)]
pub mod win {
    use super::{Bounds, Display};
    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    };
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetCursorPos, GetWindowLongPtrW, GetWindowRect, HWND_TOPMOST, IsWindowVisible,
        SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SetWindowLongPtrW,
        SetWindowPos, ShowWindow, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    };

    fn raw(hwnd: isize) -> HWND {
        hwnd as HWND
    }

    /// The style bits the widget needs: it can never be activated, is off the taskbar and above every window.
    pub fn widget_ex_style(current: u32) -> u32 {
        (current | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST) & !WS_EX_APPWINDOW
    }

    /// Gives the window the widget's style. Call it on a window just made, before it is shown anywhere real.
    pub fn prepare(hwnd: isize) {
        // SAFETY: `hwnd` is a window of this process on the UI thread; reading and writing its extended style
        // touches no memory of ours, and a stale handle just fails.
        unsafe {
            let cur = GetWindowLongPtrW(raw(hwnd), GWL_EXSTYLE) as u32;
            SetWindowLongPtrW(raw(hwnd), GWL_EXSTYLE, widget_ex_style(cur) as isize);
        }
    }

    /// Lets clicks fall through the window (pass) or catches them. The same bits winit's set_cursor_hittest sets, but
    /// set here so winit never rewrites the whole extended style (which would drop the never-activate bits).
    pub fn set_click_through(hwnd: isize, pass: bool) {
        const BITS: u32 = WS_EX_TRANSPARENT | WS_EX_LAYERED;
        // SAFETY: as prepare.
        unsafe {
            let cur = GetWindowLongPtrW(raw(hwnd), GWL_EXSTYLE) as u32;
            let next = if pass { cur | BITS } else { cur & !BITS };
            SetWindowLongPtrW(raw(hwnd), GWL_EXSTYLE, next as isize);
        }
    }

    /// Whether the window has every bit of the widget's style.
    pub fn is_prepared(hwnd: isize) -> bool {
        let cur = ex_style(hwnd);
        widget_ex_style(cur) == cur
    }

    /// Moves and sizes the window, above every window, without activating it.
    pub fn place(hwnd: isize, b: Bounds) {
        // SAFETY: a plain window-manager call on a window of this process; no activation (SWP_NOACTIVATE).
        unsafe {
            SetWindowPos(
                raw(hwnd),
                HWND_TOPMOST,
                b.x,
                b.y,
                b.w,
                b.h,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }

    /// The window's rectangle as Windows keeps it, in device pixels. Windows can refuse a size: winit's undecorated
    /// window keeps `WS_CAPTION`, so the system's minimum tracking height applies (about 35 css px).
    pub fn rect(hwnd: isize) -> Option<Bounds> {
        let mut r = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: `r` is a valid RECT for the call to fill; a stale handle just fails.
        if unsafe { GetWindowRect(raw(hwnd), &mut r) } == 0 {
            return None;
        }
        Some(Bounds {
            x: r.left,
            y: r.top,
            w: r.right - r.left,
            h: r.bottom - r.top,
        })
    }

    /// Shows the window without activating it and puts it on top again.
    pub fn show(hwnd: isize) {
        // SAFETY: as `place`; SW_SHOWNOACTIVATE shows the window in its place and leaves the foreground alone.
        unsafe {
            ShowWindow(raw(hwnd), SW_SHOWNOACTIVATE);
            SetWindowPos(
                raw(hwnd),
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE
                    | SWP_NOOWNERZORDER
                    | windows_sys::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                    | windows_sys::Win32::UI::WindowsAndMessaging::SWP_NOSIZE,
            );
        }
    }

    pub fn hide(hwnd: isize) {
        // SAFETY: as `place`.
        unsafe {
            ShowWindow(raw(hwnd), SW_HIDE);
        }
    }

    pub fn ex_style(hwnd: isize) -> u32 {
        // SAFETY: reads a window's extended style; a stale handle answers 0.
        unsafe { GetWindowLongPtrW(raw(hwnd), GWL_EXSTYLE) as u32 }
    }

    pub fn is_visible(hwnd: isize) -> bool {
        // SAFETY: reads a window's visibility; a stale handle answers false.
        unsafe { IsWindowVisible(raw(hwnd)) != 0 }
    }

    /// The monitor under the pointer: its work area in device pixels and its scale. None when Windows will not say.
    pub fn display_under_cursor() -> Option<Display> {
        let mut pt = POINT { x: 0, y: 0 };
        // SAFETY: `pt` is a valid POINT for the call to fill.
        if unsafe { GetCursorPos(&mut pt) } == 0 {
            return None;
        }
        // SAFETY: MonitorFromPoint takes the point by value and answers a monitor handle (never null with NEAREST).
        let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
        if hmon.is_null() {
            return None;
        }
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            rcMonitor: RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            rcWork: RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            dwFlags: 0,
        };
        // SAFETY: `info` has cbSize set as the call requires; `hmon` was just returned by MonitorFromPoint.
        if unsafe { GetMonitorInfoW(hmon, &mut info) } == 0 {
            return None;
        }
        let (mut dx, mut dy) = (0u32, 0u32);
        // SAFETY: `hmon` is valid and both out-pointers are valid u32s.
        let hr = unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) };
        let scale = if hr == 0 && dx > 0 {
            f64::from(dx) / 96.0
        } else {
            1.0
        };
        let r = info.rcWork;
        Some(Display {
            work: Bounds {
                x: r.left,
                y: r.top,
                w: r.right - r.left,
                h: r.bottom - r.top,
            },
            scale,
        })
    }
}

/// The window half on macOS (rule 1139): a floating panel that never activates Flare, through
/// `flare_win::float_panel`. The handle is the window's content `NSView`. Bounds are top-left points (the display
/// it reads has scale 1), so `bounds_at` works unchanged.
///
/// Under test a stand-in plays the window (`stand_in`): every call on its handle is recorded instead of reaching
/// AppKit, so the widget's rules are checked with no window shown and no focus taken.
#[cfg(target_os = "macos")]
pub mod win {
    use super::{Bounds, Display};
    use flare_win::float_panel as panel;

    /// The bits the probe reads, as on Windows: the Mac panel's own facts in the same shape.
    pub const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
    pub const WS_EX_TOPMOST: u32 = 0x0000_0008;
    pub const WS_EX_TRANSPARENT: u32 = 0x0000_0020;

    /// What the stand-in window was told.
    #[cfg(test)]
    #[derive(Clone, Debug, Default, PartialEq)]
    pub struct StandIn {
        pub handle: isize,
        pub prepared: bool,
        pub through: bool,
        pub placed: Option<Bounds>,
        pub visible: bool,
        pub shows: u32,
        /// The app in front, as the stand-in says it (`front_app`).
        pub front: Option<u32>,
        /// Whether Flare is the active app (a click activated it on a system with no never-activate switch).
        pub active: bool,
        /// The apps given the focus back, in order.
        pub handed_back: Vec<u32>,
        pub watching_away: bool,
    }

    #[cfg(test)]
    thread_local! {
        static STAND_IN: std::cell::RefCell<Option<StandIn>> = const { std::cell::RefCell::new(None) };
    }

    /// Plays the window with handle `handle` by a stand-in from now on (None: the real AppKit window again).
    #[cfg(test)]
    pub fn stand_in(handle: Option<isize>) {
        STAND_IN.with(|s| {
            *s.borrow_mut() = handle.map(|handle| StandIn {
                handle,
                ..StandIn::default()
            })
        });
    }

    /// The stand-in as it is now.
    #[cfg(test)]
    pub fn stand_in_state() -> Option<StandIn> {
        STAND_IN.with(|s| s.borrow().clone())
    }

    /// Changes the stand-in (the test plays the system: the app in front, Flare activated by a click).
    #[cfg(test)]
    pub fn with_stand_in(f: impl FnOnce(&mut StandIn)) {
        STAND_IN.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                f(st)
            }
        });
    }

    /// Runs `f` on the stand-in when one plays this handle (or any, for `None`).
    #[cfg(test)]
    fn fake<R>(h: Option<isize>, f: impl FnOnce(&mut StandIn) -> R) -> Option<R> {
        STAND_IN.with(|s| {
            let mut s = s.borrow_mut();
            let st = s.as_mut()?;
            (h.is_none_or(|h| h == st.handle)).then(|| f(st))
        })
    }

    pub fn prepare(hwnd: isize) {
        #[cfg(test)]
        if fake(Some(hwnd), |s| {
            s.prepared = true;
        })
        .is_some()
        {
            return;
        }
        panel::prepare(hwnd);
    }

    pub fn set_click_through(hwnd: isize, pass: bool) {
        #[cfg(test)]
        if fake(Some(hwnd), |s| {
            s.through = pass;
        })
        .is_some()
        {
            return;
        }
        panel::set_click_through(hwnd, pass);
    }

    pub fn is_prepared(hwnd: isize) -> bool {
        #[cfg(test)]
        if let Some(r) = fake(Some(hwnd), |s| s.prepared) {
            return r;
        }
        panel::is_prepared(hwnd)
    }

    pub fn place(hwnd: isize, b: Bounds) {
        #[cfg(test)]
        if fake(Some(hwnd), |s| {
            s.placed = Some(b);
        })
        .is_some()
        {
            return;
        }
        panel::place(
            hwnd,
            panel::TopLeft {
                x: f64::from(b.x),
                y: f64::from(b.y),
                w: f64::from(b.w),
                h: f64::from(b.h),
            },
        );
    }

    /// The panel takes the size it is given.
    pub fn rect(_hwnd: isize) -> Option<Bounds> {
        None
    }

    /// Shows the panel above the app in front, never activating Flare.
    pub fn show(hwnd: isize) {
        #[cfg(test)]
        if fake(Some(hwnd), |s| {
            s.visible = true;
            s.shows += 1;
        })
        .is_some()
        {
            return;
        }
        panel::show(hwnd);
    }

    pub fn hide(hwnd: isize) {
        #[cfg(test)]
        if fake(Some(hwnd), |s| {
            s.visible = false;
        })
        .is_some()
        {
            return;
        }
        panel::hide(hwnd);
    }

    /// The panel's facts in the Windows bits: never activates, floats, lets clicks through.
    pub fn ex_style(hwnd: isize) -> u32 {
        #[cfg(test)]
        if let Some(r) = fake(Some(hwnd), |s| {
            let mut bits = 0;
            if s.prepared {
                bits |= WS_EX_NOACTIVATE | WS_EX_TOPMOST;
            }
            if s.through {
                bits |= WS_EX_TRANSPARENT;
            }
            bits
        }) {
            return r;
        }
        let mut bits = 0;
        if panel::never_activates(hwnd) {
            bits |= WS_EX_NOACTIVATE;
        }
        if panel::is_floating(hwnd) {
            bits |= WS_EX_TOPMOST;
        }
        if panel::click_through(hwnd) {
            bits |= WS_EX_TRANSPARENT;
        }
        bits
    }

    pub fn is_visible(hwnd: isize) -> bool {
        #[cfg(test)]
        if let Some(r) = fake(Some(hwnd), |s| s.visible) {
            return r;
        }
        panel::is_visible(hwnd)
    }

    /// The visible frame of the screen under the pointer, in points (scale 1: the panel is placed in points).
    pub fn display_under_cursor() -> Option<Display> {
        let t = panel::work_area_under_pointer()?;
        Some(Display {
            work: Bounds {
                x: t.x.round() as i32,
                y: t.y.round() as i32,
                w: t.w.round() as i32,
                h: t.h.round() as i32,
            },
            scale: 1.0,
        })
    }

    /// The app in front, when it is not Flare (the one to give the focus back to).
    pub fn front_app() -> Option<u32> {
        #[cfg(test)]
        if let Some(r) = fake(None, |s| s.front) {
            return r;
        }
        panel::front_app_pid().filter(|p| *p != std::process::id())
    }

    /// After a click on the picker: if Flare became the active app (a system with no never-activate switch), the
    /// app that was in front gets the focus back. True when it was handed back.
    pub fn hand_back(front: Option<u32>) -> bool {
        #[cfg(test)]
        if let Some(r) = fake(None, |s| {
            let give = s.active && front.is_some();
            if give {
                s.handed_back.extend(front);
                s.active = false;
            }
            give
        }) {
            return r;
        }
        match front {
            Some(pid) if panel::flare_active() => panel::activate(pid),
            _ => false,
        }
    }

    /// While on, a click in another app cancels the picker (`dictation_ctl::widget_away`).
    pub fn watch_away(on: bool) {
        #[cfg(test)]
        if fake(None, |s| s.watching_away = on).is_some() {
            return;
        }
        panel::watch_clicks_away(on, crate::dictation_ctl::widget_away);
    }
}

/// The window half off Windows and macOS: nothing is styled, placed or shown, and no display is known.
#[cfg(not(any(windows, target_os = "macos")))]
pub mod win {
    use super::{Bounds, Display};

    pub const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
    pub const WS_EX_TOPMOST: u32 = 0x0000_0008;

    pub fn prepare(_hwnd: isize) {}

    pub fn set_click_through(_hwnd: isize, _pass: bool) {}

    pub fn is_prepared(_hwnd: isize) -> bool {
        false
    }

    pub fn place(_hwnd: isize, _b: Bounds) {}

    pub fn rect(_hwnd: isize) -> Option<Bounds> {
        None
    }

    pub fn show(_hwnd: isize) {}

    pub fn hide(_hwnd: isize) {}

    pub fn ex_style(_hwnd: isize) -> u32 {
        0
    }

    pub fn is_visible(_hwnd: isize) -> bool {
        false
    }

    pub fn display_under_cursor() -> Option<Display> {
        None
    }

    pub fn front_app() -> Option<u32> {
        None
    }

    pub fn hand_back(_front: Option<u32>) -> bool {
        false
    }

    pub fn watch_away(_on: bool) {}
}

#[cfg(not(windows))]
use win::{WS_EX_NOACTIVATE, WS_EX_TOPMOST};
/// The extended-style bits the probe reads.
#[cfg(windows)]
use windows_sys::Win32::UI::WindowsAndMessaging::{WS_EX_NOACTIVATE, WS_EX_TOPMOST};

/// What the probe reads (Task 27): the widget as it is, without drawing anything.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub exists: bool,
    /// The widget is meant to be showing (under `--e2e` it is shown parked, off every monitor).
    pub visible: bool,
    /// Whether the window can be activated: false always.
    pub focusable: bool,
    pub topmost: bool,
    /// 0 when nothing shows, else the face (1 listening, 2 transcribing, 3 pick, 4 sending, 5 sent, 6 note).
    pub phase: i32,
    /// The face's words (the chip's accessible label).
    pub title: String,
    /// The live words or the heard words.
    pub text: String,
    /// The picker's lines, headers included.
    pub items: Vec<Item>,
    /// Where it would be on a real run, in device pixels.
    pub bounds: Bounds,
    /// Where it is now.
    pub parked: bool,
    /// The window's size in css px.
    pub width: u32,
    pub height: u32,
    /// The chip's face number (tape::ChipFace) and the toast above it.
    pub chip: i32,
    pub toast: String,
}

struct Widget {
    comp: DictationWidget,
    hwnd: Option<isize>,
    /// Not given to Slint's `show()` yet: so it is for a moment after every `make` on the GPU renderer, until `attach`
    /// gives it the GPU device in use (rule 1824).
    #[cfg(windows)]
    unshown: bool,
    shown: bool,
    face: Option<Face>,
    bounds: Bounds,
    size: WidgetSize,
    e2e: bool,
    /// Whether clicks should pass through (wanted) and whether the window has been told so (applied).
    through: bool,
    applied_through: Option<bool>,
    /// The monitor chosen at the last show: a size change keeps the chip there (Appendix E).
    display: Option<Display>,
    model: Rc<VecModel<WidgetItem>>,
    settle: slint::Timer,
    /// Polls for the real window until the event loop has made it.
    attach: slint::Timer,
    /// The chip's frame clock (16 ms, or 390 ms with reduced motion) while the blob moves.
    frame: slint::Timer,
    /// The end face's hold, then the leave.
    leave: slint::Timer,
    /// The picker's grow and fold.
    morph: slint::Timer,
    /// The level filter (fast attack, slow release) and the heard total that turns the blob.
    blob: BlobLevel,
    /// The frame clock's own time, in ms (a frame adds its period), so the breath and the turn are deterministic.
    clock_ms: f64,
    /// When the chip's face last changed, on that clock (the end faces' bloom and drain count from it).
    face_at_ms: f64,
    /// The picker is mounted (growing, open or folding).
    picker: bool,
    /// The face waiting for the fold to end.
    pending: Option<Face>,
    /// The picker is on screen: on macOS a click in another app cancels it (rule 1139).
    picking: bool,
    /// The face with "Try again" is on screen.
    retrying: bool,
}

thread_local! {
    /// The app in front when the picker or the face with "Try again" came up, or when the pointer last came over a
    /// button of that face (macOS: the one a click gives the focus
    /// back to, should the click have activated Flare). Kept apart from `WIDGET` so a click handler never borrows it.
    static CLICK_FRONT: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// A row clicked: the pick goes to the service, and on macOS the app that was in front keeps (or gets back) the
/// focus.
pub fn on_row_click(id: String) {
    crate::dictation_ctl::widget_pick(id);
    keep_front();
}

/// "Try again" pressed: the recording is sent again, and the app in front keeps the focus as for a row.
pub fn on_retry_click() {
    crate::dictation_ctl::widget_retry();
    keep_front();
}

/// The close button pressed: the recording is let go.
pub fn on_dismiss_click() {
    crate::dictation_ctl::widget_dismiss();
    keep_front();
}

/// The pointer came over one of those two buttons. Their face stays for minutes, so the app in front is read again just
/// before a click: `None` with Flare in front, and then no app gets the focus. A press that brings the pointer with it is
/// not told here (it may have activated Flare already), so the app noted before it stands.
pub fn on_button_hover() {
    #[cfg(not(windows))]
    CLICK_FRONT.with(|f| f.set(win::front_app()));
}

/// After a click: on macOS the app that was in front gets the focus back, should the click have taken it.
fn keep_front() {
    #[cfg(not(windows))]
    win::hand_back(CLICK_FRONT.with(|f| f.get()));
}

/// The picker (`pick`) or the face with "Try again" (`retry`) came or went: on macOS, note the app in front. Only the
/// picker watches for a click in another app: a failed recording waits through one.
fn catching_changed(pick: bool, retry: bool) {
    #[cfg(not(windows))]
    {
        CLICK_FRONT.with(|f| {
            f.set(if pick || retry {
                win::front_app()
            } else {
                None
            })
        });
        win::watch_away(pick);
    }
    #[cfg(windows)]
    let _ = (pick, retry, &CLICK_FRONT);
}

thread_local! {
    static WIDGET: RefCell<Option<Widget>> = const { RefCell::new(None) };
}

/// [`bounds_at`] with the blob's anchor.
#[cfg(test)]
pub fn bounds_for(work: Bounds, scale: f64, size: WidgetSize) -> Bounds {
    bounds_at(work, scale, size, ANCHOR)
}

/// Where the widget gets its window handle and its monitor from. Production reads winit and Windows; the tests put
/// their own in (a window that appears only after a few polls, a pointer that moves between monitors).
#[cfg(test)]
type HandleSource = Rc<dyn Fn(&slint::Window) -> Option<isize>>;

#[cfg(test)]
#[derive(Default)]
struct Sources {
    handle: Option<HandleSource>,
    display: Option<Rc<dyn Fn() -> Option<Display>>>,
}

#[cfg(test)]
thread_local! {
    static SOURCES: RefCell<Sources> = RefCell::new(Sources::default());
}

#[cfg(test)]
pub fn test_sources(
    handle: impl Fn(&slint::Window) -> Option<isize> + 'static,
    display: impl Fn() -> Option<Display> + 'static,
) {
    SOURCES.with(|s| {
        *s.borrow_mut() = Sources {
            handle: Some(Rc::new(handle)),
            display: Some(Rc::new(display)),
        }
    });
}

fn source_handle(w: &slint::Window) -> Option<isize> {
    #[cfg(test)]
    if let Some(f) = SOURCES.with(|s| s.borrow().handle.clone()) {
        return f(w);
    }
    hwnd_of(w)
}

fn source_display() -> Option<Display> {
    #[cfg(test)]
    if let Some(f) = SOURCES.with(|s| s.borrow().display.clone()) {
        return f();
    }
    win::display_under_cursor()
}

fn hwnd_of(w: &slint::Window) -> Option<isize> {
    w.with_winit_window(|w| match w.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        // macOS: the content NSView, which `flare_win::float_panel` takes (rule 1139).
        RawWindowHandle::AppKit(h) => Some(h.ns_view.as_ptr() as isize),
        _ => None,
    })
    .flatten()
}

fn to_item(i: &Item) -> WidgetItem {
    WidgetItem {
        header: i.header,
        id: SharedString::from(i.id.as_str()),
        n: i32::from(i.n),
        label: SharedString::from(i.label.as_str()),
        agent: i32::from(i.agent),
    }
}

/// The in-tab chip's slot sits this far above the terminal area's foot (`TapeChip`'s default `lift`).
pub const TAB_LIFT: f32 = 16.0;

thread_local! {
    /// The chip's look as the "Dictation look" setting says (rule 1690), set by dictation's preferences.
    static LOOK: std::cell::Cell<tape::ChipLook> = const { std::cell::Cell::new(tape::ChipLook::Blob) };
}

/// The widget's chip takes this look from its next frame on (the in-tab chip reads it from the same preferences). A
/// widget on screen takes the look's own square at once, and a chip on it is painted for that square even with no
/// frame clock running (an end face at reduced motion); a chip that has left stays gone (rule 1690).
pub fn set_look(look: tape::ChipLook) {
    if LOOK.with(|l| l.replace(look)) == look {
        return;
    }
    WIDGET.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else {
            return;
        };
        let Some(w) = slot.as_mut() else { return };
        if !w.shown || w.picker {
            return;
        }
        let Some(f) = w.face.clone() else { return };
        let size = size_of(&w.comp, &f, w.comp.get_flat());
        if size != w.size {
            w.place(size);
        }
        if w.comp.get_face() != 0 {
            w.push_blob(&f);
        }
    });
}

/// The look the widget's chip wears.
pub fn look() -> tape::ChipLook {
    LOOK.with(std::cell::Cell::get)
}

/// The room below the blob's centre for a slot `lift` css px above its box's foot: the painted square is twice that.
pub fn blob_cap(lift: f32) -> f32 {
    lift + tape::SLOT / 2.0
}

/// What a blob was painted from: the look, the light ground, the scale's and the cap's bits.
type PaintKey = (BlobLook, bool, u32, u32);

thread_local! {
    /// The last blob painted and what it was painted from: a look that did not change is not painted again.
    static PAINTED: RefCell<Option<(PaintKey, slint::Image)>> = const { RefCell::new(None) };
}

/// One frame of the blob as the Slint chip takes it: painted at the window's `scale` (`tape::paint`), with the
/// hairline and the shadow on a `light` ground, in a square `2 * cap` css px wide.
pub fn chip_blob(b: &BlobLook, light: bool, scale: f32, cap: f32) -> ChipBlob {
    let key = (*b, light, scale.to_bits(), cap.to_bits());
    let body = PAINTED.with(|c| {
        let mut c = c.borrow_mut();
        if let Some((_, img)) = c.as_ref().filter(|(k, _)| *k == key) {
            return img.clone();
        }
        let p = tape::paint(b, light, scale, cap);
        let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
            &p.rgba, p.side, p.side,
        );
        let img = slint::Image::from_rgba8_premultiplied(buf);
        *c = Some((key, img.clone()));
        img
    });
    let side = {
        let s = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let mut n = (2.0 * cap.max(1.0) * s).ceil() as u32;
        n += n & 1;
        n as f32 / s
    };
    ChipBlob {
        body,
        side,
        form: b.kind.is_form(),
        r: b.r,
        check: b.check,
        mark: b.mark,
        strike: b.strike,
        disc: b.disc,
    }
}

/// The blob a face shows at rest (the scenes and `set_face`): its level held steady, the end faces' glyphs whole.
pub fn still_blob(f: &Face, reduced: bool) -> BlobLook {
    tape::chip_look(
        look(),
        f.chip,
        f.starting,
        &BlobLevel::steady(f.level),
        0.0,
        5000.0,
        reduced,
    )
}

/// Whether the widget's blob wears the light ground's hairline and shadow: always on a see-through window (its ground
/// is whatever app is behind it), the theme's own on a flat one.
fn widget_light(comp: &DictationWidget) -> bool {
    !comp.get_flat() || comp.get_light()
}

/// The label of the toast's button ("" for none).
fn action_of(f: &Face) -> &'static str {
    if f.retry { texts::TRY_AGAIN } else { "" }
}

/// Puts a face's chip, words and toast on the card (not the picker).
fn set_chip(comp: &DictationWidget, f: &Face) {
    comp.set_face(f.chip.number());
    comp.set_starting(f.starting);
    comp.set_head(SharedString::from(f.title.as_str()));
    comp.set_words(SharedString::from(f.text.as_str()));
    comp.set_toast(SharedString::from(f.toast.as_str()));
    comp.set_action(action_of(f).into());
    comp.set_leaving(false);
}

/// Sets every property of the card to a face at once, with no motion: the scenes and the tests. A pick face shows
/// the picker open.
pub fn set_face(comp: &DictationWidget, model: &VecModel<WidgetItem>, f: &Face) {
    let picking = f.phase == 3;
    model.set_vec(f.items.iter().map(to_item).collect::<Vec<_>>());
    comp.set_picker_h(picker_h(&f.items) as f32);
    comp.set_picking(picking);
    comp.set_open(picking);
    set_chip(comp, f);
    let size = size_of(comp, f, comp.get_flat());
    let scale = comp.get_win_scale();
    comp.set_blob(chip_blob(
        &still_blob(f, comp.global::<Motion>().get_reduced()),
        widget_light(comp),
        scale,
        blob_cap(foot_css(f64::from(scale), size)),
    ));
    comp.set_win_w(size.w as f32);
    comp.set_win_h(size.h as f32);
    comp.set_foot(foot_css(f64::from(comp.get_win_scale()), size));
    comp.set_reach(look().reach());
}

/// The window size a face needs (the toast measured by the card itself).
fn size_of(comp: &DictationWidget, f: &Face, flat: bool) -> WidgetSize {
    if f.phase == 3 {
        return widget_size_for(look(), Some(picker_h(&f.items)), None, flat);
    }
    let toast = (!f.toast.is_empty()).then(|| {
        (
            comp.get_toast_w().ceil() as u32,
            comp.get_toast_h().ceil() as u32,
        )
    });
    widget_size_for(look(), None, toast, flat)
}

impl Widget {
    fn make(e2e: bool) -> Option<Widget> {
        CREATING.store(true, Ordering::Relaxed);
        let made = DictationWidget::new();
        let comp = match made {
            Ok(c) => c,
            Err(e) => {
                CREATING.store(false, Ordering::Relaxed);
                log::warn!("dictation widget: cannot make the window: {e}");
                return None;
            }
        };
        comp.global::<Motion>()
            .set_reduced(!crate::e2e::animations_enabled());
        comp.set_flat(!ALPHA_SURFACE.load(Ordering::Relaxed));
        let model = Rc::new(VecModel::<WidgetItem>::default());
        comp.set_items(ModelRc::from(model.clone()));
        // untimed: a row click only posts one event-loop call and returns at once
        comp.on_pick(|id| on_row_click(id.to_string()));
        // untimed: as a row click
        comp.on_action_clicked(on_retry_click);
        // untimed: as a row click
        comp.on_dismiss(on_dismiss_click);
        // untimed: reads which app is in front and returns at once
        comp.on_button_hovered(on_button_hover);
        follow_gpu(&comp);
        // On Windows this is the normal way, with or without a loss: Slint gives a new window the spare it was handed at
        // start and draws inside `show()`. So the window is made hidden, gets the device in use, and is shown then
        // (`attach`, rule 1824).
        let unshown = !slint_gives_the_device_in_use();
        let shown = if unshown { Ok(()) } else { comp.show() };
        CREATING.store(false, Ordering::Relaxed);
        if let Err(e) = shown {
            log::warn!("dictation widget: cannot show the window: {e}");
            return None;
        }
        Some(Widget {
            comp,
            hwnd: None,
            #[cfg(windows)]
            unshown,
            shown: false,
            face: None,
            bounds: Bounds::default(),
            size: widget_size_for(look(), None, None, false),
            e2e,
            through: true,
            applied_through: None,
            display: None,
            model,
            settle: slint::Timer::default(),
            attach: slint::Timer::default(),
            frame: slint::Timer::default(),
            leave: slint::Timer::default(),
            morph: slint::Timer::default(),
            blob: BlobLevel::new(),
            clock_ms: 0.0,
            face_at_ms: 0.0,
            picker: false,
            pending: None,
            picking: false,
            retrying: false,
        })
    }

    fn reduced(&self) -> bool {
        self.comp.global::<Motion>().get_reduced()
    }

    /// Takes the window's handle once the event loop has made the window (show() only registers it). Styles it, tells
    /// it whether clicks pass, and hides it or shows it as the card is meant to be. True once it has a handle.
    fn attach(&mut self) -> bool {
        #[cfg(windows)]
        if self.unshown {
            if !crate::gpu_recovery::ready(self.comp.window()) {
                return false;
            }
            self.unshown = false;
            if let Some(h) = source_handle(self.comp.window()) {
                win::prepare(h);
            }
            if let Err(e) = self.comp.show() {
                log::warn!("dictation widget: cannot show the window: {e}");
            }
        }
        if self.hwnd.is_none() {
            self.hwnd = source_handle(self.comp.window());
        }
        let Some(h) = self.hwnd else { return false };
        self.attach.stop();
        win::prepare(h);
        self.sync_through();
        if self.shown {
            self.move_to_bounds();
            self.show_now();
        } else {
            win::hide(h);
        }
        true
    }

    /// Keeps trying to attach on a short timer, for a while.
    fn start_attach_timer(&mut self) {
        if self.attach.running() {
            return;
        }
        let tries = std::cell::Cell::new(0u32);
        self.attach.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_millis(10),
            move || {
                tries.set(tries.get() + 1);
                WIDGET.with(|cell| {
                    let Ok(mut slot) = cell.try_borrow_mut() else {
                        return;
                    };
                    let Some(w) = slot.as_mut() else { return };
                    if w.attach() {
                        return;
                    }
                    // No GPU device for now: `gpu_is_back` starts this again.
                    #[cfg(windows)]
                    if w.unshown && crate::gpu_recovery::waiting() {
                        w.attach.stop();
                        return;
                    }
                    if tries.get() > 400 {
                        w.attach.stop();
                        log::warn!("dictation widget: the window has no handle");
                    }
                });
            },
        );
    }

    /// Tells the window whether clicks pass, when it has a handle and has not been told yet.
    fn sync_through(&mut self) {
        let Some(h) = self.hwnd else { return };
        if self.applied_through != Some(self.through) {
            win::set_click_through(h, self.through);
            self.applied_through = Some(self.through);
        }
    }

    /// Puts the never-activate style back if anything took it off (cheap, run on every update).
    fn keep_style(&self) {
        if let Some(h) = self.hwnd
            && !win::is_prepared(h)
        {
            win::prepare(h);
        }
    }

    fn apply_inks(&self, i: Inks) {
        apply_inks(&self.comp, i);
    }

    /// The chip shows a face: its clock runs while the blob moves; an end face holds, then leaves.
    fn draw_chip(&mut self, f: &Face) {
        let prev = self.comp.get_face();
        if f.chip == ChipFace::Listening && prev != ChipFace::Listening.number() {
            self.blob.clear();
        }
        let same = self.face.as_ref().is_some_and(|p| {
            p.phase == f.phase && p.chip == f.chip && p.toast == f.toast && p.retry == f.retry
        }) && prev == f.chip.number();
        if same {
            // A level or words update: those properties only.
            self.comp.set_words(SharedString::from(f.text.as_str()));
            self.comp.set_starting(f.starting);
            self.comp.set_head(SharedString::from(f.title.as_str()));
            return;
        }
        set_chip(&self.comp, f);
        self.face_at_ms = self.clock_ms;
        self.push_blob(f);
        self.sync_frame(f.chip);
        self.leave.stop();
        let end = match f.chip {
            ChipFace::Done => Some(tape::EndKind::Done),
            ChipFace::Kept => Some(tape::EndKind::Kept),
            ChipFace::Error => Some(tape::EndKind::Error),
            ChipFace::Quiet => Some(tape::EndKind::Quiet),
            _ => None,
        };
        // With a toast up the chip stays beside it, and both leave when the service hides the widget (spec 7: "the
        // toast for 3 s above it, then both leave"). A quiet end has no glyph to show beside it: it leaves at once
        // (spec 2.2) and the toast stays.
        if let Some(kind) = end.filter(|k| f.toast.is_empty() || *k == tape::EndKind::Quiet) {
            let reduced = self.reduced();
            let hold = tape::hold_ms(kind, reduced);
            let gone = tape::leave_ms(reduced);
            let weak = self.comp.as_weak();
            let step = move || {
                if let Some(c) = weak.upgrade() {
                    c.set_leaving(true);
                }
            };
            if hold == 0 {
                step();
            }
            self.leave.start(
                slint::TimerMode::SingleShot,
                std::time::Duration::from_millis(hold.max(1)),
                move || {
                    step();
                    WIDGET.with(|cell| {
                        let Ok(slot) = cell.try_borrow() else { return };
                        let Some(w) = slot.as_ref() else { return };
                        let weak = w.comp.as_weak();
                        w.leave.start(
                            slint::TimerMode::SingleShot,
                            std::time::Duration::from_millis(gone.max(1)),
                            move || {
                                // The chip is out of the tree; the toast keeps its own time.
                                if let Some(c) = weak.upgrade() {
                                    c.set_face(0);
                                    c.set_leaving(false);
                                }
                                // Nothing to paint for a chip that is gone: its frame clock stops too.
                                WIDGET.with(|cell| {
                                    if let Ok(slot) = cell.try_borrow()
                                        && let Some(w) = slot.as_ref()
                                    {
                                        w.frame.stop();
                                    }
                                });
                            },
                        );
                    });
                },
            );
        }
    }

    /// The blob for the face on the card now.
    fn push_blob(&self, f: &Face) {
        let look = tape::chip_look(
            look(),
            f.chip,
            f.starting,
            &self.blob,
            self.clock_ms,
            self.clock_ms - self.face_at_ms,
            self.reduced(),
        );
        self.comp.set_blob(chip_blob(
            &look,
            widget_light(&self.comp),
            self.comp.get_win_scale(),
            blob_cap(self.comp.get_foot()),
        ));
    }

    /// The frame clock runs only while the blob moves: listening, working, and (full motion only) the end faces'
    /// bloom and drain.
    fn sync_frame(&mut self, chip: ChipFace) {
        let want = match chip {
            ChipFace::Listening | ChipFace::Working => true,
            ChipFace::Done | ChipFace::Kept | ChipFace::Error => !self.reduced(),
            ChipFace::Quiet | ChipFace::None => false,
        };
        if !want {
            self.frame.stop();
            return;
        }
        if self.frame.running() {
            return;
        }
        let every = if self.reduced() {
            tape::REDUCED_MS as u64
        } else {
            tape::FRAME_MS
        };
        self.frame.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_millis(every),
            move || {
                WIDGET.with(|cell| {
                    let Ok(mut slot) = cell.try_borrow_mut() else {
                        return;
                    };
                    if let Some(w) = slot.as_mut() {
                        w.tick(every as f64);
                    }
                });
            },
        );
    }

    /// One frame of the chip's clock.
    fn tick(&mut self, period_ms: f64) {
        self.clock_ms += period_ms;
        let now = self.clock_ms;
        let Some(f) = self.face.clone() else { return };
        let level = if f.chip == ChipFace::Listening {
            f.level
        } else {
            0.0
        };
        self.blob.frame(level, now);
        self.push_blob(&f);
        // The face with "Try again" stays for minutes: once its glyph is drawn the chip stands still, and nothing ticks.
        if f.retry && now - self.face_at_ms >= tape::ERROR_CYCLE_MS {
            self.frame.stop();
        }
    }

    /// Computes where the widget goes on the monitor chosen at show and moves it there (parked under --e2e).
    fn place(&mut self, size: WidgetSize) {
        self.size = size;
        let d = self.display.unwrap_or(Display {
            work: Bounds {
                x: 0,
                y: 0,
                w: 1920,
                h: 1040,
            },
            scale: 1.0,
        });
        self.comp.set_win_w(size.w as f32);
        self.comp.set_win_h(size.h as f32);
        self.comp.set_foot(foot_css(d.scale, size));
        self.comp.set_reach(look().reach());
        self.bounds = bounds_at(d.work, d.scale, size, anchor_of(look()));
        self.move_to_bounds();
        if self.shown {
            self.start_settle();
        }
    }
    /// Moves the window to its bounds. Should Windows keep it bigger than asked (its minimum tracking size), the
    /// bounds grow about the same anchor, up and to both sides, and the window is put there: the card lays out from
    /// the size it really has, so the chip stays on its spot (rule 1395). A move onto a monitor of another scale can
    /// also come back resized (winit's answer to WM_DPICHANGED, which the settle timer undoes): the window is placed a
    /// second time, on the same monitor now, and only what Windows keeps then is taken.
    fn move_to_bounds(&mut self) {
        let Some(h) = self.hwnd else { return };
        let want = self.bounds_applied();
        let kept = |got: Option<Bounds>| got.is_none_or(|g| (g.w, g.h) == (want.w, want.h));
        win::place(h, want);
        if kept(win::rect(h)) {
            return;
        }
        win::place(h, want);
        let Some(got) = win::rect(h) else { return };
        let (dw, dh) = (got.w - want.w, got.h - want.h);
        if (dw, dh) == (0, 0) || dw < 0 || dh < 0 {
            return;
        }
        // An odd excess is split down, keeping the centre on the anchor's pixel only when it is even.
        self.bounds = Bounds {
            x: self.bounds.x - dw / 2,
            y: self.bounds.y - dh,
            w: got.w,
            h: got.h,
        };
        win::place(h, self.bounds_applied());
    }

    fn click_through(&mut self, pass: bool) {
        self.through = pass;
        self.sync_through();
    }
    fn show_now(&mut self) {
        let Some(h) = self.hwnd else { return };
        self.move_to_bounds();
        win::show(h);
        self.start_settle();
    }

    /// A DPI change on the way onto another monitor can make winit move the window to its own suggestion: put it back a
    /// moment later, where it was meant to go.
    fn start_settle(&self) {
        let Some(hw) = self.hwnd else { return };
        let target = self.bounds_applied();
        self.settle.start(
            slint::TimerMode::SingleShot,
            std::time::Duration::from_millis(60),
            move || {
                win::place(hw, target);
            },
        );
    }
    fn bounds_applied(&self) -> Bounds {
        if self.e2e {
            let (px, py) = flare_win::window_park::parked_origin();
            Bounds {
                x: px,
                y: py,
                ..self.bounds
            }
        } else {
            self.bounds
        }
    }

    /// The picker opens: the window takes the picker's size first, then the chip's box grows into the picker.
    fn open_picker(&mut self, f: &Face) {
        self.model
            .set_vec(f.items.iter().map(to_item).collect::<Vec<_>>());
        self.comp.set_picker_h(picker_h(&f.items) as f32);
        self.comp.set_chosen(SharedString::default());
        self.comp.set_toast(SharedString::default());
        self.comp.set_action(SharedString::default());
        self.comp.set_face(ChipFace::Working.number());
        self.comp.set_head(SharedString::from(f.title.as_str()));
        self.comp.set_words(SharedString::from(f.text.as_str()));
        self.leave.stop();
        self.frame.stop();
        self.pending = None;
        let flat = self.comp.get_flat();
        self.place(widget_size_for(
            look(),
            Some(picker_h(&f.items)),
            None,
            flat,
        ));
        self.picker = true;
        self.comp.set_picking(true);
        if self.reduced() || flat {
            self.comp.set_open(true);
            return;
        }
        self.comp.set_open(false);
        let weak = self.comp.as_weak();
        self.morph.start(
            slint::TimerMode::SingleShot,
            std::time::Duration::from_millis(16),
            move || {
                if let Some(c) = weak.upgrade() {
                    c.set_open(true);
                }
            },
        );
    }

    /// A new list while the picker is up (or folding): the rows, the height and the window follow it, and a fold
    /// under way is called off.
    fn refresh_picker(&mut self, f: &Face) {
        if self.pending.take().is_some() {
            self.morph.stop();
            self.comp.set_open(true);
        }
        self.comp.set_chosen(SharedString::default());
        self.model
            .set_vec(f.items.iter().map(to_item).collect::<Vec<_>>());
        self.comp.set_picker_h(picker_h(&f.items) as f32);
        self.comp.set_head(SharedString::from(f.title.as_str()));
        self.comp.set_words(SharedString::from(f.text.as_str()));
        let flat = self.comp.get_flat();
        let size = widget_size_for(look(), Some(picker_h(&f.items)), None, flat);
        if size != self.size {
            self.place(size);
        }
    }

    /// The picker closes onto `f`: the picked row keeps the picked look for 120 ms, the box folds back in 350 ms,
    /// then the chip shows `f` and the window takes the chip's size.
    fn fold_picker(&mut self, f: &Face) {
        if let Some(to) = f.title.strip_prefix("Sending to ")
            && let Some(row) = f
                .items
                .iter()
                .chain(
                    self.face
                        .as_ref()
                        .map(|p| p.items.as_slice())
                        .unwrap_or(&[])
                        .iter(),
                )
                .find(|i| !i.header && i.label == to)
        {
            self.comp.set_chosen(SharedString::from(row.id.as_str()));
        }
        let first = self.pending.is_none();
        self.pending = Some(f.clone());
        if !first {
            return;
        }
        if self.reduced() || self.comp.get_flat() {
            self.end_fold();
            return;
        }
        let weak = self.comp.as_weak();
        self.morph.start(
            slint::TimerMode::SingleShot,
            std::time::Duration::from_millis(PICKED_MS),
            move || {
                if let Some(c) = weak.upgrade() {
                    c.set_open(false);
                }
                WIDGET.with(|cell| {
                    let Ok(slot) = cell.try_borrow() else { return };
                    let Some(w) = slot.as_ref() else { return };
                    w.morph.start(
                        slint::TimerMode::SingleShot,
                        std::time::Duration::from_millis(MORPH_MS),
                        || {
                            WIDGET.with(|cell| {
                                let Ok(mut slot) = cell.try_borrow_mut() else {
                                    return;
                                };
                                if let Some(w) = slot.as_mut() {
                                    w.end_fold();
                                }
                            });
                        },
                    );
                });
            },
        );
    }

    /// The fold is over: the chip shows the face that waited, the window shrinks to it.
    fn end_fold(&mut self) {
        self.morph.stop();
        self.picker = false;
        self.comp.set_picking(false);
        self.comp.set_open(false);
        if let Some(f) = self.pending.take() {
            self.draw_chip(&f);
            let size = size_of(&self.comp, &f, self.comp.get_flat());
            self.place(size);
        }
    }
}

/// Lets the widget's window follow the GPU device (rule 1824). Its notifier only proves which renderer draws it.
#[cfg(windows)]
fn follow_gpu(comp: &DictationWidget) {
    use slint::winit_030::{EventResult, winit::event::WindowEvent};
    let notifier = |state, _: &slint::GraphicsAPI| {
        if matches!(state, slint::RenderingState::BeforeRendering) {
            crate::gpu_pace::before_frame();
        }
    };
    let gpu = comp.window().set_rendering_notifier(notifier).is_ok();
    if gpu {
        // Its card is see-through at the edges, so no still picture may stay behind it.
        crate::gpu_recovery::follow(comp.window(), false);
    }
    // untimed: a look at two flags for a frame, two numbers for a new scale, nothing for any other event
    comp.window().on_winit_window_event(move |window, event| {
        crate::scale_guard::follow(window, event);
        let held = match event {
            WindowEvent::RedrawRequested => gpu && crate::gpu_recovery::hold_frame(window),
            WindowEvent::Resized(_) => gpu && crate::gpu_recovery::hold_resize(window),
            _ => false,
        };
        if held {
            EventResult::PreventDefault
        } else {
            EventResult::Propagate
        }
    });
}

/// macOS: the widget is drawn on the main window's device, so a phone's picture can refuse its new size too (rule 1826).
#[cfg(target_os = "macos")]
fn follow_gpu(comp: &DictationWidget) {
    crate::gpu_resize::follow(comp.window());
    // untimed: a look at one flag, two numbers for a new scale
    comp.window().on_winit_window_event(|window, event| {
        crate::scale_guard::follow(window, event);
        crate::gpu_resize::before_frame();
        slint::winit_030::EventResult::Propagate
    });
}

#[cfg(not(any(windows, target_os = "macos")))]
fn follow_gpu(_comp: &DictationWidget) {}

#[cfg(windows)]
fn slint_gives_the_device_in_use() -> bool {
    crate::gpu_recovery::slint_gives_the_device_in_use()
}

#[cfg(not(windows))]
fn slint_gives_the_device_in_use() -> bool {
    true
}

/// There is a new GPU device: a widget that was made while there was none can be shown now.
#[cfg(windows)]
pub fn gpu_is_back() {
    WIDGET.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut()
            && let Some(w) = slot.as_mut()
            && w.hwnd.is_none()
        {
            w.start_attach_timer();
        }
    });
}

/// Shows `face` (or hides the widget for `None`). `inks` is asked only at an outside start (N32). UI thread only.
pub fn set(face: Option<&OverlayState>, inks: &dyn Fn() -> Option<Inks>, e2e: bool) {
    let Some(state) = face else {
        hide();
        return;
    };
    let f = face_of(state);
    WIDGET.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            *slot = Widget::make(e2e);
        }
        let Some(w) = slot.as_mut() else { return };
        let was_shown = w.shown;
        if wants_inks(was_shown, w.face.as_ref(), &f)
            && let Some(i) = inks()
        {
            w.apply_inks(i);
        }
        if w.hwnd.is_none() {
            w.attach();
        } else {
            w.keep_style();
        }
        if !was_shown {
            w.display = source_display();
        }
        let pick = f.phase == 3;
        if pick {
            if !w.picker {
                w.open_picker(&f);
            } else {
                w.refresh_picker(&f);
            }
        } else if w.picker {
            w.fold_picker(&f);
        } else {
            w.draw_chip(&f);
            let size = size_of(&w.comp, &f, w.comp.get_flat());
            if !was_shown || size != w.size {
                w.place(size);
            }
        }
        w.face = Some(f.clone());
        w.click_through(!pick && !f.retry);
        if (w.picking, w.retrying) != (pick, f.retry) {
            (w.picking, w.retrying) = (pick, f.retry);
            catching_changed(pick, f.retry);
        }
        if !was_shown {
            w.shown = true;
            if !pick {
                let size = w.size;
                w.place(size);
            }
            w.show_now();
        }
        if w.hwnd.is_none() {
            w.start_attach_timer();
        }
    });
}

/// Hides the widget (it is kept for the next show).
pub fn hide() {
    WIDGET.with(|cell| {
        let mut slot = cell.borrow_mut();
        let Some(w) = slot.as_mut() else { return };
        if !w.shown {
            return;
        }
        w.shown = false;
        if w.picking || w.retrying {
            (w.picking, w.retrying) = (false, false);
            catching_changed(false, false);
        }
        w.settle.stop();
        w.frame.stop();
        w.leave.stop();
        w.morph.stop();
        w.picker = false;
        w.pending = None;
        w.display = None;
        w.face = None;
        w.comp.set_face(0);
        w.comp.set_picking(false);
        w.comp.set_open(false);
        w.comp.set_toast(SharedString::default());
        w.comp.set_action(SharedString::default());
        w.comp.set_leaving(false);
        if let Some(h) = w.hwnd {
            win::hide(h);
        }
    });
}

/// Which of the widget's clocks run: (frame, leave, morph). For the tests: a hidden widget runs none.
#[cfg(all(test, windows))]
pub fn clocks() -> (bool, bool, bool) {
    WIDGET.with(|cell| {
        cell.borrow().as_ref().map_or((false, false, false), |w| {
            (w.frame.running(), w.leave.running(), w.morph.running())
        })
    })
}

/// Quit: the widget goes with the app.
pub fn close() {
    WIDGET.with(|cell| {
        if let Some(w) = cell.borrow_mut().take() {
            if w.picking || w.retrying {
                catching_changed(false, false);
            }
            w.attach.stop();
            w.frame.stop();
            w.leave.stop();
            w.morph.stop();
            if let Some(h) = w.hwnd {
                win::hide(h);
            }
            let _ = w.comp.hide();
        }
    });
}

/// The widget as it is now (Task 27's `dict.widget`).
pub fn snapshot() -> Snapshot {
    WIDGET.with(|cell| {
        let slot = cell.borrow();
        let Some(w) = slot.as_ref() else {
            return Snapshot::default();
        };
        let ex = w.hwnd.map_or(0, win::ex_style);
        let f = w.face.as_ref();
        Snapshot {
            exists: true,
            visible: w.shown && w.hwnd.is_some_and(win::is_visible),
            focusable: ex & WS_EX_NOACTIVATE == 0,
            topmost: ex & WS_EX_TOPMOST != 0,
            phase: f.map_or(0, |f| f.phase),
            title: f.map(|f| f.title.clone()).unwrap_or_default(),
            text: f.map(|f| f.text.clone()).unwrap_or_default(),
            items: f.map(|f| f.items.clone()).unwrap_or_default(),
            bounds: w.bounds,
            parked: w.e2e,
            width: if w.shown { w.size.w } else { 0 },
            height: if w.shown { w.size.h } else { 0 },
            chip: if w.shown { w.comp.get_face() } else { 0 },
            toast: w.comp.get_toast().to_string(),
        }
    })
}

/// Where the card draws its parts, in css px inside the window (tests only): the chip's box, the picker's box and
/// the toast, with the window's bounds and the face it shows.
#[cfg(all(test, windows))]
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    pub bounds: Bounds,
    pub face: i32,
    pub leaving: bool,
    pub picking: bool,
    /// x, y, w, h.
    pub chip: (f32, f32, f32, f32),
    pub picker: (f32, f32, f32, f32),
    pub toast: Option<(f32, f32, f32, f32)>,
    /// Whether the painted body on the card is one of the forms (rule 1690), and its square's side.
    pub blob_form: bool,
    pub blob_side: f32,
}

#[cfg(all(test, windows))]
pub fn geometry() -> Option<Geometry> {
    WIDGET.with(|cell| {
        let slot = cell.borrow();
        let w = slot.as_ref()?;
        let c = &w.comp;
        Some(Geometry {
            bounds: w.bounds,
            face: c.get_face(),
            leaving: c.get_leaving(),
            picking: c.get_picking(),
            chip: (
                c.get_chip_x(),
                c.get_chip_y(),
                c.get_chip_w(),
                c.get_chip_h(),
            ),
            picker: (c.get_box_x(), c.get_box_y(), c.get_box_w(), c.get_box_h()),
            toast: (!c.get_toast().is_empty()).then(|| {
                (
                    c.get_toast_x(),
                    c.get_toast_y(),
                    c.get_toast_w(),
                    c.get_toast_h(),
                )
            }),
            blob_form: c.get_blob().form,
            blob_side: c.get_blob().side,
        })
    })
}

/// Holds the card still whatever the system says (tests only).
#[cfg(all(test, windows))]
pub fn force_reduced() {
    WIDGET.with(|cell| {
        if let Some(w) = cell.borrow().as_ref() {
            w.comp.global::<Motion>().set_reduced(true);
        }
    });
}

/// Turns the card's motion on whatever the system says, so a test sees every animation (tests only).
#[cfg(all(test, windows))]
pub fn force_motion() {
    WIDGET.with(|cell| {
        if let Some(w) = cell.borrow().as_ref() {
            w.comp.global::<Motion>().set_reduced(false);
        }
    });
}
