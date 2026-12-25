//! The agent's pointer and the glow round the web panel's page while the agent works, as Flare Browser draws them
//! (Max, 2026-12-08: "match Flare Browser's look exactly"): the conic rainbow glow along the page's edges and the
//! purple gradient arrow with its label and ring ripple. What they look like is pure
//! ([`flare_surfaces::agent_glow`], [`flare_surfaces::agent_label`]); this file shows them. Flare draws them in
//! windows of its own, never in the page (docs/surfaces/decisions.md): the page cannot see, move or hide them and they
//! are in no screenshot the agent takes.
//!
//! Part A is pure pixels: the pointer's label (the agent's name drawn by the system on the dark bubble) and the
//! `browser_point` arrows, orange for the agent and blue for the person (a polygon with analytic anti-aliasing, the
//! tag's text as a GDI coverage mask, composed premultiplied BGRA). Part B is the windows: small layered popups owned
//! by Flare's main window, transparent to the mouse, never activated, with no taskbar button, each keeping one DIB
//! that a frame is painted straight into. Traits stand in for them in the tests and `--e2e`.
//!
//! The glow is four such windows, one per edge strip ([`flare_surfaces::agent_glow::strips`]): the browser is a child
//! window Slint cannot draw over, and a layered popup shows above it while every click goes through to the page. It
//! spins, so it is painted again on every frame while it shows (on at most
//! [`flare_surfaces::agent_glow::PAINT_THREADS`] threads, an unchanged frame skipped, a new size after it settles).

use flare_surfaces::agent_glow::{Look, Painter, Pic, Step};
use flare_surfaces::agent_label;

/// The agent's arrow's orange as (r, g, b), fixed: the `browser_point` arrows are the same in every theme.
const ORANGE: (u8, u8, u8) = (0xfe, 0x8f, 0x34);
/// The arrow's tag's text, near black.
const INK: (u8, u8, u8) = (0x1a, 0x1a, 0x1a);
/// The white rim, centred on the arrow's edge, in pixels at 100 %.
const RIM_PX: f64 = 1.6;
/// The arrow's tag: its height, its side padding and its text, at 100 %.
const TAG_H: f64 = 19.0;
const TAG_PAD: f64 = 7.0;
const TAG_FONT: f64 = 11.0;

/// A rendered picture: premultiplied BGRA, top-down, `w * h * 4` bytes, with the tip at `tip`.
#[derive(Clone, Debug, PartialEq)]
pub struct CursorBitmap {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
    pub tip: (i32, i32),
}

impl CursorBitmap {
    /// A picture of the glow's model with its tip at `tip`.
    pub fn from_pic(pic: Pic, tip: (i32, i32)) -> Self {
        Self {
            w: pic.w.max(0) as u32,
            h: pic.h.max(0) as u32,
            bgra: pic.px,
            tip,
        }
    }
}

/// The scale as used for drawing: finite, above 0, at most 4; else 1.
fn clean_scale(scale: f64) -> f64 {
    if scale.is_finite() && scale > 0.0 {
        scale.min(4.0)
    } else {
        1.0
    }
}

/// Signed distance from (x, y) to the polygon's edge: negative inside.
fn polygon_distance(x: f64, y: f64, pts: &[(f64, f64)]) -> f64 {
    let mut best = f64::MAX;
    let mut inside = false;
    for i in 0..pts.len() {
        let (ax, ay) = pts[i];
        let (bx, by) = pts[(i + 1) % pts.len()];
        let (ex, ey) = (bx - ax, by - ay);
        let t = (((x - ax) * ex + (y - ay) * ey) / (ex * ex + ey * ey)).clamp(0.0, 1.0);
        let (dx, dy) = (x - ax - ex * t, y - ay - ey * t);
        best = best.min((dx * dx + dy * dy).sqrt());
        // Even-odd crossing test on the edge (a, b).
        if (ay > y) != (by > y) && x < ax + (y - ay) / (by - ay) * ex {
            inside = !inside;
        }
    }
    if inside { -best } else { best }
}

/// Coverage of a pill (a rectangle with half-height round ends) at the pixel's centre.
fn pill_coverage(x: f64, y: f64, w: f64, h: f64) -> f64 {
    let r = h / 2.0;
    let cx = x.clamp(r, (w - r).max(r));
    let d = ((x - cx).powi(2) + (y - r).powi(2)).sqrt();
    (r - d + 0.5).clamp(0.0, 1.0)
}

/// Premultiplied `colour` at `a` (0..1) over premultiplied `under` (BGRA).
fn over(under: [f32; 4], colour: (u8, u8, u8), a: f32) -> [f32; 4] {
    let k = 1.0 - a;
    [
        f32::from(colour.2) * a + under[0] * k,
        f32::from(colour.1) * a + under[1] * k,
        f32::from(colour.0) * a + under[2] * k,
        255.0 * a + under[3] * k,
    ]
}

/// The pointer's label: the agent's name (`label`, cut to [`agent_label::LABEL_CHARS`]) in Flare Browser's dark
/// tooltip bubble ([`agent_label::FILL`], [`agent_label::INK`], [`agent_label::HAIRLINE`]), at the window's `scale`
/// (the label is drawn at 1x, [`flare_surfaces::agent_glow::label_scale`]). The bubble framed with its shadow, and the shadow's margin round
/// the box. None for an empty name or when the system could not draw it.
pub fn label_bubble(scale: f32, label: &str) -> Option<(Pic, i32)> {
    let text = agent_label::label_text(label);
    if text.is_empty() {
        return None;
    }
    let s = flare_surfaces::agent_glow::label_scale(scale);
    let (w, h, inner) = label_box(&text, s)?;
    let border = agent_label::border_over(agent_label::FILL, agent_label::HAIRLINE);
    let (fw, fh, px) = agent_label::pixels(w, h, s, &inner, border)?;
    Some((Pic { w: fw, h: fh, px }, agent_label::margin(s)))
}

/// The bubble's box with the text on its fill (BGRA, `w * h * 4`), drawn by GDI with ClearType as Flare Browser's
/// tooltip is: Segoe UI at 12 px, padded 8 across and 4 down.
#[cfg(windows)]
fn label_box(text: &str, scale: f32) -> Option<(i32, i32, Vec<u8>)> {
    win::bubble_box(text, scale)
}

/// Elsewhere the text is the system's coverage mask ([`label_mask`]) inked on the fill.
#[cfg(not(windows))]
fn label_box(text: &str, scale: f32) -> Option<(i32, i32, Vec<u8>)> {
    let font = (agent_label::FONT_PX * scale).round().max(1.0) as u32;
    let line = (agent_label::FONT_PX * 1.34 * scale).round().max(1.0) as u32;
    let (tw, mask) = label_mask(font, line, text);
    if tw == 0 {
        return None;
    }
    Some(agent_label::inner_from_mask(tw, line, &mask, scale))
}

// ---------------------------------------------------------------- Arrows over the page (2026-11-10)

/// The person's arrow: a clear blue, fixed in every theme, so it is never taken for the agent's orange.
pub const BLUE: (u8, u8, u8) = (0x2f, 0x7c, 0xf6);
/// The arrow's shaft, its head's length and width, at 100 %.
const SHAFT_PX: f64 = 4.0;
const HEAD_LEN_PX: f64 = 16.0;
const HEAD_W_PX: f64 = 15.0;
/// How long the agent's arrow is from its tail to the head it points with, at 100 %.
pub const POINT_TAIL_PX: f64 = 64.0;
/// The longest label an arrow carries (characters); `ask_agent` cleans it before it comes here.
pub const POINT_LABEL_CHARS: usize = 48;
/// The longest arrow drawn, in pixels each way (a bigger one is cut to it rather than a huge bitmap).
const ARROW_MAX: f64 = 8_192.0;

/// Whose arrow it is: the agent's is orange and may carry a label, the person's is blue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrowInk {
    Agent,
    Person,
}

impl ArrowInk {
    fn colour(self) -> (u8, u8, u8) {
        match self {
            ArrowInk::Agent => ORANGE,
            ArrowInk::Person => BLUE,
        }
    }
}

/// Distance from (x, y) to the segment a-b.
fn segment_distance(x: f64, y: f64, a: (f64, f64), b: (f64, f64)) -> f64 {
    let (ex, ey) = (b.0 - a.0, b.1 - a.1);
    let len2 = ex * ex + ey * ey;
    let t = if len2 > 0.0 {
        (((x - a.0) * ex + (y - a.1) * ey) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (dx, dy) = (x - a.0 - ex * t, y - a.1 - ey * t);
    (dx * dx + dy * dy).sqrt()
}

/// Where the tail of the agent's arrow goes for a head at `head` inside the page `rect` (x, y, w, h, screen or
/// client pixels alike), `len` pixels away: down and right of the head as a pointer is, turned to whichever
/// diagonal keeps the tail inside the page when the head is near an edge. The answer is from the head.
pub fn point_tail(head: (i32, i32), rect: (i32, i32, i32, i32), len: f64) -> (f64, f64) {
    let d = len / std::f64::consts::SQRT_2;
    let (x0, y0, x1, y1) = (
        f64::from(rect.0),
        f64::from(rect.1),
        f64::from(rect.0 + rect.2),
        f64::from(rect.1 + rect.3),
    );
    let inside = |dx: f64, dy: f64| {
        let (x, y) = (f64::from(head.0) + dx, f64::from(head.1) + dy);
        x >= x0 && x < x1 && y >= y0 && y < y1
    };
    [(d, d), (-d, d), (d, -d), (-d, -d)]
        .into_iter()
        .find(|(dx, dy)| inside(*dx, *dy))
        .unwrap_or((d, d))
}

/// An arrow whose head is at the bitmap's `tip` and whose tail is `tail` pixels away from it (any direction), with
/// a white rim like the cursor's, at `scale`. A `label` (the agent's) sits on an orange pill past the tail. An
/// arrow shorter than its head is drawn at its head's length in the same direction (a click with no drag points
/// down and to the right of where it was made, from up and left). Only the pixels near the shape are worked out,
/// so a long arrow across a large page costs its length, not its box.
pub fn compose_arrow(tail: (f64, f64), scale: f64, ink: ArrowInk, label: &str) -> CursorBitmap {
    let s = clean_scale(scale);
    let half = RIM_PX * s / 2.0;
    let head_len = HEAD_LEN_PX * s;
    let head_w = HEAD_W_PX * s;
    let shaft = SHAFT_PX * s / 2.0;
    let mut v = (
        tail.0.clamp(-ARROW_MAX, ARROW_MAX),
        tail.1.clamp(-ARROW_MAX, ARROW_MAX),
    );
    if !(v.0.is_finite() && v.1.is_finite()) {
        v = (0.0, 0.0);
    }
    let min_len = head_len * 1.5;
    let len = (v.0 * v.0 + v.1 * v.1).sqrt();
    if len < min_len {
        let (ux, uy) = if len > 0.0 {
            (v.0 / len, v.1 / len)
        } else {
            (
                std::f64::consts::FRAC_1_SQRT_2,
                std::f64::consts::FRAC_1_SQRT_2,
            )
        };
        v = (ux * min_len, uy * min_len);
    }
    let len = (v.0 * v.0 + v.1 * v.1).sqrt();
    // From the tail towards the head, and across it.
    let (ux, uy) = (-v.0 / len, -v.1 / len);
    let (nx, ny) = (-uy, ux);
    // The label's pill, past the tail on the side away from the head.
    let text: String = label.trim().chars().take(POINT_LABEL_CHARS).collect();
    let tag_h = (TAG_H * s).round().max(1.0) as u32;
    let (text_w, mask) = if matches!(ink, ArrowInk::Agent) && !text.is_empty() {
        label_mask((TAG_FONT * s).round().max(1.0) as u32, tag_h, &text)
    } else {
        (0, Vec::new())
    };
    let pad = (TAG_PAD * s).round() as u32;
    let tag_w = if text_w == 0 { 0 } else { text_w + 2 * pad };
    let gap = (4.0 * s).round();
    // In head-relative pixels: the pill's top left.
    let tag_at = (
        if v.0 >= 0.0 {
            v.0 + gap
        } else {
            v.0 - gap - f64::from(tag_w)
        },
        if v.1 >= 0.0 {
            v.1 + gap
        } else {
            v.1 - gap - f64::from(tag_h)
        },
    );
    // The box, in head-relative pixels, padded for the rim and the head's width.
    let m = head_w + half + 2.0;
    let (mut bx0, mut by0) = (v.0.min(0.0) - m, v.1.min(0.0) - m);
    let (mut bx1, mut by1) = (v.0.max(0.0) + m, v.1.max(0.0) + m);
    if tag_w > 0 {
        bx0 = bx0.min(tag_at.0 - 1.0);
        by0 = by0.min(tag_at.1 - 1.0);
        bx1 = bx1.max(tag_at.0 + f64::from(tag_w) + 1.0);
        by1 = by1.max(tag_at.1 + f64::from(tag_h) + 1.0);
    }
    let (ox, oy) = (bx0.floor(), by0.floor());
    let w = (bx1 - ox).ceil().max(1.0) as u32;
    let h = (by1 - oy).ceil().max(1.0) as u32;
    let head = (-ox, -oy);
    let tail_pt = (v.0 - ox, v.1 - oy);
    let base = (head.0 - ux * head_len, head.1 - uy * head_len);
    let tri = [
        head,
        (base.0 + nx * head_w / 2.0, base.1 + ny * head_w / 2.0),
        (base.0 - nx * head_w / 2.0, base.1 - ny * head_w / 2.0),
    ];
    // The shaft runs into the head a little, so the two meet with no seam.
    let shaft_end = (base.0 + ux * 2.0 * s, base.1 + uy * 2.0 * s);
    let colour = ink.colour();
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    let paint = |px: i64, py: i64, bgra: &mut [u8]| {
        if px < 0 || py < 0 || px >= i64::from(w) || py >= i64::from(h) {
            return;
        }
        let (cx, cy) = (px as f64 + 0.5, py as f64 + 0.5);
        let d = polygon_distance(cx, cy, &tri)
            .min(segment_distance(cx, cy, tail_pt, shaft_end) - shaft);
        let o = (half - d + 0.5).clamp(0.0, 1.0) as f32;
        if o <= 0.0 {
            return;
        }
        let f = (-half - d + 0.5).clamp(0.0, 1.0) as f32;
        let p = over(over([0.0; 4], (255, 255, 255), o), colour, f);
        let i = ((py as u32 * w + px as u32) * 4) as usize;
        for ch in 0..4 {
            bgra[i + ch] = p[ch].round().clamp(0.0, 255.0) as u8;
        }
    };
    // Along the shaft, a square round each step; then the head's box. Every pixel is worked out from the whole
    // shape, so one reached twice comes out the same.
    let reach = (shaft + half + 2.0).ceil() as i64;
    let steps = len.ceil() as i64;
    for k in 0..=steps {
        let t = k as f64 / steps.max(1) as f64;
        let (cx, cy) = (
            tail_pt.0 + (shaft_end.0 - tail_pt.0) * t,
            tail_pt.1 + (shaft_end.1 - tail_pt.1) * t,
        );
        for py in (cy.floor() as i64 - reach)..=(cy.floor() as i64 + reach) {
            for px in (cx.floor() as i64 - reach)..=(cx.floor() as i64 + reach) {
                paint(px, py, &mut bgra);
            }
        }
    }
    let hx0 = tri.iter().map(|p| p.0).fold(f64::MAX, f64::min) - half - 2.0;
    let hy0 = tri.iter().map(|p| p.1).fold(f64::MAX, f64::min) - half - 2.0;
    let hx1 = tri.iter().map(|p| p.0).fold(f64::MIN, f64::max) + half + 2.0;
    let hy1 = tri.iter().map(|p| p.1).fold(f64::MIN, f64::max) + half + 2.0;
    for py in hy0.floor() as i64..=hy1.ceil() as i64 {
        for px in hx0.floor() as i64..=hx1.ceil() as i64 {
            paint(px, py, &mut bgra);
        }
    }
    // The label's pill goes under the arrow: each of its pixels once.
    if tag_w > 0 {
        let (tx0, ty0) = (
            (tag_at.0 - ox).round() as u32,
            (tag_at.1 - oy).round() as u32,
        );
        for ty in 0..tag_h {
            for tx in 0..tag_w {
                let a = pill_coverage(
                    f64::from(tx) + 0.5,
                    f64::from(ty) + 0.5,
                    f64::from(tag_w),
                    f64::from(tag_h),
                ) as f32;
                if a <= 0.0 || tx0 + tx >= w || ty0 + ty >= h {
                    continue;
                }
                let mut p = over([0.0; 4], ORANGE, a);
                if tx >= pad && tx - pad < text_w {
                    let ink_a = f32::from(mask[(ty * text_w + tx - pad) as usize]) / 255.0;
                    p = over(p, INK, ink_a * a);
                }
                let i = (((ty0 + ty) * w + tx0 + tx) * 4) as usize;
                let k = 1.0 - f32::from(bgra[i + 3]) / 255.0;
                for ch in 0..4 {
                    bgra[i + ch] = (f32::from(bgra[i + ch]) + p[ch] * k)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
    CursorBitmap {
        w,
        h,
        bgra,
        tip: (head.0.round() as i32, head.1.round() as i32),
    }
}

/// Lays `bmp` (premultiplied BGRA) over a straight RGBA picture of `w * h` with its tip at (x, y): an arrow drawn into
/// a screenshot, where it is on the screen. Whatever falls outside the picture is left out.
pub fn blend_onto_rgba(rgba: &mut [u8], w: u32, h: u32, at: (i32, i32), bmp: &CursorBitmap) {
    if rgba.len() != (w as usize) * (h as usize) * 4
        || bmp.bgra.len() != (bmp.w * bmp.h * 4) as usize
    {
        return;
    }
    let (x0, y0) = (at.0 - bmp.tip.0, at.1 - bmp.tip.1);
    for by in 0..bmp.h {
        let y = y0 + by as i32;
        if y < 0 || y >= h as i32 {
            continue;
        }
        for bx in 0..bmp.w {
            let x = x0 + bx as i32;
            if x < 0 || x >= w as i32 {
                continue;
            }
            let s = ((by * bmp.w + bx) * 4) as usize;
            let a = u32::from(bmp.bgra[s + 3]);
            if a == 0 {
                continue;
            }
            let d = ((y as u32 * w + x as u32) * 4) as usize;
            let k = 255 - a;
            // Premultiplied source over the picture (its alpha kept: a screenshot is opaque).
            for (ch, src) in [(0, 2), (1, 1), (2, 0)] {
                let under = u32::from(rgba[d + ch]);
                rgba[d + ch] =
                    ((u32::from(bmp.bgra[s + src]) * 255 + under * k + 127) / 255).min(255) as u8;
            }
            rgba[d + 3] = (a + u32::from(rgba[d + 3]) * k / 255).min(255) as u8;
        }
    }
}

// ---------------------------------------------------------------- Part B: GDI and the window

#[cfg(windows)]
mod win {
    use super::CursorBitmap;
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use std::sync::Once;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
        BLENDFUNCTION, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleDC,
        CreateDIBSection, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DIB_RGB_COLORS,
        DT_CALCRECT, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject,
        DrawTextW, FW_NORMAL, FillRect, GdiFlush, GetTextExtentPoint32W, HBITMAP, HDC, HGDIOBJ,
        OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, HTCLIENT, HTTRANSPARENT, IDC_CROSS,
        LoadCursorW, MA_NOACTIVATE, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SetCursor,
        ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
        WM_MOUSEMOVE, WM_NCHITTEST, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WNDCLASSW,
        WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
    };

    const CLASS: &str = "FlareAgentCursor";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn dib_info(w: u32, h: u32) -> BITMAPINFO {
        BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [Default::default()],
        }
    }

    /// The tag's text, white on black, read back as 0..255 coverage: (width, `width * h` bytes).
    pub fn label_mask(font_px: u32, h: u32, text: &str) -> (u32, Vec<u8>) {
        if text.is_empty() || h == 0 {
            return (0, Vec::new());
        }
        let face = wide("Segoe UI");
        let w16: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: a memory DC and a font made here and released below; `face` outlives the call.
        let (hdc, font) = unsafe {
            let hdc = CreateCompatibleDC(null_mut());
            let font = CreateFontW(
                -(font_px as i32),
                0,
                0,
                0,
                600,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                ANTIALIASED_QUALITY as u32,
                0,
                face.as_ptr(),
            );
            (hdc, font)
        };
        let mut ext = SIZE { cx: 0, cy: 0 };
        // SAFETY: the font is ours and selected into our DC; `w16` and `ext` live across the call.
        let old_font = unsafe {
            let old = SelectObject(hdc, font);
            GetTextExtentPoint32W(hdc, w16.as_ptr(), w16.len() as i32, &mut ext);
            old
        };
        let w = (ext.cx.max(0) as u32 + 1).min(4096);
        let n = (w * h) as usize;
        let info = dib_info(w, h);
        let mut bits: *mut c_void = null_mut();
        // SAFETY: a 32-bit DIB section on our DC; GDI fills `bits`.
        let bmp = unsafe { CreateDIBSection(hdc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0) };
        let mut out = vec![0u8; n];
        if !bmp.is_null() && !bits.is_null() {
            let mut w16 = w16.clone();
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            };
            // SAFETY: our bitmap into our DC; `bits` holds n * 4 writable bytes; `w16` and `rc` live
            // across the call.
            unsafe {
                let old_bmp = SelectObject(hdc, bmp);
                std::ptr::write_bytes(bits as *mut u8, 0, n * 4);
                SetBkMode(hdc, TRANSPARENT as i32);
                SetTextColor(hdc, 0x00FF_FFFF);
                DrawTextW(
                    hdc,
                    w16.as_mut_ptr(),
                    w16.len() as i32,
                    &mut rc,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
                let src = std::slice::from_raw_parts(bits as *const u8, n * 4);
                // BGRA: the red channel is byte 2.
                for (o, p) in out.iter_mut().zip(src.as_chunks::<4>().0.iter()) {
                    *o = p[2];
                }
                SelectObject(hdc, old_bmp);
            }
        }
        // SAFETY: release everything made here, after the last read of `bits`.
        unsafe {
            SelectObject(hdc, old_font);
            if !bmp.is_null() {
                DeleteObject(bmp);
            }
            DeleteObject(font);
            DeleteDC(hdc);
        }
        (w, out)
    }

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            // Never the mouse's, never activated.
            WM_NCHITTEST => HTTRANSPARENT as LRESULT,
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            // SAFETY: the default handling of the window's own message.
            _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
        }
    }

    fn register() -> bool {
        static ONCE: Once = Once::new();
        static OK: AtomicBool = AtomicBool::new(false);
        ONCE.call_once(|| {
            // SAFETY: the class name is leaked so it outlives the class; the procedure is ours.
            let ok = unsafe {
                let name: &'static [u16] = Box::leak(wide(CLASS).into_boxed_slice());
                let wc = WNDCLASSW {
                    style: 0,
                    lpfnWndProc: Some(proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: GetModuleHandleW(null()),
                    hIcon: null_mut(),
                    hCursor: null_mut(),
                    hbrBackground: null_mut(),
                    lpszMenuName: null(),
                    lpszClassName: name.as_ptr(),
                };
                RegisterClassW(&wc) != 0
            };
            OK.store(ok, Ordering::SeqCst);
        });
        OK.load(Ordering::SeqCst)
    }

    /// The pointer label's box: the text drawn by GDI with ClearType on the bubble's opaque fill (as Flare Browser's
    /// tooltip bubble), one line, padded. BGRA, `w * h * 4`; its alpha is GDI's and is not read.
    pub fn bubble_box(text: &str, scale: f32) -> Option<(i32, i32, Vec<u8>)> {
        use flare_surfaces::agent_label::{FILL, FONT_PX, INK, PAD_X, PAD_Y};
        let colorref =
            |[r, g, b]: [u8; 3]| u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16);
        let mut chars: Vec<u16> = text.encode_utf16().collect();
        let n = i32::try_from(chars.len()).ok()?;
        if n == 0 {
            return None;
        }
        let face = wide("Segoe UI");
        let flags = DT_SINGLELINE | DT_NOPREFIX;
        // SAFETY: GDI objects made here and let go before the return; the read of the DIB stays inside its `w * h * 4`
        // bytes; `chars` and `face` outlive the calls that read them.
        unsafe {
            let dc: HDC = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return None;
            }
            let font = CreateFontW(
                -((FONT_PX * scale).round() as i32),
                0,
                0,
                0,
                FW_NORMAL as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                CLEARTYPE_QUALITY as u32,
                0,
                face.as_ptr(),
            );
            let old_font = SelectObject(dc, font as HGDIOBJ);
            let mut r = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            DrawTextW(dc, chars.as_mut_ptr(), n, &mut r, flags | DT_CALCRECT);
            let (tw, th) = ((r.right - r.left).max(1), (r.bottom - r.top).max(1));
            let (px, py) = (
                (PAD_X * scale).round() as i32,
                (PAD_Y * scale).round() as i32,
            );
            let (w, h) = (tw + 2 * px, th + 2 * py);
            let mut out = None;
            let info = dib_info(w as u32, h as u32);
            let mut bits: *mut c_void = null_mut();
            let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if !bmp.is_null() && !bits.is_null() {
                let old_bmp = SelectObject(dc, bmp as HGDIOBJ);
                let brush = CreateSolidBrush(colorref(FILL));
                let all = RECT {
                    left: 0,
                    top: 0,
                    right: w,
                    bottom: h,
                };
                FillRect(dc, &all, brush);
                DeleteObject(brush as HGDIOBJ);
                SetBkMode(dc, TRANSPARENT as i32);
                SetTextColor(dc, colorref(INK));
                let mut at = RECT {
                    left: px,
                    top: py,
                    right: px + tw,
                    bottom: py + th,
                };
                DrawTextW(dc, chars.as_mut_ptr(), n, &mut at, flags);
                GdiFlush();
                let len = (w as usize) * (h as usize) * 4;
                out = Some((
                    w,
                    h,
                    std::slice::from_raw_parts(bits as *const u8, len).to_vec(),
                ));
                SelectObject(dc, old_bmp);
            }
            if !bmp.is_null() {
                DeleteObject(bmp as HGDIOBJ);
            }
            SelectObject(dc, old_font);
            DeleteObject(font as HGDIOBJ);
            DeleteDC(dc);
            out
        }
    }

    /// A memory DC with one 32-bit DIB selected into it, kept from frame to frame: a layered window's pixels are
    /// painted straight into it and handed to the system, with no DIB made per frame (the glow repaints every frame
    /// for a whole turn). Made again only when the size changes.
    struct Dib {
        dc: HDC,
        bmp: HBITMAP,
        old: HGDIOBJ,
        bits: *mut u8,
        w: i32,
        h: i32,
    }

    impl Dib {
        fn new() -> Option<Self> {
            // SAFETY: a memory DC made here, let go in `Drop`.
            let dc = unsafe { CreateCompatibleDC(null_mut()) };
            (!dc.is_null()).then_some(Self {
                dc,
                bmp: null_mut(),
                old: null_mut(),
                bits: null_mut(),
                w: 0,
                h: 0,
            })
        }

        /// The DIB at `w` by `h` (made again only when the size changes). False when it could not be made.
        fn size(&mut self, w: i32, h: i32) -> bool {
            if w <= 0 || h <= 0 || w > 16_384 || h > 16_384 {
                return false;
            }
            if (w, h) == (self.w, self.h) && !self.bits.is_null() {
                return true;
            }
            self.free();
            let info = dib_info(w as u32, h as u32);
            let mut bits: *mut c_void = null_mut();
            // SAFETY: a DIB section on our own DC, selected into it; the old one was let go above.
            unsafe {
                let bmp =
                    CreateDIBSection(self.dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
                if bmp.is_null() || bits.is_null() {
                    if !bmp.is_null() {
                        DeleteObject(bmp as HGDIOBJ);
                    }
                    return false;
                }
                self.old = SelectObject(self.dc, bmp as HGDIOBJ);
                self.bmp = bmp;
            }
            self.bits = bits as *mut u8;
            (self.w, self.h) = (w, h);
            true
        }

        fn free(&mut self) {
            if !self.bmp.is_null() {
                // SAFETY: our own DC and DIB; the DC's first bitmap goes back in before the DIB is deleted.
                unsafe {
                    SelectObject(self.dc, self.old);
                    DeleteObject(self.bmp as HGDIOBJ);
                }
            }
            self.bmp = null_mut();
            self.bits = null_mut();
            (self.w, self.h) = (0, 0);
        }

        /// The DIB's pixels (premultiplied BGRA rows, top down).
        fn pixels(&mut self) -> &mut [u8] {
            if self.bits.is_null() {
                return &mut [];
            }
            let n = (self.w as usize) * (self.h as usize) * 4;
            // SAFETY: the DIB is `w * h * 4` bytes, live while `bmp` is, and only this value writes it.
            unsafe { std::slice::from_raw_parts_mut(self.bits, n) }
        }

        /// The alpha of the pixel `(x, y)` (the e2e's probe of the real buffer).
        fn alpha_at(&self, x: i32, y: i32) -> Option<u8> {
            if self.bits.is_null() || x < 0 || y < 0 || x >= self.w || y >= self.h {
                return None;
            }
            let i = ((y * self.w + x) * 4 + 3) as usize;
            // SAFETY: inside the live DIB of `w * h * 4` bytes; only read.
            Some(unsafe { *self.bits.add(i) })
        }

        /// Hands the pixels to the layered window `hwnd` with its top left at (x, y) on the screen, `alpha` over all.
        fn present(&self, hwnd: HWND, (x, y): (i32, i32), alpha: u8) -> bool {
            if self.bits.is_null() {
                return false;
            }
            let dst = POINT { x, y };
            let size = SIZE {
                cx: self.w,
                cy: self.h,
            };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: alpha,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            // SAFETY: our own layered window and DC with its DIB selected; every pointer lives across the call.
            unsafe {
                UpdateLayeredWindow(
                    hwnd,
                    null_mut(),
                    &dst,
                    &size,
                    self.dc,
                    &src,
                    0,
                    &blend,
                    ULW_ALPHA,
                ) != 0
            }
        }
    }

    impl Drop for Dib {
        fn drop(&mut self) {
            self.free();
            // SAFETY: our own DC, made in `new`.
            unsafe { DeleteDC(self.dc) };
        }
    }

    /// Gives a layered window of ours a picture of `w * h` premultiplied BGRA pixels, which `fill` writes, with its top
    /// left at (x, y) on the screen and `alpha` over all, through a DIB made for this one picture (the arrow pad, shown
    /// once per drag). True when Windows took it.
    fn layered_update(
        hwnd: HWND,
        at: (i32, i32),
        (w, h): (u32, u32),
        alpha: u8,
        fill: impl FnOnce(&mut [u8]),
    ) -> bool {
        let Some(mut dib) = Dib::new() else {
            return false;
        };
        if !dib.size(w as i32, h as i32) {
            return false;
        }
        fill(dib.pixels());
        dib.present(hwnd, at, alpha)
    }

    /// The real window: made the first time the pointer (or a strip of the glow) is shown, destroyed with this value.
    /// It keeps its DIB between frames.
    pub struct CursorWindow {
        owner: isize,
        hwnd: isize,
        visible: bool,
        dib: Option<Dib>,
    }

    impl CursorWindow {
        pub fn new(owner: isize) -> Self {
            Self {
                owner,
                hwnd: 0,
                visible: false,
                dib: None,
            }
        }

        fn window(&mut self) -> Option<HWND> {
            if self.hwnd == 0 && self.owner != 0 && register() {
                let class = wide(CLASS);
                // SAFETY: a popup owned by Flare's own window, of the class registered above.
                let h = unsafe {
                    CreateWindowExW(
                        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                        class.as_ptr(),
                        class.as_ptr(),
                        WS_POPUP,
                        0,
                        0,
                        1,
                        1,
                        self.owner as HWND,
                        null_mut(),
                        GetModuleHandleW(null()),
                        null(),
                    )
                };
                if h.is_null() {
                    log::warn!("agent cursor: the window was not made");
                    // Not asked again: the cursor is a nicety, not worth a retry per frame.
                    self.owner = 0;
                } else {
                    self.hwnd = h as isize;
                }
            }
            (self.hwnd != 0).then_some(self.hwnd as HWND)
        }

        /// The window's DIB at `w` by `h`, to paint the next picture into (the window made if it is not yet). None
        /// when there is no window or no DIB.
        pub fn buffer(&mut self, w: i32, h: i32) -> Option<&mut [u8]> {
            self.window()?;
            if self.dib.is_none() {
                self.dib = Dib::new();
            }
            let dib = self.dib.as_mut()?;
            dib.size(w, h).then(|| dib.pixels())
        }

        /// Shows the picture in the DIB with its top left at (x, y) on the screen, `alpha` over all, without taking the
        /// focus. True when Windows took it.
        pub fn present(&mut self, x: i32, y: i32, alpha: u8) -> bool {
            let (Some(dib), true) = (self.dib.as_ref(), self.hwnd != 0) else {
                return false;
            };
            let ok = dib.present(self.hwnd as HWND, (x, y), alpha);
            if ok && !self.visible {
                // SAFETY: our own window; shown without taking the focus.
                unsafe { ShowWindow(self.hwnd as HWND, SW_SHOWNOACTIVATE) };
                self.visible = true;
            }
            ok
        }

        /// Shown now.
        pub fn visible(&self) -> bool {
            self.visible
        }

        /// The alpha of the pixel `(x, y)` of the picture last painted (the e2e's probe), and the picture's size.
        pub fn alpha_at(&self, x: i32, y: i32) -> Option<u8> {
            self.dib.as_ref()?.alpha_at(x, y)
        }

        pub fn size(&self) -> (i32, i32) {
            self.dib.as_ref().map_or((0, 0), |d| (d.w, d.h))
        }
    }

    impl super::CursorShell for CursorWindow {
        fn show_at(&mut self, x: i32, y: i32, bmp: &CursorBitmap, alpha: u8) -> bool {
            if bmp.w == 0 || bmp.h == 0 || bmp.bgra.len() != (bmp.w * bmp.h * 4) as usize {
                return false;
            }
            let Some(px) = self.buffer(bmp.w as i32, bmp.h as i32) else {
                return false;
            };
            px.copy_from_slice(&bmp.bgra);
            self.present(x - bmp.tip.0, y - bmp.tip.1, alpha)
        }

        fn set_alpha(&mut self, alpha: u8) -> bool {
            if !self.visible || self.hwnd == 0 {
                return false;
            }
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: alpha,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            // SAFETY: our own layered window; with no source DC it keeps its picture and place and takes
            // only the new blend, which lives across the call.
            unsafe {
                UpdateLayeredWindow(
                    self.hwnd as HWND,
                    null_mut(),
                    null(),
                    null(),
                    null_mut(),
                    null(),
                    0,
                    &blend,
                    ULW_ALPHA,
                ) != 0
            }
        }

        fn hide(&mut self) {
            if self.visible && self.hwnd != 0 {
                // SAFETY: our own window.
                unsafe { ShowWindow(self.hwnd as HWND, SW_HIDE) };
            }
            self.visible = false;
        }
    }

    impl Drop for CursorWindow {
        fn drop(&mut self) {
            // The DIB first (its DC is ours alone), then the window.
            self.dib = None;
            if self.hwnd != 0 {
                // SAFETY: our own window, on the thread that made it.
                unsafe { DestroyWindow(self.hwnd as HWND) };
                self.hwnd = 0;
            }
        }
    }

    // ---- the pad the person draws an arrow on ----------------------------------------------------------------

    const PAD_CLASS: &str = "FlareArrowPad";

    /// What the pad's window heard: presses, moves and releases (the probe reads them).
    static PAD_DOWN: AtomicU32 = AtomicU32::new(0);
    static PAD_MOVE: AtomicU32 = AtomicU32::new(0);
    static PAD_UP: AtomicU32 = AtomicU32::new(0);

    /// (presses, moves, releases) the pad's windows have had since the process began.
    pub fn pad_heard() -> (u32, u32, u32) {
        (
            PAD_DOWN.load(Ordering::SeqCst),
            PAD_MOVE.load(Ordering::SeqCst),
            PAD_UP.load(Ordering::SeqCst),
        )
    }

    unsafe extern "system" fn pad_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            // The mouse's everywhere on the pad, but never activated: the page keeps the keyboard.
            WM_NCHITTEST => HTCLIENT as LRESULT,
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            WM_SETCURSOR => {
                // SAFETY: a system cursor, set while the pointer is over our own window.
                unsafe { SetCursor(LoadCursorW(null_mut(), IDC_CROSS)) };
                1
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
                PAD_DOWN.fetch_add(1, Ordering::SeqCst);
                // SAFETY: our own window takes the mouse until the button is let go (no keyboard focus moves).
                unsafe { SetCapture(hwnd) };
                0
            }
            WM_MOUSEMOVE => {
                PAD_MOVE.fetch_add(1, Ordering::SeqCst);
                0
            }
            WM_LBUTTONUP | WM_RBUTTONUP => {
                PAD_UP.fetch_add(1, Ordering::SeqCst);
                // SAFETY: lets go of the capture taken above.
                unsafe { ReleaseCapture() };
                0
            }
            // SAFETY: the default handling of the window's own message.
            _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
        }
    }

    fn register_pad() -> bool {
        static ONCE: Once = Once::new();
        static OK: AtomicBool = AtomicBool::new(false);
        ONCE.call_once(|| {
            // SAFETY: the class name is leaked so it outlives the class; the procedure is ours.
            let ok = unsafe {
                let name: &'static [u16] = Box::leak(wide(PAD_CLASS).into_boxed_slice());
                let wc = WNDCLASSW {
                    style: 0,
                    lpfnWndProc: Some(pad_proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: GetModuleHandleW(null()),
                    hIcon: null_mut(),
                    hCursor: null_mut(),
                    hbrBackground: null_mut(),
                    lpszMenuName: null(),
                    lpszClassName: name.as_ptr(),
                };
                RegisterClassW(&wc) != 0
            };
            OK.store(ok, Ordering::SeqCst);
        });
        OK.load(Ordering::SeqCst)
    }

    /// The pad over the page while the person draws an arrow: a layered popup owned by Flare's window, every pixel at
    /// alpha 1 (all but clear, and so the mouse's), never activated, so a press on it reaches neither the page nor the
    /// keyboard focus. Made the first time it is shown, destroyed with this value.
    pub struct PadWindow {
        owner: isize,
        hwnd: isize,
        /// Where it covers now, while shown.
        at: Option<(i32, i32, u32, u32)>,
    }

    impl PadWindow {
        pub fn new(owner: isize) -> Self {
            Self {
                owner,
                hwnd: 0,
                at: None,
            }
        }

        /// The window, for the probe.
        pub fn hwnd(&self) -> isize {
            self.hwnd
        }

        fn window(&mut self) -> Option<HWND> {
            if self.hwnd == 0 && self.owner != 0 && register_pad() {
                let class = wide(PAD_CLASS);
                // SAFETY: a popup owned by Flare's own window, of the class registered above.
                let h = unsafe {
                    CreateWindowExW(
                        WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                        class.as_ptr(),
                        class.as_ptr(),
                        WS_POPUP,
                        0,
                        0,
                        1,
                        1,
                        self.owner as HWND,
                        null_mut(),
                        GetModuleHandleW(null()),
                        null(),
                    )
                };
                if h.is_null() {
                    log::warn!("arrow pad: the window was not made");
                    self.owner = 0;
                } else {
                    self.hwnd = h as isize;
                }
            }
            (self.hwnd != 0).then_some(self.hwnd as HWND)
        }
    }

    impl super::PadShell for PadWindow {
        fn show(&mut self, x: i32, y: i32, w: u32, h: u32) -> bool {
            if w == 0 || h == 0 || w > 16_384 || h > 16_384 {
                return false;
            }
            if self.at == Some((x, y, w, h)) {
                return true;
            }
            let Some(hwnd) = self.window() else {
                return false;
            };
            let ok = layered_update(hwnd, (x, y), (w, h), 255, |bits| {
                for p in bits.as_chunks_mut::<4>().0 {
                    *p = [0, 0, 0, 1];
                }
            });
            if ok {
                if self.at.is_none() {
                    // SAFETY: our own window; shown without taking the focus.
                    unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
                }
                self.at = Some((x, y, w, h));
            }
            ok
        }

        fn hide(&mut self) {
            if self.at.take().is_some() && self.hwnd != 0 {
                let hwnd = self.hwnd as HWND;
                // SAFETY: our own window. A capture it holds goes with it; another window's (a drag in Flare's own)
                // is not the pad's to let go.
                unsafe {
                    if GetCapture() == hwnd {
                        ReleaseCapture();
                    }
                    ShowWindow(hwnd, SW_HIDE);
                }
            }
        }
    }

    impl Drop for PadWindow {
        fn drop(&mut self) {
            if self.hwnd != 0 {
                // SAFETY: our own window, on the thread that made it.
                unsafe { DestroyWindow(self.hwnd as HWND) };
                self.hwnd = 0;
            }
        }
    }

    #[cfg(test)]
    mod pad_tests {
        use super::super::PadShell;
        use super::*;

        /// A window of the test's own thread that is never shown.
        fn hidden() -> HWND {
            let class = wide("STATIC");
            // SAFETY: a system class, NUL-terminated and alive for the call; no owner and never shown.
            let h = unsafe {
                CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                    class.as_ptr(),
                    class.as_ptr(),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    null_mut(),
                    null_mut(),
                    GetModuleHandleW(null()),
                    null(),
                )
            };
            assert!(!h.is_null(), "the test's window was not made");
            h
        }

        #[test]
        fn hiding_the_pad_lets_go_of_its_own_capture_only() {
            let other = hidden();
            // The pad closes its window when it is dropped.
            let mut pad = PadWindow {
                owner: 0,
                hwnd: hidden() as isize,
                at: Some((0, 0, 1, 1)),
            };
            // SAFETY: windows of this thread, and plain reads of its capture.
            unsafe {
                SetCapture(other);
                pad.hide();
                assert!(GetCapture() == other, "a drag elsewhere keeps the mouse");
                pad.at = Some((0, 0, 1, 1));
                SetCapture(pad.hwnd as HWND);
                pad.hide();
                assert!(GetCapture().is_null(), "the pad's own capture goes");
                DestroyWindow(other);
            }
        }
    }
}

#[cfg(windows)]
pub use win::{CursorWindow, PadWindow, pad_heard};

/// The agent's arrow (and the person's kept one): a window of its own like the cursor's, transparent to the mouse.
#[cfg(windows)]
pub struct ArrowWindow(CursorWindow);

#[cfg(windows)]
impl ArrowWindow {
    pub fn new(owner: isize) -> Self {
        Self(CursorWindow::new(owner))
    }
}

#[cfg(windows)]
impl CursorShell for ArrowWindow {
    fn show_at(&mut self, x: i32, y: i32, bmp: &CursorBitmap, alpha: u8) -> bool {
        self.0.show_at(x, y, bmp, alpha)
    }

    fn set_alpha(&mut self, alpha: u8) -> bool {
        self.0.set_alpha(alpha)
    }

    fn hide(&mut self) {
        self.0.hide();
    }
}

/// The glow's windows: one per edge strip, each a [`CursorWindow`] keeping its DIB, painted on every frame the look
/// changes (Flare Browser's `GlowWindows`).
#[cfg(windows)]
pub struct GlowWindow {
    parts: Vec<CursorWindow>,
    painter: Painter,
    /// One painted frame's time (ms), smoothed, and its worst; frames painted and frames found unchanged.
    frame_ms: f64,
    worst_ms: f64,
    frames: u64,
    skipped: u64,
}

#[cfg(windows)]
impl GlowWindow {
    pub fn new(owner: isize) -> Self {
        Self {
            parts: (0..4).map(|_| CursorWindow::new(owner)).collect(),
            painter: Painter::default(),
            frame_ms: 0.0,
            worst_ms: 0.0,
            frames: 0,
            skipped: 0,
        }
    }

    fn hide_parts(&mut self) {
        for part in &mut self.parts {
            part.hide();
        }
    }
}

#[cfg(windows)]
impl GlowShell for GlowWindow {
    fn frame(
        &mut self,
        at: (i32, i32),
        size: (i32, i32),
        scale: f32,
        look: &Look,
        now: f64,
    ) -> bool {
        match self.painter.begin(size.0, size.1, scale, look, at, now) {
            Step::Settling => {
                self.hide_parts();
                return false;
            }
            // Only when every strip is up (Flare Browser's): a strip whose DIB or present failed is tried again.
            Step::Unchanged if self.parts.iter().all(CursorWindow::visible) => {
                self.skipped += 1;
                return true;
            }
            Step::Unchanged | Step::Paint => {}
        }
        let t0 = std::time::Instant::now();
        let st = self.painter.strips();
        let [a, b, c, d] = &mut self.parts[..] else {
            return false;
        };
        let bufs = [
            a.buffer(st[0].w, st[0].h),
            b.buffer(st[1].w, st[1].h),
            c.buffer(st[2].w, st[2].h),
            d.buffer(st[3].w, st[3].h),
        ];
        let ready = [0, 1, 2, 3].map(|i| bufs[i].is_some());
        let outs = bufs.map(|b| b.unwrap_or(&mut []));
        self.painter.paint(scale, look, at, outs, ready);
        let mut shown = false;
        for (i, part) in self.parts.iter_mut().enumerate() {
            if ready[i] && part.present(at.0 + st[i].x, at.1 + st[i].y, 255) {
                shown = true;
            } else {
                part.hide();
            }
        }
        if !shown {
            self.painter.forget_drawn();
        }
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        self.frame_ms = if self.frames == 0 {
            ms
        } else {
            self.frame_ms * 0.9 + ms * 0.1
        };
        self.worst_ms = self.worst_ms.max(ms);
        self.frames += 1;
        shown
    }

    fn hide(&mut self) {
        self.hide_parts();
        self.painter.forget_drawn();
    }

    fn facts(&self) -> serde_json::Value {
        // Each strip's outer middle pixel in the DIB last handed to the system (top, bottom, left, right).
        let probe = |i: usize, p: &CursorWindow| {
            let (w, h) = p.size();
            match i {
                0 => p.alpha_at(w / 2, 0),
                1 => p.alpha_at(w / 2, h - 1),
                2 => p.alpha_at(0, h / 2),
                _ => p.alpha_at(w - 1, h / 2),
            }
        };
        serde_json::json!({
            "strips": self.parts.iter().map(|p| { let (w, h) = p.size(); [w, h] }).collect::<Vec<_>>(),
            "visible": self.parts.iter().map(CursorWindow::visible).collect::<Vec<_>>(),
            "edge_alpha": self.parts.iter().enumerate().map(|(i, p)| probe(i, p)).collect::<Vec<_>>(),
            "frame_ms": (self.frame_ms * 100.0).round() / 100.0,
            "worst_ms": (self.worst_ms * 100.0).round() / 100.0,
            "frames": self.frames,
            "skipped": self.skipped,
        })
    }
}

/// The tag's text rasterised by GDI: (width, `width * h` bytes of 0..255 coverage).
#[cfg(windows)]
fn label_mask(font_px: u32, h: u32, text: &str) -> (u32, Vec<u8>) {
    win::label_mask(font_px, h, text)
}

/// macOS: the tag's text drawn by AppKit (`page_overlay::label_mask`).
#[cfg(target_os = "macos")]
fn label_mask(font_px: u32, h: u32, text: &str) -> (u32, Vec<u8>) {
    crate::page_overlay::label_mask(font_px, h, text)
}

/// Other builds have no text drawing: a tag of about the right width with no ink.
#[cfg(not(any(windows, target_os = "macos")))]
fn label_mask(font_px: u32, h: u32, text: &str) -> (u32, Vec<u8>) {
    let w = (text.chars().count() as u32 * font_px * 3 / 5).max(1);
    (w, vec![0; (w * h) as usize])
}

/// The window side of the cursor, so a test (and `--e2e`) can stand in for it.
pub trait CursorShell {
    /// Shows `bmp` with its tip at (x, y) in screen pixels, at `alpha` (255 opaque) over all. True when
    /// it was shown.
    fn show_at(&mut self, x: i32, y: i32, bmp: &CursorBitmap, alpha: u8) -> bool;
    /// The picture last shown, where it is, at a new `alpha` (a fade), with no new bitmap. False when
    /// that cannot be done (nothing shown); the caller shows it again whole.
    fn set_alpha(&mut self, alpha: u8) -> bool {
        let _ = alpha;
        false
    }
    /// Gone at once.
    fn hide(&mut self);
}

/// The window side of the pad the person draws an arrow on (a test and `--e2e` stand in for it).
pub trait PadShell {
    /// Covers (x, y, w, h) in screen pixels: all but clear, the mouse's, never the keyboard's. True when shown.
    fn show(&mut self, x: i32, y: i32, w: u32, h: u32) -> bool;
    /// Gone at once.
    fn hide(&mut self);
}

/// The window side of the glow round the page, so a test (and `--e2e`) can stand in for it: one frame of `look` along
/// the page area of `size` device pixels whose top left is `at` in screen pixels, at `scale`, at `now` (seconds on the
/// caller's clock, for the settle of a new size). True while the glow shows (an unchanged frame is not painted again,
/// a new size hides it until it settles).
pub trait GlowShell {
    fn frame(
        &mut self,
        at: (i32, i32),
        size: (i32, i32),
        scale: f32,
        look: &Look,
        now: f64,
    ) -> bool;
    /// Gone at once.
    fn hide(&mut self);
    /// What the e2e reads of the real buffers (nothing for a stand-in).
    fn facts(&self) -> serde_json::Value {
        serde_json::Value::Null
    }
}

/// What the cursor's shell was last told on this thread: the e2e probe and the tests read it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CursorRecord {
    pub shown: bool,
    /// The tip, in screen pixels.
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub alpha: u8,
    /// The glow's level, 0..255 (the glow's record only).
    pub level: u8,
    /// How many times it was drawn.
    pub draws: u64,
}

type Record = std::thread::LocalKey<std::cell::RefCell<CursorRecord>>;

std::thread_local! {
    static RECORD: std::cell::RefCell<CursorRecord> = std::cell::RefCell::new(CursorRecord::default());
    static BORDER_RECORD: std::cell::RefCell<CursorRecord> =
        std::cell::RefCell::new(CursorRecord::default());
    static ARROW_RECORD: std::cell::RefCell<CursorRecord> =
        std::cell::RefCell::new(CursorRecord::default());
    static MARK_RECORD: std::cell::RefCell<CursorRecord> =
        std::cell::RefCell::new(CursorRecord::default());
    static PAD_RECORD: std::cell::RefCell<CursorRecord> =
        std::cell::RefCell::new(CursorRecord::default());
}

/// What a [`RecordArrow`] (the agent's arrow) on this thread was last told: `x`, `y` the head.
pub fn recorded_arrow() -> CursorRecord {
    ARROW_RECORD.with(|r| r.borrow().clone())
}

/// What a [`RecordMark`] (the person's arrow) on this thread was last told: `x`, `y` the head.
pub fn recorded_mark() -> CursorRecord {
    MARK_RECORD.with(|r| r.borrow().clone())
}

/// What a [`RecordPad`] on this thread was last told: `x`, `y` its top left, `w`, `h` its size.
pub fn recorded_pad() -> CursorRecord {
    PAD_RECORD.with(|r| r.borrow().clone())
}

/// The agent's arrow's stand-in, as [`RecordCursor`] is the cursor's.
pub struct RecordArrow;

impl CursorShell for RecordArrow {
    fn show_at(&mut self, x: i32, y: i32, bmp: &CursorBitmap, alpha: u8) -> bool {
        record_show(&ARROW_RECORD, x, y, bmp, alpha)
    }

    fn hide(&mut self) {
        ARROW_RECORD.with(|r| r.borrow_mut().shown = false);
    }
}

/// The person's arrow's stand-in.
pub struct RecordMark;

impl CursorShell for RecordMark {
    fn show_at(&mut self, x: i32, y: i32, bmp: &CursorBitmap, alpha: u8) -> bool {
        record_show(&MARK_RECORD, x, y, bmp, alpha)
    }

    fn hide(&mut self) {
        MARK_RECORD.with(|r| r.borrow_mut().shown = false);
    }
}

/// The pad's stand-in.
pub struct RecordPad;

impl PadShell for RecordPad {
    fn show(&mut self, x: i32, y: i32, w: u32, h: u32) -> bool {
        PAD_RECORD.with(|r| {
            let mut r = r.borrow_mut();
            r.shown = true;
            (r.x, r.y, r.w, r.h, r.alpha) = (x, y, w, h, 1);
            r.draws += 1;
        });
        true
    }

    fn hide(&mut self) {
        PAD_RECORD.with(|r| r.borrow_mut().shown = false);
    }
}

/// What a [`RecordCursor`] on this thread was last told.
pub fn recorded() -> CursorRecord {
    RECORD.with(|r| r.borrow().clone())
}

/// What a [`RecordBorder`] on this thread was last told (`x`, `y` its top left).
pub fn recorded_border() -> CursorRecord {
    BORDER_RECORD.with(|r| r.borrow().clone())
}

fn record_show(rec: &'static Record, x: i32, y: i32, bmp: &CursorBitmap, alpha: u8) -> bool {
    rec.with(|r| {
        let mut r = r.borrow_mut();
        r.shown = true;
        (r.x, r.y, r.w, r.h, r.alpha) = (x, y, bmp.w, bmp.h, alpha);
        r.draws += 1;
    });
    true
}

fn record_alpha(rec: &'static Record, alpha: u8) -> bool {
    rec.with(|r| {
        let mut r = r.borrow_mut();
        if r.shown {
            r.alpha = alpha;
        }
        r.shown
    })
}

/// A shell that keeps what it is told and shows it nowhere: tests and `--e2e` runs never make the window.
pub struct RecordCursor;

impl CursorShell for RecordCursor {
    fn show_at(&mut self, x: i32, y: i32, bmp: &CursorBitmap, alpha: u8) -> bool {
        record_show(&RECORD, x, y, bmp, alpha)
    }

    fn set_alpha(&mut self, alpha: u8) -> bool {
        record_alpha(&RECORD, alpha)
    }

    fn hide(&mut self) {
        RECORD.with(|r| r.borrow_mut().shown = false);
    }
}

/// The glow's stand-in, as [`RecordCursor`] is the arrow's: it settles and skips frames as the windows do (the same
/// [`Painter`]) but paints nothing. Its record's `x`, `y` are the page area's top left, `w`, `h` its size, `alpha` the
/// glow's opacity and `level` its level (0..255), `draws` the frames that would be painted.
#[derive(Default)]
pub struct RecordBorder(Painter);

impl GlowShell for RecordBorder {
    fn frame(
        &mut self,
        at: (i32, i32),
        size: (i32, i32),
        scale: f32,
        look: &Look,
        now: f64,
    ) -> bool {
        let step = self.0.begin(size.0, size.1, scale, look, at, now);
        if step == Step::Paint {
            self.0.mark_shown(look, at);
        }
        BORDER_RECORD.with(|r| {
            let mut r = r.borrow_mut();
            match step {
                Step::Settling => r.shown = false,
                Step::Unchanged if r.shown => {}
                Step::Unchanged | Step::Paint => {
                    r.shown = true;
                    (r.x, r.y) = at;
                    (r.w, r.h) = (size.0.max(0) as u32, size.1.max(0) as u32);
                    r.alpha = (look.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
                    r.level = (look.level.clamp(0.0, 1.0) * 255.0).round() as u8;
                    r.draws += 1;
                }
            }
            r.shown
        })
    }

    fn hide(&mut self) {
        self.0.forget_drawn();
        BORDER_RECORD.with(|r| r.borrow_mut().shown = false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(b: &CursorBitmap, x: i32, y: i32) -> [u8; 4] {
        let i = ((y as u32 * b.w + x as u32) * 4) as usize;
        [b.bgra[i], b.bgra[i + 1], b.bgra[i + 2], b.bgra[i + 3]]
    }

    fn look(opacity: f64, level: f64) -> Look {
        Look {
            opacity,
            r: flare_surfaces::agent_glow::R_OPEN,
            level,
            angles: [0.0; 2],
        }
    }

    /// The label is the system's text on the dark bubble, inside its frame, at the tooltip's own size.
    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn the_label_is_a_small_dark_bubble_with_the_agent_s_name() {
        let (pic, m) = label_bubble(1.0, "Claude").expect("drawn");
        assert!(m > 0);
        let (iw, ih) = (pic.w - 2 * m, pic.h - 2 * m);
        assert!(iw > 30 && iw < 80, "width {iw}");
        assert!(ih > 14 && ih < 30, "height {ih}");
        // Inside its box, left of the text (padded 8 px): the fill, opaque.
        let i = (((pic.h / 2) * pic.w + m + 3) * 4) as usize;
        assert_eq!(pic.px[i + 3], 255);
        let f = agent_label::FILL;
        assert_eq!(&pic.px[i..i + 3], &[f[2], f[1], f[0]]);
        // Some ink: light pixels inside the box.
        let inked = (m..pic.h - m)
            .flat_map(|y| (m..pic.w - m).map(move |x| (x, y)))
            .filter(|&(x, y)| pic.px[((y * pic.w + x) * 4 + 1) as usize] > 0x90)
            .count();
        assert!(inked > 20, "{inked} pixels of text");
        // Scaled for the DPI, and another agent's name is its own (a longer name, a wider bubble).
        let (pic2, m2) = label_bubble(2.0, "Claude").expect("drawn");
        assert!(((pic2.h - 2 * m2) - 2 * ih).abs() <= 3);
        let (codex, mc) = label_bubble(1.0, "Codex agent").expect("drawn");
        assert!(codex.w - 2 * mc > iw);
        assert!(label_bubble(1.0, "  ").is_none());
    }

    #[test]
    fn a_picture_of_the_model_keeps_its_size_and_tip() {
        let p = Pic::new(3, 2);
        let b = CursorBitmap::from_pic(p, (1, 1));
        assert_eq!((b.w, b.h, b.tip, b.bgra.len()), (3, 2, (1, 1), 24));
    }

    #[test]
    fn the_glow_s_stand_in_settles_skips_and_records_the_look() {
        let mut r = RecordBorder::default();
        assert!(!recorded_border().shown);
        assert!(r.frame((5, 6), (400, 300), 1.0, &look(0.5, 0.25), 0.0));
        let rec = recorded_border();
        assert_eq!(
            (rec.x, rec.y, rec.w, rec.h, rec.alpha, rec.level, rec.draws),
            (5, 6, 400, 300, 128, 64, 1)
        );
        assert!(!recorded().shown, "not the pointer's");
        // The same frame is not drawn again; another look is.
        assert!(r.frame((5, 6), (400, 300), 1.0, &look(0.5, 0.25), 0.1));
        assert_eq!(recorded_border().draws, 1);
        assert!(r.frame((5, 6), (400, 300), 1.0, &look(1.0, 0.25), 0.1));
        assert_eq!(recorded_border().draws, 2);
        // A new size hides it until it settles.
        assert!(!r.frame((5, 6), (420, 300), 1.0, &look(1.0, 0.25), 1.0));
        assert!(!recorded_border().shown);
        assert!(r.frame((5, 6), (420, 300), 1.0, &look(1.0, 0.25), 1.2));
        assert_eq!(recorded_border().w, 420);
        r.hide();
        assert!(!recorded_border().shown);
    }

    #[cfg(windows)]
    #[test]
    fn the_glow_s_windows_are_not_made_without_an_owner() {
        let mut w = GlowWindow::new(0);
        assert!(!w.frame((10, 10), (400, 300), 1.0, &look(1.0, 0.0), 0.0));
        assert!(!w.frame((10, 10), (0, 0), 1.0, &look(1.0, 0.0), 0.0));
        assert_eq!(w.facts()["frames"], 1, "the empty size waits to settle");
        w.hide();
    }

    #[cfg(windows)]
    #[test]
    fn the_window_is_not_made_without_an_owner() {
        let mut w = CursorWindow::new(0);
        let b = CursorBitmap::from_pic(Pic::new(4, 4), (0, 0));
        assert!(!w.show_at(10, 10, &b, 255));
        assert!(!w.set_alpha(100));
        assert!(w.buffer(4, 4).is_none());
        w.hide();
    }

    #[test]
    fn the_recording_shell_keeps_what_it_was_told() {
        let mut r = RecordCursor;
        assert!(!recorded().shown);
        let b = CursorBitmap::from_pic(Pic::new(30, 40), (2, 3));
        assert!(r.show_at(100, 200, &b, 255));
        let rec = recorded();
        assert!(rec.shown);
        assert_eq!(
            (rec.x, rec.y, rec.w, rec.alpha, rec.draws),
            (100, 200, 30, 255, 1)
        );
        r.hide();
        assert!(!recorded().shown);
    }

    // ---- arrows (2026-11-10) ----

    /// The pixel `d` pixels from the head back along the arrow (towards its tail).
    fn along(b: &CursorBitmap, tail: (f64, f64), d: f64) -> [u8; 4] {
        let len = (tail.0 * tail.0 + tail.1 * tail.1).sqrt();
        let (x, y) = (
            f64::from(b.tip.0) + tail.0 / len * d,
            f64::from(b.tip.1) + tail.1 / len * d,
        );
        px(b, x.floor() as i32, y.floor() as i32)
    }

    #[test]
    fn an_arrow_is_solid_in_its_ink_along_its_shaft_and_at_its_head() {
        for s in [1.0, 1.5, 2.25, 3.0] {
            for (tail, ink, c) in [
                ((120.0, 80.0), ArrowInk::Agent, ORANGE),
                ((-60.0, 200.0), ArrowInk::Person, BLUE),
                ((0.0, -150.0), ArrowInk::Person, BLUE),
            ] {
                let tail = (tail.0 * s, tail.1 * s);
                let b = compose_arrow(tail, s, ink, "");
                assert_eq!(b.bgra.len(), (b.w * b.h * 4) as usize);
                let len = (tail.0 * tail.0 + tail.1 * tail.1).sqrt();
                // The middle of the shaft and the inside of the head are the ink, opaque.
                let ink = |p: [u8; 4]| {
                    p[3] == 255
                        && [(p[0], c.2), (p[1], c.1), (p[2], c.0)]
                            .iter()
                            .all(|(got, want)| got.abs_diff(*want) <= 12)
                };
                let p = along(&b, tail, len / 2.0);
                assert!(ink(p), "{tail:?} at {s}: {p:?}");
                let p = along(&b, tail, HEAD_LEN_PX * s * 0.6);
                assert!(ink(p), "head {tail:?} at {s}: {p:?}");
                assert!(px(&b, b.tip.0, b.tip.1)[3] > 0, "the head's point is drawn");
                // Beside the shaft, well clear of it, nothing.
                let (nx, ny) = (-tail.1 / len, tail.0 / len);
                let mid = (
                    f64::from(b.tip.0) + tail.0 / 2.0,
                    f64::from(b.tip.1) + tail.1 / 2.0,
                );
                let off = 10.0 * s;
                assert_eq!(
                    px(&b, (mid.0 + nx * off) as i32, (mid.1 + ny * off) as i32),
                    [0; 4],
                    "{tail:?} at {s}"
                );
                assert!(
                    b.bgra
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]),
                    "premultiplied"
                );
            }
        }
    }

    #[test]
    fn a_click_with_no_drag_points_from_up_and_left_and_a_short_one_keeps_its_direction() {
        let b = compose_arrow((0.0, 0.0), 1.0, ArrowInk::Person, "");
        let min = HEAD_LEN_PX * 1.5;
        let d = std::f64::consts::FRAC_1_SQRT_2;
        assert_eq!(
            along(&b, (d, d), min - 3.0)[3],
            255,
            "drawn down and to the right"
        );
        assert_eq!(
            along(&b, (-d, -d), 10.0)[3],
            0,
            "nothing up and to the left"
        );
        let b = compose_arrow((0.0, 5.0), 1.0, ArrowInk::Person, "");
        assert_eq!(
            along(&b, (0.0, 1.0), min - 3.0)[3],
            255,
            "straight down, at its least length"
        );
        // A long arrow's picture is its own box, not padded to a page.
        let b = compose_arrow((1000.0, 0.0), 1.0, ArrowInk::Agent, "");
        assert!(b.w < 1060 && b.h < 60, "{} x {}", b.w, b.h);
        let huge = compose_arrow((1e9, f64::NAN), 1.0, ArrowInk::Agent, "");
        assert!(huge.w <= ARROW_MAX as u32 + 100, "{}", huge.w);
    }

    #[test]
    fn only_the_agents_arrow_carries_its_label_and_a_long_one_is_cut() {
        let plain = compose_arrow((60.0, 60.0), 1.0, ArrowInk::Agent, "");
        let tagged = compose_arrow((60.0, 60.0), 1.0, ArrowInk::Agent, "Click here to sign in");
        assert!(tagged.w > plain.w && tagged.h > plain.h);
        assert_eq!(tagged.tip, plain.tip, "the head stays where it was");
        let person = compose_arrow((60.0, 60.0), 1.0, ArrowInk::Person, "Click here");
        assert_eq!((person.w, person.h), (plain.w, plain.h));
        let long = compose_arrow((60.0, 60.0), 1.0, ArrowInk::Agent, &"w".repeat(200));
        let cut = compose_arrow(
            (60.0, 60.0),
            1.0,
            ArrowInk::Agent,
            &"w".repeat(POINT_LABEL_CHARS),
        );
        assert_eq!(long.w, cut.w);
    }

    #[test]
    fn the_agents_arrow_turns_its_tail_to_stay_on_the_page() {
        let page = (0, 0, 600, 400);
        let len = 64.0;
        let (dx, dy) = point_tail((300, 200), page, len);
        assert!(dx > 0.0 && dy > 0.0, "down and right in the middle");
        let (dx, dy) = point_tail((590, 200), page, len);
        assert!(dx < 0.0 && dy > 0.0, "left of a head at the right edge");
        let (dx, dy) = point_tail((300, 390), page, len);
        assert!(dx > 0.0 && dy < 0.0, "above a head at the bottom");
        let (dx, dy) = point_tail((595, 395), page, len);
        assert!(dx < 0.0 && dy < 0.0, "up and left in the far corner");
        assert!(((dx * dx + dy * dy).sqrt() - len).abs() < 0.01);
    }

    #[test]
    fn an_arrow_laid_on_a_screenshot_lands_at_its_head_and_stops_at_the_edges() {
        let (w, h) = (200u32, 100u32);
        let mut rgba = vec![255u8; (w * h * 4) as usize];
        let b = compose_arrow((40.0, 30.0), 1.0, ArrowInk::Person, "");
        blend_onto_rgba(&mut rgba, w, h, (50, 40), &b);
        // The shaft's middle, laid at (50, 40) + half the tail: the person's blue.
        let (x, y) = (50 + 20, 40 + 15);
        let i = ((y * w + x) * 4) as usize;
        assert_eq!(&rgba[i..i + 4], &[BLUE.0, BLUE.1, BLUE.2, 255]);
        // Far from it, the picture is as it was.
        let i = ((5 * w + 190) * 4) as usize;
        assert_eq!(&rgba[i..i + 4], &[255, 255, 255, 255]);
        // Half off the picture is drawn where it falls and nowhere else (no panic, nothing wraps).
        let mut small = vec![0u8; 10 * 10 * 4];
        blend_onto_rgba(&mut small, 10, 10, (-5, -5), &b);
        blend_onto_rgba(&mut small, 10, 10, (500, 500), &b);
        let mut wrong = vec![0u8; 7];
        blend_onto_rgba(&mut wrong, 10, 10, (0, 0), &b);
    }

    #[test]
    fn the_arrow_and_pad_stand_ins_keep_their_own_records() {
        let b = compose_arrow((60.0, 60.0), 1.0, ArrowInk::Agent, "x");
        let mut a = RecordArrow;
        assert!(a.show_at(10, 20, &b, 255));
        assert!(recorded_arrow().shown && !recorded_mark().shown && !recorded().shown);
        assert_eq!((recorded_arrow().x, recorded_arrow().y), (10, 20));
        a.hide();
        assert!(!recorded_arrow().shown);
        let mut m = RecordMark;
        assert!(m.show_at(1, 2, &b, 255));
        assert!(recorded_mark().shown && !recorded_arrow().shown);
        m.hide();
        let mut p = RecordPad;
        assert!(p.show(5, 6, 300, 200));
        let r = recorded_pad();
        assert_eq!((r.shown, r.x, r.y, r.w, r.h), (true, 5, 6, 300, 200));
        p.hide();
        assert!(!recorded_pad().shown);
    }

    #[cfg(windows)]
    #[test]
    fn the_pad_and_arrow_windows_are_not_made_without_an_owner() {
        let mut p = PadWindow::new(0);
        assert!(!p.show(0, 0, 100, 100));
        assert!(!p.show(0, 0, 0, 100));
        p.hide();
        let mut a = ArrowWindow::new(0);
        assert!(!a.show_at(
            0,
            0,
            &compose_arrow((50.0, 50.0), 1.0, ArrowInk::Agent, ""),
            255
        ));
        a.hide();
    }

    /// The probe of 2026-11-10 (docs/surfaces/decisions.md, "Arrows"): can an owned layered window over the page catch
    /// the mouse without taking the keyboard from the page? Run on a desktop of its own that is never shown (nothing
    /// reaches the person's screen): an owner window, a child window in the page's place holding the focus, and the
    /// pad over it.
    #[cfg(windows)]
    #[test]
    #[ignore = "the overlay probe, run by hand: cargo test -p flare-win --lib pad_probe -- --ignored --nocapture"]
    fn pad_probe() {
        let out = std::thread::spawn(probe::run)
            .join()
            .expect("the probe ran");
        println!("{out}");
        assert!(out.contains("RESULT: pass"), "{out}");
    }

    #[cfg(windows)]
    mod probe {
        use super::super::{
            ArrowInk, ArrowWindow, CursorShell, PadShell, PadWindow, compose_arrow, pad_heard,
        };
        use std::ffi::c_void;
        use std::ptr::{null, null_mut};
        use std::sync::atomic::{AtomicU32, Ordering};
        use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
        use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            GetActiveWindow, GetCapture, GetFocus, SetActiveWindow, SetFocus,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
            HTCLIENT, MA_NOACTIVATE, MSG, PM_REMOVE, PeekMessageW, PostMessageW, RegisterClassW,
            SendMessageW, TranslateMessage, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
            WM_MOUSEMOVE, WNDCLASSW, WS_CHILD, WS_OVERLAPPEDWINDOW, WS_VISIBLE, WindowFromPoint,
        };

        #[link(name = "user32")]
        unsafe extern "system" {
            fn CreateDesktopW(
                name: *const u16,
                device: *const u16,
                mode: *const c_void,
                flags: u32,
                access: u32,
                sa: *const c_void,
            ) -> *mut c_void;
            fn SetThreadDesktop(desk: *mut c_void) -> i32;
            fn CloseDesktop(desk: *mut c_void) -> i32;
        }
        const GENERIC_ALL: u32 = 0x1000_0000;

        static PAGE_PRESSES: AtomicU32 = AtomicU32::new(0);

        fn wide(s: &str) -> Vec<u16> {
            s.encode_utf16().chain(Some(0)).collect()
        }

        unsafe extern "system" fn page_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            if m == WM_LBUTTONDOWN {
                PAGE_PRESSES.fetch_add(1, Ordering::SeqCst);
            }
            // SAFETY: the default handling of the window's own message.
            unsafe { DefWindowProcW(h, m, w, l) }
        }

        unsafe extern "system" fn plain_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            // SAFETY: as above.
            unsafe { DefWindowProcW(h, m, w, l) }
        }

        fn pump() {
            // SAFETY: this thread's own queue.
            unsafe {
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }

        fn class(
            name: &str,
            proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
        ) -> Vec<u16> {
            let n = wide(name);
            // SAFETY: the name outlives the windows of the probe; the procedure is ours.
            unsafe {
                let wc = WNDCLASSW {
                    style: 0,
                    lpfnWndProc: Some(proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: GetModuleHandleW(null()),
                    hIcon: null_mut(),
                    hCursor: null_mut(),
                    hbrBackground: null_mut(),
                    lpszMenuName: null(),
                    lpszClassName: n.as_ptr(),
                };
                RegisterClassW(&wc);
            }
            n
        }

        pub fn run() -> String {
            let mut out = Vec::new();
            let name = wide(&format!("FlarePadProbe{}", std::process::id()));
            // SAFETY: a desktop of this probe's own, never switched to (never shown); this new thread has no window yet.
            let desk =
                unsafe { CreateDesktopW(name.as_ptr(), null(), null(), 0, GENERIC_ALL, null()) };
            // SAFETY: the desktop made just above, for this thread, which has no window yet.
            if desk.is_null() || unsafe { SetThreadDesktop(desk) } == 0 {
                return "RESULT: not run (no hidden desktop could be made)".to_string();
            }
            let owner_class = class("FlarePadProbeOwner", plain_proc);
            let page_class = class("FlarePadProbePage", page_proc);
            // SAFETY: windows of this thread, on the hidden desktop.
            let (owner, page) = unsafe {
                let owner = CreateWindowExW(
                    0,
                    owner_class.as_ptr(),
                    owner_class.as_ptr(),
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                    100,
                    100,
                    900,
                    700,
                    null_mut(),
                    null_mut(),
                    GetModuleHandleW(null()),
                    null(),
                );
                let page = CreateWindowExW(
                    0,
                    page_class.as_ptr(),
                    page_class.as_ptr(),
                    WS_CHILD | WS_VISIBLE,
                    0,
                    0,
                    800,
                    560,
                    owner,
                    null_mut(),
                    GetModuleHandleW(null()),
                    null(),
                );
                SetActiveWindow(owner);
                SetFocus(page);
                (owner, page)
            };
            pump();
            // SAFETY: plain reads of this thread's windows.
            let (focus0, active0) = unsafe { (GetFocus(), GetActiveWindow()) };
            out.push(format!(
                "setup: the page has the focus {} and the owner is active {}",
                focus0 == page,
                active0 == owner
            ));
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            let mut tl = POINT { x: 0, y: 0 };
            // SAFETY: plain reads of the page's place.
            unsafe {
                GetClientRect(page, &mut rc);
                ClientToScreen(page, &mut tl);
            }
            let (w, h) = ((rc.right - rc.left) as u32, (rc.bottom - rc.top) as u32);
            let mut pad = PadWindow::new(owner as isize);
            let shown = pad.show(tl.x, tl.y, w, h);
            pump();
            let ph = pad.hwnd() as HWND;
            let mid = POINT {
                x: tl.x + w as i32 / 2,
                y: tl.y + h as i32 / 2,
            };
            // The agent's arrow over the middle: it lets the mouse through to the pad.
            let mut arrow = ArrowWindow::new(owner as isize);
            let arrow_shown = arrow.show_at(
                mid.x,
                mid.y,
                &compose_arrow((60.0, 60.0), 1.0, ArrowInk::Agent, ""),
                255,
            );
            pump();
            // SAFETY: plain reads.
            let (hit_mid, hit_out, focus1, active1) = unsafe {
                (
                    WindowFromPoint(mid),
                    WindowFromPoint(POINT {
                        x: tl.x + w as i32 + 20,
                        y: mid.y,
                    }),
                    GetFocus(),
                    GetActiveWindow(),
                )
            };
            let hit = shown && hit_mid == ph;
            out.push(format!(
                "hit test: the pad was shown {shown}, the arrow {arrow_shown}; the pad is under the pointer over the page {hit}; beside the page it is not {}",
                hit_out != ph
            ));
            let keeps = focus1 == page && active1 == owner;
            out.push(format!(
                "focus: after the pad came up the page still has it {keeps}"
            ));
            // SAFETY: what Windows asks a window before a press activates it, asked of the pad.
            let ma = unsafe {
                SendMessageW(
                    ph,
                    WM_MOUSEACTIVATE,
                    owner as WPARAM,
                    ((WM_LBUTTONDOWN as isize) << 16 | HTCLIENT as isize) as LPARAM,
                )
            };
            let no_activate = ma == MA_NOACTIVATE as LRESULT;
            out.push(format!(
                "activation: the pad answers no-activate {no_activate}"
            ));
            let (d0, m0, u0) = pad_heard();
            // SAFETY: a press, a drag and a release posted to the pad, as Windows would deliver them.
            unsafe {
                PostMessageW(ph, WM_LBUTTONDOWN, 1, 10 << 16 | 10);
                for i in 1..=3 {
                    PostMessageW(ph, WM_MOUSEMOVE, 1, (10 + 20 * i) << 16 | (10 + 30 * i));
                }
                PostMessageW(ph, WM_LBUTTONUP, 0, 70 << 16 | 100);
            }
            pump();
            let (d1, m1, u1) = pad_heard();
            // SAFETY: plain reads.
            let (focus2, capture) = unsafe { (GetFocus(), GetCapture()) };
            let heard = (d1 - d0, m1 - m0, u1 - u0) == (1, 3, 1);
            let page_quiet = PAGE_PRESSES.load(Ordering::SeqCst) == 0;
            let kept = focus2 == page && capture.is_null();
            out.push(format!(
                "drag: the pad heard press, 3 moves, release {heard}; the page heard no press {page_quiet}; the page kept the focus and the capture was let go {kept}"
            ));
            pad.hide();
            pump();
            // SAFETY: plain read.
            let back = unsafe { WindowFromPoint(mid) } == page;
            out.push(format!(
                "hidden: the page is under the pointer again {back}"
            ));
            let pass = hit && keeps && no_activate && heard && page_quiet && kept && back;
            out.push(format!("RESULT: {}", if pass { "pass" } else { "fail" }));
            drop(arrow);
            drop(pad);
            // SAFETY: this thread's own windows and desktop.
            unsafe {
                DestroyWindow(owner);
                CloseDesktop(desk);
            }
            out.join("\n")
        }
    }
}
