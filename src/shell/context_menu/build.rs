//! Building one menu from the frozen inputs.

use super::{
    BuiltinCommand, ContextMenu, ContextMenuSettings, MenuCommand, MenuRow, MenuSurface, MenuTargets, PathBuf,
};

/// The builder inputs.
pub struct Build<'a> {
    /// The config document.
    pub document: &'a ContextMenuSettings,
    /// The key bindings for shortcut hints.
    pub bindings: &'a crate::keys::config::KeyConfig,
    /// The surface.
    pub surface: MenuSurface,
    /// The frozen targets.
    pub targets: MenuTargets,
    /// The clicked item.
    pub clicked: Option<PathBuf>,
    /// Whether the clicked item is a directory.
    pub clicked_dir: bool,
    /// The target header.
    pub title: String,
    /// The pointer anchor.
    pub anchor: (u16, u16),
    /// The viewport.
    pub viewport: (u16, u16),
    /// The clipboard item count.
    pub clipboard_len: usize,
    /// Whether the target is read-only, as an archive member is.
    pub read_only: bool,
}

/// The built menu plus its unfiltered rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltMenu {
    /// The menu.
    pub menu: ContextMenu,
    /// Every built row before filtering.
    pub all_rows: Vec<MenuRow>,
}

impl ContextMenu {
    /// Builds one menu from the frozen inputs.
    #[must_use]
    pub fn build(input: Build<'_>) -> BuiltMenu {
        let mut menu = ContextMenu {
            document: input.document.clone(),
            bindings: input.bindings.clone(),
            surface: input.surface,
            targets: input.targets,
            clicked: input.clicked,
            clicked_dir: input.clicked_dir,
            title: input.title.clone(),
            anchor: input.anchor,
            viewport: input.viewport,
            clipboard_len: input.clipboard_len,
            read_only: input.read_only,
            rows: Vec::new(),
            all_rows: None,
            selected: None,
            submenu: None,
            filter: String::new(),
        };
        let entries = input.document.layout().surface(input.surface);
        let mut rows = menu.entry_rows(entries);
        if input.document.show_header() && !input.title.is_empty() {
            // The view paints the target header itself, above these rows.
        }
        // The header text is painted by the view; rows start with the blank below it.
        if rows.iter().all(|row| !row.actionable()) {
            rows.retain(|row| !matches!(row, MenuRow::Divider | MenuRow::Blank));
            rows.push(MenuRow::Command {
                command: MenuCommand::Builtin(BuiltinCommand::NoActions),
                label: "No Actions".to_owned(),
                icon: String::new(),
                shortcut: None,
                danger: false,
                enabled: false,
                reason: None,
            });
        }
        if let Some(last) = rows.last()
            && matches!(last, MenuRow::Divider)
        {
            let _ = rows.pop();
        }
        if input.document.show_customize_row() {
            if !rows.is_empty() {
                rows.push(MenuRow::Divider);
            }
            rows.push(menu.command_row(BuiltinCommand::Customize));
        }
        menu.all_rows = Some(rows.clone());
        menu.rows = rows;
        BuiltMenu { all_rows: menu.all_rows.clone().unwrap_or_default(), menu }
    }
}
