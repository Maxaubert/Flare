//! The update chip and window probe (Task 39): `update.window`. Read-only: it asks the window for
//! what it shows and where, and sets nothing. The rectangles come from the boxes `app.slint` exports.

use serde_json::{Value, json};
use slint::{ComponentHandle, Model};

use super::{ProbeCtx, ProbeRegistry};
use crate::AppWindow;

/// Adds this file's probes to `r`.
pub fn register(r: &mut ProbeRegistry) {
    r.add("update.window", update_window);
}

/// One rectangle in css pixels and in device pixels (css times the scale, rounded).
fn rect(x: f32, y: f32, w: f32, h: f32, scale: f32) -> Value {
    let d = |v: f32| (v * scale).round() as i64;
    json!({
        "x": x, "y": y, "w": w, "h": h,
        "dx": d(x), "dy": d(y), "dw": d(w), "dh": d(h),
    })
}

/// The stage the window shows, in a word (`update.slint`, `UpdateWindow.stage`).
pub fn stage_word(stage: i32) -> &'static str {
    match stage {
        0 => "new",
        1 => "downloading",
        2 => "checking",
        3 => "ready",
        4 => "restarting",
        5 => "failed",
        _ => "news",
    }
}

/// `update.window`: the button, the toast and the window, as the e2e scenarios read them.
fn update_window(ctx: &ProbeCtx, _arg: &Value) -> Result<Value, String> {
    Ok(window_json(ctx.app))
}

/// The whole answer, from the window alone (so a test can drive it with no controller).
pub fn window_json(a: &AppWindow) -> Value {
    let k = a.window().scale_factor();
    let rows = |m: slint::ModelRc<crate::NoteRow>| -> Vec<Value> {
        m.iter()
            .map(|r| json!({ "kind": r.kind, "text": r.text.to_string() }))
            .collect()
    };
    let buttons: Vec<Value> = [
        (a.get_update_left_label(), a.get_update_left_enabled()),
        (a.get_update_main_label(), true),
    ]
    .iter()
    .filter(|(label, _)| !label.is_empty())
    .map(|(label, on)| json!({ "label": label.to_string(), "enabled": on }))
    .collect();
    let track = rect(
        a.get_update_track_x(),
        a.get_update_track_y(),
        a.get_update_track_w(),
        a.get_update_track_h(),
        k,
    );
    let fill = rect(
        a.get_update_track_x(),
        a.get_update_track_y(),
        a.get_update_fill_w(),
        a.get_update_track_h(),
        k,
    );
    json!({
        "open": a.get_update_open(),
        "stage": stage_word(a.get_update_stage()),
        "title": a.get_update_title().to_string(),
        "subtitle": a.get_update_sub().to_string(),
        "counts": rows(a.get_update_counts()),
        "rows": rows(a.get_update_rows()),
        "more": a.get_update_more().to_string(),
        "empty_note": a.get_update_empty_note().to_string(),
        "from": a.get_update_from().to_string(),
        "status": a.get_update_status().to_string(),
        "amount": a.get_update_amount().to_string(),
        "pct": a.get_update_pct(),
        "focus_idx": a.get_update_focus_idx(),
        "buttons": buttons,
        "box": rect(a.get_update_box_x(), a.get_update_box_y(), a.get_update_box_w(), a.get_update_box_h(), k),
        "track": track,
        "fill": fill,
        "notes": {
            "y": a.get_update_notes_y(),
            "h": a.get_update_notes_h(),
            "content_h": a.get_update_notes_content_h(),
        },
        "main": rect(a.get_update_main_x(), a.get_update_main_y(), a.get_update_main_w(), a.get_update_main_h(), k),
        "left": rect(a.get_update_left_x(), a.get_update_left_y(), a.get_update_left_w(), a.get_update_left_h(), k),
        "toast": a.get_update_notice().to_string(),
        "toast_button": a.get_update_notice_button().to_string(),
        "chip": {
            "shown": a.get_update_chip_shown(),
            "label": a.get_update_chip_label().to_string(),
            "pct": a.get_update_chip_pct(),
            "bad": a.get_update_chip_bad(),
            "rect": rect(a.get_update_chip_x(), a.get_update_chip_y(), a.get_update_chip_w(), a.get_update_chip_h(), k),
            "icon_h": a.get_update_chip_icon_h(),
        },
    })
}

#[cfg(test)]
mod tests {
    use slint::VecModel;

    use super::*;
    use crate::NoteRow;
    use crate::ui_harness::Harness;

    fn window(scale: f32) -> Harness<AppWindow> {
        Harness::new(scale, 1000, 640, || AppWindow::new().unwrap())
    }

    #[test]
    fn the_probe_names_the_rows_the_buttons_and_a_box_inside_the_window() {
        for scale in [1.0_f32, 2.25] {
            let h = window(scale);
            let rows = [(0, "One"), (0, "Two"), (2, "Three")]
                .map(|(kind, text)| NoteRow {
                    kind,
                    text: text.into(),
                })
                .to_vec();
            h.comp
                .set_update_rows(slint::ModelRc::new(VecModel::from(rows)));
            h.comp.set_update_title("Flare 0.56.0".into());
            h.comp.set_update_left_label("Later".into());
            h.comp.set_update_main_label("Download".into());
            h.comp.set_update_open(true);
            h.advance(0);
            let v = window_json(&h.comp);
            assert_eq!(v["open"], true);
            assert_eq!(v["stage"], "new");
            assert_eq!(v["title"], "Flare 0.56.0");
            assert_eq!(v["rows"][2]["text"], "Three");
            assert_eq!(v["rows"][2]["kind"], 2);
            assert_eq!(v["buttons"][0]["label"], "Later");
            assert_eq!(v["buttons"][1]["label"], "Download");
            let f = |k: &str, e: &str| v[k][e].as_f64().unwrap();
            assert!(f("box", "w") > 100.0 && f("box", "h") > 100.0);
            assert!(f("box", "x") >= 0.0 && f("box", "y") >= 0.0);
            assert!(f("box", "y") + f("box", "h") <= 640.0, "at scale {scale}");
            assert!(f("main", "x") > f("left", "x"));
        }
    }

    #[test]
    fn a_closed_window_with_no_offer_says_so() {
        let h = window(1.0);
        h.advance(0);
        let v = window_json(&h.comp);
        assert_eq!(v["open"], false);
        assert_eq!(v["chip"]["shown"], false);
        assert_eq!(v["toast"], "");
        assert_eq!(v["buttons"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn the_fill_follows_the_percentage_while_it_downloads() {
        let h = window(1.0);
        h.comp.set_update_open(true);
        h.comp.set_update_stage(1);
        h.comp.set_update_pct(50);
        h.advance(0);
        let v = window_json(&h.comp);
        assert_eq!(v["stage"], "downloading");
        let w = |k: &str| v[k]["w"].as_f64().unwrap();
        assert!((w("fill") / w("track") - 0.5).abs() < 0.05);
    }
}
