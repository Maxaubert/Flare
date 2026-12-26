//! The Settings bridge's rail and page models, kept across a rebuild (rule 1805).
//!
//! Every rebuild used to hand Slint new models, so Slint made every rail item, row and control again and the control
//! with the keyboard focus was gone: a Space on a switch, then Tab, started over from the top of the window. Here the
//! models Slint already shows are brought up to date in place. A row with the same id in the same place keeps its
//! instance (only its data changes), a row that left is removed and a new one is inserted, so the focus stays where it
//! was. A row's own lists (options, buttons, pictures) keep their model while they hold the same items.

use std::collections::HashSet;

use slint::{Model, ModelRc, SharedString, VecModel};

use crate::{RailItem, SetRow, SetSection, SettingsBridge};

/// Brings `model` to `new`, matched by `key`. Rows whose key is still there stay in place and get the new data;
/// `keep` may hand a kept row's unchanged parts to the new data first. A row is written only if it changed.
pub(crate) fn sync<T: Clone + PartialEq + 'static>(
    model: &VecModel<T>,
    new: Vec<T>,
    key: impl Fn(&T) -> SharedString,
    keep: impl Fn(&T, &mut T),
) {
    let keys: HashSet<SharedString> = new.iter().map(&key).collect();
    let mut i = 0;
    while i < model.row_count() {
        match model.row_data(i) {
            Some(old) if keys.contains(&key(&old)) => i += 1,
            _ => {
                model.remove(i);
            }
        }
    }
    let n = new.len();
    for (j, mut row) in new.into_iter().enumerate() {
        match model.row_data(j) {
            Some(old) if key(&old) == key(&row) => {
                keep(&old, &mut row);
                if old != row {
                    model.set_row_data(j, row);
                }
            }
            _ => model.insert(j, row),
        }
    }
    while model.row_count() > n {
        model.remove(model.row_count() - 1);
    }
}

/// A list model that holds the same items as `old` is `old` itself, so Slint keeps what it made for it.
fn same_list<T: PartialEq + Clone + 'static>(old: &ModelRc<T>, new: &mut ModelRc<T>) {
    if old.row_count() == new.row_count() && old.iter().eq(new.iter()) {
        *new = old.clone();
    }
}

fn keep_row(old: &SetRow, new: &mut SetRow) {
    same_list(&old.options, &mut new.options);
    same_list(&old.buttons, &mut new.buttons);
    same_list(&old.lead_buttons, &mut new.lead_buttons);
    same_list(&old.art, &mut new.art);
}

fn keep_section(old: &SetSection, new: &mut SetSection) {
    if let Some(rows) = old.rows.as_any().downcast_ref::<VecModel<SetRow>>() {
        sync(rows, new.rows.iter().collect(), |r| r.id.clone(), keep_row);
        new.rows = old.rows.clone();
    }
}

/// Shows `rail` in the bridge, in the model it already has when it can.
pub fn put_rail(b: &SettingsBridge<'_>, rail: Vec<RailItem>) {
    let now = b.get_rail();
    match now.as_any().downcast_ref::<VecModel<RailItem>>() {
        Some(m) => sync(m, rail, |r| r.id.clone(), |_, _| {}),
        None => b.set_rail(ModelRc::new(VecModel::from(rail))),
    }
}

/// Shows `sections` in the bridge, in the models it already has when it can.
pub fn put_sections(b: &SettingsBridge<'_>, sections: Vec<SetSection>) {
    let now = b.get_sections();
    match now.as_any().downcast_ref::<VecModel<SetSection>>() {
        Some(m) => sync(m, sections, |s| s.id.clone(), keep_section),
        None => b.set_sections(ModelRc::new(VecModel::from(sections))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    struct R(&'static str, i32);

    fn ids(m: &VecModel<R>) -> Vec<(&'static str, i32)> {
        m.iter().map(|r| (r.0, r.1)).collect()
    }

    #[test]
    fn rows_with_the_same_key_stay_and_the_rest_follow_the_new_list() {
        let m = VecModel::from(vec![R("a", 1), R("b", 1), R("c", 1)]);
        sync(
            &m,
            vec![R("c", 2), R("a", 2), R("d", 2)],
            |r| r.0.into(),
            |_, _| {},
        );
        assert_eq!(ids(&m), vec![("c", 2), ("a", 2), ("d", 2)]);
        sync(&m, vec![], |r| r.0.into(), |_, _| {});
        assert_eq!(ids(&m), vec![]);
        sync(&m, vec![R("x", 3), R("y", 3)], |r| r.0.into(), |_, _| {});
        assert_eq!(ids(&m), vec![("x", 3), ("y", 3)]);
    }
}
