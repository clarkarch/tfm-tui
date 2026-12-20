//! Read-only accessors for the context-menu document.

use super::{ContextMenuSettings, ContextWarning, CustomCommand, CustomCommandId, MenuLayout, Submenu, SubmenuId};

impl ContextMenuSettings {
    /// Whether menus are enabled.
    #[must_use]
    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    /// Whether rows show icons.
    #[must_use]
    pub const fn show_icons(&self) -> bool {
        self.show_icons
    }

    /// Whether labels carry the item count.
    #[must_use]
    pub const fn label_counts(&self) -> bool {
        self.label_counts
    }

    /// Whether shortcut hints show.
    #[must_use]
    pub const fn show_shortcuts(&self) -> bool {
        self.show_shortcuts
    }

    /// Whether the target header shows.
    #[must_use]
    pub const fn show_header(&self) -> bool {
        self.show_header
    }

    /// Whether the customize row shows.
    #[must_use]
    pub const fn show_customize_row(&self) -> bool {
        self.show_customize_row
    }

    /// Whether type-ahead filters.
    #[must_use]
    pub const fn type_ahead(&self) -> bool {
        self.type_ahead
    }

    /// Whether reordering animates.
    #[must_use]
    pub const fn animate_reorder(&self) -> bool {
        self.animate_reorder
    }

    /// The reorder duration.
    #[must_use]
    pub const fn reorder_ms(&self) -> u16 {
        self.reorder_ms
    }

    /// The layout.
    #[must_use]
    pub const fn layout(&self) -> &MenuLayout {
        &self.layout
    }

    /// The layout for mutation.
    pub fn layout_mut(&mut self) -> &mut MenuLayout {
        &mut self.layout
    }

    /// The submenus.
    #[must_use]
    pub fn submenus(&self) -> &[Submenu] {
        &self.submenus
    }

    /// The submenus for mutation.
    pub fn submenus_mut(&mut self) -> &mut [Submenu] {
        &mut self.submenus
    }

    /// Removes every submenu.
    #[cfg(test)]
    pub fn clear_submenus(&mut self) {
        self.submenus.clear();
    }

    /// The custom commands.
    #[must_use]
    pub fn commands(&self) -> &[CustomCommand] {
        &self.commands
    }

    /// One command by session id.
    #[must_use]
    pub fn command(&self, id: CustomCommandId) -> Option<&CustomCommand> {
        self.commands.iter().find(|command| command.session == id)
    }

    /// One submenu by session id.
    #[must_use]
    pub fn submenu(&self, id: SubmenuId) -> Option<&Submenu> {
        self.submenus.iter().find(|submenu| submenu.session == id)
    }

    /// The parse warnings.
    #[must_use]
    pub fn warnings(&self) -> &[ContextWarning] {
        &self.warnings
    }
}
