//! The preview pane's state machine, debounce, worker, cache, and thumbnail handoff.
//!
//! ## States
//!
//! A target is `None`, one folder, or one file. The mounted body is `Empty`,
//! `Text`, `Markdown`, `Folder`, `Image`, `Message`, or `Loading`, each stamped
//! with the content key it shows. A notice that stands for no content leaves it
//! unstamped, so a later settle still repaints. A read is `Idle`, `Debounced`,
//! or `Pending`: the last is the phase after the debounce came due and before
//! its settle, when the delayed loading indicator may mount.
//!
//! ## Events
//!
//! `TargetChanged` bumps the generation, cancels both timers, and drops a
//! pending image owner while keeping the mounted widget. `DebounceDue`
//! enqueues one read on the one-worker pool and arms the loading timer.
//! `LoadingDue` mounts the indicator only for the current generation with a
//! real target. `ReadSettled` cancels the loading timer for the newest
//! generation and mounts it. `ThumbnailSettled` mounts pixels only for the
//! current generation. `ThemeChanged` restyles without a generation bump.
//!
//! ## Invariants
//!
//! - Only the newest generation may mount.
//! - A target change keeps the mounted widget until the new content is ready,
//!   so the pane never flashes empty.
//! - The loading indicator is visible only while a read for the current target
//!   is pending and has outlived the delay; a settle always replaces it.
//! - A settle whose content key matches the mounted key changes nothing.
//! - A theme change restyles the mounted text and never bumps the generation.
//! - The Markdown style changes only the mounted widget, never the read, the
//!   generation, or the content key.
//! - A hidden preview resolves no target and arms no timer.
//! - One worker reads at most one file at a time; a blocked read is settled by
//!   its generation, not aborted.

use super::{RuntimeEvent, ShellLayout, ShellRuntime, ThumbnailDecision};
use crate::browser::Focus;
use crate::config::preview::{InfoMode, MarkdownStyle};
use crate::config::{TransparentBg, UiStyle};
use crate::fs::listing::{Entry, EntryAccess, EntryKind};
use crate::fs::location::Location;
use crate::preview::{ContentKey, FOLDER_CAP};
use crate::theme::{Color, ResolvedTheme};
use crate::work::{Priority, WorkPool};
use opentui::prelude::{App, AppProxy, ScrollAction};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

mod render;
mod state;

use render::{details_text, markdown_with_wrap, preview_wrap};
pub(super) use state::PreviewState;

/// Whether the mounted preview is a denied message for a real file.
fn preview_denied(target: &crate::preview::PreviewTarget, content: Option<&crate::preview::PreviewContent>) -> bool {
    matches!(target, crate::preview::PreviewTarget::File(_))
        && matches!(
            content,
            Some(crate::preview::PreviewContent::Unreadable { reason }) if reason.contains("Permission denied")
        )
}

/// The debounce before a newly focused item is read.
const DEBOUNCE: Duration = Duration::from_millis(60);

/// The opaque surface behind a preview image, or `None` when the transparent
/// canvas should show the terminal background through it.
fn preview_image_background(
    transparent_bg: TransparentBg,
    ui_style: UiStyle,
    resolved: &ResolvedTheme,
) -> Option<Color> {
    if transparent_bg == TransparentBg::Force {
        return None;
    }
    Some(match ui_style {
        UiStyle::Solid => resolved.surface_raised,
        UiStyle::Outline => crate::shell::theme_adapter::canvas_color(resolved, TransparentBg::Off),
    })
}

/// One background preview read.
struct PreviewJob {
    generation: u64,
    target: crate::preview::PreviewTarget,
    /// The archive index cache shared with the browser, when the backend has one.
    archives: Option<Arc<crate::fs::archive::ArchiveIndexCache>>,
    /// Set when a newer target supersedes this read.
    cancel: Arc<AtomicBool>,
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
    cancel: &AtomicBool,
) -> (ContentKey, crate::preview::PreviewContent) {
    use crate::preview::{PreviewContent, PreviewTarget, SudoRead, TEXT_HEAD, read_file};
    let privileged = &SudoRead;
    match target {
        PreviewTarget::None => {
            (ContentKey::unstat(Path::new(""), 0), PreviewContent::Unreadable { reason: "No selection.".to_owned() })
        }
        PreviewTarget::File(path) => read_file(path, TEXT_HEAD, privileged, archives, cancel),
        PreviewTarget::Folder(path) if crate::fs::archive::scheme::is_archive_address(path) => {
            read_file(path, TEXT_HEAD, privileged, archives, cancel)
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

/// Whether a cached key still names the entry's current bytes.
///
/// A names-only listing carries no size or mtime, so nothing can prove the
/// cache is current: the caller schedules a read instead of mounting stale
/// content.
fn cached_key_is_current(entry: Option<&Entry>, key: &ContentKey) -> bool {
    let Some(entry) = entry else {
        return true;
    };
    if entry.size.is_none() && entry.modified.is_none() {
        return false;
    }
    if entry.size.is_some_and(|size| size != key.size()) {
        return false;
    }
    if let Some(modified) = entry.modified {
        let stamp = modified.duration_since(std::time::UNIX_EPOCH).ok();
        if stamp != key.modified() {
            return false;
        }
    }
    true
}

/// The preview settings that differ between the running state and one loaded config.
///
/// `previous` is the config loaded last, so a runtime toggle the file never
/// changed survives an unrelated edit.
pub(super) fn config_changes(
    state: &super::ShellState,
    previous: Option<&crate::config::Config>,
    config: &crate::config::Config,
) -> Vec<crate::config::writer::ConfigChange> {
    use crate::config::writer::ConfigChange;
    let mut changes = Vec::new();
    if state.preview_width() != config.preview.width() {
        changes.push(ConfigChange::PreviewWidth(config.preview.width()));
    }
    let previous_enabled = previous.map(|previous| previous.preview.enabled());
    if let Some(enabled) = super::reload::merged_toggle(
        super::reload::Toggle { live: state.preview_open(), wanted: config.preview.enabled() },
        previous_enabled,
    ) {
        changes.push(ConfigChange::PreviewEnabled(enabled));
    }
    if state.preview_wrap() != config.preview.wrap() {
        changes.push(ConfigChange::PreviewWrap(config.preview.wrap()));
    }
    if state.preview_line_numbers() != config.preview.line_numbers() {
        changes.push(ConfigChange::PreviewLineNumbers(config.preview.line_numbers()));
    }
    if state.preview_markdown_style() != config.preview.markdown_style() {
        changes.push(ConfigChange::PreviewMarkdownStyle(config.preview.markdown_style()));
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
    if state.preview_entry_style() != config.preview.entry_style() {
        changes.push(ConfigChange::PreviewEntryStyle(config.preview.entry_style()));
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
    let (key, content) = read_target(&job.target, job.archives.as_deref(), &job.cancel);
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
    fn preview_pool(&mut self) -> Option<Arc<WorkPool<PreviewJob>>> {
        if self.preview.pool.is_none() {
            self.preview.pool = WorkPool::try_new(1, Arc::new(processor)).ok().map(Arc::new);
        }
        self.preview.pool.clone()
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
            self.preview.cancel_timers(app);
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
            self.preview.debounce_timer = Some(app.set_timeout(DEBOUNCE, move |_| {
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
        if !cached_key_is_current(self.entry_at(&path), &key) {
            return false;
        }
        self.mount_preview_content(app, &key, &content);
        true
    }

    /// One debounce came due.
    pub(super) fn preview_due(&mut self, app: &App, generation: u64) {
        if !self.preview.accepts(generation) || self.preview.target.is_none() {
            return;
        }
        self.preview.debounce_timer = None;
        let archives = self.listing_backend.archive_cache();
        let cancel = self.preview.cancel.clone().unwrap_or_default();
        let job =
            PreviewJob { generation, target: self.preview.target.clone(), archives, cancel, proxy: self.proxy.clone() };
        let Some(pool) = self.preview_pool() else {
            self.push_error(app, "Couldn't start the preview reader.");
            return;
        };
        pool.enqueue(job, Priority::Visible(0), Duration::ZERO);
        // The read is on the pool now, so a slow one shows the eye after the
        // shared loading delay. A fast settle cancels this timer.
        let proxy = self.proxy.clone();
        let delay = Duration::from_millis(u64::from(self.state.loading_delay_ms()));
        self.preview.loading_timer = Some(app.set_timeout(delay, move |_| {
            let _ = proxy.send(RuntimeEvent::PreviewLoadingDue { generation });
        }));
    }

    /// The loading delay expired for one generation.
    ///
    /// A stale generation or a target that resolved to nothing never mounts
    /// the indicator. Showing it clears the mounted identity: the loading body
    /// has no content key, so its settle must mount instead of matching a
    /// stale key and leaving the eye stuck.
    pub(super) fn preview_loading_due(&mut self, generation: u64) {
        // An armed timer is the proof that the read is still pending. A settle
        // that runs after the timer fired but before this event dispatches
        // retires the field, so the late event is dropped instead of parking
        // the eye on a read that already finished.
        if self.preview.loading_timer.is_none() || !self.preview.loading_is_current(generation) {
            return;
        }
        self.preview.loading_timer = None;
        self.view.preview_mut().show_loading();
        self.present_preview_icons();
        self.preview.mounted = None;
    }

    /// Retries the current passive read once after any successful authorization.
    pub(in crate::shell::runtime) fn preview_retry_after_grant(&mut self, app: &App) {
        if !self.state.preview_open() {
            return;
        }
        let Some(path) = self.preview.target.path().map(ToOwned::to_owned) else {
            return;
        };
        let _ = path;
        if !matches!(self.preview.target, crate::preview::PreviewTarget::File(_)) {
            return;
        }
        if !preview_denied(&self.preview.target, self.preview.content.as_ref().map(|(_, content)| content)) {
            return;
        }
        self.preview.cancel_timers(app);
        self.preview.generation = self.preview.generation.wrapping_add(1);
        if let Some(cancel) = self.preview.cancel.take() {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.preview.cancel = Some(Arc::new(AtomicBool::new(false)));
        self.preview.mounted = None;
        let generation = self.preview.generation;
        self.preview_due(app, generation);
    }

    /// One read settled.
    pub(super) fn preview_settled(&mut self, app: &App, outcome: &crate::preview::PreviewOutcome) {
        let settle = self.preview.accept(outcome);
        if settle == Settle::Stale {
            return;
        }
        // A current settle always retires the pending indicator, whether it
        // mounts new content or only restamps the same key.
        self.preview.cancel_timers(app);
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
            PreviewContent::Text { head } => self.mount_text_body(app, key, &head.text, head.truncated),
            PreviewContent::Markdown { text, truncated } => match self.state.preview_markdown_style() {
                MarkdownStyle::Rendered => {
                    let markdown = markdown_with_wrap(app, text, self.state.preview_wrap());
                    self.view.preview_mut().show_markdown(app, &markdown);
                    self.preview.mounted = Some(Mounted::Markdown(key.clone()));
                    self.view.preview_mut().reset_scroll();
                }
                MarkdownStyle::Source => self.mount_text_body(app, key, text, *truncated),
            },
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

    /// Paint one text head with the gutter and the viewport padding.
    ///
    /// Both the plain-text body and Markdown source mode mount through here:
    /// the source is the same capped head, highlighted by the Markdown grammar
    /// through [`crate::preview::code_filetype`].
    fn mount_text_body(&mut self, app: &App, key: &ContentKey, source: &str, truncated: bool) {
        let wrap = self.state.preview_wrap();
        // Pad a short, complete body so the gutter and scrollbar run
        // to the bottom of the viewport. A truncated head already
        // overflows, and a wrapped line only makes the estimate taller,
        // so padding by logical lines is the safe direction.
        let rows = usize::from(self.preview_body_size().1);
        let lines = source.split('\n').count();
        let padding = if truncated { 0 } else { rows.saturating_sub(lines) };
        let mut text = source.to_owned();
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
        for line in folder.lines(self.state.preview_entry_style(), self.state.preview_tree_style()) {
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
        let layout = self.state.layout();
        layout.preview_content_size(
            viewport,
            self.state.terminal_space(),
            self.state.ui_style(),
            self.state.preview_header_rows(),
            self.view.notice_rows(),
        )
    }

    /// Mount preview pixels over the pane surface so a transparent image
    /// cannot show a terminal-background square through its alpha hole.
    fn mount_preview_image(&mut self, pixels: &crate::thumbs::ThumbnailPixels) -> bool {
        let fit = self.thumbs.image_fit();
        let raster_generation = self.icon_runtime.generation();
        let shade = self.icon_runtime.scrim_shade();
        let mode = self.state.icons().mode();
        let background =
            preview_image_background(self.state.transparent_bg(), self.state.ui_style(), &self.published_theme);
        let flattened = background.map(|background| pixels.flattened(background));
        let source = flattened.as_ref().unwrap_or(pixels);
        let image = self.view.preview_mut().image_mut();
        self.icon_runtime.apply_protocol(image, mode);
        image.set_scrim_shade(shade);
        if image.mount_thumbnail(source, fit, raster_generation).is_ok() {
            self.view.preview_mut().show_image();
            return true;
        }
        false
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
        if self.mount_preview_image(pixels) {
            self.preview.thumbnail = Some(key.clone());
        }
    }

    /// Re-mount the visible preview thumbnail after the scrim shade or the
    /// pane surface changed.
    ///
    /// The pixels come from the unshaded cache; only the mounted copy carries
    /// the new shade and surface, so changes never rewrite the shared cache.
    pub(super) fn remount_preview_thumbnail(&mut self) {
        let Some(key) = self.preview.thumbnail.clone() else {
            return;
        };
        let Some(pixels) = self.thumbs.cached_pixels(&key) else {
            return;
        };
        let _ = self.mount_preview_image(&pixels);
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
    ///
    /// Folder rows and Markdown re-mount from the cached content, so a style
    /// change never re-reads the file and never bumps the generation.
    pub(super) fn refresh_preview(&mut self, app: &App) {
        self.paint_preview_info();
        let wrap = self.state.preview_wrap();
        let numbers = self.state.preview_line_numbers();
        self.view.preview_mut().set_wrap(app, wrap);
        self.view.preview_mut().set_line_numbers(numbers);
        let Some((key, content)) = self.preview.content.clone() else {
            return;
        };
        match &content {
            crate::preview::PreviewContent::Folder(folder) => self.mount_folder(app, &key, folder),
            crate::preview::PreviewContent::Markdown { .. } => self.mount_preview_content(app, &key, &content),
            _ => {}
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
        let details_line = details.then(|| {
            details_text(
                &path,
                folder,
                facts,
                self.preview.content.as_ref().map(|(_, content)| content),
                self.state.size_units(),
            )
        });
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

#[cfg(test)]
mod tests {
    use super::{cached_key_is_current, preview_image_background, resolve_target, scroll_action};
    use crate::config::{TransparentBg, UiStyle};
    use crate::fs::listing::{Entry, EntryAccess, EntryKind};
    use crate::fs::location::Location;
    use crate::keys::action::Action;
    use crate::preview::{ContentKey, PreviewTarget};
    use crate::theme::{TerminalThemeInput, ThemeSettings, resolve};
    use opentui::prelude::ScrollAction;
    use std::path::{Path, PathBuf};

    #[test]
    fn a_preview_image_flattens_onto_the_pane_surface_except_under_force() {
        let resolved = *resolve(&ThemeSettings::default(), &TerminalThemeInput::new())
            .expect("the default theme resolves")
            .theme();

        assert_eq!(
            preview_image_background(TransparentBg::Off, UiStyle::Solid, &resolved),
            Some(resolved.surface_raised),
            "solid off paints the preview pane surface"
        );
        assert_eq!(
            preview_image_background(TransparentBg::Off, UiStyle::Outline, &resolved),
            Some(crate::shell::theme_adapter::canvas_color(&resolved, TransparentBg::Off)),
            "outline off paints the workspace canvas behind the preview"
        );
        assert_eq!(
            preview_image_background(TransparentBg::Force, UiStyle::Solid, &resolved),
            None,
            "force keeps alpha so the terminal background shows through"
        );
    }

    fn entry(size: Option<u64>, modified: Option<std::time::SystemTime>) -> Entry {
        Entry {
            path: PathBuf::from("/a"),
            name: "a".into(),
            kind: EntryKind::File,
            access: EntryAccess::Unknown,
            size,
            modified,
            executable: false,
        }
    }

    #[test]
    fn a_names_only_entry_cannot_revalidate_a_cached_preview() {
        let key = ContentKey::unstat(Path::new("/a"), 1024);
        assert!(!cached_key_is_current(Some(&entry(None, None)), &key), "nothing proves the cache is current");
        assert!(cached_key_is_current(Some(&entry(Some(0), None)), &key), "a matching size revalidates");
        assert!(!cached_key_is_current(Some(&entry(Some(5), None)), &key), "a different size does not");
        assert!(cached_key_is_current(None, &key), "an entry the listing does not own keeps the cache");
    }

    #[test]
    fn only_a_denied_file_preview_retries_after_grant() {
        let file = PreviewTarget::File(PathBuf::from("/root/a.txt"));
        let denied = crate::preview::PreviewContent::Unreadable { reason: "Permission denied.".to_owned() };
        let missing = crate::preview::PreviewContent::Unreadable { reason: "The file is gone.".to_owned() };
        assert!(super::preview_denied(&file, Some(&denied)));
        assert!(!super::preview_denied(&file, Some(&missing)));
        assert!(!super::preview_denied(&PreviewTarget::Folder(PathBuf::from("/root")), Some(&denied)));
        assert!(!super::preview_denied(&PreviewTarget::None, Some(&denied)));
    }

    #[test]
    fn fence_languages_are_distinct_filetypes() {
        let text = "```rust\nfn main() {}\n```\n```rs\n```\n~~~python\n~~~\n```\n";
        assert_eq!(super::render::fence_languages(text), vec!["rust".to_owned(), "python".to_owned()]);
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
