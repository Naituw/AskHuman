//! Where the small notification window goes on macOS, worked out in logical points.
//!
//! macOS lays all displays out in one desktop space measured in points, and every display turns
//! points into pixels with its own factor (1x or 2x). tao reports a monitor in that monitor's own
//! pixels, but converts a window's size and position with the factor of the display the window is
//! on *right now*. A size worked out for a 2x display and handed to a window that still sat on a
//! 1x display therefore came out twice as large (and the other way round half as large), and the
//! same mix-up picked the wrong display for a remembered spot. Everything here is in points and
//! the window is moved with `LogicalSize` / `LogicalPosition`, the way the away-mode capsule
//! already is (`away_capsule::place`). It is plain data, so the mixed-scale cases are tested on
//! every platform; only macOS calls it.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use super::away_capsule::{Anchor, Area};

/// Space kept between the window and the edge of the work area.
pub const MARGIN: i32 = 12;

/// Width and height of the capsule of away mode, and half the width its neighbourhood needs.
const CAPSULE_HEIGHT: i32 = 56;
const CAPSULE_HALF_WIDTH: i32 = 130;

/// One display, in points: its whole frame, and the part the menu bar and the Dock leave free.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Screen {
    pub frame: Area,
    pub work: Area,
}

impl Screen {
    /// A monitor as tao reports it: every number is in that monitor's own pixels, so dividing by
    /// its own scale gives the points back whatever the scales of the other displays are.
    pub fn in_points(
        position: tauri::PhysicalPosition<i32>,
        size: tauri::PhysicalSize<u32>,
        work_position: tauri::PhysicalPosition<i32>,
        work_size: tauri::PhysicalSize<u32>,
        scale: f64,
    ) -> Self {
        Self {
            frame: super::away_capsule::area_in_points(position, size, scale),
            work: super::away_capsule::area_in_points(work_position, work_size, scale),
        }
    }
}

/// The display the window goes to: the one holding the spot where it was left (or where the large
/// window was when it shrank), else the one under the pointer, else the main display.
pub fn pick(
    screens: &[Screen],
    main: Screen,
    remembered: Option<(i32, i32)>,
    pointer: Option<(i32, i32)>,
) -> Screen {
    let holding = |at: Option<(i32, i32)>| {
        at.and_then(|(x, y)| screens.iter().find(|s| s.frame.contains(x, y)).copied())
    };
    holding(remembered)
        .or_else(|| holding(pointer))
        .unwrap_or(main)
}

/// The window's size in points: never wider than the work area less both margins, never taller
/// than the work area.
pub fn fit(work: Area, (width, height): (f64, f64)) -> (i32, i32) {
    (
        (width.round() as i32).min((work.w - MARGIN * 2).max(1)),
        (height.round() as i32).min(work.h),
    )
}

/// The window's top-left corner: where it was left, kept inside the work area, otherwise the
/// top-right corner.
pub fn spot(work: Area, (width, height): (i32, i32), remembered: Option<(i32, i32)>) -> (i32, i32) {
    let left = work.x + MARGIN;
    let right = (work.x + work.w - width - MARGIN).max(left);
    let top = work.y + MARGIN;
    let bottom = (work.y + work.h - height - MARGIN).max(top);
    remembered
        .map(|(x, y)| (x.clamp(left, right), y.clamp(top, bottom)))
        .unwrap_or((right, top))
}

/// The top edge to use for a window at `(x, y)` so that it does not cover the capsule of away mode
/// sitting at `anchor`: right below the capsule when they would overlap, otherwise unchanged.
pub fn clear_of_capsule(
    anchor: Anchor,
    work: Area,
    (x, y): (i32, i32),
    (width, height): (i32, i32),
) -> i32 {
    let below = anchor.top + CAPSULE_HEIGHT;
    let overlaps = y < below
        && y + height > anchor.top
        && x < anchor.cx + CAPSULE_HALF_WIDTH
        && x + width > anchor.cx - CAPSULE_HALF_WIDTH;
    if overlaps {
        below.min(work.y + work.h - height)
    } else {
        y
    }
}

/// A spot saved before the window was placed in points. It was in physical pixels of whichever
/// display the window happened to be on, which was not recorded. The main display's scale is right
/// for the usual single display and still lands on a screen for the rest.
pub fn legacy_in_points((x, y): (i32, i32), main_scale: f64) -> (i32, i32) {
    (
        (f64::from(x) / main_scale).round() as i32,
        (f64::from(y) / main_scale).round() as i32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::{PhysicalPosition, PhysicalSize};

    /// The Retina display of a remote session: 800 x 1137 points, 1600 x 2274 pixels.
    fn retina() -> Screen {
        Screen::in_points(
            PhysicalPosition::new(0, 0),
            PhysicalSize::new(1600, 2274),
            PhysicalPosition::new(0, 60),
            PhysicalSize::new(1600, 2214),
            2.0,
        )
    }

    /// A plain 1920 x 1080 display (1x) arranged to the right of it.
    fn plain() -> Screen {
        Screen::in_points(
            PhysicalPosition::new(800, 0),
            PhysicalSize::new(1920, 1080),
            PhysicalPosition::new(800, 25),
            PhysicalSize::new(1920, 1055),
            1.0,
        )
    }

    #[test]
    fn monitors_of_different_scales_come_back_in_the_same_points() {
        assert_eq!(
            retina(),
            Screen {
                frame: Area {
                    x: 0,
                    y: 0,
                    w: 800,
                    h: 1137
                },
                work: Area {
                    x: 0,
                    y: 30,
                    w: 800,
                    h: 1107
                },
            }
        );
        assert_eq!(plain().frame.x, 800);
        assert_eq!((plain().work.y, plain().work.h), (25, 1055));
    }

    #[test]
    fn the_card_is_the_same_size_in_points_on_every_display() {
        // 608 x 176 on the 1x display and 152 x 44 on the 2x one were what the pixel arithmetic
        // gave when the window and the display it was worked out for had different scales.
        for screen in [retina(), plain()] {
            assert_eq!(fit(screen.work, (304., 88.)), (304, 88));
            assert_eq!(fit(screen.work, (322., 242.)), (322, 242));
        }
    }

    #[test]
    fn a_window_wider_than_the_work_area_shrinks_to_it() {
        let narrow = Area {
            x: 0,
            y: 0,
            w: 300,
            h: 70,
        };
        assert_eq!(fit(narrow, (304., 88.)), (276, 70));
    }

    #[test]
    fn the_window_opens_top_right_of_the_display_it_is_meant_for() {
        let size = (304, 88);
        assert_eq!(spot(retina().work, size, None), (484, 42));
        assert_eq!(spot(plain().work, size, None), (2404, 37));
    }

    #[test]
    fn a_remembered_spot_is_kept_and_pulled_back_inside_the_work_area() {
        let size = (304, 88);
        let work = plain().work;
        assert_eq!(spot(work, size, Some((1500, 400))), (1500, 400));
        // Dragged half off every edge: it comes back to the nearest margin.
        assert_eq!(spot(work, size, Some((-50, -50))), (812, 37));
        assert_eq!(spot(work, size, Some((9000, 9000))), (2404, 980));
    }

    #[test]
    fn the_display_is_the_one_holding_the_remembered_spot_then_the_pointer_then_the_main_one() {
        let screens = [retina(), plain()];
        let main = retina();
        // Points are compared with points: (1202, 30) is on the 1x display, whatever the main
        // display's scale is.
        assert_eq!(
            pick(&screens, main, Some((1202, 30)), Some((100, 300))),
            plain()
        );
        assert_eq!(pick(&screens, main, None, Some((1200, 300))), plain());
        assert_eq!(pick(&screens, main, None, Some((100, 300))), retina());
        // A spot on a display that is gone, and no pointer: the main display.
        assert_eq!(pick(&screens, main, Some((7000, 30)), None), main);
        assert_eq!(pick(&screens, main, None, None), main);
        // A stale spot does not stop the pointer from deciding.
        assert_eq!(
            pick(&screens, main, Some((7000, 30)), Some((1200, 300))),
            plain()
        );
    }

    #[test]
    fn the_window_makes_way_for_the_capsule_only_when_they_overlap() {
        let work = retina().work;
        let anchor = Anchor { cx: 400, top: 38 };
        let size = (304, 88);
        // The capsule covers x 270..530 and y 38..94. The card in the top-right corner (x 484..788)
        // overlaps it, so it goes right below the capsule.
        assert_eq!(clear_of_capsule(anchor, work, (484, 42), size), 94);
        // Clear of it to the right: unchanged.
        assert_eq!(clear_of_capsule(anchor, work, (600, 42), size), 42);
        // Already below it: unchanged.
        assert_eq!(clear_of_capsule(anchor, work, (484, 200), size), 200);
        // Never pushed out of the work area at the bottom.
        let short = Area {
            x: 0,
            y: 30,
            w: 800,
            h: 120,
        };
        assert_eq!(clear_of_capsule(anchor, short, (484, 42), size), 62);
    }

    #[test]
    fn a_spot_saved_in_pixels_comes_back_in_points() {
        assert_eq!(legacy_in_points((1196, 40), 2.0), (598, 20));
        assert_eq!(legacy_in_points((1196, 40), 1.0), (1196, 40));
    }
}
