//! Left queue, normal answer area and right attachment preview share one geometry transaction.
use super::popup_preview::{Controller, Layout, SizeProjection};
use super::popup_preview_geometry::{
    drawer_width, hang_allowance, preview_growth, Rect, Side, MIN_PREVIEW, OVERLAY_SCRIM,
};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tauri::{Emitter, Manager, PhysicalSize, WebviewWindow, Window};
const GAP: f64 = 6.0;
/// The narrowest answer a layout keeps usable.
const MIN_ANSWER: f64 = 360.0;
/// The preview width before anyone chose one.
const DEFAULT_PREVIEW: f64 = 700.0;
/// A window narrower than this has no room for an answer and a preview at once, and an open
/// preview takes the answer's place until the user goes back to it.
const COVER_BELOW: f64 = 719.0;

/// The first persistent layout after a mode switch uses the workspace size. Keeping the
/// classic answer-column frame would collapse the sidebar.
pub(super) fn frame_when_entering_persistent(mut frame: Frame, workspace: (f64, f64)) -> Frame {
    frame.width = workspace.0;
    frame.height = workspace.1;
    frame
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Canvas {
    pub left: f64,
    pub width: f64,
    pub height: f64,
    pub frozen: bool,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Allocation {
    pub revision: u64,
    /// A reuse-only request needs a pinned layout before it can start a transaction.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_pin: bool,
    pub canvas: Option<Canvas>,
    pub sidebar_width: f64,
    /// The width a Sidebar has, or would get if one appeared: the user's last choice or the default.
    /// A single request has no Sidebar, yet its small window is the list, so the page needs the width.
    pub sidebar_preferred: f64,
    pub main_width: f64,
    pub preview_width: f64,
    pub main_height: f64,
    pub frame: Frame,
    pub limited: bool,
    /// The preview floats over the window as a drawer on its right edge (D138): `preview_width` is
    /// the drawer's width and takes nothing from `main_width`, which stays the answer's whole
    /// column. The area left of the drawer, Sidebar included, is its scrim.
    pub overlay: bool,
    /// The window is the small mini-list window (docs/specs/popup-inbox-collapse.md). The widths and
    /// `main_height` above still describe the pinned expanded layout the page keeps laid out; only
    /// `frame` is small. The viewport stays frozen for as long as this is set.
    pub collapsed: bool,
}
impl Allocation {
    pub fn left_span(&self) -> f64 {
        self.sidebar_width + if self.sidebar_width > 0.0 { GAP } else { 0.0 }
    }
    pub fn preview_layout(&self) -> Layout {
        Layout {
            revision: self.revision,
            side: if self.preview_width > 0.0 {
                if self.overlay {
                    Side::Overlay
                } else if self.limited {
                    Side::Inside
                } else {
                    Side::Right
                }
            } else {
                Side::Closed
            },
            main_width: self.main_width,
            main_height: self.main_height,
        }
    }
    pub fn minimum_width(&self) -> f64 {
        (self.left_span()
            + if self.preview_width > 0.0 && !self.overlay {
                self.main_width + GAP + 320.0
            } else {
                super::popup_size::MIN_WIDTH
            })
        .min(self.frame.width)
    }
    /// Where the preview is on the page, as `(left edge, right edge, height)` in the viewport's
    /// coordinates; the edges are what the native preview view is clipped to. The left edge is
    /// where the answer ends (a drawer starts where it begins): the divider's 6 points are the
    /// first of the preview.
    pub fn preview_span(&self) -> (f64, f64, f64) {
        let left = self.canvas.as_ref().map_or(self.left_span(), |c| c.left);
        let right = left + self.main_width;
        if self.overlay {
            return (right - self.preview_width, right, self.main_height);
        }
        (
            right,
            right
                + if self.preview_width > 0.0 {
                    GAP + self.preview_width
                } else {
                    0.0
                },
            self.main_height,
        )
    }
    fn responsive(&mut self) {
        let left_span = self.left_span();
        if let Some(canvas) = &mut self.canvas {
            canvas.width = canvas.left + self.frame.width - left_span;
            canvas.height = self.frame.height;
            canvas.frozen = false;
        }
    }
}
/// The size of the small window, measured by the page in its final small layout. Never persisted.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mini {
    pub width: f64,
    pub height: f64,
}

/// Which window form a layout transaction asks for.
#[derive(Clone, Copy, Debug, Default)]
pub enum Form {
    /// Keep whatever form the window has (callers that only change the attachment preview).
    #[default]
    Keep,
    Expanded,
    Collapsed(Mini),
}

/// What kind of native change a prepared transaction needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transition {
    /// Sidebar, preview or outer edge: an instant frame change that keeps the answer body in place.
    Plain,
    /// Expanded window shrinks to the small one.
    Collapse,
    /// The small window changes size (its list got shorter or longer).
    MiniResize,
    /// The small window grows back to the expanded layout.
    Expand,
}

/// How a form change is animated. Without one the change is instant.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Animation {
    pub duration_ms: f64,
    /// CSS-style `cubic-bezier(x1, y1, x2, y2)`; the driver default when absent.
    pub curve: Option<[f64; 4]>,
}

/// A layout transaction's inputs; `None` leaves that part as it is.
#[derive(Clone, Copy, Debug, Default)]
pub struct Request {
    pub sidebar: Option<bool>,
    pub preview: Option<bool>,
    pub sidebar_width: Option<f64>,
    pub main_extent: Option<f64>,
    pub form: Form,
    /// Files are being dragged over the window: the primary button is held on purpose, so the
    /// transaction must not wait for its release (spring-loaded expansion).
    pub dragging: bool,
    /// The round is over: put the window where the next round starts instead of anchoring it.
    pub home: bool,
    /// Switching to another message in the persistent window: skip restoring a remembered preview
    /// when it would open inside the window (a floating drawer or a full-window cover) and block
    /// further switching (D150).
    pub avoid_in_window_preview: bool,
    /// Leave the owner untouched if the live responsive canvas cannot serve this layout.
    pub reuse_only: bool,
}

/// The window as the OS reports it when a transaction is planned.
#[derive(Clone, Copy, Debug)]
struct Native {
    /// CSS content extents and their screen origin. The origin is native logical.
    frame: Frame,
    native_scale: f64,
    page_scale: f64,
    /// Work area in native logical units.
    work: Option<Rect>,
    special: bool,
}

impl Native {
    fn frame_tolerance(self) -> f64 {
        1.0 / self.native_scale.max(1.0) + 1e-3
    }

    fn matches_size(self, other: Frame) -> bool {
        let tolerance = self.frame_tolerance();
        (self.frame.width - other.width).abs() <= tolerance
            && (self.frame.height - other.height).abs() <= tolerance
    }

    fn matches_scales(self, scales: Option<(f64, f64)>) -> bool {
        scales.is_some_and(|(native, page)| {
            (self.native_scale - native).abs() <= 1e-4 && (self.page_scale - page).abs() <= 1e-4
        })
    }

    fn matches_reuse_commit(
        self,
        source: Frame,
        special: bool,
        scales: Option<(f64, f64)>,
        work: Option<Rect>,
    ) -> bool {
        self.special == special
            && self.work == work
            && self.matches_size(source)
            && self.matches_scales(scales)
    }

    fn work_css(self) -> Option<Rect> {
        self.work.map(|work| Rect {
            width: work.width / self.page_scale,
            height: work.height / self.page_scale,
            ..work
        })
    }
}

/// Saved or default dimensions, used the first time they are needed.
struct Defaults {
    main: (f64, f64),
    preview: f64,
    sidebar: f64,
}

struct Planned {
    allocation: Allocation,
    /// Main and preview dimensions the user chose, to be saved before the command returns.
    durable: Option<((f64, f64), f64)>,
}

#[derive(Debug, PartialEq, Eq)]
enum PlanError {
    Busy,
    Invalid(&'static str),
}

/// What the window's left edge or the answer body stays fixed to during a transaction.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Anchor {
    /// The answer body keeps its screen position; the window grows to the left (D5).
    Body,
    /// The window's own top-left corner keeps its position (collapse and expand).
    Window,
    /// The window goes where the next round starts (`anchor - drift`).
    Home,
}

#[derive(Clone, Default)]
pub struct Geometry {
    workspace: bool,
    // The outer edge adjusts the attachment. Only an explicit split can change the answer baseline.
    workspace_base: Option<Frame>,
    /// The open preview floats over the window because the window had no room to widen for it when
    /// it opened (D134, D138). It is decided once per opening, so moving the window never lays the
    /// preview out again.
    preview_overlay: bool,
    /// The width the user dragged the floating preview to. It belongs to this opening only: the
    /// preference the preview has beside the answer is not the width of a drawer.
    drawer: Option<f64>,
    preferred_main: Option<(f64, f64)>,
    preferred_sidebar: Option<f64>,
    preferred_preview: Option<f64>,
    anchor: Option<(f64, f64)>,
    sidebar: bool,
    preview: bool,
    revision: u64,
    pub pending: bool,
    reuse_canvas: bool,
    canvas_right: f64,
    transition_left: f64,
    transition_frame: Option<Frame>,
    /// Kind of the prepared transaction, which decides how `commit_frame` moves the window.
    transition: Option<Transition>,
    prepared: Option<Allocation>,
    published: Option<Allocation>,
    normal: Option<Frame>,
    special: bool,
    native_scale: Option<f64>,
    page_scale: Option<f64>,
    work: Option<Rect>,
    reconcile_queued: bool,
    /// How far the body anchor has moved only because window-anchored changes (collapse / expand)
    /// changed the width of the column left of the body: `anchor.x - home.x`, where `home` is where
    /// an idle window belongs. A user move shifts anchor and home alike, so it never counts. `reset`
    /// returns to `anchor.x - drift`, which is why a new round starts where the last one did.
    drift: f64,
    /// The part of `drift` the prepared transaction adds when it commits.
    drift_step: f64,
    /// The prepared transaction does not wait for a held primary button.
    dragging: bool,
}
pub fn allocate(main: f64, left: f64, right: f64, available: f64) -> (f64, f64, f64) {
    let gaps = if left > 0.0 { GAP } else { 0.0 } + if right > 0.0 { GAP } else { 0.0 };
    let budget = (available - gaps).max(1.0);
    let (mut main, mut left, mut right) = (main, left, right);
    let mut deficit = (main + left + right - budget).max(0.0);
    let right_min = if right > 0.0 { 320.0 } else { 0.0 };
    let left_min = if left > 0.0 { 180.0 } else { 0.0 };
    for (value, minimum) in [
        (&mut right, right_min),
        (&mut left, left_min),
        (&mut main, 240.0),
    ] {
        let cut = deficit.min((*value - minimum).max(0.0));
        *value -= cut;
        deficit -= cut;
    }
    if deficit > 0.0 {
        let ratio = budget / (main + left + right);
        main *= ratio;
        left *= ratio;
        right *= ratio;
    }
    (main, left, right)
}
/// Allocate within the user's existing frame. A narrow preview occupies the answer area,
/// while the original editor stays mounted and its native preview keeps the same owner.
fn workspace_regions(
    width: f64,
    sidebar: f64,
    preview: bool,
    preferred_main: f64,
) -> (f64, f64, f64) {
    if preview && width < COVER_BELOW {
        return cover_regions(width);
    }
    let min_body = if preview { COVER_BELOW } else { 420.0 };
    let left = if width >= if preview { 935.0 } else { 617.0 } {
        sidebar.min(width - GAP - min_body)
    } else {
        0.0
    };
    let body = width - if left > 0.0 { left + GAP } else { 0.0 };
    if !preview {
        return (body, left, 0.0);
    }
    let main = preferred_main.clamp(MIN_ANSWER, body - GAP - MIN_PREVIEW);
    (main, left, body - GAP - main)
}

/// An open preview in a window too narrow for an answer beside it takes the answer's place.
fn cover_regions(width: f64) -> (f64, f64, f64) {
    (1.0, 0.0, (width - GAP - 1.0).max(1.0))
}

/// Allocate an open preview that floats over a window which cannot widen for it (D138). The
/// answer and the Sidebar keep the layout they have without a preview, so opening the preview
/// squeezes neither. The preview is a drawer on the right edge, as wide as `drawer` asks and
/// never wider than the window less `OVERLAY_SCRIM`, which is what the user clicks to close it.
/// The drawer's width is the preview's third value; it takes nothing from the first.
fn overlay_regions(width: f64, sidebar: f64, drawer: f64) -> (f64, f64, f64) {
    if width < COVER_BELOW {
        return cover_regions(width);
    }
    let (main, left, _) = workspace_regions(width, sidebar, false, 0.0);
    (main, left, drawer_width(width, drawer))
}

/// How the columns of an open preview are decided.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fit {
    /// The preview has its own columns: the answer keeps its width and the preview takes the rest
    /// of the window (D50).
    Preferred,
    /// The window could not widen for the preview, which floats over it (D138).
    Overlay,
}

/// Whether the columns of a layout made by `fit` are a drawer. A window too narrow for one gives
/// the floating preview the answer's place instead (`cover_regions`).
fn floats(fit: Fit, main_width: f64, preview_width: f64) -> bool {
    fit == Fit::Overlay && main_width > 1.0 && preview_width > 0.0
}

impl Geometry {
    /// How the open preview is held. The window's width never changes the answer: a floating
    /// preview stays floating however wide the window is dragged until it is reopened.
    fn fit(&self) -> Fit {
        if self.workspace_base.is_some() && self.preview && self.preview_overlay {
            Fit::Overlay
        } else {
            Fit::Preferred
        }
    }

    fn workspace_columns(&self, width: f64, sidebar: f64, main: f64, fit: Fit) -> (f64, f64, f64) {
        // Expanding the frame must not cause the drawer to turn into a new column.
        let (main, sidebar) = if let Some(base) = self.workspace_base.filter(|_| self.preview) {
            let (answer, left, _) = workspace_regions(base.width, sidebar, false, main);
            (answer, left)
        } else {
            (main, sidebar)
        };
        match fit {
            Fit::Overlay => overlay_regions(
                width,
                sidebar,
                self.drawer
                    .or(self.preferred_preview)
                    .unwrap_or(DEFAULT_PREVIEW),
            ),
            Fit::Preferred => workspace_regions(width, sidebar, self.preview, main),
        }
    }

    /// Decide whether a remembered preview requested during a persistent-window message switch
    /// should be suppressed because it would open inside the window and block further switching
    /// (D150). An existing outside split stays open; an existing in-window preview is re-evaluated
    /// at the window's live position so moving the window into open space can reopen beside it.
    fn resolve_switch_preview(
        &mut self,
        native: Native,
        was_preview: bool,
        preferred_preview: f64,
    ) {
        if !self.workspace || !self.preview {
            return;
        }
        if native.special {
            if native.frame.width < COVER_BELOW {
                self.preview = false;
            }
            return;
        }
        if was_preview && self.workspace_base.is_some() && !self.preview_overlay {
            if native.frame.width < COVER_BELOW {
                self.preview = false;
            }
            return;
        }
        let growth = preview_growth(
            native.frame.x,
            native.frame.width,
            preferred_preview,
            native.work,
            native.page_scale,
        );
        if growth == 0.0 || native.frame.width + growth < COVER_BELOW {
            self.preview = false;
        } else if !was_preview || self.preview_overlay {
            // Start a fresh expansion from the current frame (clearing a prior overlay or any
            // stale base left from closing while maximized/full-screen).
            self.workspace_base = None;
            self.preview_overlay = false;
            self.drawer = None;
        }
    }

    /// The window the open or closed preview asks for. The window never moves for the preview
    /// (D134): it widens to the right as the room there allows. It may hang off the screen's right
    /// edge by a little (`hang_allowance`), or grow only to that edge and give the preview what is
    /// there; where neither shows enough of the preview it does not widen at all and the preview
    /// floats over it (`preview_growth`, D149). The preview changes the window's width and nothing
    /// else (D139): its top-left corner and its height are the user's, wherever they put them, so
    /// they are not fitted to a work area here.
    fn workspace_target(&mut self, native: Native, right: f64) -> Result<Frame, PlanError> {
        let Native {
            mut frame,
            special,
            work,
            page_scale,
            ..
        } = native;
        if special {
            return Ok(frame);
        }
        if !self.preview {
            if let Some(base) = self.workspace_base.take() {
                // A preview that floated never changed the window's width, so whatever the user made
                // it since stays.
                if !self.preview_overlay {
                    frame.width = base.width;
                }
            }
            self.preview_overlay = false;
            self.drawer = None;
            return self.settled(frame, page_scale, work, 0.0);
        }
        if self.workspace_base.is_none() {
            self.workspace_base = Some(frame);
            let growth = preview_growth(frame.x, frame.width, right, work, page_scale);
            self.preview_overlay = growth == 0.0;
            self.drawer = None;
            frame.width += growth;
        }
        // Only a window that widened may hang off the edge, and by no more than the preview it
        // gave room to allows. One whose preview floats over it stays exactly where it is.
        let base = self.workspace_base.map_or(frame.width, |base| base.width);
        let hanging = if self.preview_overlay {
            0.0
        } else {
            let preview = frame.width - base - GAP;
            hang_allowance(preview) * page_scale
        };
        self.settled(frame, page_scale, work, hanging)
    }

    /// The window a layout transaction leaves behind, given the width it asked for. Only a new
    /// window that is larger than the work area is fitted into it (its size came from what was
    /// remembered, not from the user's hand); a window that already has a layout keeps its corner
    /// and height whatever the work area looks like now. Which display it counts as being on
    /// changes with its width and with every drag across a seam, so a fit made against it moved
    /// windows that sat partly outside, or tall ones, each time the preview opened or closed.
    fn settled(
        &self,
        frame: Frame,
        page_scale: f64,
        work: Option<Rect>,
        hanging: f64,
    ) -> Result<Frame, PlanError> {
        check_frame(frame)?;
        let new_and_too_large = self.published.is_none()
            && work.is_some_and(|work| {
                frame.width * page_scale > work.width || frame.height * page_scale > work.height
            });
        if new_and_too_large {
            frame_from_css_hanging(frame, page_scale, work, hanging)
        } else {
            Ok(held_in_reach(frame, page_scale, work, hanging))
        }
    }

    /// The user dragged a drawer's divider to `allocation`. Later layouts of this opening keep that
    /// width; what is dragged beside the answer is a preference instead and is kept elsewhere.
    fn drawer_dragged(&mut self, allocation: &Allocation) {
        if allocation.overlay {
            self.drawer = Some(allocation.preview_width);
        }
    }

    fn is_collapsed(&self) -> bool {
        self.published.as_ref().is_some_and(|p| p.collapsed)
    }

    /// Resize events are not user edge drags while a transaction runs or the window is the small
    /// one (which has no edges to drag), so they must not touch preferences or published state.
    fn ignores_resize(&self) -> bool {
        self.pending || self.is_collapsed()
    }

    fn can_reuse_responsive_canvas(
        &self,
        planned: &Self,
        responsive: &Allocation,
        native: Native,
        adopting_workspace_frame: bool,
        has_native_canvas: bool,
    ) -> bool {
        let Some(previous) = &self.published else {
            return false;
        };
        let (Some(old), Some(new)) = (&previous.canvas, &responsive.canvas) else {
            return false;
        };
        // A user move updates the anchor but leaves the published position behind. Only the
        // newly planned position must match the live window, including any work-area clamp.
        let tolerance = native.frame_tolerance();
        let matches = |a: f64, b: f64| (a - b).abs() <= 0.5;
        has_native_canvas
            && !adopting_workspace_frame
            && planned.transition == Some(Transition::Plain)
            && self.special == native.special
            && self.workspace == planned.workspace
            && !previous.collapsed
            && !responsive.collapsed
            && !old.frozen
            && !new.frozen
            && native.matches_scales(self.native_scale.zip(self.page_scale))
            && native.matches_size(previous.frame)
            && native.matches_size(responsive.frame)
            && (responsive.frame.x - native.frame.x).abs() <= tolerance
            && (responsive.frame.y - native.frame.y).abs() <= tolerance
            && previous.overlay == responsive.overlay
            && previous.limited == responsive.limited
            && matches(previous.sidebar_width, responsive.sidebar_width)
            && matches(previous.main_width, responsive.main_width)
            && matches(previous.preview_width, responsive.preview_width)
            && matches(previous.main_height, responsive.main_height)
            && matches(previous.left_span(), responsive.left_span())
            && matches(old.left, new.left)
            && matches(old.width, new.width)
            && matches(old.height, new.height)
    }

    /// Decide the next window layout and start a transaction (`pending`). All state it changes is
    /// the owner's, so the same code runs under the lock in production and in the geometry tests.
    fn plan(
        &mut self,
        native: Native,
        request: &Request,
        defaults: &Defaults,
    ) -> Result<Planned, PlanError> {
        if self.pending {
            return Err(PlanError::Busy);
        }
        let Native {
            frame,
            native_scale,
            page_scale,
            work,
            special,
        } = native;
        let work_css = native.work_css();
        let was_collapsed = self.is_collapsed();
        let mini = match request.form {
            Form::Expanded => None,
            Form::Collapsed(mini) => Some(mini),
            Form::Keep => self
                .published
                .as_ref()
                .filter(|p| p.collapsed)
                .map(|p| Mini {
                    width: p.frame.width,
                    height: p.frame.height,
                }),
        };
        if let Some(mini) = mini {
            if !(mini.width.is_finite()
                && mini.height.is_finite()
                && mini.width >= 1.0
                && mini.height >= 1.0)
            {
                return Err(PlanError::Invalid("Small window size is invalid"));
            }
            if special {
                return Err(PlanError::Invalid(
                    "The window cannot shrink while it is maximized or full screen",
                ));
            }
        }
        let mode = if request.home {
            Anchor::Home
        } else if mini.is_some() || was_collapsed {
            Anchor::Window
        } else {
            Anchor::Body
        };
        let main = *self.preferred_main.get_or_insert(defaults.main);
        self.preferred_preview.get_or_insert(defaults.preview);
        self.preferred_sidebar.get_or_insert(defaults.sidebar);
        let anchor = *self.anchor.get_or_insert((frame.x, frame.y));
        let was_preview = self.preview;
        if let Some(sidebar) = request.sidebar {
            self.sidebar = sidebar;
        }
        if let Some(preview) = request.preview {
            self.preview = preview;
        }
        if request.avoid_in_window_preview {
            let preferred_preview = self.preferred_preview.unwrap();
            self.resolve_switch_preview(native, was_preview, preferred_preview);
        }
        if let Some(width) = request.sidebar_width.filter(|n| n.is_finite()) {
            self.preferred_sidebar = Some(width.clamp(180.0, 600.0));
        }
        let mut durable = None;
        // The small window never changes what the expanded one remembers.
        if let Some(extent) = request
            .main_extent
            .filter(|n| n.is_finite() && mini.is_none())
        {
            let remaining = frame.width
                - if self.sidebar {
                    self.published.as_ref().map_or(240.0, |p| p.sidebar_width) + GAP
                } else {
                    0.0
                }
                - GAP;
            if remaining >= 740.0 && !special && self.published.as_ref().is_some_and(|p| !p.limited)
            {
                let width = extent.clamp(420.0, remaining - 320.0);
                self.preferred_main = Some((width, main.1));
                self.preferred_preview = Some(remaining - width);
                durable = Some(((width, main.1), remaining - width));
            }
        }
        let main = self.preferred_main.unwrap();
        let left = if self.sidebar {
            self.preferred_sidebar.unwrap()
        } else {
            0.0
        };
        let right = if self.preview {
            self.preferred_preview.unwrap()
        } else {
            0.0
        };
        let available = if special {
            frame.width
        } else {
            work_css.map_or(main.0 + left + right + 2.0 * GAP, |w| w.width)
        };
        let workspace_frame = if self.workspace {
            Some(self.workspace_target(native, right)?)
        } else {
            self.workspace_base = None;
            self.preview_overlay = false;
            self.drawer = None;
            None
        };
        let fit = workspace_frame.map_or(Fit::Preferred, |_| self.fit());
        let (mut main_width, sidebar_width, preview_width) = if let Some(target) = workspace_frame {
            self.workspace_columns(target.width, left, main.0, fit)
        } else {
            allocate(main.0, left, right, available)
        };
        if special && !self.workspace {
            main_width += (frame.width
                - main_width
                - sidebar_width
                - preview_width
                - if self.sidebar { GAP } else { 0.0 }
                - if self.preview { GAP } else { 0.0 })
            .max(0.0);
        }
        let left_span_new = sidebar_width + if sidebar_width > 0.0 { GAP } else { 0.0 };
        let width =
            main_width + left_span_new + preview_width + if self.preview { GAP } else { 0.0 };
        let left_span_new_native = left_span_new * page_scale;
        let (anchor_x, anchor_y) = match mode {
            Anchor::Body => anchor,
            Anchor::Window => (frame.x + left_span_new_native, frame.y),
            Anchor::Home => (anchor.0 - self.drift, anchor.1),
        };
        let target = Frame {
            x: anchor_x - left_span_new_native,
            y: anchor_y,
            width,
            height: main.1,
        };
        let target = if let Some(target) = workspace_frame {
            target
        } else if special {
            // The OS owns the extent and position of maximized and full-screen windows. Keep the
            // sampled frame so allocation dimensions match the viewport the page actually has.
            frame
        } else {
            frame_from_css(target, page_scale, work)?
        };
        // The page keeps the expanded layout (and its pinned viewport) while the window is small.
        let mut window_frame = target;
        if let Some(mini) = mini {
            let mini_css = Frame {
                x: frame.x,
                y: frame.y,
                width: mini.width,
                height: mini.height,
            };
            window_frame = frame_from_css(mini_css, page_scale, work)?;
        }
        let left_span_old = self.published.as_ref().map_or(0.0, Allocation::left_span);
        self.revision += 1;
        self.pending = true;
        self.reuse_canvas = false;
        self.special = special;
        self.native_scale = Some(native_scale);
        self.page_scale = Some(page_scale);
        self.work = work;
        self.canvas_right = self
            .canvas_right
            .max(work_css.map_or(0.0, |w| w.width))
            .max(self.preferred_preview.unwrap() + GAP);
        // The persistent workspace never expands its window leftward to reveal a sidebar: the
        // sidebar lives inside the window and previews expand rightward via `canvas_right`.
        // Keeping `canvas.left == left_span_new` holds `PopupCanvas` at `origin.x == 0`, which
        // avoids macOS WebKit's `windowDidMove` hover-coordinate shift when a WKWebView has a
        // non-zero x origin.
        let canvas_left = if self.workspace {
            left_span_new
        } else {
            let previous_left = self
                .published
                .as_ref()
                .and_then(|previous| previous.canvas.as_ref())
                .map_or(606.0, |canvas| canvas.left);
            // A window-anchored change keeps the viewport origin on screen (the window edge sweeps over
            // painted content) and moves the body origin by the change of the column left of it.
            if mode == Anchor::Window {
                previous_left - left_span_old + left_span_new
            } else {
                previous_left
            }
        };
        let canvas = cfg!(target_os = "macos").then(|| Canvas {
            left: canvas_left,
            width: canvas_left + main_width + self.canvas_right,
            height: target.height,
            frozen: true,
        });
        let allocation = Allocation {
            revision: self.revision,
            needs_pin: false,
            canvas,
            sidebar_width,
            sidebar_preferred: self.preferred_sidebar.unwrap_or(sidebar_width),
            main_width,
            preview_width,
            main_height: target.height,
            frame: window_frame,
            limited: if self.workspace {
                fit == Fit::Overlay
            } else {
                main_width < main.0 - 0.5
                    || sidebar_width < left - 0.5
                    || preview_width < right - 0.5
            },
            overlay: floats(fit, main_width, preview_width),
            collapsed: mini.is_some(),
        };
        self.transition = Some(match (mini.is_some(), was_collapsed) {
            (true, false) => Transition::Collapse,
            (true, true) => Transition::MiniResize,
            (false, true) => Transition::Expand,
            (false, false) => Transition::Plain,
        });
        self.transition_frame = Some(frame);
        // Where the body origin sits in the window when the viewport is pinned for the change.
        self.transition_left = if mode == Anchor::Window || self.workspace {
            left_span_new
        } else {
            left_span_old
        };
        self.drift_step = if mode == Anchor::Window {
            left_span_new_native - left_span_old * page_scale
        } else {
            0.0
        };
        self.dragging = request.dragging;
        self.prepared = Some(allocation.clone());
        Ok(Planned {
            allocation,
            durable,
        })
    }

    /// The window now has `allocation.frame`: the body anchor follows it and a window-anchored
    /// change books how far it moved the body.
    fn committed(&mut self, allocation: &Allocation) {
        let page_scale = self.page_scale.unwrap_or(1.0);
        self.anchor = Some((
            allocation.frame.x + allocation.left_span() * page_scale,
            allocation.frame.y,
        ));
        self.drift += self.drift_step;
        self.drift_step = 0.0;
        self.prepared = Some(allocation.clone());
    }

    fn clear_preparation(&mut self) {
        self.pending = false;
        self.reuse_canvas = false;
        self.prepared = None;
        self.transition = None;
        self.drift_step = 0.0;
    }

    /// Drop an invalidated reuse preparation and fold the live drop position into the anchor so
    /// the immediately following reconciliation keeps the window where the user placed it.
    fn abandon_reuse(&mut self, live: Native) {
        self.clear_preparation();
        if !live.special {
            if let Some(layout) = self.published.as_ref() {
                let page_scale = self.page_scale.unwrap_or(1.0);
                self.anchor = Some((live.frame.x + layout.left_span() * page_scale, live.frame.y));
            }
            self.work = live.work;
        }
    }

    /// Publish the prepared layout as the settled one. Stale revisions are ignored.
    fn finished(&mut self, revision: u64, allocation: &Allocation) {
        if self.revision != revision {
            return;
        }
        self.clear_preparation();
        self.published = Some(allocation.clone());
        if !self.special && !allocation.collapsed {
            self.normal = Some(allocation.frame);
        }
    }

    /// The user (or the OS) moved the window. Returns whether the work area changed and the page
    /// has to be asked to reconcile. The anchor follows the window only through the settled layout,
    /// so it also holds for the small window, whose published layout keeps the expanded columns.
    fn moved_to(&mut self, frame: Frame, work: Option<Rect>, special: bool) -> bool {
        if self.pending || special {
            return false;
        }
        if let Some(layout) = self.published.as_ref() {
            let page_scale = self.page_scale.unwrap_or(1.0);
            self.anchor = Some((frame.x + layout.left_span() * page_scale, frame.y));
        }
        let changed = match (self.work, work) {
            (Some(old), Some(new)) => old != new,
            (None, None) => false,
            _ => true,
        };
        self.work = work;
        let reconcile = changed && !self.reconcile_queued;
        if reconcile {
            self.reconcile_queued = true;
        }
        reconcile
    }

    /// The window's outer edge moved to `native.frame`; `previous` is the layout it had. Settles the
    /// new layout and the preferences the drag changed. A `transient` resize (zoom, restore, a
    /// display change) changes none.
    fn resized_to(
        &mut self,
        previous: &Allocation,
        native: Native,
        transient: bool,
    ) -> Option<Resized> {
        let Native {
            frame,
            native_scale,
            page_scale,
            work,
            special,
        } = native;
        let work_css = native.work_css();
        let main = self.preferred_main?;
        let constrained = work_css.is_some_and(|work| {
            frame.width >= work.width - 2.0
                && main.0
                    + if self.sidebar {
                        self.preferred_sidebar.unwrap_or(240.0) + GAP
                    } else {
                        0.0
                    }
                    + if self.preview {
                        self.preferred_preview.unwrap_or(700.0) + GAP
                    } else {
                        0.0
                    }
                    > work.width + 2.0 / page_scale
        });
        // How the preview is held was decided when it opened, so it cannot change in the middle of a
        // drag: an edge drag of a window with the preview beside the answer gives the attachment the
        // delta (D50); one whose preview floats over it gives the delta to the answer.
        let fit = self.fit();
        let next = self.workspace.then(|| {
            self.workspace_columns(
                frame.width,
                if self.sidebar {
                    self.preferred_sidebar.unwrap_or(240.0)
                } else {
                    0.0
                },
                main.0,
                fit,
            )
        });
        let reflow = next.is_some_and(|(answer, sidebar, _)| {
            sidebar != previous.sidebar_width || (answer <= 1.0) != (previous.main_width <= 1.0)
        });
        let (main_width, left, right) = if reflow {
            // Changing the left span also moves the native canvas; do it in a layout transaction.
            resize_regions(previous, frame.width)
        } else {
            next.unwrap_or_else(|| resize_regions(previous, frame.width))
        };
        let mut preview_memory = None;
        if !transient
            && !reflow
            && !(self.workspace && !self.preview && self.sidebar && left == 0.0)
        {
            // Sidebar preferences are changed only by its divider. A closed preview gives the
            // entire width delta to the answer; an open preview receives that delta itself.
            if !self.preview && !constrained {
                self.preferred_main = Some((main_width, frame.height));
            } else {
                self.preferred_main = Some((main.0, frame.height));
                if self.preview
                    && right >= 320.0
                    && !constrained
                    && main_width > 1.0
                    && fit == Fit::Preferred
                {
                    self.preferred_preview = Some(right);
                    preview_memory = Some(right);
                }
            }
        }
        self.special = special;
        self.native_scale = Some(native_scale);
        self.page_scale = Some(page_scale);
        self.work = work;
        self.revision += 1;
        let canvas_left = if self.workspace {
            previous.left_span()
        } else {
            previous.canvas.as_ref().map_or(606.0, |canvas| canvas.left)
        };
        let canvas = cfg!(target_os = "macos").then(|| Canvas {
            left: canvas_left,
            width: canvas_left + frame.width - previous.left_span(),
            height: frame.height,
            frozen: false,
        });
        let layout = Allocation {
            revision: self.revision,
            needs_pin: false,
            canvas,
            sidebar_width: left,
            sidebar_preferred: self.preferred_sidebar.unwrap_or(left),
            main_width,
            preview_width: right,
            main_height: frame.height,
            frame,
            // A preview that floats over the window is always limited: what its divider drags is
            // not a preference.
            limited: match fit {
                Fit::Overlay => true,
                Fit::Preferred => main_width < self.preferred_main?.0 - 0.5,
            },
            overlay: floats(fit, main_width, right),
            collapsed: false,
        };
        self.anchor = Some((
            frame.x + (left + if self.sidebar { GAP } else { 0.0 }) * page_scale,
            frame.y,
        ));
        if !transient {
            self.normal = Some(frame);
        }
        self.published = Some(layout.clone());
        Some(Resized {
            layout,
            reflow,
            preview_memory,
        })
    }
}

/// What an outer-edge resize of the settled window changed (`Geometry::resized_to`).
struct Resized {
    layout: Allocation,
    /// The Sidebar or the answer column appeared or went away. Changing the left span also moves the
    /// native canvas, so the page reconciles it in a layout transaction.
    reflow: bool,
    /// The attachment width this drag chose, for the caller to remember.
    preview_memory: Option<f64>,
}

fn frame_from_css(css: Frame, page_scale: f64, work: Option<Rect>) -> Result<Frame, PlanError> {
    frame_from_css_hanging(css, page_scale, work, 0.0)
}

fn check_frame(css: Frame) -> Result<(), PlanError> {
    if !css.x.is_finite()
        || !css.y.is_finite()
        || !css.width.is_finite()
        || !css.height.is_finite()
        || css.width <= 0.0
        || css.height <= 0.0
    {
        return Err(PlanError::Invalid("Window geometry is invalid"));
    }
    Ok(())
}

/// A window that already has its place, widened to the right by a preview that may leave up to
/// `hanging` (native logical units) of it beyond the work area's right edge. Nothing else about
/// it changes: not its height, not its top edge, not a left edge outside the work area. The one
/// move is the D134 limit: a widened window dragged further out than its preview allows
/// (`hang_allowance`) comes back to the place that hangs by exactly that much. A window without
/// such an allowance (no preview, or one floating over it) is returned as it is.
fn held_in_reach(css: Frame, page_scale: f64, work: Option<Rect>, hanging: f64) -> Frame {
    let Some(work) = work.filter(|_| hanging > 0.0) else {
        return css;
    };
    // A window as wide as the work area plus its allowance gives a limit left of the work area;
    // it is never pulled further left than the work area's edge.
    let limit = (work.right() + hanging - css.width * page_scale).max(work.x);
    Frame {
        x: css.x.min(limit),
        ..css
    }
}

/// `frame_from_css` for a window whose right end may stay up to `hanging` (native logical units)
/// beyond the work area.
fn frame_from_css_hanging(
    css: Frame,
    page_scale: f64,
    work: Option<Rect>,
    hanging: f64,
) -> Result<Frame, PlanError> {
    check_frame(css)?;
    let Some(work) = work else {
        return Ok(css);
    };
    // Allocation extents are CSS pixels; origins and work areas are native logical units.
    let native_width = (css.width * page_scale).min(work.width);
    let native_height = (css.height * page_scale).min(work.height);
    // `f64::clamp` panics when min > max. A window as large as the work area gives
    // `(origin + extent) - extent`, which fractional logical units can round below `origin`.
    Ok(Frame {
        x: css
            .x
            .clamp(work.x, (work.right() + hanging - native_width).max(work.x)),
        y: css
            .y
            .clamp(work.y, (work.bottom() - native_height).max(work.y)),
        width: native_width / page_scale,
        height: native_height / page_scale,
    })
}

fn frame_size_changed(previous: Frame, current: Frame, native_scale: f64, page_scale: f64) -> bool {
    let tolerance = 1.0 / (native_scale * page_scale);
    (current.width - previous.width).abs() > tolerance
        || (current.height - previous.height).abs() > tolerance
}

fn native(window: &Window) -> Result<(Frame, f64, Option<Rect>, bool), String> {
    let native_scale = window.scale_factor().map_err(|e| e.to_string())?;
    let page_scale = super::popup_preview::page_scale(window);
    if !page_scale.is_finite() || page_scale <= 0.0 {
        return Err("Popup window has an invalid page scale".into());
    }
    // In macOS single-WebView windows Tauri reads inner_size from WKWebView. Our fixed
    // viewport is deliberately larger than the visible window. Full-size content windows
    // include the titlebar, so the actual NSWindow outer extent is the visible content size.
    #[cfg(target_os = "macos")]
    let size = window.outer_size();
    #[cfg(not(target_os = "macos"))]
    let size = window.inner_size();
    let size = size
        .map_err(|e| e.to_string())?
        .to_logical::<f64>(native_scale);
    let pos = window
        .outer_position()
        .ok()
        .map(|p| p.to_logical::<f64>(native_scale));
    let frame = Frame {
        x: pos.map_or(0.0, |p| p.x),
        y: pos.map_or(0.0, |p| p.y),
        width: size.width / page_scale,
        height: size.height / page_scale,
    };
    let work = window
        .available_monitors()
        .ok()
        .into_iter()
        .flatten()
        .map(|m| {
            let work = m.work_area();
            #[cfg(target_os = "macos")]
            let divisor = m.scale_factor();
            #[cfg(not(target_os = "macos"))]
            let divisor = native_scale;
            Rect {
                x: work.position.x as f64 / divisor,
                y: work.position.y as f64 / divisor,
                width: work.size.width as f64 / divisor,
                height: work.size.height as f64 / divisor,
            }
        })
        .max_by(|a, b| {
            let frame_work = Rect {
                x: frame.x,
                y: frame.y,
                width: frame.width * page_scale,
                height: frame.height * page_scale,
            };
            Rect { ..frame_work }
                .intersection(*a)
                .total_cmp(&frame_work.intersection(*b))
        });
    let special = window.is_maximized().unwrap_or(true) || window.is_fullscreen().unwrap_or(true);
    Ok((frame, page_scale, work, special))
}
fn state(window: &Window) -> tauri::State<'_, Mutex<Controller>> {
    window.app_handle().state::<Mutex<Controller>>()
}
fn publish(window: &Window, allocation: &Allocation) {
    let _ = window.emit("popup-inbox-layout", allocation);
    let _ = window.emit("popup-preview-layout", allocation.preview_layout());
}
fn webview(window: &Window) -> Result<WebviewWindow, String> {
    window
        .app_handle()
        .get_webview_window("popup")
        .ok_or("Popup window is unavailable".into())
}
fn geometry_conflict(stage: &'static str) -> String {
    crate::daemon::lifecycle::log_runtime_event("popup_geometry", stage, None);
    "preview geometry changed".into()
}
pub async fn wait_idle(window: &Window) -> Result<(), String> {
    for _ in 0..150 {
        if !state(window).lock().unwrap().inbox.pending {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    Err(geometry_conflict("idle_wait_expired"))
}
pub async fn prepare(window: &Window, request: Request) -> Result<Allocation, String> {
    wait_idle(window).await?;
    // A primary button held on this window normally means a drag of its title bar, edge or divider
    // in progress; a file drag over the window holds it on purpose, and the spring-loaded expansion
    // has to happen while it is held. A button held elsewhere, or a window that is not shown yet,
    // never delays a transaction: this wait is on the popup's readiness path.
    if !request.dragging {
        super::popup_gesture::yield_to_press(window, "prepare", super::popup_gesture::STEP_WAIT)
            .await;
    }
    let (mut frame, page_scale, work, special) = native(window)?;
    let native_scale = window.scale_factor().map_err(|e| e.to_string())?;
    let config = crate::config::AppConfig::load_without_secrets()
        .channels
        .popup;
    let geometry_state = super::popup_size::load_geometry_state();
    let defaults = Defaults {
        main: super::popup_size::restored_size_with_state(&config, &geometry_state),
        preview: super::popup_size::restored_preview_width_with_state(&config, &geometry_state),
        sidebar: super::popup_size::restored_sidebar_width_with_state(&config, &geometry_state),
    };
    let adopting_workspace_frame = !special
        && window
            .app_handle()
            .try_state::<super::popup_inbox::Inbox>()
            .is_some_and(|inbox| inbox.persistent() && inbox.adopts_workspace_frame());
    if adopting_workspace_frame {
        frame = frame_when_entering_persistent(frame, super::popup_size::workspace_size(&config));
    }
    let native = Native {
        frame,
        native_scale,
        page_scale,
        work,
        special,
    };
    let (previous, mut trial, planned) = {
        let state = state(window);
        let owner = state.lock().unwrap();
        let mut trial = owner.inbox.clone();
        trial.workspace = window.state::<super::popup_inbox::Inbox>().persistent();
        let planned = trial.plan(native, &request, &defaults);
        (owner.inbox.clone(), trial, planned)
    };
    let Planned {
        allocation,
        durable,
    } = match planned {
        Ok(planned) => planned,
        Err(PlanError::Busy) => return Err(geometry_conflict("prepare_busy")),
        Err(PlanError::Invalid(reason)) => return Err(reason.into()),
    };
    let mut responsive = allocation.clone();
    responsive.responsive();
    let eligible = previous.can_reuse_responsive_canvas(
        &trial,
        &responsive,
        native,
        adopting_workspace_frame,
        cfg!(target_os = "macos"),
    );
    let (allocation, pin_view) =
        if eligible && super::popup_canvas::is_responsive(&webview(window)?, &responsive).await {
            trial.reuse_canvas = true;
            trial.prepared = Some(responsive.clone());
            (responsive, None)
        } else if request.reuse_only {
            return Ok(Allocation {
                needs_pin: true,
                ..responsive
            });
        } else {
            (allocation, Some(webview(window)?))
        };
    let old_left = trial.transition_left;
    let stale_install = {
        let state = state(window);
        let mut owner = state.lock().unwrap();
        if owner.inbox.pending {
            return Err(geometry_conflict("prepare_busy"));
        }
        if owner.inbox.revision != previous.revision || owner.inbox.work != previous.work {
            true
        } else {
            // Preserve any reconcile_queued transition that raced with the async Swift check.
            trial.reconcile_queued = owner.inbox.reconcile_queued;
            owner.inbox = trial;
            false
        }
    };
    if stale_install {
        if request.reuse_only {
            return Ok(Allocation {
                needs_pin: true,
                ..allocation
            });
        }
        let _ = window.emit("popup-inbox-reconcile", ());
        return Err(geometry_conflict("prepare_busy"));
    }
    if let Some((main, preview)) = durable {
        super::popup_preview::save_dimensions(main, Some(preview));
    }
    if let Some(view) = pin_view {
        if let Err(error) = super::popup_canvas::prepare(&view, &allocation, old_left).await {
            state(window).lock().unwrap().inbox.clear_preparation();
            return Err(error);
        }
    }
    // A failed frontend cannot leave a permanently busy geometry owner.
    let owner = window.clone();
    let revision = allocation.revision;
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        // The commit may still be giving way to a drag on the window; leave it the time it was
        // promised, then a short grace period to finish.
        let waited =
            super::popup_gesture::yield_to_press(&owner, "expiry", super::popup_gesture::STEP_WAIT)
                .await;
        if waited != super::popup_gesture::Waited::Idle {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        }
        let expired = {
            let state = state(&owner);
            let mut state = state.lock().unwrap();
            let c = &mut state.inbox;
            if c.pending && c.revision == revision {
                c.clear_preparation();
                true
            } else {
                false
            }
        };
        if expired {
            crate::daemon::lifecycle::log_runtime_event(
                "popup_geometry",
                "preparation_expired",
                None,
            );
            let _ = owner.emit("popup-inbox-reconcile", ());
        }
    });
    publish(window, &allocation);
    Ok(allocation)
}
pub async fn commit_frame(
    window: &Window,
    revision: u64,
    animation: Option<Animation>,
) -> Result<Allocation, String> {
    let (
        mut allocation,
        special,
        old_left,
        source,
        transition,
        dragging,
        reuse_canvas,
        scales,
        prepared_work,
    ) = {
        let state = state(window);
        let owner = state.lock().unwrap();
        let c = &owner.inbox;
        if !c.pending || c.revision != revision {
            return Err(geometry_conflict("commit_stale"));
        }
        (
            c.prepared
                .clone()
                .ok_or_else(|| geometry_conflict("commit_missing_preparation"))?,
            c.special,
            c.transition_left,
            c.transition_frame
                .ok_or_else(|| geometry_conflict("commit_missing_frame"))?,
            c.transition.unwrap_or(Transition::Plain),
            c.dragging,
            c.reuse_canvas,
            c.native_scale.zip(c.page_scale),
            c.work,
        )
    };
    let webview = webview(window)?;
    if reuse_canvas {
        if !special && !dragging {
            super::popup_gesture::yield_to_press(window, "commit", super::popup_gesture::STEP_WAIT)
                .await;
        }
        {
            let state = state(window);
            let owner = state.lock().unwrap();
            if !owner.inbox.pending || owner.inbox.revision != revision {
                return Err(geometry_conflict("commit_stale_after_pointer"));
            }
        }
        let (frame, page_scale, work, live_special) = native(window)?;
        let live = Native {
            frame,
            native_scale: window.scale_factor().map_err(|e| e.to_string())?,
            page_scale,
            work,
            special: live_special,
        };
        if !live.matches_reuse_commit(source, special, scales, prepared_work) {
            // Abandon the stale preparation before returning so finish() cannot publish stale
            // dimensions, preserve the live drop position in the anchor, and emit reconcile so
            // deferred arrivals re-plan against the new frame.
            let abandoned = {
                let state = state(window);
                let mut owner = state.lock().unwrap();
                let c = &mut owner.inbox;
                if c.pending && c.revision == revision {
                    c.abandon_reuse(live);
                    true
                } else {
                    false
                }
            };
            if abandoned {
                let _ = window.emit("popup-inbox-reconcile", ());
            }
            return Err(geometry_conflict("reuse_frame_changed"));
        }
        if !special {
            allocation.frame = live.frame;
            let owner = state(window);
            let mut owner = owner.lock().unwrap();
            let c = &mut owner.inbox;
            if !c.pending || c.revision != revision {
                return Err(geometry_conflict("commit_stale_after_apply"));
            }
            c.committed(&allocation);
        }
    } else if !special {
        if !dragging {
            super::popup_gesture::yield_to_press(window, "commit", super::popup_gesture::STEP_WAIT)
                .await;
        }
        {
            let state = state(window);
            let owner = state.lock().unwrap();
            if !owner.inbox.pending || owner.inbox.revision != revision {
                return Err(geometry_conflict("commit_stale_after_pointer"));
            }
        }
        allocation.frame = match transition {
            Transition::Plain => {
                super::popup_canvas::apply(&webview, &allocation, old_left, source).await?
            }
            // Form changes run the display-link driver. Without an animation it is a single frame.
            _ => {
                super::popup_canvas::animate(&webview, &allocation, transition, source, animation)
                    .await?
            }
        };
        let owner = state(window);
        let mut owner = owner.lock().unwrap();
        let c = &mut owner.inbox;
        if !c.pending || c.revision != revision {
            return Err(geometry_conflict("commit_stale_after_apply"));
        }
        c.committed(&allocation);
    }
    Ok(allocation)
}
pub async fn finish(window: &Window, revision: u64, arrival: bool) -> Result<Allocation, String> {
    let (mut allocation, reuse_canvas) = {
        let state = state(window);
        let owner = state.lock().unwrap();
        let c = &owner.inbox;
        if !c.pending || c.revision != revision {
            return Err(geometry_conflict("finish_stale"));
        }
        (
            c.prepared
                .clone()
                .ok_or_else(|| geometry_conflict("finish_missing_preparation"))?,
            c.reuse_canvas,
        )
    };
    let webview = webview(window)?;
    // The small window keeps its viewport pinned: the page stays laid out for the expanded window
    // and the window shows only the top-left corner of it.
    if !allocation.collapsed && !reuse_canvas {
        // The frontend is still pinned to the final used widths while native removes the
        // offscreen reserve. Only then publish responsive CSS and allow ordinary edge drags.
        super::popup_canvas::resume(&webview, &allocation).await?;
        allocation.responsive();
    }
    {
        let state = state(window);
        let mut owner = state.lock().unwrap();
        owner.inbox.finished(revision, &allocation);
    }
    publish(window, &allocation);
    if let Some(inbox) = window.try_state::<super::popup_inbox::Inbox>() {
        let special = state(window).lock().unwrap().inbox.special;
        if !special && inbox.persistent() && inbox.adopts_workspace_frame() && !allocation.collapsed
        {
            inbox.finish_workspace_frame();
        }
    }
    if arrival
        && !window.state::<super::popup_inbox::Inbox>().persistent()
        && window
            .app_handle()
            .state::<super::popup_inbox::Inbox>()
            .presented()
    {
        let _ = super::popup_transition::front(&webview).await;
        window
            .app_handle()
            .state::<super::popup_inbox::Inbox>()
            .notify_arrival(&webview);
    }
    Ok(allocation)
}
pub async fn commit(
    window: &Window,
    revision: u64,
    animation: Option<Animation>,
    arrival: bool,
) -> Result<Allocation, String> {
    commit_frame(window, revision, animation).await?;
    finish(window, revision, arrival).await
}
fn sidebar_resize(previous: &Allocation, frame: Frame, width: f64) -> Result<Allocation, String> {
    if !width.is_finite() || previous.sidebar_width <= 0.0 {
        return Err("Sidebar resize is unavailable".into());
    }
    // A drawer takes no room from the columns beside it.
    let budget = frame.width
        - GAP
        - if previous.preview_width > 0.0 && !previous.overlay {
            previous.preview_width + GAP
        } else {
            0.0
        };
    if budget < 2.0 {
        return Err("Sidebar resize is unavailable".into());
    }
    let main_min = previous.main_width.clamp(1.0, super::popup_size::MIN_WIDTH);
    let sidebar_min = 180.0_f64.min((budget - main_min).max(1.0));
    let main_min = main_min.min(budget - sidebar_min);
    let sidebar_max = 600.0_f64.min(budget - main_min).max(sidebar_min);
    let sidebar_width = width.clamp(sidebar_min, sidebar_max);
    let mut allocation = previous.clone();
    allocation.sidebar_width = sidebar_width;
    allocation.sidebar_preferred = sidebar_width;
    allocation.main_width = budget - sidebar_width;
    allocation.main_height = frame.height;
    allocation.frame = frame;
    if let Some(canvas) = &mut allocation.canvas {
        // Move the DOM origin with the divider while leaving the native canvas and preview
        // at exactly the same screen position and viewport extent throughout the drag.
        canvas.left += sidebar_width - previous.sidebar_width;
    }
    allocation.responsive();
    Ok(allocation)
}
pub async fn resize_sidebar(
    window: &Window,
    width: f64,
    finished: bool,
) -> Result<Allocation, String> {
    wait_idle(window).await?;
    let (frame, page_scale, work, special) = native(window)?;
    let native_scale = window.scale_factor().map_err(|e| e.to_string())?;
    let view = webview(window)?;
    let (allocation, remember_main) = {
        let state = state(window);
        let mut owner = state.lock().unwrap();
        let c = &mut owner.inbox;
        if c.pending || !c.sidebar || c.is_collapsed() {
            return Err("Sidebar resize is unavailable".into());
        }
        let previous = c
            .published
            .as_ref()
            .ok_or("Sidebar resize is unavailable")?;
        let remember_main = !special && !previous.limited;
        let mut allocation = sidebar_resize(previous, frame, width)?;
        c.revision += 1;
        allocation.revision = c.revision;
        c.pending = true;
        c.prepared = Some(allocation.clone());
        (allocation, remember_main)
    };
    // The native view frames are unchanged; only the minimum size follows the new split.
    // Never prepare a reserved viewport or set the outer window frame for divider motion.
    if let Err(error) = super::popup_canvas::resume(&view, &allocation).await {
        let state = state(window);
        let mut owner = state.lock().unwrap();
        owner.inbox.pending = false;
        owner.inbox.prepared = None;
        return Err(error);
    }
    {
        let state = state(window);
        let mut owner = state.lock().unwrap();
        let c = &mut owner.inbox;
        c.pending = false;
        c.prepared = None;
        c.published = Some(allocation.clone());
        c.preferred_sidebar = Some(allocation.sidebar_width);
        if remember_main {
            c.preferred_main = Some((allocation.main_width, allocation.main_height));
            c.normal = Some(frame);
        }
        c.anchor = Some((frame.x + allocation.left_span() * page_scale, frame.y));
        c.native_scale = Some(native_scale);
        c.page_scale = Some(page_scale);
        c.work = work;
        c.special = special;
    }
    publish(window, &allocation);
    if finished {
        // Persist only the final pointer position into `state/uistate.json`, avoiding `config.json`
        // rewrites and config-watch reloads.
        super::popup_size::save_remembered_geometry_now(super::popup_size::PopupGeometryPatch {
            width: remember_main.then_some(allocation.main_width),
            height: remember_main.then_some(allocation.main_height),
            preview_width: None,
            sidebar_width: Some(allocation.sidebar_width),
        })
        .map_err(|e| format!("Unable to remember sidebar width: {e}"))?;
    }
    Ok(allocation)
}
fn preview_resize(
    previous: &Allocation,
    frame: Frame,
    extent: f64,
    special: bool,
) -> Result<(Allocation, bool), String> {
    let available = frame.width - previous.left_span();
    let budget = available - GAP;
    if !extent.is_finite() || previous.preview_width <= 0.0 || budget < 2.0 {
        return Err("Preview resize is unavailable".into());
    }
    if previous.overlay {
        // The drawer's divider is its left edge, and `extent` is where that edge is measured from the
        // answer's. The answer keeps its column, and what the drawer is dragged to is not a preference.
        let mut allocation = previous.clone();
        allocation.main_width = available;
        allocation.preview_width = (available - extent)
            .min(frame.width - OVERLAY_SCRIM)
            .max(MIN_PREVIEW);
        allocation.main_height = frame.height;
        allocation.frame = frame;
        allocation.responsive();
        return Ok((allocation, false));
    }
    let durable = !special && !previous.limited && budget >= 740.0;
    let main_width = if durable {
        extent.clamp(420.0, budget - 320.0)
    } else {
        super::popup_preview_geometry::inside_main_width(available, extent, None)
    };
    let mut allocation = previous.clone();
    allocation.main_width = main_width;
    allocation.preview_width = budget - main_width;
    allocation.main_height = frame.height;
    allocation.frame = frame;
    allocation.responsive();
    Ok((allocation, durable))
}
pub async fn resize_preview(
    window: &Window,
    request_id: &str,
    extent: f64,
    finished: bool,
) -> Result<Allocation, String> {
    wait_idle(window).await?;
    super::popup_preview::request(window, request_id)?;
    let (frame, page_scale, work, special) = native(window)?;
    let native_scale = window.scale_factor().map_err(|e| e.to_string())?;
    let view = webview(window)?;
    let (allocation, durable) = {
        let state = state(window);
        let mut owner = state.lock().unwrap();
        let c = &mut owner.inbox;
        if c.pending || !c.preview || c.is_collapsed() {
            return Err("Preview resize is unavailable".into());
        }
        let previous = c
            .published
            .as_ref()
            .ok_or("Preview resize is unavailable")?;
        let (mut allocation, durable) = preview_resize(previous, frame, extent, special)?;
        c.revision += 1;
        allocation.revision = c.revision;
        c.pending = true;
        c.prepared = Some(allocation.clone());
        (allocation, durable)
    };
    // A divider changes the split and minimum width only. Keep the real window and
    // responsive native viewport intact, and never wait for the mouse to be released.
    let result = super::popup_canvas::resume(&view, &allocation).await;
    {
        let state = state(window);
        let mut owner = state.lock().unwrap();
        let c = &mut owner.inbox;
        c.pending = false;
        c.prepared = None;
        result?;
        super::popup_preview::request(window, request_id)?;
        c.published = Some(allocation.clone());
        c.drawer_dragged(&allocation);
        if durable {
            c.preferred_main = Some((allocation.main_width, allocation.main_height));
            c.preferred_preview = Some(allocation.preview_width);
            if let Some(base) = c.workspace_base.as_mut() {
                base.width = allocation.left_span() + allocation.main_width;
            }
            c.normal = Some(frame);
        }
        c.anchor = Some((frame.x + allocation.left_span() * page_scale, frame.y));
        c.native_scale = Some(native_scale);
        c.page_scale = Some(page_scale);
        c.work = work;
        c.special = special;
    }
    publish(window, &allocation);
    if finished && durable {
        super::popup_preview::save_dimensions(
            (allocation.main_width, allocation.main_height),
            Some(allocation.preview_width),
        );
    }
    Ok(allocation)
}
pub fn published(window: &Window) -> Option<Layout> {
    let owner = state(window);
    let owner = owner.lock().ok()?;
    let c = &owner.inbox;
    c.prepared
        .as_ref()
        .or(c.published.as_ref())
        .map(Allocation::preview_layout)
}
pub fn preview_bounds(window: &Window) -> Option<(f64, f64, f64)> {
    let owner = state(window);
    let owner = owner.lock().ok()?;
    let c = &owner.inbox;
    Some(c.prepared.as_ref().or(c.published.as_ref())?.preview_span())
}
pub fn resized(window: &Window, event: PhysicalSize<u32>) -> Option<SizeProjection> {
    let (frame, page_scale, work, special) = native(window).ok()?;
    let native_scale = window.scale_factor().ok()?;
    // AppKit sends intermediate resize events while zooming/restoring, before isZoomed
    // reflects the destination. Only a real edge drag may update durable dimensions.
    #[cfg(target_os = "macos")]
    let user_resize = window.ns_window().ok().is_some_and(|pointer| unsafe {
        use objc2::{msg_send, runtime::AnyObject};
        let native = pointer as *mut AnyObject;
        let live: bool = msg_send![native, inLiveResize];
        live
    });
    #[cfg(not(target_os = "macos"))]
    let user_resize = true;
    #[cfg(not(target_os = "macos"))]
    if window.inner_size().ok()? != event {
        return None;
    }
    #[cfg(target_os = "macos")]
    let _ = event;
    let state = state(window);
    let mut owner = state.lock().ok()?;
    let c = &mut owner.inbox;
    // The small window has no edges to drag and its size is never remembered (R10).
    if c.ignores_resize() {
        return None;
    }
    let previous = c.published.clone()?;
    let restoring = c.special && !special;
    let dpi_changed = c
        .native_scale
        .is_some_and(|old| (old - native_scale).abs() > 0.001)
        || c.page_scale
            .is_some_and(|old| (old - page_scale).abs() > 0.001);
    let transient = special || restoring || dpi_changed || !user_resize;
    if !frame_size_changed(previous.frame, frame, native_scale, page_scale) {
        return None;
    }
    let workspace = c.workspace;
    let resized = c.resized_to(
        &previous,
        Native {
            frame,
            native_scale,
            page_scale,
            work,
            special,
        },
        transient,
    )?;
    let normal = c.preferred_main?;
    drop(owner);
    // AppKit resizes the canvas, WebView and native preview synchronously. This event only
    // updates authoritative geometry and persistence; it must never reset their frames.
    publish(window, &resized.layout);
    if resized.reflow || dpi_changed || (restoring && (!cfg!(target_os = "macos") || workspace)) {
        let _ = window.emit("popup-inbox-reconcile", ());
    }
    if transient {
        return None;
    }
    Some(SizeProjection {
        main: (
            (normal.0 * page_scale * native_scale).round() as u32,
            (normal.1 * page_scale * native_scale).round() as u32,
        ),
        preview: resized.preview_memory,
    })
}
fn resize_regions(previous: &Allocation, width: f64) -> (f64, f64, f64) {
    let available = (width - previous.left_span()).max(1.0);
    if previous.overlay {
        // The answer takes the whole change; the drawer keeps its width as far as the window lets it.
        return (
            available,
            previous.sidebar_width,
            previous
                .preview_width
                .min(width - OVERLAY_SCRIM)
                .max(MIN_PREVIEW),
        );
    }
    if previous.preview_width > 0.0 {
        let main = previous.main_width.min((available - GAP - 1.0).max(1.0));
        (
            main,
            previous.sidebar_width,
            (available - main - GAP).max(1.0),
        )
    } else {
        (available, previous.sidebar_width, 0.0)
    }
}
pub fn moved(window: &Window) {
    let Ok((frame, _, work, special)) = native(window) else {
        return;
    };
    let reconcile = {
        let state = state(window);
        let mut owner = state.lock().unwrap();
        owner.inbox.moved_to(frame, work, special)
    };
    if reconcile {
        let window = window.clone();
        tauri::async_runtime::spawn(async move {
            // The window changed work area because it is being dragged: reconcile once the drag is
            // over, not while the user still holds the title bar.
            super::popup_gesture::yield_to_press(
                &window,
                "reconcile",
                super::popup_gesture::RECONCILE_WAIT,
            )
            .await;
            self::state(&window).lock().unwrap().inbox.reconcile_queued = false;
            let _ = window.emit("popup-inbox-reconcile", ());
        });
    }
}
pub async fn reset(window: &Window) -> Result<(), String> {
    // The window is hidden by now; it goes back to where the next round starts, in one instant
    // transaction that also restores the expanded form when the round ended on the small window.
    let allocation = prepare(
        window,
        Request {
            sidebar: Some(false),
            preview: Some(false),
            form: Form::Expanded,
            home: true,
            ..Request::default()
        },
    )
    .await?;
    commit(window, allocation.revision, None, false).await?;
    let owner = state(window);
    let mut owner = owner.lock().unwrap();
    let canvas_right = owner.inbox.canvas_right;
    owner.inbox = Geometry {
        canvas_right,
        ..Geometry::default()
    };
    Ok(())
}

/// Capture the live outer frame, layout anchor, and focus state before a lossless reload.
pub fn capture_reload_geometry(
    window: &WebviewWindow,
) -> Option<super::popup_reload::ReloadWindowGeometry> {
    let (frame, page_scale, _, special) = native(&window.as_ref().window()).ok()?;
    if special {
        return None;
    }
    let controller = window.app_handle().try_state::<Mutex<Controller>>()?;
    let owner = controller.lock().unwrap();
    let c = &owner.inbox;
    // The restored preview will expand exactly once from the pre-preview workspace frame. The
    // window never moves for the preview, so only its width goes back. A preview that floats never
    // changed the width, and is restored over the window as it is.
    let frame = c
        .workspace_base
        .filter(|_| !c.preview_overlay)
        .map_or(frame, |base| Frame {
            width: base.width,
            ..frame
        });
    let width = frame.width * page_scale;
    let height = frame.height * page_scale;
    if !(frame.x.is_finite()
        && frame.y.is_finite()
        && width.is_finite()
        && height.is_finite()
        && width >= 1.0
        && height >= 1.0)
    {
        return None;
    }
    let (anchor, drift, preferred_main, preferred_sidebar, preferred_preview) = {
        let anchor = c
            .published
            .as_ref()
            .map(|layout| (frame.x + layout.left_span() * page_scale, frame.y))
            .or(c.anchor);
        (
            anchor,
            c.drift,
            c.preferred_main,
            c.preferred_sidebar,
            c.preferred_preview,
        )
    };
    drop(owner);
    Some(super::popup_reload::ReloadWindowGeometry {
        x: frame.x,
        y: frame.y,
        width,
        height,
        anchor_x: anchor.map(|(x, _)| x),
        anchor_y: anchor.map(|(_, y)| y),
        drift,
        preferred_main_width: preferred_main.map(|(w, _)| w),
        preferred_main_height: preferred_main.map(|(_, h)| h),
        preferred_sidebar,
        preferred_preview,
        focused: window.is_focused().unwrap_or(false),
    })
}

/// Seed the layout controller from a reload handoff so the first layout transaction keeps the exact
/// screen position and pane extents of the retiring Popup Host.
pub fn seed_reload_geometry(
    app: &tauri::AppHandle,
    geom: &super::popup_reload::ReloadWindowGeometry,
) {
    let Some(controller) = app.try_state::<Mutex<Controller>>() else {
        return;
    };
    let mut owner = controller.lock().unwrap();
    seed_geometry(&mut owner.inbox, geom);
}

fn seed_geometry(c: &mut Geometry, geom: &super::popup_reload::ReloadWindowGeometry) {
    if let (Some(ax), Some(ay)) = (geom.anchor_x, geom.anchor_y) {
        if ax.is_finite() && ay.is_finite() {
            c.anchor = Some((ax, ay));
            c.drift = if geom.drift.is_finite() {
                geom.drift
            } else {
                0.0
            };
        }
    }
    if let (Some(w), Some(h)) = (geom.preferred_main_width, geom.preferred_main_height) {
        if w.is_finite()
            && h.is_finite()
            && w >= super::popup_size::MIN_WIDTH
            && h >= super::popup_size::MIN_HEIGHT
        {
            c.preferred_main = Some((w, h));
        }
    }
    if let Some(w) = geom.preferred_sidebar.filter(|v| v.is_finite() && *v > 0.0) {
        c.preferred_sidebar = Some(w.clamp(180.0, 600.0));
    }
    if let Some(w) = geom.preferred_preview.filter(|v| v.is_finite() && *v > 0.0) {
        c.preferred_preview = Some(w.max(320.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Resampled {
        written: Frame,
        resampled: Frame,
        physical: (u32, u32),
    }

    fn apply_and_resample(frame: &Frame, page_scale: f64, native_scale: f64) -> Resampled {
        let (width, height) = super::super::popup_canvas::platform_logical_size(
            (frame.width, frame.height),
            page_scale,
            true,
        )
        .unwrap();
        let written = Frame {
            width,
            height,
            ..*frame
        };
        let physical = (
            (width * native_scale).round() as u32,
            (height * native_scale).round() as u32,
        );
        Resampled {
            written,
            resampled: Frame {
                width: physical.0 as f64 / native_scale / page_scale,
                height: physical.1 as f64 / native_scale / page_scale,
                ..*frame
            },
            physical,
        }
    }

    fn assert_native_containment(frame: Frame, work: Rect) {
        assert!(frame.x >= work.x);
        assert!(frame.y >= work.y);
        assert!(frame.x + frame.width <= work.right() + 0.001);
        assert!(frame.y + frame.height <= work.bottom() + 0.001);
    }

    fn assert_css_extents_resampled(expected: &Frame, actual: Frame, page_scale: f64) {
        assert!((actual.width - expected.width).abs() <= 0.001 / page_scale);
        assert!((actual.height - expected.height).abs() <= 0.001 / page_scale);
    }

    #[test]
    fn window_as_large_as_the_work_area_survives_float_rounding() {
        // For these fractional work areas `(origin + extent) - extent` rounds below `origin`, which
        // made `f64::clamp` panic (and abort the Popup Host) once the window filled the work area.
        let work = Rect {
            x: 0.1,
            y: 24.0,
            width: 4.0,
            height: 488.8,
        };
        assert!(work.right() - work.width < work.x);
        assert!(work.bottom() - work.height < work.y);
        for page_scale in [1.0, 1.25, 1.5] {
            let css = Frame {
                x: work.x - 50.0,
                y: work.y - 50.0,
                width: work.width / page_scale + 100.0,
                height: work.height / page_scale + 100.0,
            };
            let frame = frame_from_css(css, page_scale, Some(work)).unwrap();
            assert_eq!((frame.x, frame.y), (work.x, work.y), "{page_scale}");
            assert!((frame.width * page_scale - work.width).abs() <= 1e-9);
            assert!((frame.height * page_scale - work.height).abs() <= 1e-9);
        }
    }

    fn layout(preview: f64) -> Allocation {
        Allocation {
            revision: 1,
            needs_pin: false,
            canvas: Some(Canvas {
                left: 606.0,
                width: 4000.0,
                height: 620.0,
                frozen: true,
            }),
            sidebar_width: 240.0,
            sidebar_preferred: 240.0,
            main_width: 560.0,
            preview_width: preview,
            main_height: 620.0,
            frame: Frame {
                x: 0.0,
                y: 0.0,
                width: 806.0 + if preview > 0.0 { preview + GAP } else { 0.0 },
                height: 620.0,
            },
            limited: false,
            overlay: false,
            collapsed: false,
        }
    }
    /// A window 806 wide (Sidebar and the default answer) whose preview floats over it as a drawer.
    fn drawer(width: f64) -> Allocation {
        let mut allocation = layout(width);
        allocation.frame.width = 806.0;
        allocation.limited = true;
        allocation.overlay = true;
        allocation.responsive();
        allocation
    }
    #[test]
    fn entering_persistent_mode_expands_a_classic_frame_to_the_workspace() {
        // Linux classic popups measured 554 wide. A persistent layout that keeps that
        // width hides the sidebar; the first workspace frame has to grow to 806.
        let classic = Frame {
            x: 40.0,
            y: 50.0,
            width: 554.0,
            height: 614.0,
        };
        let mut sim = Sim::new();
        sim.run(Request::default());
        let preferred_main = sim.geometry.preferred_main;
        sim.geometry.workspace = true;
        sim.frame = frame_when_entering_persistent(classic, (806.0, 620.0));
        let layout = sim.run(workspace_preview(false));
        let frame = layout.frame;
        assert_eq!(
            (frame.x, frame.y, frame.width, frame.height),
            (40.0, 50.0, 806.0, 620.0)
        );
        assert_eq!((layout.main_width, layout.sidebar_width), (560.0, 240.0));
        assert_eq!(sim.geometry.preferred_main, preferred_main);
    }

    #[test]
    fn workspace_columns_fit_without_changing_the_frame() {
        for w in [320., 390., 616., 617., 718., 719., 934., 935., 1152.] {
            for preview in [true, false] {
                let (main, left, right) = workspace_regions(w, 266., preview, 560.);
                assert_eq!(left > 0., w >= if preview { 935. } else { 617. });
                assert_eq!(main == 1., preview && w < 719.);
                let gaps = if left > 0. { GAP } else { 0. } + if preview { GAP } else { 0. };
                assert_eq!(main + left + right + gaps, w);
            }
        }
    }
    #[test]
    fn outer_resize_keeps_sidebar_and_gives_delta_to_main_without_preview() {
        let previous = layout(0.0);
        assert_eq!(resize_regions(&previous, 966.0), (720.0, 240.0, 0.0));
        assert_eq!(resize_regions(&previous, 666.0), (420.0, 240.0, 0.0));
        assert_eq!(previous.minimum_width(), 666.0);
    }
    #[test]
    fn outer_resize_keeps_main_and_sidebar_when_preview_is_open() {
        let previous = layout(700.0);
        assert_eq!(resize_regions(&previous, 1672.0), (560.0, 240.0, 860.0));
        assert_eq!(resize_regions(&previous, 1132.0), (560.0, 240.0, 320.0));
        assert_eq!(previous.minimum_width(), 1132.0);
    }
    #[test]
    fn responsive_canvas_has_no_unused_right_reserve_and_keeps_main_origin() {
        let mut allocation = layout(700.0);
        allocation.responsive();
        let canvas = allocation.canvas.unwrap();
        assert!(!canvas.frozen);
        assert_eq!(canvas.left, 606.0);
        assert_eq!(canvas.width, 1872.0);
    }
    #[test]
    fn sidebar_drag_redistributes_inside_fixed_window_and_native_viewport() {
        for preview in [0.0, 700.0] {
            let mut previous = layout(preview);
            previous.responsive();
            let initial = previous.clone();
            for width in [340.0, 180.0, 380.0, 260.0, 240.0] {
                let next = sidebar_resize(&previous, previous.frame, width).unwrap();
                assert_eq!(next.sidebar_width, width);
                assert_eq!(next.sidebar_width + next.main_width, 800.0);
                assert_eq!(next.preview_width, preview);
                assert_eq!(
                    serde_json::to_value(next.frame).unwrap(),
                    serde_json::to_value(initial.frame).unwrap()
                );
                let canvas = next.canvas.as_ref().unwrap();
                let original = initial.canvas.as_ref().unwrap();
                assert_eq!(canvas.width, original.width);
                assert_eq!(
                    next.left_span() - canvas.left,
                    initial.left_span() - original.left
                );
                assert_eq!(
                    canvas.left + next.main_width,
                    original.left + initial.main_width
                );
                assert!(!canvas.frozen);
                previous = next;
            }
        }
    }
    #[test]
    fn sidebar_drag_respects_main_floor_and_existing_constrained_layout() {
        let previous = layout(0.0);
        let wide = sidebar_resize(&previous, previous.frame, 900.0).unwrap();
        assert_eq!((wide.sidebar_width, wide.main_width), (380.0, 420.0));
        let narrow = sidebar_resize(&previous, previous.frame, -30.0).unwrap();
        assert_eq!((narrow.sidebar_width, narrow.main_width), (180.0, 620.0));
        let mut constrained = previous;
        constrained.sidebar_width = 150.0;
        constrained.main_width = 300.0;
        constrained.frame.width = 456.0;
        constrained.limited = true;
        let result = sidebar_resize(&constrained, constrained.frame, 500.0).unwrap();
        assert_eq!((result.sidebar_width, result.main_width), (150.0, 300.0));
        assert!(result.limited);
        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(sidebar_resize(&constrained, constrained.frame, invalid).is_err());
        }
        constrained.sidebar_width = 0.0;
        assert!(sidebar_resize(&constrained, constrained.frame, 240.0).is_err());
    }
    #[test]
    fn preview_drag_keeps_window_sidebar_and_native_viewport_unchanged() {
        for sidebar in [0.0, 240.0] {
            let mut previous = layout(700.0);
            previous.sidebar_width = sidebar;
            previous.frame.width = previous.left_span() + 560.0 + GAP + 700.0;
            previous.responsive();
            let initial = previous.clone();
            for extent in [720.0, 840.0, 420.0, 500.0, 560.0] {
                let (next, durable) =
                    preview_resize(&previous, previous.frame, extent, false).unwrap();
                assert!(durable);
                assert_eq!(next.main_width, extent);
                assert_eq!(next.main_width + next.preview_width, 1260.0);
                assert_eq!(next.sidebar_width, initial.sidebar_width);
                assert_eq!(
                    serde_json::to_value(next.frame).unwrap(),
                    serde_json::to_value(initial.frame).unwrap()
                );
                assert_eq!(
                    serde_json::to_value(&next.canvas).unwrap(),
                    serde_json::to_value(&initial.canvas).unwrap()
                );
                previous = next;
            }
        }
    }
    #[test]
    fn preview_drag_clamps_normal_widths_and_keeps_limited_or_special_adjustments_temporary() {
        let previous = layout(700.0);
        for (wanted, expected) in [(-30.0, 420.0), (3000.0, 940.0)] {
            let (next, durable) = preview_resize(&previous, previous.frame, wanted, false).unwrap();
            assert!(durable);
            assert_eq!(next.main_width, expected);
            assert!(next.preview_width >= 320.0);
        }
        let (special, durable) = preview_resize(&previous, previous.frame, -30.0, true).unwrap();
        assert!(!durable);
        assert_eq!(special.main_width, 240.0);
        let mut limited = previous.clone();
        limited.limited = true;
        limited.frame.width = limited.left_span() + 600.0;
        let (next, durable) = preview_resize(&limited, limited.frame, 900.0, false).unwrap();
        assert!(!durable);
        assert_eq!((next.main_width, next.preview_width), (297.0, 297.0));
        limited.frame.width = limited.left_span() + 400.0;
        let (next, durable) = preview_resize(&limited, limited.frame, 900.0, false).unwrap();
        assert!(!durable);
        assert_eq!((next.main_width, next.preview_width), (197.0, 197.0));
        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(preview_resize(&previous, previous.frame, invalid, false).is_err());
        }
        assert!(preview_resize(&layout(0.0), previous.frame, 560.0, false).is_err());
    }
    #[test]
    fn a_drawers_edge_drag_changes_only_its_own_width_and_never_a_preference() {
        let previous = drawer(646.0);
        // The divider sits on the drawer's left edge; `extent` is that edge measured from the answer's.
        for (extent, expected) in [
            (160.0, 400.0),
            (0.0, 560.0),
            (400.0, 320.0),
            (-100.0, 646.0),
        ] {
            let (next, durable) = preview_resize(&previous, previous.frame, extent, false).unwrap();
            assert!(!durable, "{extent}");
            assert!(next.overlay && next.limited, "{extent}");
            assert_eq!(
                (next.sidebar_width, next.main_width, next.preview_width),
                (240.0, 560.0, expected),
                "{extent}"
            );
            assert_eq!(
                serde_json::to_value(next.frame).unwrap(),
                serde_json::to_value(previous.frame).unwrap()
            );
        }
        // Full screen has the same rule: the drawer never takes the scrim's strip.
        let (special, durable) = preview_resize(&previous, previous.frame, -900.0, true).unwrap();
        assert!(!durable);
        assert_eq!(special.preview_width, 646.0);
    }
    #[test]
    fn a_drawer_takes_no_room_from_the_columns_beside_it() {
        let previous = drawer(646.0);
        assert_eq!(previous.minimum_width(), 666.0);
        // An edge drag gives its whole change to the answer; the drawer keeps its width while the
        // window leaves it the scrim's strip.
        assert_eq!(resize_regions(&previous, 1006.0), (760.0, 240.0, 646.0));
        assert_eq!(resize_regions(&previous, 720.0), (474.0, 240.0, 560.0));
        // The Sidebar's divider shares what is left of the window with the answer alone.
        let next = sidebar_resize(&previous, previous.frame, 300.0).unwrap();
        assert_eq!(
            (next.sidebar_width, next.main_width, next.preview_width),
            (300.0, 500.0, 646.0)
        );
        assert!(next.overlay);
    }
    #[test]
    fn a_drawer_is_clipped_to_its_own_columns_for_the_native_preview() {
        let (answer_end, right, height) = layout(700.0).preview_span();
        assert_eq!(
            (answer_end, right, height),
            (606.0 + 560.0, 606.0 + 560.0 + 706.0, 620.0)
        );
        let (left, right, height) = drawer(646.0).preview_span();
        // The drawer's left edge is where the native view may start, and the window's edge ends it.
        assert_eq!(
            (left, right, height),
            (606.0 + 560.0 - 646.0, 606.0 + 560.0, 620.0)
        );
        assert_eq!(layout(0.0).preview_span().0, layout(0.0).preview_span().1);
    }
    #[test]
    fn reduces_preview_then_sidebar_then_main() {
        assert_eq!(allocate(560.0, 240.0, 700.0, 1200.0), (560.0, 240.0, 388.0));
        assert_eq!(allocate(560.0, 240.0, 700.0, 1100.0), (560.0, 208.0, 320.0));
        assert_eq!(allocate(560.0, 240.0, 700.0, 900.0), (388.0, 180.0, 320.0));
        assert_eq!(allocate(560.0, 0.0, 0.0, 900.0), (560.0, 0.0, 0.0));
    }
    #[test]
    fn css_page_scale_keeps_inbox_and_preview_layouts_inside_the_viewport() {
        for page_scale in [1.25, 1.5] {
            let css_width = 1200.0 / page_scale;
            let (main, sidebar, preview) = allocate(560.0, 240.0, 700.0, css_width);
            assert!(main + sidebar + preview + 2.0 * GAP <= css_width + 0.001);
            assert_eq!(sidebar, 180.0);
            assert!(preview >= 320.0);
        }
    }
    #[test]
    fn inbox_narrow_viewport_degrades_inside_without_dropping_sidebar() {
        for page_scale in [1.25, 1.5] {
            let css_width = 900.0 / page_scale;
            let (main, sidebar, preview) = allocate(560.0, 240.0, 700.0, css_width);
            assert!(main > 0.0);
            assert!(sidebar > 0.0);
            assert!(preview > 0.0);
            assert!(main + sidebar + preview + 2.0 * GAP <= css_width + 0.001);
        }
    }
    #[test]
    fn native_work_area_and_screen_origin_stay_logical_while_css_extents_scale() {
        for page_scale in [1.25, 1.5] {
            for native_scale in [1.0, 2.0] {
                let native_origin = (-1280.0, 72.0);
                let native_size = (1800.0, 1350.0);
                let css_frame = Frame {
                    x: native_origin.0,
                    y: native_origin.1,
                    width: native_size.0 / page_scale,
                    height: native_size.1 / page_scale,
                };
                let native_work = Rect {
                    x: native_origin.0,
                    y: native_origin.1,
                    width: 2400.0,
                    height: 1800.0,
                };
                let mut geometry = Geometry::default();
                let allocation = geometry
                    .plan(
                        Native {
                            frame: css_frame,
                            native_scale,
                            page_scale,
                            work: Some(native_work),
                            special: false,
                        },
                        &Request {
                            sidebar: Some(true),
                            preview: Some(true),
                            form: Form::Expanded,
                            ..Request::default()
                        },
                        &Defaults {
                            main: (560.0, 620.0),
                            preview: 700.0,
                            sidebar: 240.0,
                        },
                    )
                    .unwrap()
                    .allocation;
                let native = apply_and_resample(&allocation.frame, page_scale, native_scale);
                assert_eq!(
                    (allocation.frame.x, allocation.frame.y),
                    native_origin,
                    "{page_scale}/{native_scale}"
                );
                assert_native_containment(native.written, native_work);
                assert_css_extents_resampled(&allocation.frame, native.resampled, page_scale);
            }
        }
    }

    #[test]
    fn production_native_work_area_bounds_fractional_css_layouts() {
        for page_scale in [1.25, 1.5] {
            for native_scale in [1.0, 2.0] {
                let native_work = Rect {
                    x: -1280.0,
                    y: 72.0,
                    width: 1800.0,
                    height: 1800.0,
                };
                let mut geometry = Geometry::default();
                let allocation = geometry
                    .plan(
                        Native {
                            frame: Frame {
                                x: -600.0,
                                y: 100.0,
                                width: 1000.0 / page_scale,
                                height: 750.0 / page_scale,
                            },
                            native_scale,
                            page_scale,
                            work: Some(native_work),
                            special: false,
                        },
                        &Request {
                            sidebar: Some(true),
                            preview: Some(true),
                            form: Form::Expanded,
                            ..Request::default()
                        },
                        &Defaults {
                            main: (560.0, 620.0),
                            preview: 700.0,
                            sidebar: 240.0,
                        },
                    )
                    .unwrap()
                    .allocation;
                let native = apply_and_resample(&allocation.frame, page_scale, native_scale);
                assert_native_containment(native.written, native_work);
                assert_css_extents_resampled(&allocation.frame, native.resampled, page_scale);
                assert_eq!(
                    allocation.sidebar_width
                        + allocation.main_width
                        + allocation.preview_width
                        + 2.0 * GAP,
                    native_work.width / page_scale,
                    "{page_scale}/{native_scale}"
                );
            }
        }
    }

    #[test]
    fn collapsed_window_converts_css_extent_and_keeps_native_work_bounds() {
        for page_scale in [1.25, 1.5] {
            for native_scale in [1.0, 2.0] {
                let work = Rect {
                    x: 100.0,
                    y: 50.0,
                    width: 1200.0,
                    height: 900.0,
                };
                let mut geometry = Geometry::default();
                let allocation = geometry
                    .plan(
                        Native {
                            frame: Frame {
                                x: 100.0,
                                y: 70.0,
                                width: 1200.0 / page_scale,
                                height: 900.0 / page_scale,
                            },
                            native_scale,
                            page_scale,
                            work: Some(work),
                            special: false,
                        },
                        &Request {
                            form: Form::Collapsed(Mini {
                                width: 260.0,
                                height: 180.0,
                            }),
                            ..Request::default()
                        },
                        &Defaults {
                            main: (560.0, 620.0),
                            preview: 700.0,
                            sidebar: 240.0,
                        },
                    )
                    .unwrap()
                    .allocation;
                assert_eq!(
                    (allocation.frame.width, allocation.frame.height),
                    (260.0, 180.0),
                    "{page_scale}/{native_scale}"
                );
                let native = apply_and_resample(&allocation.frame, page_scale, native_scale);
                assert_native_containment(native.written, work);
                assert_css_extents_resampled(&allocation.frame, native.resampled, page_scale);
                let mut memory = super::super::popup_size::SizeMemory::default();
                memory.restoring((560.0, 620.0));
                assert_eq!(
                    memory.observe(native.physical, native_scale * page_scale, true,),
                    None,
                    "collapsed dimensions must not replace preferences"
                );
            }
        }
    }

    // ---- The small window (docs/specs/popup-inbox-collapse.md) --------------------------------

    const MINI: Mini = Mini {
        width: 260.0,
        height: 180.0,
    };
    /// Width of the Sidebar column plus its gap in the default layout.
    const LEFT: f64 = 246.0;
    const HOME_X: f64 = 600.0;

    /// A window and the geometry owner, with the native steps of a transaction simulated: the
    /// window takes the planned frame, then the page's final layout is published.
    struct Sim {
        geometry: Geometry,
        frame: Frame,
        work: Rect,
        special: bool,
        native_scale: f64,
        page_scale: f64,
    }

    impl Sim {
        fn new() -> Self {
            Self::with_scale(1.0, 1.0)
        }

        fn with_scale(native_scale: f64, page_scale: f64) -> Self {
            Sim {
                geometry: Geometry::default(),
                frame: Frame {
                    x: HOME_X,
                    y: 120.0,
                    width: 560.0,
                    height: 620.0,
                },
                work: Rect {
                    x: 0.0,
                    y: 25.0,
                    width: 1728.0,
                    height: 1000.0,
                },
                special: false,
                native_scale,
                page_scale,
            }
        }

        fn native(&self) -> Native {
            Native {
                frame: self.frame,
                native_scale: self.native_scale,
                page_scale: self.page_scale,
                work: Some(self.work),
                special: self.special,
            }
        }

        fn defaults() -> Defaults {
            Defaults {
                main: (560.0, 620.0),
                preview: 700.0,
                sidebar: 240.0,
            }
        }

        fn try_prepare(&mut self, request: Request) -> Result<Planned, PlanError> {
            self.geometry
                .plan(self.native(), &request, &Self::defaults())
        }

        /// Prepare, move the window, finish: what `prepare`, `commit_frame` and `finish` do.
        fn run(&mut self, request: Request) -> Allocation {
            let Planned { mut allocation, .. } = self.try_prepare(request).unwrap();
            self.frame = allocation.frame;
            self.geometry.committed(&allocation);
            if !allocation.collapsed {
                allocation.responsive();
            }
            let revision = allocation.revision;
            self.geometry.finished(revision, &allocation);
            allocation
        }

        /// Run one transaction through the native physical-pixel round trip so the next round
        /// starts from the extents the OS would report.
        fn run_resampled(&mut self, request: Request) -> Allocation {
            let Planned { mut allocation, .. } = self.try_prepare(request).unwrap();
            allocation.frame =
                apply_and_resample(&allocation.frame, self.page_scale, self.native_scale).resampled;
            self.frame = allocation.frame;
            self.geometry.committed(&allocation);
            if !allocation.collapsed {
                allocation.responsive();
            }
            let revision = allocation.revision;
            self.geometry.finished(revision, &allocation);
            allocation
        }

        fn user_move(&mut self, dx: f64) -> bool {
            self.frame.x += dx;
            self.geometry
                .moved_to(self.frame, Some(self.work), self.special)
        }

        /// The user drags the window's outer edge by `dw`: what the resize event handler settles.
        fn user_resize(&mut self, dw: f64) -> Allocation {
            self.frame.width += dw;
            let previous = self.geometry.published.clone().unwrap();
            self.geometry
                .resized_to(&previous, self.native(), false)
                .unwrap()
                .layout
        }

        /// `popup_inbox_idle`: the window goes home, then the next round starts from nothing.
        fn end_round(&mut self) {
            self.run(Request {
                sidebar: Some(false),
                preview: Some(false),
                form: Form::Expanded,
                home: true,
                ..Request::default()
            });
            let canvas_right = self.geometry.canvas_right;
            self.geometry = Geometry {
                canvas_right,
                ..Geometry::default()
            };
        }
    }

    fn workspace_preview(open: bool) -> Request {
        Request {
            sidebar: Some(true),
            preview: Some(open),
            ..Request::default()
        }
    }

    #[test]
    fn needs_pin_is_only_sent_when_the_page_must_pin() {
        let mut allocation = layout(0.0);
        let json = serde_json::to_value(&allocation).unwrap();
        assert!(json.get("needsPin").is_none());
        allocation.needs_pin = true;
        assert_eq!(serde_json::to_value(&allocation).unwrap()["needsPin"], true);
    }

    #[test]
    fn reuse_requires_the_same_window_mode_scales_and_responsive_layout() {
        let mut next = layout(700.0);
        next.responsive();
        let native = Native {
            frame: next.frame,
            ..Sim::with_scale(2.0, 1.0).native()
        };
        let previous = Geometry {
            published: Some(next.clone()),
            native_scale: Some(native.native_scale),
            page_scale: Some(native.page_scale),
            ..Geometry::default()
        };
        let planned = Geometry {
            transition: Some(Transition::Plain),
            ..previous.clone()
        };
        let eligible = |plan: &Geometry, allocation: &Allocation, live| {
            previous.can_reuse_responsive_canvas(plan, allocation, live, false, true)
        };
        assert!(eligible(&planned, &next, native));
        assert!(!previous.can_reuse_responsive_canvas(&planned, &next, native, false, false));
        assert!(!previous.can_reuse_responsive_canvas(&planned, &next, native, true, true));
        let mut switched = planned.clone();
        switched.workspace = true;
        assert!(!eligible(&switched, &next, native));
        for changed in [
            Native {
                special: true,
                ..native
            },
            Native {
                native_scale: 1.0,
                ..native
            },
            Native {
                page_scale: 1.25,
                ..native
            },
        ] {
            assert!(!eligible(&planned, &next, changed));
        }

        // Change one property at a time while keeping the same outer frame.
        let changes: &[fn(&mut Allocation)] = &[
            |a| a.sidebar_width += 1.0,
            |a| a.main_width -= 1.0,
            |a| a.main_height += 1.0,
            |a| a.preview_width += 1.0,
            |a| a.overlay = true,
            |a| a.limited = true,
            |a| a.collapsed = true,
            |a| a.canvas.as_mut().unwrap().left += 1.0,
            |a| a.canvas.as_mut().unwrap().width += 1.0,
            |a| a.canvas.as_mut().unwrap().height += 1.0,
            |a| a.canvas.as_mut().unwrap().frozen = true,
            |a| a.canvas = None,
        ];
        for change in changes {
            let mut changed = next.clone();
            change(&mut changed);
            assert!(!eligible(&planned, &changed, native), "{changed:?}");
            let old = Geometry {
                published: Some(changed.clone()),
                ..previous.clone()
            };
            assert!(
                !old.can_reuse_responsive_canvas(&planned, &next, native, false, true),
                "{changed:?}"
            );
        }
    }

    #[test]
    fn reuse_commit_accepts_moves_and_pixel_rounding_but_rejects_resizes() {
        let mut live = Sim::with_scale(2.0, 1.0).native();
        let source = live.frame;
        live.frame.x += 70.0;
        live.frame.y -= 25.0;
        live.frame.width += 0.5;
        assert!(live.matches_size(source));
        live.frame.width += 0.01;
        assert!(!live.matches_size(source));
        live.frame.width = source.width;
        live.frame.height -= 1.0;
        assert!(!live.matches_size(source));
    }

    #[cfg(target_os = "macos")]
    mod reuse {
        use super::*;

        fn can_reuse(sim: &Sim, request: Request) -> bool {
            let mut trial = sim.geometry.clone();
            let mut responsive = trial
                .plan(sim.native(), &request, &Sim::defaults())
                .unwrap()
                .allocation;
            responsive.responsive();
            sim.geometry
                .can_reuse_responsive_canvas(&trial, &responsive, sim.native(), false, true)
        }

        #[test]
        fn unchanged_arrivals_and_switches_reuse_expanded_canvases() {
            let mut classic = Sim::new();
            let sidebar = ask(true, Form::Expanded);
            assert!(!can_reuse(&classic, sidebar));
            first_window(&mut classic);
            assert!(!can_reuse(&classic, sidebar));
            classic.run(sidebar);
            assert!(can_reuse(&classic, sidebar));
            let preview = Request {
                preview: Some(true),
                ..sidebar
            };
            classic.run(preview);
            assert!(can_reuse(&classic, preview));

            for (x, overlay) in [(216.0, false), (700.0, true)] {
                let (mut workspace, _) = window_at(x);
                assert!(can_reuse(&workspace, sidebar));
                assert!(can_reuse(&workspace, workspace_switch_preview(false)));
                assert!(!can_reuse(&workspace, preview));
                let open = workspace.run(preview);
                assert_eq!(open.overlay, overlay);
                assert!(can_reuse(&workspace, preview));
                assert_eq!(
                    can_reuse(&workspace, workspace_switch_preview(true)),
                    !overlay
                );
                assert!(!can_reuse(&workspace, sidebar));
            }
        }

        #[test]
        fn reuse_follows_a_move_but_rejects_a_resize_or_work_area_clamp() {
            let mut sim = Sim::new();
            let request = ask(true, Form::Expanded);
            let published = sim.run(request);
            sim.frame.y += 40.0;
            assert!(!sim.user_move(60.0));
            assert_ne!(
                sim.frame.x,
                sim.geometry.published.as_ref().unwrap().frame.x
            );
            assert_ne!(
                sim.frame.y,
                sim.geometry.published.as_ref().unwrap().frame.y
            );
            assert!(can_reuse(&sim, request));
            sim.frame.width += 5.0;
            assert!(!can_reuse(&sim, request));
            sim.frame.width = published.frame.width;
            sim.work.width = sim.frame.x + sim.frame.width - 30.0;
            assert!(!can_reuse(&sim, request));
            sim.work.width = sim.frame.width - 50.0;
            assert!(!can_reuse(&sim, request));
        }

        #[test]
        fn a_changed_preview_split_or_window_form_needs_a_pin() {
            let mut sim = Sim::new();
            let preview = workspace_preview(true);
            sim.run(preview);
            assert!(!can_reuse(
                &sim,
                Request {
                    main_extent: Some(500.0),
                    ..preview
                }
            ));
            let collapse = ask(true, Form::Collapsed(MINI));
            assert!(!can_reuse(&sim, collapse));
            sim.run(collapse);
            assert!(!can_reuse(
                &sim,
                ask(
                    true,
                    Form::Collapsed(Mini {
                        height: 240.0,
                        ..MINI
                    })
                )
            ));
            assert!(!can_reuse(&sim, ask(true, Form::Expanded)));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn workspace_preview_preserves_the_rendered_answer_after_a_fractional_split() {
        let mut sim = Sim::new();
        sim.geometry.workspace = true;
        sim.geometry.preferred_sidebar = Some(265.421875);
        sim.frame.width = 1016.;
        sim.work.width = 2560.;
        let rendered = |layout: Allocation| {
            let canvas = layout.canvas.as_ref().unwrap();
            let viewport = layout.frame.width + canvas.left - layout.left_span();
            viewport.round() - canvas.left
        };
        let base = sim.run(workspace_preview(false));
        assert_eq!(base.sidebar_width, 265.421875);
        let open = sim.run(workspace_preview(true));
        let close = sim.run(workspace_preview(false));
        assert_eq!(rendered(base), open.main_width);
        assert_eq!(rendered(close), open.main_width);
    }

    #[test]
    fn workspace_preview_expands_only_once_and_restores_its_width() {
        let mut sim = Sim::new();
        sim.geometry.workspace = true;
        sim.frame.width = 808.;
        sim.frame.x = 100.;
        let base = sim.run(workspace_preview(false));
        let open = sim.run(workspace_preview(true));
        assert_eq!((open.frame.width, open.frame.x), (1514., 100.));
        assert_eq!(
            (open.main_width, open.sidebar_width),
            (base.main_width, base.sidebar_width)
        );
        assert_eq!(sim.run(workspace_preview(true)).frame.width, 1514.);
        let close = sim.run(workspace_preview(false));
        assert_eq!(
            (close.frame.x, close.frame.width, close.main_width),
            (100., 808., base.main_width)
        );
    }

    #[test]
    fn workspace_preview_honours_moves_and_floats_when_the_screen_has_no_room() {
        let mut sim = Sim::with_scale(2., 1.25);
        sim.geometry.workspace = true;
        sim.frame.width = 840.;
        sim.work.width = 1320. * 1.25;
        // The window ends at the work area's right edge: there is no room to widen it, so the
        // preview floats over it and leaves the Sidebar and the answer as they were.
        let opened = sim.run(workspace_preview(true));
        assert_eq!((opened.frame.x, opened.frame.width), (600., 840.));
        assert_eq!(
            (
                opened.sidebar_width,
                opened.main_width,
                opened.preview_width
            ),
            (240., 594., 680.)
        );
        assert!(opened.limited && opened.overlay);
        sim.work.width = 2000.;
        sim.user_move(75.);
        let closed = sim.run(workspace_preview(false));
        assert_eq!((closed.frame.x, closed.frame.width), (675., 840.));
        // The window is as narrow as the work area (the user dragged it that narrow): a preview
        // has no room beside the answer and takes its place.
        sim.work.width = 390. * 1.25;
        sim.frame.width = 390.;
        let tiny = sim.run(workspace_preview(true));
        assert_eq!((tiny.sidebar_width, tiny.main_width), (0., 1.));
        assert_eq!(sim.run(workspace_preview(false)).frame.width, 390.);
        assert_eq!(sim.geometry.preferred_preview, Some(700.));
    }

    /// A persistent window 806 wide (Sidebar and the default answer) at `x`, preview closed. The
    /// work area is 1728 wide, so the preview's 706 fit to the right of it up to `x` = 216, all but
    /// the 233 that may hang off the screen up to `x` = 449, and the 356 that a window held to the
    /// screen's edge needs up to `x` = 566.
    fn window_at(x: f64) -> (Sim, Allocation) {
        let mut sim = Sim::new();
        sim.geometry.workspace = true;
        sim.frame.width = 806.;
        sim.frame.x = x;
        let base = sim.run(workspace_preview(false));
        assert_eq!((base.main_width, base.sidebar_width), (560., 240.));
        (sim, base)
    }

    /// How an opening preview is held, in the order the rule tries them (D149).
    #[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
    enum How {
        Full,
        Hanging,
        Edge,
        Floating,
    }

    /// How `open`, the layout of a window whose left edge is at `x` (native units) on a work area
    /// `work` wide, holds a preview whose own width is `own`. `zoom` is the page scale.
    fn how(open: &Allocation, x: f64, work: f64, own: f64, zoom: f64) -> How {
        // A window too narrow for a drawer is covered instead, which is also not widening it.
        if open.limited {
            How::Floating
        } else if x + open.frame.width * zoom > work + 1e-6 {
            How::Hanging
        } else if open.preview_width < own - 1e-6 {
            How::Edge
        } else {
            How::Full
        }
    }

    #[test]
    fn opening_the_preview_never_moves_the_window() {
        // (x, the window's width once open, how far it then hangs off the right edge, the
        // preview's width)
        for (x, width, hang, preview) in [
            // The whole preview fits.
            (0., 1512., 0., 700.),
            (216., 1512., 0., 700.),
            // Up to a third of it hangs off the screen.
            (217., 1512., 1., 700.),
            (400., 1512., 184., 700.),
            (449., 1512., 233., 700.),
            // Too much would hang: the window grows only to the screen's edge, and the preview is
            // what is left of it, whole.
            (450., 1278., 0., 466.),
            (500., 1228., 0., 416.),
            (566., 1162., 0., 350.),
            // Not even half of it fits: the preview floats over the window.
            (567., 806., 0., 646.),
            (800., 806., 0., 646.),
            (922., 806., 0., 646.),
        ] {
            let (mut sim, _) = window_at(x);
            let open = sim.run(workspace_preview(true));
            let floats = width == 806.;
            assert_eq!(open.frame.x, x, "x = {x}");
            assert_eq!(open.frame.width, width, "x = {x}");
            assert_eq!(
                (open.frame.x + open.frame.width - 1728.).max(0.),
                hang,
                "x = {x}"
            );
            assert_eq!(open.limited, floats, "x = {x}");
            assert_eq!(open.overlay, floats, "x = {x}");
            assert_eq!(
                open.preview_layout().side,
                if floats { Side::Overlay } else { Side::Right },
                "x = {x}"
            );
            // However it is held, the answer and the Sidebar keep the columns they had; the
            // preview is a column of its own, or a drawer that leaves 160 of the window to its
            // scrim.
            assert_eq!(
                (open.main_width, open.sidebar_width, open.preview_width),
                (560., 240., preview),
                "x = {x}"
            );
            // What the user prefers is not changed by a layout that could not give it.
            assert_eq!(sim.geometry.preferred_preview, Some(700.), "x = {x}");
        }
    }
    #[test]
    fn a_preview_is_held_by_how_much_of_it_the_screen_would_show() {
        // The window is 806 wide, so with the work area at `work` it can widen by `work - 806` at
        // most, which is where the preview's own width comes from: the width asked for unless the
        // work area leaves less. The room to the right of the window is `work - 806 - x`; the
        // preview needs all of its own width to be full, all but a third of it (at most 240) to
        // hang, and half of it (at least 320, at most the 646 of a drawer) to reach the edge.
        // (the work area's width, the width asked for, the last x that is full, hanging, at the edge)
        for (work, preferred, last) in [
            // The default width: 700 own, 233.33 may hang, 350 are needed.
            (3008., 700., [1496., 1729., 1846.]),
            // At 960 the cap of 240 already binds (a third would be 320), and half is 480.
            (3008., 960., [1236., 1476., 1716.]),
            // A wide preview: the cap of 240 binds before a third (467) does.
            (3008., 1400., [796., 1036., 1550.]),
            // So wide that half of it (1098) is more than the drawer's 646.
            (3008., 3000., [0., 240., 1550.]),
            // The preview is judged by the 916 that this work area leaves it, not by the 1400
            // asked for.
            (1728., 1400., [0., 240., 458.]),
            // A work area that leaves 628: half of it is under 320, so 320 is what the edge needs.
            (1440., 2400., [0., 209., 308.]),
            (1440., 700., [0., 209., 308.]),
        ] {
            let own = (preferred + 6f64).min(work - 806.) - 6.;
            let [full, hanging, edge] = last;
            for (x, expected) in [
                (full, How::Full),
                (full + 1., How::Hanging),
                (hanging, How::Hanging),
                (hanging + 1., How::Edge),
                (edge, How::Edge),
                (edge + 1., How::Floating),
                (work - 806., How::Floating),
            ] {
                let name = format!("{work} wide, preview {preferred}, window at {x}");
                let (mut sim, _) = window_at(x);
                sim.work.width = work;
                sim.geometry.preferred_preview = Some(preferred);
                let open = sim.run(workspace_preview(true));
                assert_eq!(open.frame.x, x, "{name}");
                assert_eq!(how(&open, x, work, own, 1.), expected, "{name}");
                assert_eq!(open.limited, expected == How::Floating, "{name}");
                match expected {
                    How::Floating => {
                        // The window stays as it is, and the preview is a drawer as wide as the
                        // window leaves it room for, with 160 left of it to click on.
                        assert_eq!(open.frame.width, 806., "{name}");
                        assert_eq!(open.preview_width, preferred.min(806. - 160.), "{name}");
                    }
                    How::Edge => {
                        // The window ends on the edge and the preview has all that is left.
                        assert_eq!(x + open.frame.width, work, "{name}");
                        assert_eq!(open.preview_width, work - x - 806. - 6., "{name}");
                    }
                    How::Hanging | How::Full => {
                        assert_eq!(open.frame.width, 806. + own + 6., "{name}");
                        assert_eq!(open.preview_width, own, "{name}");
                    }
                }
                // The answer and the Sidebar do not depend on which of them it is.
                assert_eq!(
                    (open.main_width, open.sidebar_width),
                    (560., 240.),
                    "{name}"
                );
                // The width the user asked for is not changed by a layout that could not give it.
                assert_eq!(sim.geometry.preferred_preview, Some(preferred), "{name}");
            }
        }
    }
    #[test]
    fn a_zoomed_page_judges_a_preview_in_its_own_pixels() {
        // The window's width and the preview's are CSS pixels, which a zoom makes larger on the
        // screen; the work area and the window's left edge are native. A window 806 wide is
        // 1007.5 native at 1.25 and 1209 at 1.5, and the work area is 3008 native wide. The room
        // to its right is `(3008 - x) / zoom - 806` in CSS pixels, so a preview of 700 is full up
        // to x = 1118 at 1.25 and 740 at 1.5, hangs (233.33 at most) up to x = 1409 and 1090,
        // and reaches the edge (350 needed) up to x = 1555 and 1265.
        // (the page zoom, the width asked for, the window's left edge, how it is held)
        for (zoom, preferred, x, expected) in [
            (1.25, 700., 1100., How::Full),
            (1.25, 700., 1130., How::Hanging),
            (1.25, 700., 1400., How::Hanging),
            (1.25, 700., 1420., How::Edge),
            (1.25, 700., 1550., How::Edge),
            (1.25, 700., 1560., How::Floating),
            (1.5, 700., 700., How::Full),
            (1.5, 700., 760., How::Hanging),
            (1.5, 700., 1080., How::Hanging),
            (1.5, 700., 1100., How::Edge),
            (1.5, 700., 1260., How::Edge),
            (1.5, 700., 1280., How::Floating),
            // 1400 hangs 240 at most (a third would be 467), and 646 is the most the edge needs.
            (1.25, 1400., 200., How::Full),
            (1.25, 1400., 260., How::Hanging),
            (1.25, 1400., 520., How::Hanging),
            (1.25, 1400., 560., How::Edge),
            (1.25, 1400., 1180., How::Edge),
            (1.25, 1400., 1200., How::Floating),
            // At 1.5 the work area leaves 1199.33 of CSS pixels: the preview is that wide, not 1400.
            (1.5, 1400., 100., How::Hanging),
            (1.5, 1400., 340., How::Hanging),
            (1.5, 1400., 380., How::Edge),
            (1.5, 1400., 880., How::Edge),
            (1.5, 1400., 910., How::Floating),
        ] {
            let name = format!("zoom {zoom}, preview {preferred}, window at {x}");
            let mut sim = Sim::with_scale(1., zoom);
            sim.geometry.workspace = true;
            sim.work.width = 3008.;
            sim.frame.width = 806.;
            sim.frame.x = x;
            let base = sim.run(workspace_preview(false));
            assert_eq!(
                (base.main_width, base.sidebar_width),
                (560., 240.),
                "{name}"
            );
            sim.geometry.preferred_preview = Some(preferred);
            let open = sim.run(workspace_preview(true));
            let own = (preferred + 6.).min(3008. / zoom - 806.) - 6.;
            assert_eq!(open.frame.x, x, "{name}");
            assert_eq!(how(&open, x, 3008., own, zoom), expected, "{name}");
            // What hangs off the work area is measured on the screen and in the preview's pixels.
            let hang = ((x + open.frame.width * zoom - 3008.) / zoom).max(0.);
            match expected {
                How::Floating => assert_eq!(open.frame.width, 806., "{name}"),
                How::Edge => {
                    assert!((x + open.frame.width * zoom - 3008.).abs() < 1e-9, "{name}");
                    assert!(hang < 1e-9, "{name}");
                }
                How::Hanging => {
                    assert!(
                        (open.frame.width - (806. + own + 6.)).abs() < 1e-9,
                        "{name}"
                    );
                    assert!(hang <= (own / 3.).min(240.) + 1e-9, "{name}: {hang}");
                    assert!(open.preview_width - hang >= 320., "{name}");
                }
                How::Full => {
                    assert!(
                        (open.frame.width - (806. + own + 6.)).abs() < 1e-9,
                        "{name}"
                    );
                    assert!(hang < 1e-9, "{name}");
                }
            }
        }
    }
    #[test]
    fn a_window_widened_for_a_wide_preview_comes_back_to_where_the_most_that_may_hang_does() {
        let (mut sim, _) = window_at(900.);
        sim.work.width = 3008.;
        sim.geometry.preferred_preview = Some(1400.);
        let open = sim.run(workspace_preview(true));
        // The window widens by 1406 and hangs 104 off the work area's edge, which leaves 1296 of the
        // preview on screen. A preview that wide may hang by 240 at most (a third of it would be
        // 467), so its left edge may go as far as 3008 + 240 - 2212 = 1036.
        assert_eq!((open.frame.x, open.frame.width), (900., 2212.));
        assert!(!open.overlay);
        // Dragged out within the allowance, it stays; dragged further, the next layout of this
        // opening pulls it back to where the most that may hang does.
        sim.user_move(100.);
        assert_eq!(sim.run(workspace_preview(true)).frame.x, 1000.);
        sim.user_move(300.);
        let pulled = sim.run(workspace_preview(true));
        assert!((pulled.frame.x - 1036.).abs() < 1e-9);
        // Closing gives the width back, and the window stays where it was left.
        let closed = sim.run(workspace_preview(false));
        assert_eq!(closed.frame.width, 806.);
        assert_eq!(closed.frame.x, pulled.frame.x);
    }
    #[test]
    fn a_preview_never_changes_the_top_edge_or_the_height_of_the_window() {
        // The work area spans 25..1025 vertically. Each window is one the user put there: hanging
        // below the screen, above the work area, or taller than it.
        for (name, y, height) in [
            ("hangs below the screen", 600., 620.),
            ("starts above the work area", -40., 620.),
            ("is taller than the work area", 25., 1400.),
            ("is taller and lower", 300., 1400.),
            ("fills the work area", 25., 1000.),
        ] {
            // x = 100 gives the preview room to widen the window; x = 700 makes it float.
            for x in [100., 700.] {
                let (mut sim, _) = window_at(x);
                sim.frame.y = y;
                sim.frame.height = height;
                for open in [true, true, false, true, false, false] {
                    let layout = sim.run(workspace_preview(open));
                    let name = format!("window {name}, x = {x}, open = {open}");
                    assert_eq!((layout.frame.y, layout.frame.height), (y, height), "{name}");
                    assert_eq!(layout.main_height, height, "{name}");
                    assert_eq!(layout.frame.x, x, "{name}");
                    assert_eq!(layout.preview_layout().main_height, height, "{name}");
                }
            }
        }
    }

    #[test]
    fn a_window_partly_outside_the_work_area_stays_where_it_is_for_the_preview() {
        // The work area is 0..1728 wide: -300 hangs off its left edge; 1200 and 1500 hang off its
        // right edge, which leaves the preview no room to widen the window.
        for (x, widened) in [(-300., true), (1200., false), (1500., false)] {
            let (mut sim, base) = window_at(x);
            assert_eq!(sim.frame.x, x);
            for open in [true, false, true, false] {
                let layout = sim.run(workspace_preview(open));
                assert_eq!(layout.frame.x, x, "x = {x}, open = {open}");
                let width = if open && widened { 1512. } else { 806. };
                assert_eq!(layout.frame.width, width, "x = {x}, open = {open}");
                if open {
                    assert_eq!(layout.overlay, !widened, "x = {x}");
                    // The columns are what the window has everywhere else on the screen.
                    assert_eq!(
                        (layout.main_width, layout.sidebar_width),
                        (base.main_width, base.sidebar_width),
                        "x = {x}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_window_across_two_displays_is_not_fitted_to_whichever_one_counts_now() {
        // A second display to the right and higher up: the window's width decides which of the
        // two it is on, so one transaction can see one work area and the next the other.
        let (mut sim, _) = window_at(100.);
        let first = sim.work;
        let second = Rect {
            x: first.right(),
            y: -391.,
            width: 2560.,
            height: 1440.,
        };
        sim.frame.y = 40.;
        sim.frame.height = 1399.;
        for work in [first, second, first, second] {
            sim.work = work;
            for open in [true, false] {
                let layout = sim.run(workspace_preview(open));
                assert_eq!(
                    (layout.frame.x, layout.frame.y, layout.frame.height),
                    (100., 40., 1399.),
                    "open = {open}, work = {work:?}"
                );
            }
        }
    }

    #[test]
    fn a_new_window_larger_than_the_work_area_is_fitted_once_and_then_left_alone() {
        let mut sim = Sim::new();
        sim.geometry.workspace = true;
        // A remembered size taller than the work area (the display it was made on was larger).
        sim.frame = Frame {
            x: 100.,
            y: 300.,
            width: 806.,
            height: 1400.,
        };
        let first = sim.run(workspace_preview(false));
        assert_eq!(
            (first.frame.x, first.frame.y, first.frame.height),
            (100., sim.work.y, sim.work.height)
        );
        // The user moves it afterwards; no later layout pulls it back.
        sim.frame.y = 400.;
        for open in [true, false, true, false] {
            let layout = sim.run(workspace_preview(open));
            assert_eq!(
                (layout.frame.y, layout.frame.height),
                (400., sim.work.height),
                "open = {open}"
            );
        }
    }

    #[test]
    fn the_first_layout_keeps_the_frame_of_a_window_that_fits_the_work_area() {
        // What a lossless reload hands over: a window the user left partly below the screen.
        let mut sim = Sim::new();
        sim.geometry.workspace = true;
        sim.frame = Frame {
            x: 100.,
            y: 700.,
            width: 806.,
            height: 620.,
        };
        let first = sim.run(workspace_preview(false));
        assert_eq!(
            (
                first.frame.x,
                first.frame.y,
                first.frame.width,
                first.frame.height
            ),
            (100., 700., 806., 620.)
        );
    }

    #[test]
    fn a_preview_that_does_not_widen_the_window_floats_over_it() {
        let (mut sim, _) = window_at(700.);
        let open = sim.run(workspace_preview(true));
        assert!(open.limited && open.overlay);
        assert_eq!((open.frame.x, open.frame.width), (700., 806.));
        // Nothing is squeezed: the drawer is as wide as the window lets it be, leaving 160.
        assert_eq!(
            (open.sidebar_width, open.main_width, open.preview_width),
            (240., 560., 646.)
        );
        assert_eq!(open.preview_layout().side, Side::Overlay);
        let close = sim.run(workspace_preview(false));
        assert!(!close.overlay && !close.limited);
        assert_eq!(close.preview_layout().side, Side::Closed);
    }

    #[test]
    fn the_sidebar_and_the_answer_stay_where_they_are_under_a_floating_preview() {
        // Base 1100 at x = 600 and base 1200 at x = 500 both end 28 short of the right edge.
        for (width, x, answer) in [(1100., 600., 854.), (1200., 500., 954.), (719., 900., 473.)] {
            let mut sim = Sim::new();
            sim.geometry.workspace = true;
            sim.frame.width = width;
            sim.frame.x = x;
            let base = sim.run(workspace_preview(false));
            assert_eq!((base.sidebar_width, base.main_width), (240., answer));
            let open = sim.run(workspace_preview(true));
            assert_eq!(open.frame.width, width);
            assert_eq!(
                (open.sidebar_width, open.main_width, open.preview_width),
                (240., answer, 700f64.min(width - 160.)),
                "{width}"
            );
            let close = sim.run(workspace_preview(false));
            assert_eq!((close.sidebar_width, close.main_width), (240., answer));
        }
    }

    #[test]
    fn a_window_widened_only_to_the_work_area_keeps_the_answer_and_gives_the_gain_to_the_preview() {
        let (mut sim, _) = window_at(100.);
        sim.work.width = 1280.;
        let open = sim.run(workspace_preview(true));
        // 706 would not fit: the window becomes as wide as the work area, 474 wider.
        assert_eq!((open.frame.x, open.frame.width), (100., 1280.));
        assert!(!open.limited && !open.overlay);
        assert_eq!(
            (open.sidebar_width, open.main_width, open.preview_width),
            (240., 560., 468.)
        );
        // What the user prefers is not touched by a layout that could not give it.
        assert_eq!(sim.geometry.preferred_preview, Some(700.));
        assert_eq!(sim.geometry.preferred_main.map(|main| main.0), Some(560.));
    }

    #[test]
    fn closing_the_preview_restores_the_width_and_leaves_the_window_where_the_user_put_it() {
        for x in [100., 400., 700.] {
            let (mut sim, base) = window_at(x);
            sim.run(workspace_preview(true));
            sim.user_move(-30.);
            let closed = sim.run(workspace_preview(false));
            assert_eq!(
                (closed.frame.x, closed.frame.width),
                (x - 30., 806.),
                "x = {x}"
            );
            assert_eq!(
                (closed.main_width, closed.sidebar_width),
                (base.main_width, base.sidebar_width),
                "x = {x}"
            );
        }
    }

    #[test]
    fn the_attachment_area_is_unchanged_after_the_user_drags_the_open_window_out_and_reopens() {
        let (mut sim, _) = window_at(300.);
        let open = sim.run(workspace_preview(true));
        assert_eq!(open.frame.width, 1512.);
        sim.user_move(100.);
        // The new position is within the allowance: a later transaction leaves it alone.
        assert_eq!(sim.run(workspace_preview(true)).frame.x, 400.);
        sim.run(workspace_preview(false));
        let reopened = sim.run(workspace_preview(true));
        assert_eq!(
            (
                reopened.frame.x,
                reopened.frame.width,
                reopened.main_width,
                reopened.preview_width
            ),
            (400., 1512., open.main_width, open.preview_width)
        );
    }
    #[test]
    fn dragging_the_open_window_out_further_than_the_preview_allows_pulls_it_back_to_the_limit() {
        let (mut sim, _) = window_at(400.);
        sim.run(workspace_preview(true));
        // A third of the 700 (233.33) may hang off the edge, which is less than the cap of 240: the
        // window's left edge may go as far as 1728 + 233.33 - 1512 = 449.33.
        sim.user_move(300.);
        let pulled = sim.run(workspace_preview(true));
        assert!((pulled.frame.x - (1728. + 700. / 3. - 1512.)).abs() < 1e-9);
    }
    #[test]
    fn where_the_preview_sits_is_decided_when_it_opens_not_by_moving_the_window() {
        let (mut sim, _) = window_at(700.);
        sim.run(workspace_preview(true));
        // Plenty of room now, but the open preview keeps sharing the window until it is reopened.
        sim.user_move(-600.);
        let again = sim.run(workspace_preview(true));
        assert_eq!((again.frame.x, again.frame.width), (100., 806.));
        assert!(again.limited);
        sim.run(workspace_preview(false));
        let reopened = sim.run(workspace_preview(true));
        assert_eq!((reopened.frame.x, reopened.frame.width), (100., 1512.));
        assert!(!reopened.limited);
    }

    #[test]
    fn opening_never_moves_the_window_and_keeps_the_allowed_part_of_the_preview_visible() {
        for preferred in [320., 700., 1400., 2400.] {
            for base_width in [500., 806., 1100., 1300.] {
                // The preview's own width, and what the drawer would be if it floated.
                let own = (preferred + 6f64).min(1728. - base_width) - 6.;
                let drawer = preferred.min(base_width - 160.).max(320.);
                let mut previous = How::Full;
                for x in (0..=(1728 - base_width as i32)).step_by(5) {
                    let x = x as f64;
                    let mut sim = Sim::new();
                    sim.geometry.workspace = true;
                    sim.geometry.preferred_preview = Some(preferred);
                    sim.frame.width = base_width;
                    sim.frame.x = x;
                    let name = format!("preview {preferred}, window {base_width} at {x}");
                    sim.run(workspace_preview(false));
                    let open = sim.run(workspace_preview(true));
                    assert_eq!(open.frame.x, x, "{name}");
                    assert!(open.frame.width <= 1728. + 1e-9, "{name}");
                    let hang = (open.frame.x + open.frame.width - 1728.).max(0.);
                    let held = how(&open, x, 1728., own, 1.);
                    // Moving the window to the right only ever takes it from one way of holding the
                    // preview to a later one: full, hanging, to the edge, floating.
                    assert!(held >= previous, "{name}: {held:?} after {previous:?}");
                    previous = held;
                    match held {
                        How::Full => assert_eq!(hang, 0., "{name}"),
                        How::Hanging => {
                            // At most a third of the preview and at most 240 hang, and the 320 that
                            // a preview needs stay on screen.
                            assert!(hang <= (own / 3.).min(240.) + 1e-9, "{name}: {hang}");
                            assert!(open.preview_width - hang >= 320. - 1e-9, "{name}");
                        }
                        How::Edge => {
                            // The window ends on the edge, and the preview is whole and gets at
                            // least half of its own width (or 320, but never more than a drawer).
                            assert_eq!(hang, 0., "{name}");
                            assert!(open.frame.width > base_width, "{name}");
                            let least = (own / 2.).max(320.).min(drawer);
                            assert!(open.preview_width >= least - 1e-9, "{name}");
                            assert!((x + open.frame.width - 1728.).abs() < 1e-9, "{name}");
                        }
                        How::Floating => {
                            assert_eq!(hang, 0., "{name}");
                            assert_eq!(open.frame.width, base_width, "{name}");
                            // It floats only where even the edge cannot give the preview enough.
                            let room = 1728. - x - base_width - 6.;
                            let least = (own / 2.).max(320.).min(drawer);
                            assert!(own < 320. || room < least, "{name}: {room} < {least}");
                        }
                    }
                    assert_eq!(sim.run(workspace_preview(false)).frame.x, x, "{name}");
                }
            }
        }
    }

    #[test]
    fn closing_a_preview_held_to_the_edge_gives_the_width_back_and_keeps_the_preference() {
        let (mut sim, base) = window_at(500.);
        let open = sim.run(workspace_preview(true));
        assert_eq!((open.frame.x, open.frame.width), (500., 1228.));
        assert!(!open.limited && !open.overlay);
        let closed = sim.run(workspace_preview(false));
        assert_eq!((closed.frame.x, closed.frame.width), (500., 806.));
        assert_eq!(
            (closed.main_width, closed.sidebar_width),
            (base.main_width, base.sidebar_width)
        );
        // What was too narrow to give is not what the user prefers.
        assert_eq!(sim.geometry.preferred_preview, Some(700.));
        assert_eq!(sim.geometry.preferred_main.map(|main| main.0), Some(560.));
    }

    #[test]
    fn dragging_the_edge_of_a_window_held_to_the_edge_changes_only_the_attachment() {
        let (mut sim, _) = window_at(500.);
        let open = sim.run(workspace_preview(true));
        assert_eq!(open.preview_width, 416.);
        let narrower = sim.user_resize(-50.);
        assert_eq!(
            (
                narrower.main_width,
                narrower.sidebar_width,
                narrower.preview_width
            ),
            (560., 240., 366.)
        );
        assert!(!narrower.limited && !narrower.overlay);
        // The user chose that width with the edge, so it is what they prefer from now on.
        assert_eq!(sim.geometry.preferred_preview, Some(366.));
    }

    #[test]
    fn a_preference_wider_than_the_screen_can_hold_is_held_as_the_widest_it_can_get() {
        // A 1440 wide work area leaves 628 for a preview beside a window 806 wide. Going back to a
        // small screen with a preview that was dragged very wide on a big one changes nothing.
        for x in 0..=634 {
            let x = f64::from(x);
            let held = |preferred: f64| {
                let (mut sim, _) = window_at(x);
                sim.work.width = 1440.;
                sim.geometry.preferred_preview = Some(preferred);
                let open = sim.run(workspace_preview(true));
                assert_eq!(sim.geometry.preferred_preview, Some(preferred));
                (open.frame.width, open.preview_width, open.overlay)
            };
            assert_eq!(held(700.), held(2400.), "x = {x}");
            assert_eq!(held(1324.), held(2400.), "x = {x}");
        }
    }
    #[test]
    fn dragging_the_outer_edge_of_an_expanded_window_changes_only_the_attachment() {
        let (mut sim, _) = window_at(100.);
        sim.run(workspace_preview(true));
        let narrower = sim.user_resize(-100.);
        assert_eq!(
            (
                narrower.main_width,
                narrower.sidebar_width,
                narrower.preview_width
            ),
            (560., 240., 600.)
        );
        assert!(!narrower.limited);
        assert_eq!(sim.geometry.preferred_preview, Some(600.));
        let wider = sim.user_resize(250.);
        assert_eq!(wider.preview_width, 850.);
        assert_eq!(sim.geometry.preferred_preview, Some(850.));
        // The next opening gives the attachment the width the edge was dragged to.
        sim.run(workspace_preview(false));
        let reopened = sim.run(workspace_preview(true));
        assert_eq!(
            (
                reopened.frame.x,
                reopened.frame.width,
                reopened.main_width,
                reopened.preview_width
            ),
            (100., 1662., 560., 850.)
        );
    }

    #[test]
    fn dragging_the_edge_of_a_window_with_a_floating_preview_gives_the_change_to_the_answer() {
        let (mut sim, _) = window_at(700.);
        sim.run(workspace_preview(true));
        let wider = sim.user_resize(100.);
        assert_eq!(
            (wider.sidebar_width, wider.main_width, wider.preview_width),
            (240., 660., 700.)
        );
        assert!(wider.limited && wider.overlay);
        assert_eq!(sim.geometry.preferred_preview, Some(700.));
        assert_eq!(sim.geometry.preferred_main.map(|main| main.0), Some(560.));
        // The drawer shrinks only when the window leaves it less than its own width.
        let narrower = sim.user_resize(-150.);
        assert_eq!((narrower.main_width, narrower.preview_width), (510., 596.));
        assert!(narrower.overlay);
        assert_eq!(sim.geometry.preferred_preview, Some(700.));
    }

    #[test]
    fn a_window_too_narrow_for_a_drawer_is_covered_and_floats_again_when_widened() {
        let (mut sim, _) = window_at(700.);
        let open = sim.run(workspace_preview(true));
        assert!(open.overlay);
        sim.frame.width = 700.;
        let resized = sim.geometry.resized_to(&open, sim.native(), false).unwrap();
        // The Sidebar goes and the answer yields its place: the native canvas moves, which only a
        // layout transaction may do. Until it settles the drawer is the page's last layout.
        assert!(resized.reflow);
        assert!(resized.layout.overlay);
        let covered = sim.run(workspace_preview(true));
        assert_eq!(
            (
                covered.frame.width,
                covered.sidebar_width,
                covered.main_width,
                covered.preview_width
            ),
            (700., 0., 1., 693.)
        );
        assert!(covered.limited && !covered.overlay);
        assert_eq!(covered.preview_layout().side, Side::Inside);
        sim.frame.width = 900.;
        let resized = sim
            .geometry
            .resized_to(&covered, sim.native(), false)
            .unwrap();
        assert!(resized.reflow);
        let settled = sim.run(workspace_preview(true));
        assert_eq!(
            (
                settled.sidebar_width,
                settled.main_width,
                settled.preview_width
            ),
            (240., 654., 700.)
        );
        assert!(settled.overlay);
    }

    #[test]
    fn a_floating_preview_keeps_the_width_it_was_dragged_to_until_it_closes() {
        let (mut sim, _) = window_at(700.);
        let open = sim.run(workspace_preview(true));
        let (dragged, durable) = preview_resize(&open, sim.frame, 160., false).unwrap();
        assert!(!durable);
        sim.geometry.drawer_dragged(&dragged);
        sim.geometry.published = Some(dragged);
        let settled = sim.run(workspace_preview(true));
        assert_eq!(settled.preview_width, 400.);
        assert_eq!(sim.user_resize(100.).preview_width, 400.);
        assert_eq!(sim.geometry.preferred_preview, Some(700.));
        // Closing keeps the window as the user left it: the drawer never changed its width.
        let closed = sim.run(workspace_preview(false));
        assert_eq!(closed.frame.width, 906.);
        let reopened = sim.run(workspace_preview(true));
        assert_eq!(reopened.preview_width, 700.);
    }

    #[test]
    fn a_floating_preview_never_squeezes_the_answer_and_always_leaves_a_scrim() {
        for width in 719..=2400 {
            let width = width as f64;
            let (main, left, drawer) = overlay_regions(width, 240., 700.);
            // The answer and the Sidebar are what the window has without a preview.
            assert_eq!(
                (main, left, 0.),
                workspace_regions(width, 240., false, 560.),
                "{width}"
            );
            assert_eq!(main + left + GAP, width, "{width}");
            assert!(
                drawer >= 320. && drawer <= width - 160.,
                "{width}: {drawer}"
            );
            assert_eq!(drawer, 700f64.min(width - 160.), "{width}");
        }
        // (window width, answer, drawer)
        for (width, main, drawer) in [
            (719., 473., 559.),
            (806., 560., 646.),
            (860., 614., 700.),
            (1100., 854., 700.),
            (2400., 2154., 700.),
        ] {
            assert_eq!(
                overlay_regions(width, 240., 700.),
                (main, 240., drawer),
                "{width}"
            );
        }
        // A window under 719 has no room for a drawer: the preview takes the answer's place.
        for width in [320., 616., 718.] {
            assert_eq!(overlay_regions(width, 240., 700.), cover_regions(width));
        }
        // The drawer is never narrower than a preview can be, and asks for no more than it is given.
        assert_eq!(overlay_regions(1000., 240., 100.).2, 320.);
        assert_eq!(overlay_regions(1000., 240., 5000.).2, 840.);
    }

    #[test]
    fn workspace_drawer_and_full_screen_do_not_acquire_an_extra_column_or_width() {
        let mut sim = Sim::new();
        sim.geometry.workspace = true;
        sim.frame.width = 500.;
        let open = sim.run(workspace_preview(true));
        assert_eq!(
            (open.sidebar_width, open.main_width, open.preview_width),
            (0., 500., 700.)
        );
        assert_eq!(sim.run(workspace_preview(false)).frame.width, 500.);
        sim.frame.width = 1728.;
        sim.special = true;
        for preview in [true, false] {
            let next = sim.run(workspace_preview(preview));
            assert_eq!(next.frame.width, 1728.);
        }
    }

    fn workspace_switch_preview(open: bool) -> Request {
        Request {
            avoid_in_window_preview: true,
            ..workspace_preview(open)
        }
    }

    #[test]
    fn switching_messages_skips_in_window_preview_but_restores_outside_fits() {
        // Full (216), hanging (449), and edge-snapped (566) all widen outside the window, so
        // switching to a message with an open preview restores it side-by-side.
        for (x, expected_width, expected_preview) in [
            (216., 1512., 700.),
            (449., 1512., 700.),
            (566., 1162., 350.),
        ] {
            let (mut sim, _) = window_at(x);
            let restored = sim.run(workspace_switch_preview(true));
            assert_eq!(restored.frame.x, x, "x = {x}");
            assert_eq!(restored.frame.width, expected_width, "x = {x}");
            assert_eq!(restored.preview_width, expected_preview, "x = {x}");
            assert!(!restored.overlay && !restored.limited, "x = {x}");
        }
        // One point past the edge threshold (567) and further right (800) would open as a floating
        // drawer inside the window, so switching messages suppresses the preview instead.
        for x in [567., 800.] {
            let (mut sim, _) = window_at(x);
            let suppressed = sim.run(workspace_switch_preview(true));
            assert_eq!(suppressed.frame.x, x, "x = {x}");
            assert_eq!(suppressed.frame.width, 806., "x = {x}");
            assert_eq!(suppressed.preview_width, 0., "x = {x}");
            assert!(!suppressed.overlay && !suppressed.limited, "x = {x}");
            assert!(sim.geometry.workspace_base.is_none(), "x = {x}");
            // An explicit manual open at the same position still opens the floating drawer.
            let manual = sim.run(workspace_preview(true));
            assert!(manual.overlay && manual.limited, "x = {x}");
            assert_eq!(manual.preview_width, 646., "x = {x}");
        }
        // A narrow window that would open as a full-window cover (< 719) is also suppressed.
        let mut narrow = Sim::new();
        narrow.geometry.workspace = true;
        narrow.work.width = 500.;
        narrow.frame.width = 500.;
        narrow.frame.x = 0.;
        narrow.run(workspace_preview(false));
        let suppressed = narrow.run(workspace_switch_preview(true));
        assert_eq!(suppressed.preview_width, 0.);
        assert_eq!(suppressed.main_width, 500.);
        assert!(!suppressed.overlay && !suppressed.limited);
    }

    #[test]
    fn switching_between_two_previewed_messages_keeps_outside_split_and_rechecks_in_window() {
        // Message A already has an outside side-by-side split: switching to message B keeps it.
        let (mut sim, _) = window_at(100.);
        let open_a = sim.run(workspace_preview(true));
        assert_eq!(open_a.frame.width, 1512.);
        assert!(!open_a.overlay);
        sim.user_move(200.);
        let switched_b = sim.run(workspace_switch_preview(true));
        assert_eq!(switched_b.preview_width, 700.);
        assert!(!switched_b.overlay && !switched_b.limited);

        // Message A has a floating overlay at x = 700: switching to message B at x = 700 closes it.
        let (mut sim, _) = window_at(700.);
        let overlay_a = sim.run(workspace_preview(true));
        assert!(overlay_a.overlay);
        let closed_b = sim.run(workspace_switch_preview(true));
        assert_eq!(closed_b.preview_width, 0.);
        assert_eq!(closed_b.frame.width, 806.);
        assert!(!closed_b.overlay && !closed_b.limited);
        assert!(sim.geometry.workspace_base.is_none());

        // Reopen A's overlay at x = 700, drag the window left to x = 100 (stays floating per D138),
        // then switch to message B: re-evaluation sees room beside the window and expands outside.
        let overlay_again = sim.run(workspace_preview(true));
        assert!(overlay_again.overlay);
        sim.user_move(-600.);
        assert_eq!(sim.frame.x, 100.);
        let expanded_b = sim.run(workspace_switch_preview(true));
        assert_eq!(expanded_b.frame.x, 100.);
        assert_eq!(expanded_b.frame.width, 1512.);
        assert_eq!(expanded_b.preview_width, 700.);
        assert!(!expanded_b.overlay && !expanded_b.limited);
    }

    #[test]
    fn switching_messages_in_maximized_or_fullscreen_window_only_skips_full_cover() {
        let mut sim = Sim::new();
        sim.geometry.workspace = true;
        sim.special = true;
        sim.frame.width = 1440.;
        sim.run(workspace_preview(false));
        let wide = sim.run(workspace_switch_preview(true));
        assert_eq!(wide.frame.width, 1440.);
        assert_eq!(wide.sidebar_width, 240.);
        assert!(wide.preview_width > 0.);
        assert!(!wide.overlay);

        sim.run(workspace_preview(false));
        sim.frame.width = 718.;
        let narrow = sim.run(workspace_switch_preview(true));
        assert_eq!(
            (
                narrow.sidebar_width,
                narrow.main_width,
                narrow.preview_width
            ),
            (240., 472., 0.)
        );
    }

    #[test]
    fn switching_messages_respects_page_zoom_and_leaves_classic_popup_unchanged() {
        let mut sim = Sim::with_scale(2., 1.25);
        sim.geometry.workspace = true;
        sim.work.width = 3008.;
        sim.frame.width = 806.;
        let edge = 3008. - (806. + 356.) * 1.25;
        sim.frame.x = edge;
        sim.run(workspace_preview(false));
        let at_edge = sim.run(workspace_switch_preview(true));
        assert_eq!(at_edge.preview_width, 350.);
        assert!(!at_edge.overlay);

        sim.run(workspace_preview(false));
        sim.frame.x = edge + 2.;
        let past_edge = sim.run(workspace_switch_preview(true));
        assert_eq!(past_edge.preview_width, 0.);
        assert!(!past_edge.overlay);

        // Classic (non-persistent) popup ignores the persistent switch flag.
        let mut classic = Sim::new();
        classic.work.width = 800.;
        classic.frame.width = 800.;
        first_window(&mut classic);
        let classic_open = classic.run(Request {
            sidebar: Some(true),
            preview: Some(true),
            avoid_in_window_preview: true,
            ..Request::default()
        });
        assert!(classic_open.preview_width > 0.);
    }

    fn ask(sidebar: bool, form: Form) -> Request {
        Request {
            sidebar: Some(sidebar),
            preview: Some(false),
            form,
            ..Request::default()
        }
    }

    /// Where the pinned viewport starts on screen; window-anchored changes must not move it.
    #[cfg(target_os = "macos")]
    fn viewport_origin(allocation: &Allocation) -> f64 {
        allocation.frame.x + allocation.left_span() - allocation.canvas.as_ref().unwrap().left
    }

    type Round = fn(&mut Sim, f64);

    /// Runs `round` six times, moving the window by `shift` (or back) inside it, and checks that
    /// each round starts exactly where the previous one started plus what the user moved.
    fn assert_rounds_do_not_drift(name: &str, shift: f64, round: Round) {
        let mut sim = Sim::new();
        let mut expected = None;
        for index in 0..6 {
            let moved = if index % 2 == 0 { shift } else { -shift };
            let before = sim.frame.x;
            round(&mut sim, moved);
            if let Some(first) = expected {
                assert_eq!(before, first, "{name}: round {index} started at {before}");
            }
            expected = Some(before + moved);
            assert!(sim.geometry.published.is_none(), "{name}: not reset");
            assert_eq!(sim.geometry.drift, 0.0);
        }
    }

    fn first_window(sim: &mut Sim) -> Allocation {
        sim.run(ask(false, Form::Expanded))
    }

    #[test]
    fn collapse_keeps_the_left_top_corner_and_the_expanded_layout() {
        let mut sim = Sim::new();
        let single = first_window(&mut sim);
        let grown = sim.run(ask(true, Form::Expanded));
        assert_eq!(grown.frame.x, single.frame.x - LEFT);
        assert_eq!(sim.geometry.anchor, Some((single.frame.x, single.frame.y)));
        let small = sim.run(ask(true, Form::Collapsed(MINI)));
        assert!(small.collapsed);
        assert_eq!(small.frame.x, grown.frame.x);
        assert_eq!(small.frame.y, grown.frame.y);
        assert_eq!((small.frame.width, small.frame.height), (260.0, 180.0));
        // The page stays laid out for the expanded window; only the frame is small.
        assert_eq!(small.sidebar_width, grown.sidebar_width);
        assert_eq!(small.main_width, grown.main_width);
        assert_eq!(small.main_height, grown.main_height);
        assert_eq!(small.limited, grown.limited);
        // The body keeps its place on screen across both changes.
        assert_eq!(sim.geometry.anchor, Some((single.frame.x, single.frame.y)));
        let expanded = sim.run(ask(true, Form::Expanded));
        assert!(!expanded.collapsed);
        assert_eq!(expanded.frame.x, grown.frame.x);
        assert_eq!(expanded.frame.y, grown.frame.y);
        assert_eq!(expanded.frame.width, grown.frame.width);
        assert_eq!(expanded.frame.height, grown.frame.height);
    }

    #[test]
    fn the_sidebar_width_is_known_before_a_sidebar_exists() {
        // A single request has no Sidebar, but its small window is the list: the page needs the width
        // it will have to measure the list before the Sidebar column appears.
        let mut sim = Sim::new();
        let single = first_window(&mut sim);
        assert_eq!(single.sidebar_width, 0.0);
        assert_eq!(single.sidebar_preferred, 240.0);
        // The user's choice replaces the default, and survives the Sidebar going away again.
        let wide = sim.run(Request {
            sidebar: Some(true),
            sidebar_width: Some(330.0),
            ..ask(true, Form::Expanded)
        });
        assert_eq!((wide.sidebar_width, wide.sidebar_preferred), (330.0, 330.0));
        let gone = sim.run(ask(false, Form::Expanded));
        assert_eq!((gone.sidebar_width, gone.sidebar_preferred), (0.0, 330.0));
        let small = sim.run(ask(true, Form::Collapsed(MINI)));
        assert_eq!(small.sidebar_width, 330.0);
        assert_eq!(small.sidebar_preferred, 330.0);
    }

    #[test]
    fn form_changes_are_classified() {
        let mut sim = Sim::new();
        first_window(&mut sim);
        for (form, expected) in [
            (Form::Expanded, Transition::Plain),
            (Form::Collapsed(MINI), Transition::Collapse),
            (
                Form::Collapsed(Mini {
                    width: 300.0,
                    height: 240.0,
                }),
                Transition::MiniResize,
            ),
            (Form::Keep, Transition::MiniResize),
            (Form::Expanded, Transition::Expand),
            (Form::Keep, Transition::Plain),
        ] {
            sim.try_prepare(ask(false, form)).unwrap();
            assert_eq!(sim.geometry.transition, Some(expected));
            sim.geometry.pending = false;
            // Settle it the way the owner does so that the next step sees the new form.
            sim.run(ask(false, form));
        }
    }

    #[test]
    fn keep_retains_the_small_window_size() {
        let mut sim = Sim::new();
        first_window(&mut sim);
        sim.run(ask(false, Form::Collapsed(MINI)));
        let kept = sim.run(Request {
            preview: Some(false),
            ..Request::default()
        });
        assert!(kept.collapsed);
        assert_eq!((kept.frame.width, kept.frame.height), (260.0, 180.0));
    }

    #[test]
    fn fractional_keep_collapsed_size_is_stable_without_false_resize() {
        for page_scale in [1.25, 1.5] {
            for native_scale in [1.0, 2.0] {
                let mut sim = Sim::with_scale(native_scale, page_scale);
                sim.run_resampled(ask(false, Form::Expanded));
                sim.run_resampled(ask(false, Form::Collapsed(MINI)));
                for _ in 0..4 {
                    let kept = sim.run_resampled(Request {
                        preview: Some(false),
                        ..Request::default()
                    });
                    assert_eq!(
                        (kept.frame.width, kept.frame.height),
                        (260.0, 180.0),
                        "{page_scale}/{native_scale}"
                    );
                    let native = apply_and_resample(&kept.frame, page_scale, native_scale);
                    assert_css_extents_resampled(&kept.frame, native.resampled, page_scale);
                    assert!(!frame_size_changed(
                        kept.frame,
                        native.resampled,
                        native_scale,
                        page_scale
                    ));
                }
            }
        }
    }

    #[test]
    fn fractional_expanded_resampling_does_not_persist_a_false_resize() {
        for page_scale in [1.25, 1.5] {
            for native_scale in [1.0, 2.0] {
                let mut sim = Sim::with_scale(native_scale, page_scale);
                let expanded = sim.run_resampled(Request {
                    sidebar: Some(true),
                    preview: Some(true),
                    form: Form::Expanded,
                    ..Request::default()
                });
                let mut memory = super::super::popup_size::SizeMemory::default();
                memory.restoring((expanded.frame.width, expanded.frame.height));
                for _ in 0..4 {
                    let kept = sim.run_resampled(Request::default());
                    assert!(!kept.collapsed);
                    assert_eq!(sim.geometry.page_scale, Some(page_scale));
                    assert_eq!(sim.geometry.native_scale, Some(native_scale));
                    let native = apply_and_resample(&kept.frame, page_scale, native_scale);
                    assert_css_extents_resampled(&kept.frame, native.resampled, page_scale);
                    assert!(!frame_size_changed(
                        expanded.frame,
                        native.resampled,
                        native_scale,
                        page_scale
                    ));
                    assert_eq!(
                        memory.observe(native.physical, native_scale * page_scale, true),
                        None,
                        "{page_scale}/{native_scale}"
                    );
                }
            }
        }
    }

    #[test]
    fn special_window_keeps_the_sampled_frame_during_sidebar_and_preview_changes() {
        for page_scale in [1.0, 1.25, 1.5] {
            for native_scale in [1.0, 2.0] {
                let sampled = Frame {
                    x: 100.0,
                    y: 70.0,
                    width: 1200.0,
                    height: 900.0,
                };
                let mut geometry = Geometry::default();
                for (sidebar, preview) in [(true, false), (false, true), (true, true)] {
                    let allocation = geometry
                        .plan(
                            Native {
                                frame: sampled,
                                native_scale,
                                page_scale,
                                work: Some(Rect {
                                    x: 0.0,
                                    y: 25.0,
                                    width: 1728.0,
                                    height: 1000.0,
                                }),
                                special: true,
                            },
                            &Request {
                                sidebar: Some(sidebar),
                                preview: Some(preview),
                                form: Form::Expanded,
                                ..Request::default()
                            },
                            &Sim::defaults(),
                        )
                        .unwrap()
                        .allocation;
                    assert_eq!(
                        (
                            allocation.frame.x,
                            allocation.frame.y,
                            allocation.frame.width,
                            allocation.frame.height,
                        ),
                        (sampled.x, sampled.y, sampled.width, sampled.height),
                        "{page_scale}/{native_scale}: sidebar={sidebar}, preview={preview}"
                    );
                    assert_eq!(allocation.main_height, sampled.height);
                    if let Some(canvas) = &allocation.canvas {
                        assert_eq!(canvas.height, sampled.height);
                    }
                    assert_eq!(
                        allocation.sidebar_width
                            + allocation.main_width
                            + allocation.preview_width
                            + if sidebar { GAP } else { 0.0 }
                            + if preview { GAP } else { 0.0 },
                        sampled.width
                    );
                    let revision = allocation.revision;
                    geometry.finished(revision, &allocation);
                }
            }
        }
    }

    #[test]
    fn the_small_window_is_clamped_to_the_work_area() {
        let mut sim = Sim::new();
        first_window(&mut sim);
        let huge = sim.run(ask(
            false,
            Form::Collapsed(Mini {
                width: 9000.0,
                height: 9000.0,
            }),
        ));
        assert_eq!(huge.frame.width, sim.work.width);
        assert_eq!(huge.frame.height, sim.work.height);
        assert_eq!(huge.frame.x, sim.work.x);
        assert_eq!(huge.frame.y, sim.work.y);
        // A window near the right edge stays inside the screen when it is small and when it grows.
        let mut sim = Sim::new();
        first_window(&mut sim);
        sim.frame.x = sim.work.right() - 300.0;
        sim.geometry.moved_to(sim.frame, Some(sim.work), false);
        let edge = sim.run(ask(false, Form::Collapsed(MINI)));
        assert_eq!(edge.frame.x, sim.work.right() - 300.0);
        let back = sim.run(ask(false, Form::Expanded));
        assert_eq!(back.frame.x, sim.work.right() - back.frame.width);
    }

    #[test]
    fn invalid_small_window_requests_are_refused_without_side_effects() {
        let mut sim = Sim::new();
        first_window(&mut sim);
        for (width, height) in [
            (f64::NAN, 100.0),
            (100.0, f64::INFINITY),
            (0.0, 100.0),
            (100.0, 0.5),
            (-10.0, 100.0),
        ] {
            let result = sim.try_prepare(ask(false, Form::Collapsed(Mini { width, height })));
            assert_eq!(
                result.err(),
                Some(PlanError::Invalid("Small window size is invalid"))
            );
            assert!(!sim.geometry.pending);
        }
        // Maximized and full-screen windows keep their size.
        sim.special = true;
        let result = sim.try_prepare(ask(false, Form::Collapsed(MINI)));
        assert!(matches!(result, Err(PlanError::Invalid(_))));
        assert!(!sim.geometry.pending);
        assert!(!sim.geometry.is_collapsed());
    }

    #[test]
    fn a_transaction_in_flight_refuses_the_next_one() {
        let mut sim = Sim::new();
        first_window(&mut sim);
        sim.try_prepare(ask(false, Form::Collapsed(MINI))).unwrap();
        assert!(sim.geometry.pending);
        assert_eq!(
            sim.try_prepare(ask(false, Form::Expanded)).err(),
            Some(PlanError::Busy)
        );
        // A stale revision cannot finish the transaction that is in flight.
        let revision = sim.geometry.revision;
        let prepared = sim.geometry.prepared.clone().unwrap();
        sim.geometry.finished(revision + 1, &prepared);
        assert!(sim.geometry.pending);
        sim.geometry.finished(revision, &prepared);
        assert!(!sim.geometry.pending);
        assert!(sim.geometry.is_collapsed());
    }

    #[test]
    fn resize_events_never_count_as_edge_drags_while_pending_or_small() {
        let mut sim = Sim::new();
        assert!(!sim.geometry.ignores_resize());
        first_window(&mut sim);
        assert!(!sim.geometry.ignores_resize());
        sim.try_prepare(ask(false, Form::Collapsed(MINI))).unwrap();
        assert!(sim.geometry.ignores_resize());
        sim.geometry.pending = false;
        assert!(!sim.geometry.ignores_resize());
        sim.run(ask(false, Form::Collapsed(MINI)));
        assert!(sim.geometry.ignores_resize());
        sim.run(ask(false, Form::Expanded));
        assert!(!sim.geometry.ignores_resize());
    }

    #[test]
    fn the_small_window_remembers_nothing() {
        let mut sim = Sim::new();
        first_window(&mut sim);
        let main = sim.geometry.preferred_main;
        let normal = sim.geometry.normal.map(|f| (f.x, f.y, f.width, f.height));
        let planned = sim
            .try_prepare(Request {
                main_extent: Some(500.0),
                ..ask(false, Form::Collapsed(MINI))
            })
            .unwrap();
        assert!(planned.durable.is_none());
        sim.geometry.pending = false;
        sim.run(ask(false, Form::Collapsed(MINI)));
        assert_eq!(sim.geometry.preferred_main, main);
        assert_eq!(
            sim.geometry.normal.map(|f| (f.x, f.y, f.width, f.height)),
            normal
        );
    }

    #[test]
    fn moving_the_small_window_moves_the_anchor_by_the_expanded_columns() {
        let mut sim = Sim::new();
        first_window(&mut sim);
        sim.run(ask(true, Form::Expanded));
        let small = sim.run(ask(true, Form::Collapsed(MINI)));
        assert_eq!(small.frame.x, HOME_X - LEFT);
        assert!(!sim.user_move(300.0));
        assert_eq!(sim.geometry.anchor.map(|a| a.0), Some(HOME_X + 300.0));
        // Ignored while a transaction runs and for maximized windows.
        sim.try_prepare(ask(true, Form::Expanded)).unwrap();
        sim.user_move(50.0);
        assert_eq!(sim.geometry.anchor.map(|a| a.0), Some(HOME_X + 300.0));
        sim.geometry.pending = false;
        sim.special = true;
        sim.user_move(50.0);
        assert_eq!(sim.geometry.anchor.map(|a| a.0), Some(HOME_X + 300.0));
    }

    #[test]
    fn a_work_area_change_asks_for_one_reconcile() {
        let mut sim = Sim::new();
        first_window(&mut sim);
        let other = Rect {
            width: 1440.0,
            ..sim.work
        };
        assert!(sim.geometry.moved_to(sim.frame, Some(other), false));
        assert!(!sim.geometry.moved_to(sim.frame, Some(sim.work), false));
        sim.geometry.reconcile_queued = false;
        assert!(sim.geometry.moved_to(sim.frame, Some(other), false));
    }

    #[test]
    fn dragging_is_remembered_for_the_prepared_transaction_only() {
        let mut sim = Sim::new();
        first_window(&mut sim);
        sim.try_prepare(Request {
            dragging: true,
            ..ask(false, Form::Collapsed(MINI))
        })
        .unwrap();
        assert!(sim.geometry.dragging);
        sim.geometry.pending = false;
        sim.try_prepare(ask(false, Form::Expanded)).unwrap();
        assert!(!sim.geometry.dragging);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn window_anchored_changes_keep_the_viewport_on_screen() {
        let mut sim = Sim::new();
        first_window(&mut sim);
        let grown = sim.run(ask(true, Form::Expanded));
        let origin = viewport_origin(&grown);
        // Collapse, a change of the left column while small, expand: the pinned viewport never moves,
        // and the body origin only follows the column left of it.
        let small = sim.run(ask(true, Form::Collapsed(MINI)));
        assert_eq!(viewport_origin(&small), origin);
        let shorter = sim.run(ask(false, Form::Collapsed(MINI)));
        assert_eq!(viewport_origin(&shorter), origin);
        assert!(shorter.canvas.as_ref().unwrap().frozen);
        let again = sim.run(ask(true, Form::Collapsed(MINI)));
        assert_eq!(viewport_origin(&again), origin);
        let back = sim.run(ask(false, Form::Expanded));
        assert_eq!(viewport_origin(&back), origin);
        assert!(!back.canvas.as_ref().unwrap().frozen);
        assert_eq!(
            back.canvas.as_ref().unwrap().left,
            grown.canvas.as_ref().unwrap().left - LEFT
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn plain_changes_keep_the_body_and_do_not_shift_the_canvas() {
        let mut sim = Sim::new();
        let single = first_window(&mut sim);
        let grown = sim.run(ask(true, Form::Expanded));
        assert_eq!(
            grown.canvas.as_ref().unwrap().left,
            single.canvas.as_ref().unwrap().left
        );
        assert_eq!(
            sim.geometry.anchor.map(|a| a.0),
            Some(single.frame.x + single.left_span())
        );
    }

    #[test]
    fn rounds_that_grow_collapse_and_expand_start_where_they_ended() {
        assert_rounds_do_not_drift("grow, collapse, expand", 0.0, |sim, _| {
            first_window(sim);
            sim.run(ask(true, Form::Expanded));
            sim.run(ask(true, Form::Collapsed(MINI)));
            sim.run(ask(true, Form::Expanded));
            sim.end_round();
        });
    }

    #[test]
    fn rounds_keep_where_the_user_moved_the_small_window() {
        assert_rounds_do_not_drift("collapse, user move, expand", 300.0, |sim, shift| {
            first_window(sim);
            sim.run(ask(true, Form::Expanded));
            sim.run(ask(true, Form::Collapsed(MINI)));
            sim.user_move(shift);
            sim.run(ask(true, Form::Expanded));
            sim.end_round();
        });
    }

    #[test]
    fn rounds_where_a_request_arrives_at_the_small_window_start_where_they_ended() {
        assert_rounds_do_not_drift("single collapse, arrival expands", 0.0, |sim, _| {
            first_window(sim);
            sim.run(ask(false, Form::Collapsed(MINI)));
            // The second request is a primary one: Sidebar appears and the window expands.
            let arrived = sim.run(ask(true, Form::Expanded));
            assert_eq!(arrived.frame.x, HOME_X);
            assert_eq!(sim.geometry.drift, LEFT);
            sim.end_round();
        });
    }

    #[test]
    fn fractional_collapse_arrival_and_home_rounds_keep_the_same_origin() {
        for page_scale in [1.25, 1.5] {
            for native_scale in [1.0, 2.0] {
                let mut sim = Sim::with_scale(native_scale, page_scale);
                sim.work.width = 3000.0;
                for round in 0..6 {
                    assert_eq!(
                        sim.frame.x, HOME_X,
                        "{page_scale}/{native_scale}: round {round} did not start at home"
                    );
                    first_window(&mut sim);
                    let small = sim.run(ask(false, Form::Collapsed(MINI)));
                    assert_eq!(small.frame.x, HOME_X);
                    let arrived = sim.run(ask(true, Form::Expanded));
                    assert_eq!(arrived.frame.x, HOME_X);
                    assert_eq!(sim.geometry.drift, LEFT * page_scale);
                    sim.end_round();
                    assert_eq!(
                        sim.frame.x, HOME_X,
                        "{page_scale}/{native_scale}: round {round} did not return home"
                    );
                }
            }
        }
    }

    #[test]
    fn rounds_where_a_request_ends_while_small_start_where_they_ended() {
        assert_rounds_do_not_drift("pair collapse, one ends, expand", 0.0, |sim, _| {
            first_window(sim);
            sim.run(ask(true, Form::Expanded));
            sim.run(ask(true, Form::Collapsed(MINI)));
            // One request is gone: the list is shorter and the Sidebar column disappears.
            let shorter = sim.run(ask(false, Form::Collapsed(MINI)));
            assert_eq!(shorter.frame.x, HOME_X - LEFT);
            assert_eq!(sim.geometry.drift, -LEFT);
            sim.run(ask(false, Form::Expanded));
            sim.end_round();
        });
    }

    #[test]
    fn rounds_that_end_while_small_start_where_they_ended() {
        assert_rounds_do_not_drift("end while small", 0.0, |sim, _| {
            first_window(sim);
            sim.run(ask(true, Form::Expanded));
            sim.run(ask(true, Form::Collapsed(MINI)));
            sim.end_round();
        });
    }

    #[test]
    fn a_round_that_never_collapses_still_returns_to_its_start() {
        assert_rounds_do_not_drift("sidebar only", 0.0, |sim, _| {
            first_window(sim);
            sim.run(ask(true, Form::Expanded));
            sim.run(ask(false, Form::Expanded));
            sim.run(ask(true, Form::Expanded));
            sim.end_round();
        });
    }

    #[test]
    fn going_home_from_the_small_window_expands_it_without_a_sidebar() {
        let mut sim = Sim::new();
        first_window(&mut sim);
        sim.run(ask(true, Form::Expanded));
        sim.run(ask(true, Form::Collapsed(MINI)));
        sim.user_move(120.0);
        let home = sim.run(Request {
            sidebar: Some(false),
            preview: Some(false),
            form: Form::Expanded,
            home: true,
            ..Request::default()
        });
        assert!(!home.collapsed);
        assert_eq!(sim.geometry.transition, None);
        assert_eq!(home.sidebar_width, 0.0);
        assert_eq!(home.frame.x, HOME_X + 120.0);
    }

    #[test]
    fn seeded_reload_geometry_keeps_exact_position_with_sidebar() {
        let mut old = Sim::new();
        first_window(&mut old);
        old.user_move(185.0);
        let expanded = old.run(ask(true, Form::Expanded));
        let captured = super::super::popup_reload::ReloadWindowGeometry {
            x: expanded.frame.x,
            y: expanded.frame.y,
            width: expanded.frame.width,
            height: expanded.frame.height,
            anchor_x: old.geometry.anchor.map(|(x, _)| x),
            anchor_y: old.geometry.anchor.map(|(_, y)| y),
            drift: old.geometry.drift,
            preferred_main_width: old.geometry.preferred_main.map(|(w, _)| w),
            preferred_main_height: old.geometry.preferred_main.map(|(_, h)| h),
            preferred_sidebar: old.geometry.preferred_sidebar,
            preferred_preview: old.geometry.preferred_preview,
            focused: true,
        };

        let mut next = Sim::new();
        next.frame = expanded.frame;
        seed_geometry(&mut next.geometry, &captured);
        let restored = next.run(ask(true, Form::Expanded));
        assert_eq!(restored.frame.x, expanded.frame.x);
        assert_eq!(restored.frame.y, expanded.frame.y);
        assert_eq!(restored.frame.width, expanded.frame.width);
        assert_eq!(restored.frame.height, expanded.frame.height);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn workspace_canvas_stays_at_zero_origin_across_lifecycle() {
        let mut sim = Sim::new();
        sim.geometry.workspace = true;
        sim.frame.width = 960.;
        sim.work.width = 2560.;

        let check_zero = |label: &str, layout: &Allocation| {
            let canvas = layout.canvas.as_ref().expect("macos canvas");
            assert_eq!(
                canvas.left,
                layout.left_span(),
                "{label}: canvas origin must stay at 0 (visibleLeft - canvas.left == 0)"
            );
            if !layout.collapsed {
                assert_eq!(
                    canvas.width, layout.frame.width,
                    "{label}: settled responsive canvas width must match window width"
                );
            }
        };

        let initial = sim.run(workspace_preview(false));
        check_zero("initial", &initial);

        let opened = sim.run(workspace_preview(true));
        check_zero("preview open", &opened);

        let closed = sim.run(workspace_preview(false));
        check_zero("preview close", &closed);

        let widened = sim.user_resize(120.);
        check_zero("outer resize", &widened);

        let split = sidebar_resize(&widened, widened.frame, 300.).unwrap();
        check_zero("sidebar divider drag", &split);

        // Narrow below the sidebar threshold so the sidebar collapses into a drawer.
        sim.frame.width = 500.;
        let narrow = sim.run(workspace_preview(false));
        assert_eq!(narrow.sidebar_width, 0.0);
        check_zero("narrow drawer", &narrow);

        // Widen back so the sidebar reappears inside the window.
        sim.frame.width = 960.;
        let restored = sim.run(workspace_preview(false));
        assert!(restored.sidebar_width > 0.0);
        check_zero("restored sidebar", &restored);

        // Collapse to mini and expand back.
        let collapsed = sim.run(Request {
            sidebar: Some(true),
            preview: Some(false),
            form: Form::Collapsed(MINI),
            ..Request::default()
        });
        check_zero("collapsed", &collapsed);
        let expanded = sim.run(Request {
            sidebar: Some(true),
            preview: Some(false),
            form: Form::Expanded,
            ..Request::default()
        });
        check_zero("expanded", &expanded);
    }

    #[test]
    fn reuse_commit_validation_allows_moves_and_rejects_resize_scale_or_special_changes() {
        let source = Frame {
            x: 100.,
            y: 120.,
            width: 900.,
            height: 640.,
        };
        let scales = Some((2.0, 1.0));
        let work = Some(Rect {
            x: 0.,
            y: 0.,
            width: 1920.,
            height: 1080.,
        });
        let base = Native {
            frame: source,
            native_scale: 2.0,
            page_scale: 1.0,
            work,
            special: false,
        };
        assert!(base.matches_reuse_commit(source, false, scales, work));

        // Pure move on the same display keeps size, work area, and special state intact.
        let moved = Native {
            frame: Frame {
                x: 240.,
                y: 80.,
                ..source
            },
            ..base
        };
        assert!(moved.matches_reuse_commit(source, false, scales, work));

        // Moving onto a display with a different work area invalidates reuse so reconciliation runs.
        let narrower_display = Native {
            work: Some(Rect {
                x: 1920.,
                y: 0.,
                width: 1280.,
                height: 800.,
            }),
            ..moved
        };
        assert!(!narrower_display.matches_reuse_commit(source, false, scales, work));

        // Maximized/fullscreen reuse passes only while still special with the same size and scale.
        let special = Native {
            special: true,
            ..base
        };
        assert!(special.matches_reuse_commit(source, true, scales, work));
        assert!(!base.matches_reuse_commit(source, true, scales, work));
        assert!(!special.matches_reuse_commit(source, false, scales, work));

        // Resizes and scale changes invalidate reuse.
        let resized = Native {
            frame: Frame {
                width: 920.,
                ..source
            },
            ..base
        };
        assert!(!resized.matches_reuse_commit(source, false, scales, work));
        let rescaled = Native {
            native_scale: 1.0,
            ..base
        };
        assert!(!rescaled.matches_reuse_commit(source, false, scales, work));
    }

    #[test]
    fn abandoning_reuse_on_cross_display_move_keeps_the_drop_position_on_reconcile() {
        let mut sim = Sim::new();
        sim.work = Rect {
            x: 0.,
            y: 0.,
            width: 1920.,
            height: 1080.,
        };
        sim.frame = Frame {
            x: 100.,
            y: 120.,
            width: 806.,
            height: 620.,
        };
        let initial = sim.run(ask(true, Form::Expanded));
        assert_eq!(initial.frame.width, 806.);

        // Start a reuse-eligible preparation, then simulate moving onto a second display while
        // pending (when moved_to ignores drags) before commit sees the work-area change.
        let _pending = sim.try_prepare(ask(true, Form::Expanded)).unwrap();
        let display_two = Rect {
            x: 1920.,
            y: 0.,
            width: 1280.,
            height: 800.,
        };
        let dropped = Frame {
            x: 2200.,
            y: 120.,
            ..initial.frame
        };
        let live = Native {
            frame: dropped,
            native_scale: 2.0,
            page_scale: 1.0,
            work: Some(display_two),
            special: false,
        };
        assert!(!live.matches_reuse_commit(
            initial.frame,
            false,
            sim.geometry.native_scale.zip(sim.geometry.page_scale),
            sim.geometry.work
        ));
        sim.geometry.abandon_reuse(live);
        assert!(!sim.geometry.pending);

        // Subsequent reconciliation plans on display 2 and keeps x=2200 instead of jumping to 1920.
        sim.work = display_two;
        sim.frame = dropped;
        let reconciled = sim.run(ask(true, Form::Expanded));
        assert_eq!(reconciled.frame.x, 2200.);
        assert_eq!(reconciled.frame.width, 806.);
    }
}
