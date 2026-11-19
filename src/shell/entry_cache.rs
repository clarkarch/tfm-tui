//! Per-entry role and rendered label cache for the file views.
//!
//! Roles and truncated labels are pure functions of the entry name and the
//! label geometry, so they are computed once per entry instead of on every
//! keypress and hover sync. The cache clears when the geometry changes or
//! the listing is replaced.

use crate::browser::geometry::BrowserLayout;
use crate::fs::listing::{Entry, EntryKind};
use crate::icons::catalog::Catalog;
use crate::shell::label;
use opentui::prelude::App;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;

/// One cached role and rendered label, keyed by entry path.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Cached {
    name: OsString,
    kind: EntryKind,
    role: String,
    label: String,
}

/// The role and label cache for one file view.
#[derive(Debug, Default)]
pub(crate) struct EntryCache {
    entries: BTreeMap<PathBuf, Cached>,
}

impl EntryCache {
    /// Drop every cached entry, after a geometry or listing change.
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }

    /// The role and rendered label for one entry at one label width.
    pub(crate) fn get(
        &mut self,
        app: &App,
        entry: &Entry,
        width: u16,
        layout: BrowserLayout,
        catalog: Option<&Catalog>,
    ) -> (String, String) {
        if let Some(cached) = self.entries.get(&entry.path)
            && cached.name == entry.name
            && cached.kind == entry.kind
        {
            return (cached.role.clone(), cached.label.clone());
        }
        let role = catalog.map_or_else(|| "generic-file".to_owned(), |catalog| catalog.role_id_for_entry(entry));
        let label = label::render(app, &entry.name, width, layout);
        self.entries.insert(
            entry.path.clone(),
            Cached { name: entry.name.clone(), kind: entry.kind, role: role.clone(), label: label.clone() },
        );
        (role, label)
    }
}
