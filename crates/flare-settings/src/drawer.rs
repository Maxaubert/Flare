//! The second shell's drawer: its height in logical pixels, one value for every tab. Key `flare.window.drawerHeight`
//! (a whole number, clamped to 96..=4000; junk reads the initial 240). The window clamps what it shows to the page and
//! leaves the stored height alone. Whether a drawer is open is never stored.

use crate::kv::PrefStore;

const HEIGHT_KEY: &str = "flare.window.drawerHeight";

pub struct DrawerHeight {
    pub initial: i32,
    pub min: i32,
    pub max: i32,
}

pub const DRAWER_HEIGHT: DrawerHeight = DrawerHeight {
    initial: 240,
    min: 96,
    // Taller than any page: it only keeps a broken value out of the store.
    max: 4000,
};

/// A number, clamped and rounded; anything that is not a finite number reads the initial height.
pub fn valid_drawer_height(v: Option<&str>) -> i32 {
    match v.map(|s| s.trim().parse::<f64>()) {
        Some(Ok(n)) => valid_drawer_height_num(n),
        _ => DRAWER_HEIGHT.initial,
    }
}

/// NaN and the infinities read the initial height; any other number is clamped and rounded to whole pixels.
pub fn valid_drawer_height_num(n: f64) -> i32 {
    if !n.is_finite() {
        return DRAWER_HEIGHT.initial;
    }
    n.clamp(f64::from(DRAWER_HEIGHT.min), f64::from(DRAWER_HEIGHT.max))
        .round() as i32
}

pub fn drawer_height(s: &PrefStore) -> i32 {
    valid_drawer_height(s.get(HEIGHT_KEY).as_deref())
}

pub fn set_drawer_height(s: &PrefStore, px: f64) {
    s.set(HEIGHT_KEY, &valid_drawer_height_num(px).to_string());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kv::FileBackend;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn the_height_is_240_until_dragged_and_junk_is_240() {
        let s = PrefStore::memory();
        assert_eq!(drawer_height(&s), 240);
        for junk in ["", "tall", "NaN", "inf", "-inf", "1e999"] {
            s.set("flare.window.drawerHeight", junk);
            assert_eq!(drawer_height(&s), 240, "{junk:?}");
        }
        assert_eq!(valid_drawer_height(None), 240);
        assert_eq!(valid_drawer_height(Some(" 300 ")), 300);
        assert_eq!(valid_drawer_height_num(f64::NAN), 240);
    }

    #[test]
    fn the_height_is_whole_and_inside_its_limits() {
        let s = PrefStore::memory();
        set_drawer_height(&s, 260.6);
        assert_eq!(s.get("flare.window.drawerHeight").as_deref(), Some("261"));
        assert_eq!(drawer_height(&s), 261);
        set_drawer_height(&s, 5.0);
        assert_eq!(drawer_height(&s), 96);
        set_drawer_height(&s, 1e9);
        assert_eq!(drawer_height(&s), 4000);
    }

    #[test]
    fn the_height_is_there_after_a_restart() {
        let dir = tempfile::tempdir().expect("a folder");
        let file = dir.path().join("settings.json");
        let open = || {
            PrefStore::new(Arc::new(FileBackend::open(
                file.clone(),
                Duration::from_millis(1),
            )))
        };
        let s = open();
        set_drawer_height(&s, 333.0);
        s.flush();
        drop(s);
        assert_eq!(drawer_height(&open()), 333);
    }
}
