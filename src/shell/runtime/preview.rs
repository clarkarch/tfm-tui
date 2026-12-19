//! The preview pane's state machine, debounce, worker, cache, and thumbnail handoff.
//!
//! ## States
//!
//! A target is `None`, one folder, or one file. The mounted body is `Empty`,
//! `Text`, `Markdown`, `Folder`, `Image`, or `Message`, each stamped with the
//! content key it shows. A notice that stands for no content leaves it
//! unstamped, so a later settle still repaints.
//!
//! ## Events
//!
//! `TargetChanged` bumps the generation, cancels the debounce, and drops a
//! pending image owner while keeping the mounted widget. `DebounceDue`
//! enqueues one read on the one-worker pool. `ReadSettled` mounts only the
//! newest generation. `ThumbnailSettled` mounts pixels only for the current
//! generation. `ThemeChanged` restyles without a generation bump.
//!
//! ## Invariants
//!
//! - Only the newest generation may mount.
//! - A target change keeps the mounted widget until the new content is ready,
//!   so the pane never flashes empty.
//! - A settle whose content key matches the mounted key changes nothing.
//! - A theme change restyles the mounted text and never bumps the generation.
//! - A hidden preview resolves no target and arms no timer.
//! - One worker reads at most one file at a time; a blocked read is settled by
//!   its generation, not aborted.

use super::{RuntimeEvent, ShellLayout, ShellRuntime, ThumbnailDecision};
use crate::browser::Focus;
use crate::config::preview::InfoMode;
use crate::fs::listing::{Entry, EntryAccess, EntryKind};
use crate::fs::location::Location;
use crate::preview::{ContentKey, FOLDER_CAP};
use crate::work::{Priority, WorkPool};
use opentui::app::TimerId;
use opentui::prelude::{App, AppProxy, ScrollAction};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The debounce before a newly focused item is read.
const DEBOUNCE: Duration = Duration::from_millis(60);

/// One background preview read.
struct PreviewJob {
    generation: u64,
    target: crate::preview::PreviewTarget,
    /// The archive index cache shared with the browser, when the backend has one.
    archives: Option<Arc<crate::fs::archive::ArchiveIndexCache>>,
    proxy: AppProxy,
}

/// One mounted body identity. The widgets live in the view adapter.
#[derive(Debug)]
enum Mounted {
    Text(ContentKey),
    Markdown(ContentKey),
    Folder(ContentKey),
    Image(ContentKey),
    Message(ContentKey),
}

impl Mounted {
    fn key(&self) -> &ContentKey {
        match self {
            Self::Text(key) | Self::Markdown(key) | Self::Folder(key) | Self::Image(key) | Self::Message(key) => key,
        }
    }
}

/// The result of one settle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Settle {
    /// An older generation.
    Stale,
    /// The same content is already mounted.
    SameKey,
    /// Replace the body.
    Mount,
}

/// The preview pane's live state.
pub(super) struct PreviewState {
    target: crate::preview::PreviewTarget,
    generation: u64,
    timer: Option<TimerId>,
    pool: Option<Arc<WorkPool<PreviewJob>>>,
    mounted: Option<Mounted>,
    content: Option<(ContentKey, crate::preview::PreviewContent)>,
    thumbnail: Option<crate::thumbs::ThumbnailKey>,
    cells: (u16, u16),
}

impl PreviewState {
    pub(super) const fn new() -> Self {
        Self {
            target: crate::preview::PreviewTarget::None,
            generation: 0,
            timer: None,
            pool: None,
            mounted: None,
            content: None,
            thumbnail: None,
            cells: (0, 0),
        }
    }

    /// Whether one generation is the current one.
    const fn accepts(&self, generation: u64) -> bool {
        generation == self.generation
    }

    /// The current generation, for a mounted runtime test.
    #[cfg(test)]
    pub(super) const fn generation(&self) -> u64 {
        self.generation
    }

    /// The target the shared preview currently follows, for a mounted test.
    #[cfg(test)]
    pub(super) fn target_path(&self) -> Option<&Path> {
        self.target.path()
    }

    /// The newest read's key, for a mounted runtime test.
    #[cfg(test)]
    pub(super) fn content_key(&self) -> Option<&ContentKey> {
        self.content.as_ref().map(|(key, _)| key)
    }

    /// Accept one settle: stamp the cache and decide whether to mount.
    fn accept(&mut self, outcome: &crate::preview::PreviewOutcome) -> Settle {
        if !self.accepts(outcome.generation) {
            return Settle::Stale;
        }
        let same = self.mounted.as_ref().is_some_and(|mounted| mounted.key() == &outcome.key);
        self.content = Some((outcome.key.clone(), outcome.content.clone()));
        if same { Settle::SameKey } else { Settle::Mount }
    }

    /// Adopt one target, reporting whether it changed.
    fn set_target(&mut self, target: crate::preview::PreviewTarget) -> bool {
        if self.target == target {
            return false;
        }
        self.target = target;
        self.generation = self.generation.wrapping_add(1);
        self.thumbnail = None;
        true
    }

    /// Stop the worker and drop queued reads.
    pub(super) fn shutdown(&mut self) {
        if let Some(mut pool) = self.pool.take()
            && let Some(pool) = Arc::get_mut(&mut pool)
        {
            pool.shutdown();
        }
    }
}

/// The target one preview resolves from the browser facts.
fn resolve_target(
    open: bool,
    focused: Option<(&Path, bool)>,
    selection_len: usize,
    location: &Location,
) -> crate::preview::PreviewTarget {
    use crate::preview::PreviewTarget;
    if !open || selection_len > 1 {
        return PreviewTarget::None;
    }
    if let Some((path, is_dir)) = focused {
        return if is_dir { PreviewTarget::Folder(path.to_owned()) } else { PreviewTarget::File(path.to_owned()) };
    }
    match location {
        Location::Directory(path) => PreviewTarget::Folder(path.clone()),
        Location::Recent | Location::Starred | Location::Archive { .. } => PreviewTarget::None,
    }
}

/// Read one target on the worker.
fn read_target(
    target: &crate::preview::PreviewTarget,
    archives: Option<&crate::fs::archive::ArchiveIndexCache>,
) -> (ContentKey, crate::preview::PreviewContent) {
    use crate::preview::{PreviewContent, PreviewTarget, SudoRead, TEXT_HEAD, read_file};
    match target {
        PreviewTarget::None => {
            (ContentKey::unstat(Path::new(""), 0), PreviewContent::Unreadable { reason: "No selection.".to_owned() })
        }
        PreviewTarget::File(path) => read_file(path, TEXT_HEAD, &SudoRead, archives),
        PreviewTarget::Folder(path) if crate::fs::archive::scheme::is_archive_address(path) => {
            read_file(path, TEXT_HEAD, &SudoRead, archives)
        }
        PreviewTarget::Folder(path) => match crate::sys::stat::lstat(path) {
            Ok(stat) => {
                let key = ContentKey::from_stat(path, &stat, FOLDER_CAP);
                match crate::preview::folder::read_folder(path, FOLDER_CAP) {
                    Ok(folder) => (key, PreviewContent::Folder(folder)),
                    Err(_) => (key, PreviewContent::Unreadable { reason: "The folder can't be read.".to_owned() }),
                }
            }
            Err(error) => {
                let reason = if error == rustix::io::Errno::NOENT {
                    "The folder is gone.".to_owned()
                } else {
                    "The folder can't be read.".to_owned()
                };
                (ContentKey::unstat(path, FOLDER_CAP), PreviewContent::Unreadable { reason })
            }
        },
    }
}

/// The preview settings that differ between the running state and one loaded config.
pub(super) fn config_changes(
    state: &super::ShellState,
    config: &crate::config::Config,
) -> Vec<crate::config::writer::ConfigChange> {
    use crate::config::writer::ConfigChange;
    let mut changes = Vec::new();
    if state.preview_width() != config.preview.width() {
        changes.push(ConfigChange::PreviewWidth(config.preview.width()));
    }
    if state.preview_open() != config.preview.enabled() {
        changes.push(ConfigChange::PreviewEnabled(config.preview.enabled()));
    }
    if state.preview_wrap() != config.preview.wrap() {
        changes.push(ConfigChange::PreviewWrap(config.preview.wrap()));
    }
    if state.preview_line_numbers() != config.preview.line_numbers() {
        changes.push(ConfigChange::PreviewLineNumbers(config.preview.line_numbers()));
    }
    if state.preview_info() != config.preview.info() {
        changes.push(ConfigChange::PreviewInfo(config.preview.info()));
    }
    if state.preview_info_details() != config.preview.info_details() {
        changes.push(ConfigChange::PreviewInfoDetails(config.preview.info_details()));
    }
    if state.preview_divider() != config.preview.divider() {
        changes.push(ConfigChange::PreviewDivider(config.preview.divider()));
    }
    if state.preview_folder_style() != config.preview.folder_style() {
        changes.push(ConfigChange::PreviewFolderStyle(config.preview.folder_style()));
    }
    if state.preview_folder_summary() != config.preview.folder_summary() {
        changes.push(ConfigChange::PreviewFolderSummary(config.preview.folder_summary()));
    }
    if state.preview_tree_style() != config.preview.tree_style() {
        changes.push(ConfigChange::PreviewTreeStyle(config.preview.tree_style()));
    }
    if state.preview_tree_connector_color() != config.preview.tree_connector_color() {
        changes.push(ConfigChange::PreviewTreeConnectorColor(config.preview.tree_connector_color()));
    }
    if state.preview_folder_icons() != config.preview.folder_icons() {
        changes.push(ConfigChange::PreviewFolderIcons(config.preview.folder_icons()));
    }
    changes
}

#[allow(clippy::needless_pass_by_value, reason = "the work pool processor takes the job by value")]
fn processor(job: PreviewJob) {
    let generation = job.generation;
    let (key, content) = read_target(&job.target, job.archives.as_deref());
    let _ = job.proxy.send(RuntimeEvent::PreviewSettled(Box::new(crate::preview::PreviewOutcome {
        generation,
        key,
        content,
    })));
}

/// The scroll action one key maps to while the preview owns focus.
pub(super) fn scroll_action(action: crate::keys::action::Action) -> Option<ScrollAction> {
    use crate::keys::action::Action;
    match action {
        Action::MoveUp => Some(ScrollAction::Up),
        Action::MoveDown => Some(ScrollAction::Down),
        Action::PageUp => Some(ScrollAction::PageUp),
        Action::PageDown => Some(ScrollAction::PageDown),
        Action::MoveFirst => Some(ScrollAction::Top),
        Action::MoveLast => Some(ScrollAction::Bottom),
        _ => None,
    }
}

impl ShellRuntime {
    fn preview_pool(&mut self) -> Arc<WorkPool<PreviewJob>> {
        self.preview.pool.get_or_insert_with(|| Arc::new(WorkPool::new(1, Arc::new(processor)))).clone()
    }

    /// The visible listing entry one path names, when the listing owns it.
    fn entry_at(&self, path: &Path) -> Option<&Entry> {
        self.active_pane().tabs.browser().visible_entries().into_iter().find(|entry| entry.path == path)
    }

    /// The browser facts one preview resolves from.
    ///
    /// The listing already knows the kind, so a stat only runs for a path the
    /// listing does not own (a search hit or a just-navigated entry).
    fn focused_target(&self) -> Option<(PathBuf, bool)> {
        let Focus::Entry { path, .. } = self.active_pane().tabs.browser().focus() else {
            return None;
        };
        let listed = self.entry_at(path).map(|entry| entry.kind);
        let folder = match listed {
            Some(kind) => {
                matches!(kind, EntryKind::Directory | EntryKind::Symlink(crate::fs::listing::SymlinkKind::Directory))
            }
            None => crate::sys::stat::stat(path).is_ok_and(|stat| crate::sys::stat::is_dir(&stat)),
        };
        Some((path.clone(), folder))
    }

    /// Resolve the target and schedule a read only when it changed.
    pub(super) fn sync_preview(&mut self, app: &App) {
        let focused = if self.state.preview_open() { self.focused_target() } else { None };
        let target = resolve_target(
            self.state.preview_open(),
            focused.as_ref().map(|(path, folder)| (path.as_path(), *folder)),
            self.active_pane_mut().tabs.browser().selection().len(),
            self.active_pane_mut().tabs.browser().location(),
        );
        let changed = self.preview.set_target(target);
        if changed {
            if let Some(timer) = self.preview.timer.take() {
                app.cancel_timer(timer);
            }
            self.thumbs.clear_preview_slot();
        }
        if self.preview.target.is_none() {
            if changed || self.preview.mounted.is_none() {
                self.mount_preview_notice("No preview.", None);
            }
            return;
        }
        if changed {
            // Returning to a target whose bytes are still cached mounts at
            // once, without a read.
            if self.mount_cached_preview(app) {
                self.paint_preview_info();
                return;
            }
            let generation = self.preview.generation;
            let proxy = self.proxy.clone();
            self.preview.timer = Some(app.set_timeout(DEBOUNCE, move |_| {
                let _ = proxy.send(RuntimeEvent::PreviewDue { generation });
            }));
        }
    }

    /// Mount the one cached outcome when it still names this target's bytes.
    fn mount_cached_preview(&mut self, app: &App) -> bool {
        let Some(path) = self.preview.target.path().map(Path::to_owned) else {
            return false;
        };
        let Some((key, content)) = self.preview.content.clone() else {
            return false;
        };
        if key.path() != path {
            return false;
        }
        if let Some(entry) = self.entry_at(&path) {
            if entry.size.is_some_and(|size| size != key.size()) {
                return false;
            }
            if let Some(modified) = entry.modified {
                let stamp = modified.duration_since(std::time::UNIX_EPOCH).ok();
                if stamp != key.modified() {
                    return false;
                }
            }
        }
        self.mount_preview_content(app, &key, &content);
        true
    }

    /// One debounce came due.
    pub(super) fn preview_due(&mut self, _app: &App, generation: u64) {
        if !self.preview.accepts(generation) || self.preview.target.is_none() {
            return;
        }
        self.preview.timer = None;
        let archives = self.listing_backend.archive_cache();
        let job = PreviewJob { generation, target: self.preview.target.clone(), archives, proxy: self.proxy.clone() };
        let pool = self.preview_pool();
        pool.enqueue(job, Priority::Visible(0), Duration::ZERO);
    }

    /// One read settled.
    pub(super) fn preview_settled(&mut self, app: &App, outcome: &crate::preview::PreviewOutcome) {
        let settle = self.preview.accept(outcome);
        if settle != Settle::Mount {
            return;
        }
        self.mount_preview_content(app, &outcome.key, &outcome.content);
        self.paint_preview_info();
    }

    /// Paint one settled content into the view.
    fn mount_preview_content(&mut self, app: &App, key: &ContentKey, content: &crate::preview::PreviewContent) {
        use crate::preview::PreviewContent;
        match content {
            PreviewContent::Text { head } => {
                let wrap = self.state.preview_wrap();
                // Pad a short, complete body so the gutter and scrollbar run
                // to the bottom of the viewport. A truncated head already
                // overflows, and a wrapped line only makes the estimate taller,
                // so padding by logical lines is the safe direction.
                let rows = usize::from(self.preview_body_size().1);
                let lines = head.text.split('\n').count();
                let padding = if head.truncated { 0 } else { rows.saturating_sub(lines) };
                let mut text = head.text.clone();
                if padding > 0 {
                    if !text.ends_with('\n') {
                        text.push('\n');
                    }
                    text.push_str(&"\n".repeat(padding.saturating_sub(1)));
                }
                let code = opentui::widget::Code::new(app)
                    .set_code(text)
                    .filetype(crate::preview::code_filetype(key.path()))
                    .line_numbers(false)
                    .wrap(preview_wrap(wrap));
                let numbers = opentui::widget::LineNumbers::new(app, &code);
                numbers.show_line_numbers(self.state.preview_line_numbers());
                numbers.fg(crate::shell::theme_adapter::to_open_color(self.published_theme.text_faint));
                self.view.preview_mut().show_text(app, &code, &numbers);
                self.preview.mounted = Some(Mounted::Text(key.clone()));
                self.view.preview_mut().reset_scroll();
            }
            PreviewContent::Markdown { text, .. } => {
                let markdown = markdown_with_wrap(app, text, self.state.preview_wrap());
                self.view.preview_mut().show_markdown(app, &markdown);
                self.preview.mounted = Some(Mounted::Markdown(key.clone()));
                self.view.preview_mut().reset_scroll();
            }
            PreviewContent::Folder(folder) => {
                self.mount_folder(app, key, folder);
            }
            PreviewContent::Image => {
                self.view.preview_mut().show_image();
                self.preview.mounted = Some(Mounted::Image(key.clone()));
                self.request_preview_thumbnail();
            }
            PreviewContent::Binary => self.mount_preview_message_key(key, "Binary file"),
            PreviewContent::Empty => self.mount_preview_message_key(key, "Empty file"),
            PreviewContent::Unreadable { reason } => self.mount_preview_message_key(key, reason),
        }
    }

    /// Paint folder rows with the current style and entry icons.
    fn mount_folder(&mut self, app: &App, key: &ContentKey, folder: &crate::preview::FolderPreview) {
        use crate::shell::preview_view::{FolderRowSpec, FolderTone};
        let icons = self.state.icons();
        let folder_surface = self.state.folder_icons();
        let entry_icons = self.state.preview_folder_icons();
        let catalog = if entry_icons { crate::icons::catalog::Catalog::embedded().ok() } else { None };
        let mut rows: Vec<FolderRowSpec> = folder
            .summary_lines(self.state.preview_folder_summary())
            .into_iter()
            .map(|text| FolderRowSpec { prefix: String::new(), text, tone: FolderTone::Muted, recipe: None })
            .collect();
        for line in folder.lines(self.state.preview_folder_style(), self.state.preview_tree_style()) {
            let recipe = if entry_icons {
                catalog.as_ref().and_then(|catalog| {
                    super::icons::classify_entry(catalog, &line.name, line.folder, folder_surface, icons)
                })
            } else {
                None
            };
            rows.push(FolderRowSpec {
                prefix: line.prefix,
                text: line.label,
                tone: if line.folder { FolderTone::Folder } else { FolderTone::File },
                recipe,
            });
        }
        self.view.preview_mut().show_folder_rows(app, &rows, self.state.preview_tree_connector_color());
        self.preview.mounted = Some(Mounted::Folder(key.clone()));
        self.view.preview_mut().reset_scroll();
        self.present_preview_icons();
    }

    /// Paint one message and stamp its key.
    fn mount_preview_message_key(&mut self, key: &ContentKey, text: &str) {
        self.mount_preview_notice(text, Some(key));
    }

    /// Paint one notice and stamp the mounted body.
    ///
    /// A notice that stands in for content carries that content's key. One
    /// with no target or no key leaves the body unstamped, so a later settle
    /// still repaints instead of matching a stale key.
    fn mount_preview_notice(&mut self, text: &str, key: Option<&ContentKey>) {
        self.view.preview_mut().show_message(text);
        self.view.preview_mut().reset_scroll();
        self.preview.mounted = key.map(|key| Mounted::Message(key.clone()));
    }

    /// Ask the thumbnail owner table for the preview raster.
    fn request_preview_thumbnail(&mut self) {
        let crate::preview::PreviewTarget::File(path) = &self.preview.target else {
            return;
        };
        let Ok(stat) = crate::sys::stat::stat(path) else {
            return;
        };
        let Some(size) = u64::try_from(stat.st_size).ok() else {
            return;
        };
        let entry = Entry {
            path: path.clone(),
            name: path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default().into(),
            kind: EntryKind::File,
            access: EntryAccess::Unknown,
            size: Some(size),
            modified: crate::sys::stat::modified_time(&stat),
            executable: false,
        };
        let cells = self.preview_body_size();
        let generation = self.preview.generation;
        match self.thumbs.decide_preview(&entry, cells, generation) {
            ThumbnailDecision::Ready { key, pixels, .. } => {
                self.preview_thumbnail_ready(&key, &pixels, generation);
            }
            ThumbnailDecision::Pending { .. } => {}
            ThumbnailDecision::Icon => {
                let key = self.preview.mounted.as_ref().map(|mounted| mounted.key().clone());
                self.mount_preview_notice("No image preview.", key.as_ref());
            }
        }
    }

    /// The preview body size in cells.
    fn preview_body_size(&self) -> (u16, u16) {
        let viewport = self.state.viewport();
        let layout = ShellLayout::calculate(
            viewport,
            self.state.sidebar_width(),
            self.state.preview_open(),
            self.state.preview_width(),
            self.state.terminal().height(),
        );
        layout.preview_content_size(
            viewport,
            self.state.terminal_space(),
            self.state.ui_style(),
            self.state.preview_header_rows(),
            self.view.notice_rows(),
        )
    }

    /// One preview thumbnail settled.
    pub(super) fn preview_thumbnail_ready(
        &mut self,
        key: &crate::thumbs::ThumbnailKey,
        pixels: &Arc<crate::thumbs::ThumbnailPixels>,
        generation: u64,
    ) {
        if !self.preview.accepts(generation) {
            return;
        }
        let fit = self.thumbs.image_fit();
        let raster_generation = self.icon_runtime.generation();
        let shade = self.icon_runtime.scrim_shade();
        let image = self.view.preview_mut().image_mut();
        image.set_scrim_shade(shade);
        let mounted = image.mount_thumbnail(pixels, fit, raster_generation);
        if mounted.is_ok() {
            self.preview.thumbnail = Some(key.clone());
            self.view.preview_mut().show_image();
        }
    }

    /// Re-mount the visible preview thumbnail after the scrim shade changed.
    ///
    /// The pixels come from the unshaded cache; only the mounted copy carries
    /// the new shade, so the scrim never rewrites the shared cache.
    pub(super) fn remount_preview_thumbnail(&mut self) {
        let Some(key) = self.preview.thumbnail.clone() else {
            return;
        };
        let Some(pixels) = self.thumbs.cached_pixels(&key) else {
            return;
        };
        let fit = self.thumbs.image_fit();
        let raster_generation = self.icon_runtime.generation();
        let shade = self.icon_runtime.scrim_shade();
        let image = self.view.preview_mut().image_mut();
        image.set_scrim_shade(shade);
        if image.mount_thumbnail(&pixels, fit, raster_generation).is_ok() {
            self.view.preview_mut().show_image();
        }
    }

    /// One preview thumbnail failed; say so instead of leaving a blank slot.
    ///
    /// The failure carries no content key, so the notice leaves the body
    /// unstamped and a later settle for the same key repaints.
    pub(super) fn preview_thumbnail_failed(&mut self) {
        self.preview.thumbnail = None;
        self.mount_preview_notice("No image preview.", None);
    }

    /// Repaint the header and the mounted body after a settings change.
    pub(super) fn refresh_preview(&mut self, app: &App) {
        self.paint_preview_info();
        let wrap = self.state.preview_wrap();
        let numbers = self.state.preview_line_numbers();
        self.view.preview_mut().set_wrap(app, wrap);
        self.view.preview_mut().set_line_numbers(numbers);
        if let Some((key, crate::preview::PreviewContent::Folder(folder))) = self.preview.content.clone() {
            self.mount_folder(app, &key, &folder);
        }
    }

    /// Repaint the header lines from the target and the live settings.
    pub(super) fn paint_preview_info(&mut self) {
        use crate::preview::HeaderFacts;
        let mode = self.state.preview_info();
        if matches!(mode, InfoMode::None) {
            self.view.preview_mut().show_info(&crate::shell::preview_view::InfoPaint::default());
            return;
        }
        let Some(path) = self.preview.target.path().map(Path::to_owned) else {
            self.view.preview_mut().show_info(&crate::shell::preview_view::InfoPaint {
                name: Some("Preview"),
                divider: self.state.preview_divider(),
                ..crate::shell::preview_view::InfoPaint::default()
            });
            return;
        };
        let facts = HeaderFacts::of(&path);
        let folder = facts.is_some_and(|facts| facts.folder)
            || matches!(self.preview.target, crate::preview::PreviewTarget::Folder(_));
        let name =
            path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
        let name = if folder { format!("{name}/") } else { name };
        let details = self.state.preview_info_details();
        let divider = self.state.preview_divider();
        let name_line = matches!(mode, InfoMode::Name | InfoMode::Both).then(|| name.clone());
        let path_line = match mode {
            InfoMode::Path => Some(path.display().to_string()),
            InfoMode::Both => path.parent().map(|parent| parent.display().to_string()),
            InfoMode::Name | InfoMode::None => None,
        };
        let details_line = details
            .then(|| details_text(&path, folder, facts, self.preview.content.as_ref().map(|(_, content)| content)));
        self.view.preview_mut().show_info(&crate::shell::preview_view::InfoPaint {
            name: name_line.as_deref(),
            path: path_line.as_deref(),
            details: details_line.as_deref(),
            divider,
        });
    }

    /// Route one scroll action to the preview body.
    pub(super) fn scroll_preview(&mut self, action: ScrollAction) {
        self.view.preview_mut().scroll(action);
    }

    /// Apply the region size and header budget to the mounted preview.
    pub(super) fn layout_preview(&mut self, layout: ShellLayout) {
        let header = self.state.preview_header_rows();
        let notice = self.view.notice_rows();
        self.view.preview_mut().apply_layout(
            layout,
            self.state.viewport(),
            self.state.terminal_space(),
            self.state.ui_style(),
            header,
            notice,
        );
        // A changed cell box re-plans a mounted image, and nothing else.
        let cells = self.preview_body_size();
        if cells != self.preview.cells {
            self.preview.cells = cells;
            if matches!(self.preview.mounted, Some(Mounted::Image(_))) {
                self.request_preview_thumbnail();
            }
        }
    }
}

/// Build a Markdown body whose fences and tables follow the preview wrap mode.
///
/// Markdown's prose wraps at the widget width, which `PreviewView` sets from the
/// same mode. Fences are code blocks, so each fence language gets a renderer
/// that builds the code view with the configured wrap.
fn markdown_with_wrap(app: &App, text: &str, wrap: crate::browser::geometry::WrapMode) -> opentui::widget::Markdown {
    use opentui::prelude::Widget;
    let native = preview_wrap(wrap);
    let mut markdown =
        opentui::widget::Markdown::new(app).prose_wrap(native).table_options(opentui::widget::MarkdownTableOptions {
            wrap: Some(native),
            ..opentui::widget::MarkdownTableOptions::default()
        });
    for language in fence_languages(text) {
        markdown = markdown.code_block_renderer(&language, move |block| {
            Some(
                opentui::widget::Code::new(block.app)
                    .set_code(block.code)
                    .filetype(block.language)
                    .wrap(native)
                    .focusable(false)
                    .as_any(),
            )
        });
    }
    markdown.set_markdown(text.to_owned())
}

/// The distinct fence languages of one Markdown source, as filetypes.
fn fence_languages(text: &str) -> Vec<String> {
    let mut languages: Vec<String> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        let Some(rest) = trimmed.strip_prefix("```").or_else(|| trimmed.strip_prefix("~~~")) else {
            continue;
        };
        let Some(info) = rest.split_whitespace().next() else {
            continue;
        };
        if let Some(language) = opentui::syntax::filetype_for_info_string(info)
            && !languages.contains(&language)
        {
            languages.push(language);
        }
    }
    languages
}

/// Map the configured wrap mode onto the fork's text wrap.
fn preview_wrap(mode: crate::browser::geometry::WrapMode) -> opentui::prelude::WrapMode {
    match mode {
        crate::browser::geometry::WrapMode::None => opentui::prelude::WrapMode::None,
        crate::browser::geometry::WrapMode::Char => opentui::prelude::WrapMode::Char,
        crate::browser::geometry::WrapMode::Word => opentui::prelude::WrapMode::Word,
    }
}

/// One muted details line for the header.
fn details_text(
    path: &Path,
    folder: bool,
    facts: Option<crate::preview::HeaderFacts>,
    content: Option<&crate::preview::PreviewContent>,
) -> String {
    if folder {
        let count = match content {
            Some(crate::preview::PreviewContent::Folder(folder)) => folder.summary.total,
            _ => 0,
        };
        return format!("Folder · {count} items");
    }
    let kind = crate::preview::kind_label(path, folder);
    let size = facts.map_or_else(String::new, |facts| crate::shell::list::human_bytes(facts.size));
    let modified = facts.and_then(|facts| facts.modified).map_or_else(String::new, |modified| {
        crate::shell::list::format_modified(Some(modified), std::time::SystemTime::now())
    });
    let parts: Vec<&str> =
        [kind, size.as_str(), modified.as_str()].into_iter().filter(|part| !part.is_empty()).collect();
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::{Mounted, PreviewState, Settle, resolve_target, scroll_action};
    use crate::fs::location::Location;
    use crate::keys::action::Action;
    use crate::preview::{ContentKey, PreviewContent, PreviewOutcome, PreviewTarget};
    use opentui::prelude::ScrollAction;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    fn key(name: &str) -> ContentKey {
        ContentKey::new(PathBuf::from(name), Some(Duration::from_secs(1)), 10, 64)
    }

    fn outcome(generation: u64, key: ContentKey) -> PreviewOutcome {
        PreviewOutcome { generation, key, content: PreviewContent::Binary }
    }

    #[test]
    fn fence_languages_are_distinct_filetypes() {
        let text = "```rust\nfn main() {}\n```\n```rs\n```\n~~~python\n~~~\n```\n";
        assert_eq!(super::fence_languages(text), vec!["rust".to_owned(), "python".to_owned()]);
    }

    #[test]
    fn a_hidden_target_or_a_multi_selection_resolves_nothing() {
        let dir = Location::Directory(PathBuf::from("/tmp/x"));
        assert_eq!(resolve_target(false, Some((Path::new("/a"), false)), 0, &dir), PreviewTarget::None);
        assert_eq!(resolve_target(true, Some((Path::new("/a"), false)), 2, &dir), PreviewTarget::None);
        assert_eq!(
            resolve_target(true, Some((Path::new("/a"), false)), 1, &dir),
            PreviewTarget::File(PathBuf::from("/a"))
        );
        assert_eq!(
            resolve_target(true, Some((Path::new("/a"), true)), 0, &dir),
            PreviewTarget::Folder(PathBuf::from("/a"))
        );
        assert_eq!(resolve_target(true, None, 0, &dir), PreviewTarget::Folder(PathBuf::from("/tmp/x")));
        assert_eq!(resolve_target(true, None, 0, &Location::Recent), PreviewTarget::None);
    }

    #[test]
    fn a_stale_settle_is_dropped_and_a_same_key_settle_does_not_remount() {
        let mut state = PreviewState::new();
        assert!(state.set_target(PreviewTarget::File(PathBuf::from("a.txt"))));
        assert_eq!(state.generation, 1);
        assert!(!state.set_target(PreviewTarget::File(PathBuf::from("a.txt"))), "the same target schedules nothing");
        let first = key("a.txt");
        assert_eq!(state.accept(&outcome(0, first.clone())), Settle::Stale, "an old generation never mounts");
        assert_eq!(state.accept(&outcome(1, first.clone())), Settle::Mount);
        state.mounted = Some(Mounted::Text(first.clone()));
        assert_eq!(state.accept(&outcome(1, first.clone())), Settle::SameKey);
        assert_eq!(state.accept(&outcome(1, key("b.txt"))), Settle::Mount);
        assert_eq!(
            state.content.as_ref().map(|(key, _)| key.clone()),
            Some(key("b.txt")),
            "the cache holds the newest read"
        );
    }

    #[test]
    fn a_target_change_bumps_the_generation_and_clears_the_thumbnail() {
        let mut state = PreviewState::new();
        state.thumbnail = Some(crate::thumbs::ThumbnailKey::new(
            PathBuf::from("a.png"),
            None,
            10,
            crate::thumbs::ThumbnailBox::clamped(2, 2),
            crate::thumbs::ThumbnailKind::Image,
        ));
        assert!(state.set_target(PreviewTarget::File(PathBuf::from("b.png"))));
        assert!(state.thumbnail.is_none(), "a pending image owner is cleared");
        assert_eq!(state.generation, 1);
    }

    #[test]
    fn preview_keys_map_to_scroll_actions_and_other_keys_do_not() {
        assert_eq!(scroll_action(Action::MoveUp), Some(ScrollAction::Up));
        assert_eq!(scroll_action(Action::MoveDown), Some(ScrollAction::Down));
        assert_eq!(scroll_action(Action::PageUp), Some(ScrollAction::PageUp));
        assert_eq!(scroll_action(Action::PageDown), Some(ScrollAction::PageDown));
        assert_eq!(scroll_action(Action::MoveFirst), Some(ScrollAction::Top));
        assert_eq!(scroll_action(Action::MoveLast), Some(ScrollAction::Bottom));
        assert_eq!(scroll_action(Action::Open), None);
    }
}
