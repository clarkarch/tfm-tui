//! Rendering the context-menu document back to TOML and menu tokens.

use super::{ContextMenuSettings, MenuSurface};
use toml::Value;

impl ContextMenuSettings {
    /// Serializes the layout for one surface.
    #[must_use]
    pub fn layout_tokens(&self, surface: MenuSurface) -> Vec<String> {
        self.layout.surface(surface).iter().map(|entry| entry.token(self)).collect()
    }

    /// Serializes the document back to a TOML table.
    #[must_use]
    pub fn to_toml(&self) -> toml::Table {
        let mut table = toml::Table::new();
        table.insert("enabled".to_owned(), Value::Boolean(self.enabled));
        table.insert("show-icons".to_owned(), Value::Boolean(self.show_icons));
        table.insert("show-shortcuts".to_owned(), Value::Boolean(self.show_shortcuts));
        table.insert("label-counts".to_owned(), Value::Boolean(self.label_counts));
        table.insert("show-header".to_owned(), Value::Boolean(self.show_header));
        table.insert("show-customize-row".to_owned(), Value::Boolean(self.show_customize_row));
        table.insert("type-ahead".to_owned(), Value::Boolean(self.type_ahead));
        table.insert("animate-reorder".to_owned(), Value::Boolean(self.animate_reorder));
        table.insert("reorder-ms".to_owned(), Value::Integer(i64::from(self.reorder_ms)));
        let mut layout = toml::Table::new();
        for surface in MenuSurface::ALL {
            layout.insert(
                surface.key().to_owned(),
                Value::Array(self.layout_tokens(surface).into_iter().map(Value::String).collect()),
            );
        }
        table.insert("layout".to_owned(), Value::Table(layout));
        let rows = self
            .submenus
            .iter()
            .map(|submenu| {
                let mut row = toml::Table::new();
                row.insert("id".to_owned(), Value::String(submenu.id.clone()));
                row.insert("label".to_owned(), Value::String(submenu.label.clone()));
                row.insert("icon".to_owned(), Value::String(submenu.icon.clone()));
                if let Some(action) = submenu.action {
                    row.insert("action".to_owned(), Value::String(action.name().to_owned()));
                }
                row.insert("surfaces".to_owned(), Value::Array(surface_values(&submenu.surfaces)));
                row.insert(
                    "entries".to_owned(),
                    Value::Array(submenu.entries.iter().map(|entry| Value::String(entry.token(self))).collect()),
                );
                Value::Table(row)
            })
            .collect();
        table.insert("submenu".to_owned(), Value::Array(rows));
        let rows = self
            .commands
            .iter()
            .map(|command| {
                let mut row = toml::Table::new();
                row.insert("id".to_owned(), Value::String(command.id.clone()));
                row.insert("label".to_owned(), Value::String(command.label.clone()));
                row.insert("icon".to_owned(), Value::String(command.icon.clone()));
                row.insert("surfaces".to_owned(), Value::Array(surface_values(&command.surfaces)));
                row.insert("targets".to_owned(), Value::String(command.targets.as_str().to_owned()));
                row.insert("folder".to_owned(), Value::String(command.folder.as_str().to_owned()));
                row.insert("mode".to_owned(), Value::String(command.mode.as_str().to_owned()));
                row.insert("confirm".to_owned(), Value::Boolean(command.confirm));
                row.insert("refresh".to_owned(), Value::Boolean(command.refresh));
                row.insert("shell".to_owned(), Value::Boolean(command.shell));
                row.insert("timeout-ms".to_owned(), Value::Integer(i64::from(command.timeout_ms)));
                row.insert("run".to_owned(), Value::String(command.run.clone()));
                Value::Table(row)
            })
            .collect();
        table.insert("command".to_owned(), Value::Array(rows));
        table
    }
}

fn surface_values(surfaces: &[MenuSurface]) -> Vec<Value> {
    surfaces.iter().map(|surface| Value::String(surface.key().to_owned())).collect()
}
