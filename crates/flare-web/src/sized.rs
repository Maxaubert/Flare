//! The maths of a page laid out at a size of its own ([`flare_surfaces::page_look`]), for both hosts: where an
//! agent's mouse call lands on Windows, and on macOS how large the off-screen view is and where the pointer is on it.

use std::borrow::Cow;

use flare_surfaces::page_look::PageAsk;
use flare_surfaces::web::PhysRect;
use serde_json::Value;

/// A DevTools call's parameters for a page the browser itself scales by `k` (Windows, `setDeviceMetricsOverride`'s
/// `scale`). `Input.dispatchMouseEvent` takes its place after that scale, while every other place in DevTools (the
/// layout, an element's box, a picture's clip) is in the page's own pixels: so x and y are multiplied here, and
/// nothing else is. A wheel's deltas stay as they are. Text that does not parse goes on as it came.
pub fn scaled_mouse<'a>(method: &str, params: &'a str, k: f64) -> Cow<'a, str> {
    if k == 1.0 || method != "Input.dispatchMouseEvent" {
        return Cow::Borrowed(params);
    }
    let Ok(mut v) = serde_json::from_str::<Value>(params) else {
        return Cow::Borrowed(params);
    };
    for axis in ["x", "y"] {
        if let Some(at) = v.get(axis).and_then(Value::as_f64) {
            v[axis] = Value::from(at * k);
        }
    }
    Cow::Owned(v.to_string())
}

/// The size (CSS pixels) and device scale of an off-screen view whose page has a size of its own, on a window at
/// `scale`. None: the view has the size of its rectangle.
pub fn own_size(ask: PageAsk, scale: f64) -> Option<(i32, i32, f64)> {
    ask.size
        .map(|l| (l.w, l.h, if l.dpr > 0.0 { l.dpr } else { scale }))
}

/// How many of the window's pixels one CSS pixel of the page takes, across and down, when the page has a size of its
/// own and its picture fills `bounds`. None: the window's scale says it (also while the rectangle is empty).
pub fn px_per_css(ask: PageAsk, bounds: PhysRect) -> Option<(f64, f64)> {
    let l = ask.size.filter(|l| l.w > 0 && l.h > 0)?;
    (!bounds.is_empty()).then(|| {
        (
            f64::from(bounds.w) / f64::from(l.w),
            f64::from(bounds.h) / f64::from(l.h),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flare_surfaces::page_look::{PageLook, PageSize, ask, place};
    use serde_json::json;

    fn sized(size: PageSize, slot: PhysRect, scale: f32) -> (PhysRect, PageAsk) {
        let look = PageLook {
            size,
            ..PageLook::default()
        };
        let (rect, laid) = place(look, slot, scale);
        (rect, ask(look, laid))
    }

    fn read(s: &str) -> Value {
        serde_json::from_str(s).unwrap()
    }

    #[test]
    fn only_a_mouse_calls_place_is_scaled() {
        const MOUSE: &str = "Input.dispatchMouseEvent";
        for kind in ["mouseMoved", "mousePressed", "mouseReleased"] {
            let p =
                json!({"type": kind, "x": 250.0, "y": 320.0, "button": "left", "clickCount": 1});
            assert_eq!(
                read(&scaled_mouse(MOUSE, &p.to_string(), 0.5)),
                json!({"type": kind, "x": 125.0, "y": 160.0, "button": "left", "clickCount": 1})
            );
        }
        // Whole numbers too, and a wheel keeps how far it turns.
        let wheel = json!({"type": "mouseWheel", "x": 100, "y": 40, "deltaX": 0, "deltaY": 300});
        assert_eq!(
            read(&scaled_mouse(MOUSE, &wheel.to_string(), 0.25)),
            json!({"type": "mouseWheel", "x": 25.0, "y": 10.0, "deltaX": 0, "deltaY": 300})
        );
    }

    #[test]
    fn every_other_call_goes_on_as_it_came() {
        const MOUSE: &str = "Input.dispatchMouseEvent";
        let press = r#"{ "type": "mousePressed", "x": 250, "y": 320 }"#;
        assert_eq!(scaled_mouse(MOUSE, press, 1.0), press, "full scale");
        for (method, params) in [
            ("Input.dispatchKeyEvent", r#"{ "type": "keyDown", "x": 5 }"#),
            ("DOM.getNodeForLocation", r#"{ "x": 5, "y": 6 }"#),
            (
                "Page.captureScreenshot",
                r#"{ "clip": { "x": 5, "y": 6 } }"#,
            ),
            (MOUSE, "not json"),
            (MOUSE, ""),
        ] {
            assert_eq!(scaled_mouse(method, params, 0.5), params, "{method}");
        }
        assert_eq!(read(&scaled_mouse(MOUSE, "{}", 0.5)), json!({}));
        assert_eq!(read(&scaled_mouse(MOUSE, "[1]", 0.5)), json!([1]));
    }

    #[test]
    fn an_off_screen_view_has_the_pages_size_and_the_devices_scale() {
        let slot = PhysRect {
            x: 10,
            y: 20,
            w: 780,
            h: 844,
        };
        let (_, phone) = sized(PageSize::Phone, slot, 2.0);
        assert_eq!(own_size(phone, 2.0), Some((390, 844, 3.0)));
        let (_, desktop) = sized(PageSize::Desktop, slot, 2.0);
        assert_eq!(own_size(desktop, 2.0), Some((1280, 800, 2.0)));
        assert_eq!(own_size(PageAsk::default(), 2.0), None);
    }

    #[test]
    fn a_place_on_the_fitted_picture_is_the_same_place_on_the_page() {
        // 844 device pixels high at 2x: the phone page is at half its size, one device pixel to a CSS pixel.
        let slot = PhysRect {
            x: 10,
            y: 20,
            w: 780,
            h: 844,
        };
        let (rect, phone) = sized(PageSize::Phone, slot, 2.0);
        assert_eq!((rect.w, rect.h), (390, 844));
        assert_eq!(px_per_css(phone, rect), Some((1.0, 1.0)));
        // The far corner of the picture is the far corner of the page, at any fit.
        for (w, h) in [(300, 2000), (2000, 300), (1500, 1500)] {
            let (rect, ask) = sized(PageSize::TabletLarge, PhysRect { w, h, ..slot }, 1.5);
            let (kx, ky) = px_per_css(ask, rect).unwrap();
            assert!((f64::from(rect.w) / kx - 1024.0).abs() < 1e-6);
            assert!((f64::from(rect.h) / ky - 1366.0).abs() < 1e-6);
        }
        assert_eq!(px_per_css(phone, PhysRect::default()), None, "no room yet");
        assert_eq!(px_per_css(PageAsk::default(), rect), None);
    }
}
