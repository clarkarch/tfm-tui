//! Framework-only visual phases and the input gate.

use crate::fs::breadcrumbs::CrumbKind;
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

impl NavPhase {
    pub(super) const fn with_enabled(self, enabled: bool) -> Self {
        match (enabled, self.hovered()) {
            (false, false) => Self::DisabledResting,
            (false, true) => Self::DisabledHovered,
            (true, false) => Self::EnabledResting,
            (true, true) => Self::EnabledHovered,
        }
    }

    pub(super) const fn with_hovered(self, hovered: bool) -> Self {
        match (self.enabled(), hovered) {
            (false, false) => Self::DisabledResting,
            (false, true) => Self::DisabledHovered,
            (true, false) => Self::EnabledResting,
            (true, true) => Self::EnabledHovered,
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
#[derive(Debug, Clone)]
pub(crate) struct ToolbarInputAdapter {
    phase: Rc<Cell<ToolbarPhase>>,
}

impl ToolbarInputAdapter {
    pub(super) fn new() -> Self {
        Self { phase: Rc::new(Cell::new(ToolbarPhase::Off)) }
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

    pub(super) fn set(&self, phase: ToolbarPhase) {
        self.phase.set(phase);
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
