//! The quick view popover's drag (quick view v2, rule 1412): one engine for an item inside its section and for a
//! whole section in the list of sections. Pure; the glue feeds it the pointer and draws what it says.
//!
//! At the start every slot's top and height is taken once, and only that frozen layout is used for the whole drag:
//! never the live, shifted rows (measuring those is a feedback loop that makes a row flicker between two places). The
//! dragged row follows the pointer 1:1, held inside its own list; its centre against the other rows' frozen midpoints
//! picks the slot, with a 6 px dead zone around each boundary that favours the slot it already has. The other rows
//! move aside by the dragged row's height plus the gap. On release the row glides to its slot and the order is
//! committed. The algorithm is the approved mockup's (`docs/superpowers/specs/2026-11-30-quick-view-v2.html`).

/// The dead zone around each boundary, in px.
pub const DEAD: f32 = 6.0;
/// How long the rows ease aside and the released row glides, in ms.
pub const GLIDE_MS: u64 = 160;

/// One row's place in the frozen layout, relative to its list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub top: f32,
    pub h: f32,
}

/// A drag in progress.
#[derive(Clone, Debug, PartialEq)]
pub struct Drag {
    slots: Vec<Slot>,
    gap: f32,
    pub from: usize,
    pub to: usize,
    /// The dragged row's offset from its frozen top, held inside the list.
    pub dy: f32,
}

impl Drag {
    /// A drag of row `from` over `slots` (the layout as it is now, taken once), the rows `gap` apart.
    pub fn new(slots: Vec<Slot>, gap: f32, from: usize) -> Option<Self> {
        (from < slots.len()).then_some(Self {
            slots,
            gap,
            from,
            to: from,
            dy: 0.0,
        })
    }

    /// The offsets the dragged row may take: from the list's top to its foot.
    pub fn bounds(&self) -> (f32, f32) {
        let s = &self.slots;
        let me = s[self.from];
        let last = s[s.len() - 1];
        (s[0].top - me.top, (last.top + last.h) - (me.top + me.h))
    }

    /// The pointer moved `raw` px from where the drag began: the row follows, held inside the list, and the slot is
    /// picked again. True when the slot changed.
    pub fn follow(&mut self, raw: f32) -> bool {
        let (lo, hi) = self.bounds();
        self.dy = raw.clamp(lo, hi.max(lo));
        // Held at either end of the list, the row is in the end slot: the dead zone must not make the first or the
        // last slot unreachable (the row's centre can go no further than that slot's midpoint).
        let to = if hi > 0.0 && self.dy >= hi - 0.5 {
            self.slots.len() - 1
        } else if lo < 0.0 && self.dy <= lo + 0.5 {
            0
        } else {
            self.target()
        };
        let changed = to != self.to;
        self.to = to;
        changed
    }

    /// The slot for the row's centre now: the mockup's loop, against the frozen midpoints, with the dead zone.
    fn target(&self) -> usize {
        let s = &self.slots;
        let me = s[self.from];
        let c = me.top + self.dy + me.h / 2.0;
        let mut to = self.from;
        for (i, o) in s.iter().enumerate() {
            if i == self.from {
                continue;
            }
            let mid = o.top + o.h / 2.0;
            if i > self.from && c > mid + if self.to >= i { -DEAD } else { DEAD } {
                to = to.max(i);
            }
            if i < self.from && c < mid + if self.to <= i { DEAD } else { -DEAD } {
                to = to.min(i);
            }
        }
        to
    }

    /// Moves the slot straight to `to` (the keys: one place up or down), the row still where it was.
    pub fn aim(&mut self, to: usize) {
        self.to = to.min(self.slots.len() - 1);
    }

    /// How far row `i` (not the dragged one) is moved aside now.
    pub fn shift(&self, i: usize) -> f32 {
        let h = self.slots[self.from].h + self.gap;
        if i == self.from {
            return 0.0;
        }
        if self.from < self.to && i > self.from && i <= self.to {
            -h
        } else if self.from > self.to && i >= self.to && i < self.from {
            h
        } else {
            0.0
        }
    }

    /// Where the dragged row glides on release: its offset in its new slot.
    pub fn settle_dy(&self) -> f32 {
        let s = &self.slots;
        let me = s[self.from];
        if self.to > self.from {
            (s[self.to].top + s[self.to].h - me.h) - me.top
        } else {
            s[self.to].top - me.top
        }
    }

    /// The list in its new order.
    pub fn reorder<T: Clone>(&self, list: &[T]) -> Vec<T> {
        let mut out = list.to_vec();
        if self.from < out.len() && self.to < out.len() {
            let m = out.remove(self.from);
            out.insert(self.to, m);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Five 30 px rows with no gap (a section's items).
    fn items() -> Vec<Slot> {
        (0..5)
            .map(|i| Slot {
                top: i as f32 * 30.0,
                h: 30.0,
            })
            .collect()
    }

    /// Rule 1412 (a): the pointer held at every pixel across the whole list, and then jittered ±3 px around each
    /// boundary for many moves: the slot changes at most once per crossing and never goes back and forth.
    #[test]
    fn the_slot_never_flickers_across_a_boundary() {
        for from in 0..5 {
            // A slow sweep down and back up, a pixel at a time.
            let mut d = Drag::new(items(), 0.0, from).unwrap();
            let (lo, hi) = d.bounds();
            d.follow(lo - 10.0);
            let mut down = vec![d.to];
            let mut raw = lo - 10.0;
            while raw <= hi + 10.0 {
                d.follow(raw);
                if *down.last().unwrap() != d.to {
                    down.push(d.to);
                }
                raw += 1.0;
            }
            assert_eq!(
                down,
                vec![0, 1, 2, 3, 4],
                "from {from}: down, each slot once"
            );
            let mut up = vec![d.to];
            while raw >= lo - 10.0 {
                d.follow(raw);
                if *up.last().unwrap() != d.to {
                    up.push(d.to);
                }
                raw -= 1.0;
            }
            assert_eq!(
                up,
                vec![4, 3, 2, 1, 0],
                "from {from}: back up, each slot once"
            );
            // Jitter around every boundary the row can reach: ±3 px, 200 moves each.
            for b in 0..5 {
                let mid = b as f32 * 30.0 + 15.0;
                // The row's centre on the midpoint: dy = mid - (from's centre). Jitter on it and on either edge of
                // its dead zone, coming from above and from below.
                let at = mid - (from as f32 * 30.0 + 15.0);
                for centre in [at - DEAD, at, at + DEAD] {
                    for start in [centre - 40.0, centre + 40.0] {
                        let mut d = Drag::new(items(), 0.0, from).unwrap();
                        d.follow(start);
                        d.follow(centre);
                        let mut changes = 0;
                        let mut last = d.to;
                        for k in 0..200 {
                            let j = [-3.0, 2.0, -1.0, 3.0, 0.0, -2.0, 1.0][k % 7];
                            d.follow(centre + j);
                            if d.to != last {
                                changes += 1;
                                last = d.to;
                            }
                        }
                        assert!(
                            changes <= 1,
                            "from {from}, boundary {b}, centre {centre}, start {start}: {changes} changes"
                        );
                    }
                }
            }
        }
    }

    /// Rule 1412: the slot changes only once the centre is 6 px past a row's midpoint, and going back needs the same.
    #[test]
    fn the_dead_zone_favours_the_slot_it_has() {
        let mut d = Drag::new(items(), 0.0, 0).unwrap();
        // Row 1's midpoint is 45; the dragged row's centre is 15 + dy.
        d.follow(30.0 + 5.0);
        assert_eq!(d.to, 0, "5 px past the midpoint: not yet");
        d.follow(30.0 + 7.0);
        assert_eq!(d.to, 1);
        d.follow(30.0 - 5.0);
        assert_eq!(d.to, 1, "5 px back: it stays");
        d.follow(30.0 - 7.0);
        assert_eq!(d.to, 0);
    }

    /// Rule 1413: the row is held inside its own list, so an item can never reach another section's rows.
    #[test]
    fn the_row_stays_inside_its_list() {
        let mut d = Drag::new(items(), 0.0, 2).unwrap();
        d.follow(-1000.0);
        assert_eq!((d.dy, d.to), (-60.0, 0));
        d.follow(1000.0);
        assert_eq!((d.dy, d.to), (60.0, 4));
        assert_eq!(d.settle_dy(), 60.0);
    }

    /// The others move aside by the dragged row's height and the gap; release glides to the slot the drag showed, and
    /// the new order is that slot.
    #[test]
    fn the_rows_make_room_and_the_release_commits_what_was_shown() {
        // Sections of different heights, 6 px apart.
        let slots = vec![
            Slot { top: 0.0, h: 150.0 },
            Slot {
                top: 156.0,
                h: 300.0,
            },
        ];
        let mut d = Drag::new(slots, 6.0, 0).unwrap();
        d.follow(240.0);
        assert_eq!(d.to, 1);
        assert_eq!(d.shift(1), -156.0);
        assert_eq!(d.shift(0), 0.0);
        // The dragged section lands with its foot on the list's foot.
        assert_eq!(d.settle_dy(), 306.0);
        assert_eq!(d.reorder(&["usage", "perf"]), vec!["perf", "usage"]);
        let mut d = Drag::new(items(), 0.0, 3).unwrap();
        d.follow(-50.0);
        assert_eq!(
            d.to, 2,
            "row 1's midpoint less the dead zone not passed yet"
        );
        d.follow(-60.0);
        assert_eq!(
            d.to, 2,
            "back up past row 1's midpoint needs the dead zone too"
        );
        d.follow(-67.0);
        assert_eq!(d.to, 1);
        assert_eq!(
            (0..5).map(|i| d.shift(i)).collect::<Vec<_>>(),
            vec![0.0, 30.0, 30.0, 0.0, 0.0]
        );
        assert_eq!(d.settle_dy(), -60.0);
        assert_eq!(d.reorder(&[0, 1, 2, 3, 4]), vec![0, 3, 1, 2, 4]);
    }

    #[test]
    fn the_keys_aim_one_place_without_the_pointer() {
        let mut d = Drag::new(items(), 0.0, 1).unwrap();
        d.aim(2);
        assert_eq!(d.shift(2), -30.0);
        assert_eq!(d.settle_dy(), 30.0);
        assert!(Drag::new(items(), 0.0, 5).is_none());
    }
}
