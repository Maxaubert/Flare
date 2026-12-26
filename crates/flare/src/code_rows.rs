//! The coloured rows of a code file in the side panel's text view.
//!
//! `flare_surfaces::code` colours the file's lines once, on the load worker. This model turns them into what the window
//! draws, a row's pieces with the column each one starts at, and only for the rows the window asks for: the ones in
//! view. A re-wrap makes a new model over the same colours; nothing is coloured again.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use flare_surfaces::code::{Ink, Inks};
use flare_surfaces::wrap::display_cols;
use slint::{Model, ModelRc, ModelTracker, SharedString, VecModel};

use crate::CodeRun;
use crate::panel_sel::{RowMap, byte_at};

/// A row with more pieces than this is drawn plain: each piece is an element of the window, and a data file that is not
/// wrapped can have a thousand of them on every line.
const ROW_RUNS_MAX: usize = 200;
/// The rows kept made. More than a screen holds, so a scroll makes only the rows that come into view.
const KEEP_ROWS: usize = 512;

/// The number `CodeRun.ink` carries (`TextView.ink-of` in `panel.slint` gives each one its colour).
fn ink_no(ink: Ink) -> i32 {
    match ink {
        Ink::Plain => 0,
        Ink::Keyword => 1,
        Ink::Str => 2,
        Ink::Number => 3,
        Ink::Comment => 4,
        Ink::Name => 5,
    }
}

struct CodeRows {
    lines: Arc<Vec<SharedString>>,
    inks: Arc<Inks>,
    map: Rc<RowMap>,
    /// The rows made so far: the same row gives the same model, so the window keeps its elements.
    made: RefCell<HashMap<usize, ModelRc<CodeRun>>>,
}

/// The rows of `lines` as `map` wraps them, in the colours of `inks`.
pub fn model(
    lines: &Arc<Vec<SharedString>>,
    inks: &Arc<Inks>,
    map: &Rc<RowMap>,
) -> ModelRc<ModelRc<CodeRun>> {
    ModelRc::new(CodeRows::new(lines, inks, map))
}

impl CodeRows {
    fn new(lines: &Arc<Vec<SharedString>>, inks: &Arc<Inks>, map: &Rc<RowMap>) -> Self {
        Self {
            lines: Arc::clone(lines),
            inks: Arc::clone(inks),
            map: Rc::clone(map),
            made: RefCell::default(),
        }
    }

    /// The pieces of `row`, in order: joined they are the row. None at all for a row that is drawn plain.
    fn pieces(&self, row: usize) -> Vec<CodeRun> {
        let Some((line, first, mut rest)) = self.map.row_at(&self.lines, row) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        // The runs count characters of the line, the window places a piece by screen columns of the row.
        let (mut at, mut col) = (first, 0);
        for run in self.inks.line(line) {
            let end = (run.start as usize).saturating_add(run.len as usize);
            if end <= at {
                continue;
            }
            if rest.is_empty() {
                break;
            }
            if out.len() == ROW_RUNS_MAX {
                return Vec::new();
            }
            let (piece, after) = rest.split_at(byte_at(rest, end - at));
            out.push(CodeRun {
                col: i32::try_from(col).unwrap_or(i32::MAX),
                text: piece.into(),
                ink: ink_no(run.ink),
            });
            col += display_cols(piece);
            at = end;
            rest = after;
        }
        out
    }
}

impl Model for CodeRows {
    type Data = ModelRc<CodeRun>;

    fn row_count(&self) -> usize {
        self.map.row_count()
    }

    fn row_data(&self, row: usize) -> Option<Self::Data> {
        if row >= self.row_count() {
            return None;
        }
        if let Some(made) = self.made.borrow().get(&row) {
            return Some(made.clone());
        }
        let new = ModelRc::new(VecModel::from(self.pieces(row)));
        let mut made = self.made.borrow_mut();
        if made.len() >= KEEP_ROWS {
            made.clear();
        }
        made.insert(row, new.clone());
        Some(new)
    }

    /// The rows never change: another wrap or another file is another model.
    fn model_tracker(&self) -> &dyn ModelTracker {
        &()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel_ctl::wrap_lines;
    use flare_surfaces::code::{colour, lang_of};

    /// The rows of `text` in the colours of a `.rs` file, wrapped at `cols` (0: not wrapped), and their plain text.
    fn rust(text: &str, cols: usize) -> (CodeRows, Vec<SharedString>) {
        let lines: Arc<Vec<SharedString>> = Arc::new(text.lines().map(Into::into).collect());
        let lang = lang_of("a.rs").unwrap();
        let inks = colour(lines.as_slice(), lang, &|| false).unwrap();
        let (map, rows) = if cols == 0 {
            (RowMap::lines(lines.len()), lines.to_vec())
        } else {
            let (rows, nums) = wrap_lines(&lines, cols, &|| false);
            (RowMap::wrapped(cols, &nums), rows)
        };
        (CodeRows::new(&lines, &Arc::new(inks), &Rc::new(map)), rows)
    }

    fn pieces(rows: &CodeRows, row: usize) -> Vec<(i32, String, i32)> {
        let row = rows.row_data(row).unwrap();
        row.iter()
            .map(|r| (r.col, r.text.to_string(), r.ink))
            .collect()
    }

    #[test]
    fn a_wrapped_rows_runs_join_to_the_row() {
        let text =
            "let name = \"a long string that goes over the cut\"; // and a note\n\n    x(12);\n";
        for cols in [0, 8, 11, 20, 33] {
            let (rows, plain) = rust(text, cols);
            assert_eq!(rows.row_count(), plain.len(), "cols {cols}");
            for (n, want) in plain.iter().enumerate() {
                let got = pieces(&rows, n);
                let joined: String = got.iter().map(|p| p.1.as_str()).collect();
                assert_eq!(joined, want.as_str(), "cols {cols}, row {n}");
                let mut col = 0;
                for (at, piece, _) in &got {
                    assert_eq!(*at, col, "cols {cols}, row {n}: {got:?}");
                    col += display_cols(piece) as i32;
                }
            }
        }
        // A string cut by the wrap is a string on both sides of the cut.
        let (rows, plain) = rust(text, 20);
        assert!(
            plain[1].starts_with(|c: char| c.is_alphabetic()),
            "{plain:?}"
        );
        assert_eq!(pieces(&rows, 0)[0].2, ink_no(Ink::Keyword));
        assert_eq!(pieces(&rows, 1)[0].2, ink_no(Ink::Str), "{plain:?}");
    }

    #[test]
    fn a_wide_character_moves_the_next_run_two_columns() {
        let (rows, _) = rust("\"\u{65e5}\u{672c}\"+12", 0);
        let got = pieces(&rows, 0);
        assert_eq!(got[0], (0, "\"\u{65e5}\u{672c}\"".to_string(), 2));
        // Four characters, six columns.
        assert_eq!(got[1].0, 6, "{got:?}");
        assert_eq!(got.last().unwrap(), &(7, "12".to_string(), 3));
    }

    #[test]
    fn only_the_rows_asked_for_are_made() {
        let (rows, _) = rust(&"let a = 1;\n".repeat(5_000), 0);
        assert_eq!(rows.row_count(), 5_000);
        assert!(
            rows.made.borrow().is_empty(),
            "nothing before the first ask"
        );
        for n in 40..80 {
            assert!(rows.row_data(n).is_some());
        }
        assert_eq!(rows.made.borrow().len(), 40);
        // The same row is the same model, so the window keeps what it built for it.
        let (first, again) = (rows.row_data(50), rows.row_data(50));
        assert_eq!(first, again);
        assert!(rows.row_data(5_000).is_none(), "below the last row");
        // A walk through the whole file keeps no more than a few screens.
        for n in 0..5_000 {
            assert!(rows.row_data(n).is_some());
        }
        assert!(rows.made.borrow().len() <= KEEP_ROWS);
    }

    #[test]
    fn a_row_with_too_many_pieces_is_drawn_plain() {
        let (rows, _) = rust(&format!("{}\nlet a = 1;", "1,".repeat(500)), 0);
        assert_eq!(rows.row_data(0).unwrap().row_count(), 0);
        assert!(rows.row_data(1).unwrap().row_count() > 1);
        // Wrapped, the same line is coloured: a row holds few pieces.
        let (rows, _) = rust(&"1,".repeat(500), 40);
        assert!(rows.row_data(0).unwrap().row_count() > 1);
    }
}
