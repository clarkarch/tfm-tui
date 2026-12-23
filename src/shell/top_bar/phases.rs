//! Framework-only visual phases and the input gate.

use crate::fs::breadcrumbs::CrumbKind;
use crate::panes::layout::PaneSide;
use std::cell::Cell;
use std::rc::Rc;

/// The visual phase of one navigation button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NavPhase {
    /// Disabled, pointer outside.
    DisabledResting,
    /// Disabled, pointer over.
    DisabledHovered,
    /// Enabled, pointer outside.
    EnabledResting,
    /// Enabled, pointer over.
    EnabledHovered,
}

/// Whether the pointer is over one navigation button, the hover axis of
/// [`NavPhase`]. A two-variant state keeps the shared phase table free of a
/// second boolean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hover {
    /// The pointer is elsewhere.
    Resting,
    /// The pointer is over the button.
    Hovered,
}

impl Hover {
    const fn of(hovered: bool) -> Self {
        if hovered { Self::Hovered } else { Self::Resting }
    }
}

impl NavPhase {
    pub(super) const fn with_enabled(self, enabled: bool) -> Self {
        Self::of(enabled, Hover::of(self.hovered()))
    }

    pub(super) const fn with_hovered(self, hovered: bool) -> Self {
        Self::of(self.enabled(), Hover::of(hovered))
    }

    /// The one phase table both setters share.
    const fn of(enabled: bool, hovered: Hover) -> Self {
        match (enabled, hovered) {
            (false, Hover::Resting) => Self::DisabledResting,
            (false, Hover::Hovered) => Self::DisabledHovered,
            (true, Hover::Resting) => Self::EnabledResting,
            (true, Hover::Hovered) => Self::EnabledHovered,
        }
    }

    pub(super) const fn enabled(self) -> bool {
        matches!(self, Self::EnabledResting | Self::EnabledHovered)
    }

    pub(super) const fn hovered(self) -> bool {
        matches!(self, Self::DisabledHovered | Self::EnabledHovered)
    }
}

/// The visual phase of one ordinary button or crumb.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ButtonPhase {
    /// Pointer outside.
    Resting,
    /// Pointer over.
    Hovered,
}

/// The toolbar phase projected for the global key router.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ToolbarPhase {
    /// No toolbar control owns input.
    Off,
    /// The path editor owns typing.
    PathEditor,
    /// The sort popup owns the cursor.
    SortMenu,
    /// The search box owns typing.
    Search,
}

/// Framework-only input gate so the key closure knows the toolbar phase.
///
/// One adapter is shared by both panes, because the toolbar mode lives in the
/// shell state rather than in a pane. The phase is owned by the bar that last
/// opened a control: an inactive bar only ever syncs `Off`, and it must not
/// clear the active bar's phase. `owner` is that one owner, so no second
/// boolean has to stand for it.
#[derive(Debug, Clone)]
pub(crate) struct ToolbarInputAdapter {
    phase: Rc<Cell<ToolbarPhase>>,
    owner: Rc<Cell<Option<PaneSide>>>,
}

impl ToolbarInputAdapter {
    pub(crate) fn new() -> Self {
        Self { phase: Rc::new(Cell::new(ToolbarPhase::Off)), owner: Rc::new(Cell::new(None)) }
    }

    /// Whether a toolbar control currently owns input.
    pub(crate) fn is_active(&self) -> bool {
        self.phase.get() != ToolbarPhase::Off
    }

    /// Whether the path editor currently owns typing.
    pub(crate) fn path_editor(&self) -> bool {
        self.phase.get() == ToolbarPhase::PathEditor
    }

    /// Whether the search box currently owns typing.
    pub(crate) fn search(&self) -> bool {
        self.phase.get() == ToolbarPhase::Search
    }

    /// Project one bar's phase. A non-`Off` phase claims ownership; `Off` only
    /// clears it when this bar is the owner, so the inactive bar syncing with no
    /// toolbar cannot wipe the active bar's live control.
    pub(super) fn set(&self, side: PaneSide, phase: ToolbarPhase) {
        match phase {
            ToolbarPhase::Off => {
                if self.owner.get() == Some(side) {
                    self.phase.set(ToolbarPhase::Off);
                    self.owner.set(None);
                }
            }
            ToolbarPhase::PathEditor | ToolbarPhase::SortMenu | ToolbarPhase::Search => {
                self.phase.set(phase);
                self.owner.set(Some(side));
            }
        }
    }
}

/// The emphasis of one mounted crumb: the current location is lit, every
/// parent is muted. Set once at rebuild and read by every color path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CrumbEmphasis {
    /// The current location's own crumb, directory or virtual.
    Current,
    /// A parent crumb: the Home/Root base or a middle segment.
    Parent,
}

impl CrumbEmphasis {
    /// The emphasis for one crumb kind.
    ///
    /// The current location's own crumb is lit; every ancestor stays muted.
    pub(super) const fn of(kind: CrumbKind) -> Self {
        match kind {
            CrumbKind::Current | CrumbKind::Virtual => Self::Current,
            CrumbKind::Base | CrumbKind::Segment => Self::Parent,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::NavPhase;

    #[test]
    fn the_two_phase_setters_agree_on_every_combination() {
        let phases =
            [NavPhase::DisabledResting, NavPhase::DisabledHovered, NavPhase::EnabledResting, NavPhase::EnabledHovered];
        for phase in phases {
            for enabled in [false, true] {
                let next = phase.with_enabled(enabled);
                assert_eq!(next.enabled(), enabled, "the enabled setter takes its axis");
                assert_eq!(next.hovered(), phase.hovered(), "the enabled setter keeps hover");
            }
            for hovered in [false, true] {
                let next = phase.with_hovered(hovered);
                assert_eq!(next.enabled(), phase.enabled(), "the hover setter keeps enabled");
                assert_eq!(next.hovered(), hovered, "the hover setter takes its axis");
            }
        }
    }
}
