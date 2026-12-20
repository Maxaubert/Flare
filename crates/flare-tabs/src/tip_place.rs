//! place_tip: where a tooltip goes (Task 9).

/// How far the tip's arrow stands out of the bubble; its base is twice as wide (`ui/tip.slint` draws it).
pub const TIP_ARROW: f64 = 6.0;
/// The gap between the item and its tip's bubble: the arrow and 4 px of air.
pub const TIP_GAP: f64 = TIP_ARROW + 4.0;
/// The gap between a path in the terminal and its thumbnail, which has no arrow.
pub const THUMB_GAP: f64 = 6.0;
/// The bubble's distance from the window's edge.
pub const TIP_MARGIN: f64 = 6.0;
/// The nearest the arrow's point comes to the bubble's corner: half its base and 2 px, where the 6 px corner is nearly
/// flat (the arrow's part inside the bubble covers the rest).
const ARROW_INSET: f64 = TIP_ARROW + 2.0;
/// How long the pointer rests on an item before its name tip shows (rule 1770): Windows' own first tooltip delay. An
/// icon tip ([`TipKind::Icon`]) does not wait.
pub const TIP_SHOW_MS: u64 = 500;
/// After a shown tip went because the pointer left its item, a name tip shows at once for this long (rule 1770), as a
/// native toolbar's tips follow the pointer along a row of buttons.
pub const TIP_WARM_MS: u64 = 300;

/// What a tooltip names (rule 1770), said by the place that asks for it (`TipKind` in `ui/tip.slint`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TipKind {
    /// A control with no words of its own (an icon button, a swatch, a logo): its tip shows at once.
    Icon,
    /// Words the item already shows, in full or with more detail (a tab's whole path, a cut line): its tip waits
    /// [`TIP_SHOW_MS`], unless a tip is open or just went.
    Name,
}

/// The side a tip is placed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TipSide {
    /// Under the item.
    Below,
    /// Over the item.
    Above,
    /// Beside the item, on its right.
    Right,
    /// Beside the item, on its left.
    Left,
}

/// A rectangle in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxF {
    /// Left edge.
    pub left: f64,
    /// Top edge.
    pub top: f64,
    /// Width.
    pub width: f64,
    /// Height.
    pub height: f64,
}

/// Where the tip goes and the side it ended on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TipSpot {
    /// Left edge of the tip.
    pub x: f64,
    /// Top edge of the tip.
    pub y: f64,
    /// Where it ended up, after any flip.
    pub side: TipSide,
    /// The arrow's point along the bubble's edge, from its left (below, above) or its top (right, left): the item's
    /// centre, also when the bubble was pushed in from the window's edge. None when the bubble had no room clear of
    /// the item, so no arrow fits between them.
    pub arrow: Option<f64>,
}

/// [`place_box`] for a tooltip: the gap its arrow needs.
pub fn place_tip(item: BoxF, tip: (f64, f64), view: (f64, f64), prefer: TipSide) -> TipSpot {
    place_box(item, tip, view, prefer, TIP_GAP)
}

/// Port of placeTip: centred under the item, above when there is no room below, beside it where asked
/// (flipping to the other side, else below), `gap` from it, always inside the view by [`TIP_MARGIN`].
pub fn place_box(
    item: BoxF,
    tip: (f64, f64),
    view: (f64, f64),
    prefer: TipSide,
    gap: f64,
) -> TipSpot {
    let (tw, th) = tip;
    let (vw, vh) = view;
    let fits_below = item.top + item.height + gap + th <= vh - TIP_MARGIN;
    let fits_above = item.top - gap - th >= TIP_MARGIN;
    let fits_right = item.left + item.width + gap + tw <= vw - TIP_MARGIN;
    let fits_left = item.left - gap - tw >= TIP_MARGIN;
    // Below, or above where only above has room: also for a side tip with no room on either hand.
    let upright = if !fits_below && fits_above {
        TipSide::Above
    } else {
        TipSide::Below
    };
    let side = match prefer {
        TipSide::Below => upright,
        TipSide::Above if !fits_above && fits_below => TipSide::Below,
        TipSide::Right if !fits_right => {
            if fits_left {
                TipSide::Left
            } else {
                upright
            }
        }
        TipSide::Left if !fits_left => {
            if fits_right {
                TipSide::Right
            } else {
                upright
            }
        }
        other => other,
    };
    let max_x = (vw - TIP_MARGIN - tw).max(TIP_MARGIN);
    let max_y = (vh - TIP_MARGIN - th).max(TIP_MARGIN);
    let clamp = |v: f64, hi: f64| v.clamp(TIP_MARGIN, hi);
    // The arrow: at `centre` along the bubble's edge, which starts at `start` and is `len` long. `kept` is whether the
    // bubble stayed clear of the item.
    let arrow = |centre: f64, start: f64, len: f64, kept: bool| {
        let inset = ARROW_INSET.min(len / 2.0);
        kept.then(|| (centre - start).clamp(inset, len - inset))
    };
    match side {
        TipSide::Below | TipSide::Above => {
            let x = clamp(item.left + item.width / 2.0 - tw / 2.0, max_x);
            let y = if side == TipSide::Below {
                item.top + item.height + gap
            } else {
                item.top - gap - th
            };
            let (x, held) = (x.round(), clamp(y, max_y));
            TipSpot {
                x,
                y: held.round(),
                side,
                arrow: arrow(item.left + item.width / 2.0, x, tw, held == y),
            }
        }
        TipSide::Right | TipSide::Left => {
            let x = if side == TipSide::Right {
                item.left + item.width + gap
            } else {
                item.left - gap - tw
            };
            let y = clamp(item.top + item.height / 2.0 - th / 2.0, max_y).round();
            let held = clamp(x, max_x);
            TipSpot {
                x: held.round(),
                y,
                side,
                arrow: arrow(item.top + item.height / 2.0, y, th, held == x),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: (f64, f64) = (1200.0, 800.0);
    const TIP: (f64, f64) = (120.0, 26.0);

    #[test]
    fn centres_the_tip_under_the_item() {
        let spot = place_tip(
            BoxF {
                left: 500.0,
                top: 4.0,
                width: 32.0,
                height: 32.0,
            },
            TIP,
            VIEW,
            TipSide::Below,
        );
        assert_eq!(spot.side, TipSide::Below);
        assert_eq!(spot.x + 60.0, 516.0);
        assert_eq!(spot.y, 46.0);
        assert_eq!(spot.arrow, Some(60.0), "the middle of the bubble");
    }

    #[test]
    fn keeps_it_inside_at_the_right_edge() {
        let spot = place_tip(
            BoxF {
                left: 1160.0,
                top: 4.0,
                width: 36.0,
                height: 32.0,
            },
            TIP,
            VIEW,
            TipSide::Below,
        );
        assert_eq!(spot.x + 120.0, 1194.0);
        // Rule 1591: the arrow stays on the item's centre, off the bubble's.
        assert_eq!(spot.x + spot.arrow.unwrap(), 1178.0);
    }

    #[test]
    fn goes_above_when_there_is_no_room_below() {
        let spot = place_tip(
            BoxF {
                left: 500.0,
                top: 770.0,
                width: 32.0,
                height: 24.0,
            },
            TIP,
            VIEW,
            TipSide::Below,
        );
        assert_eq!(spot.side, TipSide::Above);
        assert_eq!(spot.y, 734.0);
    }

    #[test]
    fn sits_beside_and_flips_at_the_edge() {
        let row = BoxF {
            left: 8.0,
            top: 200.0,
            width: 220.0,
            height: 34.0,
        };
        let right = place_tip(row, TIP, VIEW, TipSide::Right);
        assert_eq!(right.side, TipSide::Right);
        assert_eq!(right.x, 238.0);
        assert_eq!(right.y + 13.0, 217.0);
        assert_eq!(right.arrow, Some(13.0));

        let at_edge = BoxF {
            left: 1000.0,
            ..row
        };
        assert_eq!(
            place_tip(at_edge, TIP, VIEW, TipSide::Right).side,
            TipSide::Left
        );
    }

    /// Rule 1591: on every side, and at every place along every window edge, the arrow's point is on the item's centre,
    /// except where the item's centre is nearer the bubble's corner than an arrow can be.
    #[test]
    fn the_arrow_points_at_the_items_centre_on_every_side_and_at_every_edge() {
        use TipSide::{Above, Below, Left, Right};
        for prefer in [Below, Above, Right, Left] {
            for x in 0..=58 {
                for y in 0..=38 {
                    let item = BoxF {
                        left: f64::from(x) * 20.0,
                        top: f64::from(y) * 20.0,
                        width: 33.0,
                        height: 28.0,
                    };
                    let s = place_tip(item, TIP, VIEW, prefer);
                    let (centre, start, len) = match s.side {
                        Below | Above => (item.left + 16.5, s.x, TIP.0),
                        Right | Left => (item.top + 14.0, s.y, TIP.1),
                    };
                    let at = s.arrow.expect("there is room on some side");
                    assert!((8.0..=len - 8.0).contains(&at), "{prefer:?} {item:?}");
                    let off = (start + at - centre).abs();
                    let in_reach = (start + 8.0..=start + len - 8.0).contains(&centre);
                    assert!(off < 1e-9 || !in_reach, "{prefer:?} {item:?} off {off}");
                    assert!(off <= 2.0, "{prefer:?} {item:?} off {off}");
                    // The bubble leaves the arrow its room.
                    let gap = match s.side {
                        Below => s.y - (item.top + item.height),
                        Above => item.top - (s.y + TIP.1),
                        Right => s.x - (item.left + item.width),
                        Left => item.left - (s.x + TIP.0),
                    };
                    assert_eq!(gap, TIP_GAP, "{prefer:?} {item:?}");
                }
            }
        }
    }

    /// Rule 1591: a row at the foot of a window too narrow for a tip on either hand has its tip above it, not over it.
    #[test]
    fn a_side_tip_with_no_room_on_either_hand_goes_above_at_the_windows_foot() {
        let row = BoxF {
            left: 8.0,
            top: 760.0,
            width: 204.0,
            height: 34.0,
        };
        for prefer in [TipSide::Right, TipSide::Left] {
            let s = place_tip(row, (328.0, 26.0), (500.0, 800.0), prefer);
            assert_eq!(s.side, TipSide::Above);
            assert_eq!(s.y + 26.0 + TIP_GAP, 760.0);
            assert_eq!(s.x + s.arrow.unwrap(), 110.0);
        }
    }

    /// Rule 1591: a bubble with no room on any side lies over the item, and then it has no arrow.
    #[test]
    fn a_bubble_over_its_item_has_no_arrow() {
        let item = BoxF {
            left: 0.0,
            top: 10.0,
            width: 150.0,
            height: 30.0,
        };
        let s = place_tip(item, TIP, (150.0, 50.0), TipSide::Below);
        assert_eq!(s.arrow, None);
    }
}
