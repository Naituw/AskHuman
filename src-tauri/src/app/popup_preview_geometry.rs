//! Pure geometry for a fixed right-side panel, with temporary horizontal split as a last resort.
use serde::Serialize;
pub const DIVIDER: f64 = 6.0;
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Side {
    #[default]
    Closed,
    Right,
    Inside,
    /// A drawer over the persistent inbox window; the classic popup never has one.
    Overlay,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
impl Rect {
    pub fn right(self) -> f64 {
        self.x + self.width
    }
    pub fn bottom(self) -> f64 {
        self.y + self.height
    }
    pub fn intersection(self, other: Self) -> f64 {
        (self.right().min(other.right()) - self.x.max(other.x)).max(0.0)
            * (self.bottom().min(other.bottom()) - self.y.max(other.y)).max(0.0)
    }
}
// Preserve the original main width before reducing the preview, then shift the entire frame left.
// Only a work area narrower than main + readable preview requires a temporary split.
pub fn place_right(main: Rect, work: Rect, scale: f64, preview_width: f64) -> (Side, Rect) {
    if !scale.is_finite() || scale <= 0.0 || !work.width.is_finite() || work.width <= 0.0 {
        return (Side::Inside, main);
    }
    let available = work.width - main.width;
    let (side, width) = if available >= (320.0 + DIVIDER) * scale {
        (
            Side::Right,
            main.width + available.min((preview_width.max(320.0) + DIVIDER) * scale),
        )
    } else {
        (Side::Inside, work.width)
    };
    (
        side,
        Rect {
            // `f64::clamp` panics when min > max, and `(x + width) - width` can round below `x`.
            x: main.x.clamp(work.x, (work.right() - width).max(work.x)),
            width,
            ..main
        },
    )
}
pub fn inside_main_width(total: f64, wanted: f64, fraction: Option<f64>) -> f64 {
    let usable = (total - DIVIDER).max(1.0);
    let minimum_preview = 320.0_f64.min(usable / 2.0);
    let minimum_main = 240.0_f64.min(usable / 2.0);
    fraction
        .map_or(wanted, |share| usable * share)
        .clamp(minimum_main, usable - minimum_preview)
}
/// The narrowest attachment preview a layout keeps usable.
pub const MIN_PREVIEW: f64 = 320.0;
/// What a preview that floats over the persistent window leaves visible at the window's left edge
/// (D138). That strip is the scrim the user clicks to close the preview.
pub const OVERLAY_SCRIM: f64 = 160.0;
/// A preview whose window hangs off the right edge of the screen keeps at least this share of its
/// width on the screen (D149), so at most a third of it is cut.
pub const HANG_KEEP: f64 = 2.0 / 3.0;
/// ... and at most this many points of it are cut, however wide the preview is (D149).
pub const MAX_HANG: f64 = 240.0;
/// A window that grows only to the right edge of the screen gives the preview at least this share
/// of the width it would have had with all the room it asked for (D149).
pub const EDGE_SHARE: f64 = 0.5;
/// How wide a preview that floats over a window `window` wide is when it asks for `asked`: as
/// wide as asked, but never wider than the window less the scrim, and never narrower than a preview
/// can be (D138).
pub fn drawer_width(window: f64, asked: f64) -> f64 {
    asked.min(window - OVERLAY_SCRIM).max(MIN_PREVIEW)
}
/// How much of a preview `width` wide may hang off the right edge of the screen (D134, D149): a
/// third of it at most, never more than `MAX_HANG`, and never so much that less than `MIN_PREVIEW`
/// stays on the screen.
pub fn hang_allowance(width: f64) -> f64 {
    ((1.0 - HANG_KEEP) * width)
        .min(MAX_HANG)
        .min(width - MIN_PREVIEW)
        .max(0.0)
}
/// How far the window of the persistent inbox widens to the right for a preview that asks for
/// `preferred` wide, in CSS pixels (D134, D146, D149). The window's left edge is `x` in native
/// logical units and its width is `width` CSS pixels; `work` is the work area it is on. Zero means
/// the window stays as it is and the preview floats over it (D138).
///
/// The window never becomes wider than the work area, so the preview never gets more than the work
/// area leaves beside the window: that width, not the preferred one, is the preview's own, and the
/// shares below are shares of it. A preference wider than the screen can hold makes no difference.
/// Three ways of holding the preview follow, in this order:
///
/// - **Full or hanging.** The window grows by the preview's own width. The room to the right shows
///   all of it, or all but `hang_allowance`, which then hangs off the screen's edge.
/// - **To the edge.** The window grows only to the right edge of the work area, so the preview
///   is narrower than its own width but whole. It needs at least `EDGE_SHARE` of its own width,
///   and `MIN_PREVIEW`, but never more than the floating preview would have.
/// - **Floating.** Anything less: the window keeps its width, which is what a preview narrower
///   than `MIN_PREVIEW` also gets.
pub fn preview_growth(
    x: f64,
    width: f64,
    preferred: f64,
    work: Option<Rect>,
    page_scale: f64,
) -> f64 {
    let wanted = preferred.max(MIN_PREVIEW) + DIVIDER;
    let Some(work) = work else {
        return wanted;
    };
    let growth = wanted.min(work.width / page_scale - width);
    let own = growth - DIVIDER;
    if own < MIN_PREVIEW {
        return 0.0;
    }
    let room = (work.right() - x) / page_scale - width;
    let shown = growth.min(room) - DIVIDER;
    if shown >= own - hang_allowance(own) {
        return growth;
    }
    let edge_least = (EDGE_SHARE * own)
        .max(MIN_PREVIEW)
        .min(drawer_width(width, preferred));
    if shown >= edge_least {
        room
    } else {
        0.0
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shifts_left_to_keep_a_full_right_preview() {
        let main = Rect {
            x: 700.0,
            y: 80.0,
            width: 560.0,
            height: 652.0,
        };
        let work = Rect {
            x: 0.0,
            y: 25.0,
            width: 1440.0,
            height: 850.0,
        };
        let (side, frame) = place_right(main, work, 1.0, 700.0);
        assert_eq!(side, Side::Right);
        assert_eq!(frame.x, 174.0);
        assert_eq!(frame.width, 1266.0);
        assert_eq!(frame.y, main.y);
    }
    #[test]
    fn reduces_preview_before_narrowing_the_main_region() {
        let main = Rect {
            x: 100.0,
            y: 80.0,
            width: 560.0,
            height: 652.0,
        };
        let work = Rect {
            x: 0.0,
            y: 25.0,
            width: 1000.0,
            height: 850.0,
        };
        assert_eq!(
            place_right(main, work, 1.0, 900.0),
            (
                Side::Right,
                Rect {
                    x: 0.0,
                    width: 1000.0,
                    ..main
                }
            )
        );
        let (side, frame) = place_right(
            main,
            Rect {
                width: 800.0,
                ..work
            },
            1.0,
            900.0,
        );
        assert_eq!(side, Side::Inside);
        assert_eq!(frame.width, 800.0);
        assert_eq!(inside_main_width(800.0, 560.0, None), 474.0);
        assert_eq!(inside_main_width(1000.0, 560.0, None), 560.0);
    }
    #[test]
    fn handles_negative_coordinates_and_physical_scale_without_moving_vertically() {
        let main = Rect {
            x: -1200.0,
            y: 80.0,
            width: 1120.0,
            height: 1304.0,
        };
        let work = Rect {
            x: -2880.0,
            y: 50.0,
            width: 2880.0,
            height: 1700.0,
        };
        let (side, frame) = place_right(main, work, 2.0, 700.0);
        assert_eq!(side, Side::Right);
        assert_eq!(frame.x, -2532.0);
        assert_eq!(frame.width, 2532.0);
        assert_eq!(frame.y, 80.0);
    }
    #[test]
    fn full_width_frame_survives_float_rounding_of_the_work_origin() {
        let main = Rect {
            x: 100.0,
            y: 80.0,
            width: 560.0,
            height: 652.0,
        };
        // `(0.1 + 4.0) - 4.0` rounds below 0.1, which used to make `f64::clamp` panic.
        let work = Rect {
            x: 0.1,
            y: 25.0,
            width: 4.0,
            height: 850.0,
        };
        assert!(work.right() - work.width < work.x);
        let (side, frame) = place_right(main, work, 1.0, 700.0);
        assert_eq!(side, Side::Inside);
        assert_eq!((frame.x, frame.width), (work.x, work.width));
    }

    #[derive(Debug, PartialEq)]
    enum Held {
        Full,
        Hanging,
        Edge,
        Floating,
    }

    /// How a window `width` wide with its left edge at `x` holds a preview that asks for
    /// `preferred`, on a work area `work_width` wide that starts at 0 (page scale 1).
    fn held(x: f64, width: f64, preferred: f64, work_width: f64) -> Held {
        let work = Rect {
            width: work_width,
            height: 1000.0,
            ..Rect::default()
        };
        let growth = preview_growth(x, width, preferred, Some(work), 1.0);
        let own = (preferred.max(MIN_PREVIEW) + DIVIDER).min(work_width - width) - DIVIDER;
        if growth == 0.0 {
            Held::Floating
        } else if x + width + growth > work_width + 1e-9 {
            Held::Hanging
        } else if growth < own + DIVIDER - 1e-9 {
            Held::Edge
        } else {
            Held::Full
        }
    }

    #[test]
    fn a_third_of_a_preview_may_hang_off_the_screen_but_never_more_than_240_or_all_but_320() {
        // A preview of 320 has nothing to spare; below 480 the 320 that must stay is the limit;
        // from 720 a third of it is more than 240, which is the cap.
        for (width, allowed) in [
            (200.0, 0.0),
            (320.0, 0.0),
            (400.0, 80.0),
            (480.0, 160.0),
            (600.0, 600.0 / 3.0),
            (700.0, 700.0 / 3.0),
            (720.0, 240.0),
            (1324.0, 240.0),
            (3000.0, 240.0),
        ] {
            assert!((hang_allowance(width) - allowed).abs() < 1e-9, "{width}");
        }
    }

    #[test]
    fn the_drawer_is_as_wide_as_asked_but_leaves_the_scrim_and_stays_a_preview() {
        assert_eq!(drawer_width(806.0, 700.0), 646.0);
        assert_eq!(drawer_width(1267.0, 700.0), 700.0);
        assert_eq!(drawer_width(1267.0, 2400.0), 1107.0);
        assert_eq!(drawer_width(719.0, 700.0), 559.0);
        assert_eq!(drawer_width(806.0, 100.0), MIN_PREVIEW);
        assert_eq!(drawer_width(400.0, 700.0), MIN_PREVIEW);
    }

    #[test]
    fn a_preview_is_held_by_how_much_of_it_the_window_would_show() {
        // (the work area's width, the window's width, the width asked for, and the last left edge
        // of the window that is held in each of the first three ways: full, hanging, to the edge;
        // one point further it floats)
        for (work, window, preferred, last) in [
            // The default window on a laptop: 700 wide, a third of it may hang (233), and at
            // least half of it (350) must show to the edge.
            (1728.0, 806.0, 700.0, [216.0, 449.0, 566.0]),
            // A big screen and a wide preview: the cap of 240 binds before a third (441) does,
            // and half of the preview is 662.
            (3008.0, 1267.0, 1324.0, [411.0, 651.0, 1073.0]),
            (2560.0, 1206.0, 1047.0, [301.0, 541.0, 824.0]),
            // A preference the screen cannot hold is judged by the 628 it can: 2400 and 700 are
            // the same here, and half of 628 is less than 320, so 320 is what the edge needs.
            (1440.0, 806.0, 2400.0, [0.0, 209.0, 308.0]),
            (1440.0, 806.0, 700.0, [0.0, 209.0, 308.0]),
        ] {
            let name = format!("{work} wide, window {window}, preview {preferred}");
            let [full, hanging, edge] = last;
            assert_eq!(held(0.0, window, preferred, work), Held::Full, "{name}");
            for (x, expected) in [
                (full, Held::Full),
                (full + 1.0, Held::Hanging),
                (hanging, Held::Hanging),
                (hanging + 1.0, Held::Edge),
                (edge, Held::Edge),
                (edge + 1.0, Held::Floating),
                (work - window, Held::Floating),
            ] {
                assert_eq!(held(x, window, preferred, work), expected, "{name} at {x}");
            }
        }
    }

    #[test]
    fn a_window_held_to_the_edge_ends_on_the_edge_and_gives_the_preview_all_that_is_left() {
        let work = Rect {
            width: 1728.0,
            height: 1000.0,
            ..Rect::default()
        };
        for x in [450.0, 500.0, 566.0] {
            let growth = preview_growth(x, 806.0, 700.0, Some(work), 1.0);
            assert_eq!(x + 806.0 + growth, 1728.0, "x = {x}");
            // The preview is the growth less the divider: 466 at 450, 350 at 566.
            assert_eq!(growth - DIVIDER, 916.0 - x, "x = {x}");
        }
    }

    #[test]
    fn what_the_preview_could_not_be_given_anyway_does_not_make_it_harder_to_hold() {
        // On a 1440 wide screen a 806 wide window leaves 628 for the preview, so a preview that
        // asks for 700, 1324 or 2400 is held the same way wherever the window is.
        for x in 0..=634 {
            let x = f64::from(x);
            let growth = |preferred| {
                let work = Rect {
                    width: 1440.0,
                    height: 1000.0,
                    ..Rect::default()
                };
                preview_growth(x, 806.0, preferred, Some(work), 1.0)
            };
            assert_eq!(growth(700.0), growth(2400.0), "x = {x}");
            assert_eq!(growth(1324.0), growth(2400.0), "x = {x}");
        }
    }

    #[test]
    fn the_edge_never_asks_for_more_than_the_drawer_would_give() {
        // A 806 wide window's drawer is 646 wide at most. The 3008 wide screen leaves 2196 for a
        // preview of 3000, and half of that is 1098: more than the drawer, so the drawer's 646 is
        // what a window held to the edge has to give (otherwise a preview that floats would be
        // wider than one beside the answer).
        let work = Rect {
            width: 3008.0,
            height: 1000.0,
            ..Rect::default()
        };
        let growth = |x| preview_growth(x, 806.0, 3000.0, Some(work), 1.0);
        // At x = 1396 the room is 806 and shows 800: under 1098, over 646.
        assert_eq!(growth(1396.0), 806.0);
        // The room that shows 646 is 652, which is x = 1550; one point further it floats.
        assert_eq!(growth(1550.0), 652.0);
        assert_eq!(growth(1551.0), 0.0);
    }

    #[test]
    fn a_zoomed_page_judges_a_preview_in_its_own_pixels() {
        // The window's width and the preview's are CSS pixels, the work area and the left edge
        // are native logical units. At 1.25 a 806 wide window is 1007.5 native; the work area
        // leaves 3008 / 1.25 - 806 = 1600.4 for the preview, which asks for 700 and has 700.
        let work = Rect {
            width: 3008.0,
            height: 1000.0,
            ..Rect::default()
        };
        let growth = |x| preview_growth(x, 806.0, 700.0, Some(work), 1.25);
        // Full while the room (in CSS pixels) holds 706: x <= 3008 - (806 + 706) * 1.25 = 1118.
        assert_eq!(growth(1118.0), 706.0);
        // Hanging by a third of 700 (233.33 CSS pixels, 291.67 native): room >= 706 - 233.33.
        assert_eq!(growth(1118.0 + 291.0), 706.0);
        // The edge: a room of at least 356 CSS pixels, so the window ends on the work area's edge.
        let edge = 3008.0 - (806.0 + 356.0) * 1.25;
        assert_eq!(growth(edge), 356.0);
        assert_eq!(growth(edge + 2.0), 0.0);
    }

    #[test]
    fn without_a_work_area_the_window_grows_by_what_was_asked() {
        assert_eq!(preview_growth(0.0, 806.0, 700.0, None, 1.0), 706.0);
        assert_eq!(preview_growth(0.0, 806.0, 100.0, None, 1.0), 326.0);
    }
}
