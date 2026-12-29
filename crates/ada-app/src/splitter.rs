//! The widths of the page (sidebar | chat | dock), owned by the shell.
//!
//! The views draw the panels with the native `ResizablePanelGroup` and keep the handles and the
//! drag: the shell only stores the widths the person chose (`ada.panel.state`) and tells the views
//! which widths to draw (`ada.layout`). The views report dock visibility (`ada.layout.report`).
//!
//! # The window, the page and the NSH surface
//!
//! The dock's rail lives inside the NSH views (`DockRail.tsx`), so the views draw across the whole
//! window (`App.tsx`) and `ada.layout`'s `viewport` carries [`Geometry::page_width`] ==
//! [`Geometry::window_width`]. The host reserves no right overlay rail, while [`Geometry::fixed`]
//! still accounts for the rail inside the views when fitting the sidebar and dock widths.
//!
//! # Fitting the panels to the window
//!
//! The stored widths are what the person chose; the widths *drawn* are those fitted to the window
//! ([`Geometry::fitted`]), so a saved sidebar never eats the centre and the dock never covers it.
//! The criterion, in the order it is applied:
//!
//! 1. The centre (what is left between the sidebar and the dock) aims for `CHAT_MIN` (560), measured in
//!    the views' own units: window width minus the page padding and the three gaps (`4 * pad`), the
//!    dock's rail and the collapsed sidebar's rail.
//! 2. What the two bodies take beyond that is cut from the sidebar first, down to its minimum (200),
//!    then from the open dock, down to its minimum (320). A closed dock or a collapsed sidebar takes
//!    no room and is not cut.
//! 3. If the centre is still under `CHAT_MIN` at both minimums, it shrinks further. The dock
//!    always stays beside it and never floats over it.
//!
//! Nothing is written back: the stored widths come back when the window grows. The views bound their
//! own handles with the same numbers (`clampWidth`/`clampLeftWidth` in `layout.ts`) and the shell
//! refuses anything outside them when it stores (`panel.rs`). The views take the centre's width from
//! the same arithmetic (`centerWidth` in `panels.ts`) to reflow what they draw.
use crate::panel;

/// The dock's rail, the collapsed sidebar and the chat's minimum, in the views' own units (`panels.ts`,
/// `layout.ts`). The page padding and the gap between panels are one value that follows the density.
pub const DOCK_RAIL: f32 = 48.;
/// Outer margin framing the native dock rail (`right`, `bottom`, and under the title bar),
/// matching `App.tsx`'s `p-2` (8 px) outer shell padding so all four rounded corners of `#dock-rail`
/// line up with `Sidebar` and `TaskPanel`.
pub const DOCK_MARGIN: f32 = 8.;
/// Total horizontal width reserved on the window's right edge for the native dock rail plus its
/// outer margin (`48 + 8 = 56`). `App.tsx`'s `p-2` supplies the symmetric 8 px gap between
/// `TaskPanel` and `#dock-rail`, so `TaskPanel` never overlaps the rail.
pub const DOCK_RESERVE: f32 = DOCK_RAIL + DOCK_MARGIN;
/// The collapsed sidebar's rail: the legacy `w-9` (36 px), the width the views already reserve
/// (`LEFT_RAIL_WIDTH` in `layout.ts`). It must match them or a 4 px band appears beside the rail.
pub const LEFT_RAIL: f32 = 36.;
const CHAT_MIN: f32 = 560.;

/// The page padding, which is also the gap between panels and the margin the views keep around
/// their content. It follows the density and is the one value the native chrome reuses when it
/// has to line up with the page (the dock's bottom edge).
pub fn page_padding(compact: bool) -> f32 {
    if compact { 8. } else { 12. }
}



/// What decides where the boundaries are.
#[derive(Debug, Clone, Copy)]
pub struct Geometry {
    pub window_width: f32,
    pub compact: bool,
    pub left_width: u16,
    pub left_collapsed: bool,
    pub right_width: u16,
    /// The views show the dock (a project or task is selected, not Explore, not a wide chat).
    pub dock_visible: bool,
    /// A panel is open in the dock, not only its rail.
    pub dock_open: bool,
}

impl Geometry {
    /// The page padding, which is also the gap between panels.
    pub fn pad(&self) -> f32 {
        page_padding(self.compact)
    }

    /// What the page takes whatever the panels' widths: padding and gaps, the dock's rail reserve
    /// and the collapsed sidebar's rail.
    fn fixed(&self) -> f32 {
        4. * self.pad()
            + if self.dock_visible { DOCK_RESERVE } else { 0. }
            + if self.left_collapsed { LEFT_RAIL } else { 0. }
    }

    fn left_body(&self) -> f32 {
        if self.left_collapsed { 0. } else { f32::from(self.left_width) }
    }

    /// The open dock's body, which takes room from the centre; nothing while it is closed.
    fn right_body(&self) -> f32 {
        if self.dock_visible && self.dock_open { f32::from(self.right_width) } else { 0. }
    }

    /// The same geometry with the panels cut to what the window holds (see the module docs).
    pub fn fitted(self) -> Geometry {
        let budget = (self.window_width - self.fixed() - CHAT_MIN).floor() as i32;
        let (left, right) = (self.left_body() as i32, self.right_body() as i32);
        let mut excess = left + right - budget;
        let cut_left = excess.clamp(0, (left - i32::from(panel::LEFT_MIN_WIDTH)).max(0));
        excess -= cut_left;
        let cut_right = excess.clamp(0, (right - i32::from(panel::MIN_WIDTH)).max(0));
        Geometry {
            left_width: (i32::from(self.left_width) - cut_left) as u16,
            right_width: (i32::from(self.right_width) - cut_right) as u16,
            ..self
        }
    }

    /// The width the screens have between the sidebar and the dock, even below `CHAT_MIN`.
    pub fn center_width(&self) -> f32 {
        self.window_width - self.fixed() - self.left_body() - self.right_body()
    }

    /// The width of the page: the window width, since the dock rail now lives inside the NSH
    /// views (`DockRail.tsx`) and the host no longer draws or reserves a right overlay rail.
    pub fn page_width(&self) -> f32 {
        self.window_width
    }

    /// The dock no longer floats. Keep the `right_floating` layout payload field for compatibility.
    pub fn right_floating(&self) -> bool {
        false
    }
}

