//! The status bar content model and its one-line formatter.
//!
//! ## States
//!
//! [`StatusContent`] is either the live [`StatusSummary`] fallback or one
//! transient message with the generation that owns the bar. [`StatusModel`]
//! owns exactly one content state.
//!
//! ## Events
//!
//! - [`StatusEvent::SummaryChanged`] reports fresh runtime data. It is ignored
//!   while a transient is live.
//! - [`StatusEvent::TransientShown`] stamps a new generation and returns a
//!   deadline effect.
//! - [`StatusEvent::TransientExpired`] clears only the named navigation
//!   generation and falls back to the summary.
//! - [`StatusEvent::TransientCleared`] closes a live transient early.
//! - [`StatusEvent::ProgressUpdated`] shows or updates the live progress line.
//! - [`StatusEvent::ProgressTick`] advances its spinner frame.
//! - [`StatusEvent::ProgressFinished`] closes it.
//! - [`StatusEvent::SettingsChanged`] reformats the current content.
//!
//! ## Invariants
//!
//! - A transient never becomes the permanent summary.
//! - Only one message is live, and only a navigation generation can expire.
//! - Progress is live rather than timed: it arms no deadline and survives a
//!   summary change until its owner clears it.
//! - A drag outranks progress, and progress outranks a navigation transient.
//! - Expiry falls back to the summary so the next sync recomputes live data.
//! - A disabled bar still accepts summary updates.
//! - An all-content-off bar falls back to the location name.
//! - Truncation uses a right ellipsis and drops alignment to left first.

use super::label;
use crate::config::SizeUnits;
use crate::config::status_bar::{Alignment, CountStyle, StatusBarSettings};
use crate::text::{format_size, plural};
use opentui::prelude::App;

/// Which job the live progress line reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProgressStage {
    /// Reading one directory; the count of entries read so far.
    Reading {
        /// Entries read so far.
        entries: usize,
        /// The location display name the runtime resolved.
        location: String,
    },
    /// Walking one subtree; folders visited and hits so far.
    Walking {
        /// Directories visited so far.
        visited: usize,
        /// Matching entries found so far.
        hits: usize,
    },
    /// A full metadata pass.
    Stats,
}

impl ProgressStage {
    /// The line for one stage and spinner frame.
    fn text(&self, frame: u8) -> String {
        let glyph = crate::shell::runtime::spinner_frame(frame);
        match self {
            Self::Reading { entries, location } => format!("{glyph} Reading {location}… {entries} items"),
            Self::Walking { visited, hits } => format!("{glyph} Searching… {hits} matches in {visited} folders"),
            Self::Stats => format!("{glyph} Reading file details…"),
        }
    }
}

/// One navigation transient message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StatusMessage {
    /// A navigation is heading toward this folder name.
    Navigation {
        /// The target folder name.
        target: String,
    },
    /// A live pointer gesture is carrying this many items.
    Drag {
        /// The carried item count.
        count: u32,
    },
    /// A live job is making progress.
    Progress {
        /// What the job is doing and how far it got.
        stage: ProgressStage,
        /// The spinner frame index, stamped by the runtime.
        frame: u8,
    },
}

impl StatusMessage {
    fn text(&self) -> String {
        match self {
            Self::Navigation { target } => format!("→ {target}"),
            Self::Drag { count } => drag_text(*count),
            Self::Progress { stage, frame } => stage.text(*frame),
        }
    }

    /// How long the message lives, when it is timed at all.
    ///
    /// A drag stays until the gesture ends and progress stays until its owner
    /// finishes it, so neither has a deadline nor arms a timer.
    fn deadline_ms(&self, settings: StatusBarSettings) -> Option<u64> {
        match self {
            Self::Navigation { .. } => Some(u64::from(settings.transient_ms())),
            Self::Drag { .. } | Self::Progress { .. } => None,
        }
    }

    /// Whether the message is a drag count.
    const fn is_drag(&self) -> bool {
        matches!(self, Self::Drag { .. })
    }

    /// Whether the message is a progress line.
    const fn is_progress(&self) -> bool {
        matches!(self, Self::Progress { .. })
    }
}

/// The drag line for one carried count.
fn drag_text(count: u32) -> String {
    if count == 1 { "Dragging 1 item".to_owned() } else { format!("Dragging {count} items") }
}

/// Which text color the line should use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum StatusTone {
    /// The resting summary text.
    #[default]
    Summary,
    /// A brighter transient message.
    Transient,
}

/// The live bar content.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum StatusContent {
    /// The summary is recomputed from live state on every sync.
    #[default]
    Summary,
    /// One transient message owns the bar until it is cleared or its
    /// generation expires.
    Transient {
        /// The message text.
        message: StatusMessage,
        /// The generation that a timer must match to expire it.
        generation: u64,
    },
}

/// An event that may change the status content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StatusEvent {
    /// The runtime produced fresh summary data.
    SummaryChanged,
    /// Show one new transient message.
    TransientShown(StatusMessage),
    /// One transient timer came due.
    TransientExpired(u64),
    /// Close a live transient early.
    TransientCleared,
    /// Show or update the live progress line.
    ProgressUpdated(StatusMessage),
    /// Advance the spinner frame of a live progress line.
    ProgressTick(u8),
    /// Close a live progress line.
    ProgressFinished,
    /// Settings changed; the visible content should be reformatted.
    SettingsChanged,
}

/// An effect the runtime applies after a status transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatusEffect {
    /// Repaint the bar from live state.
    Repaint,
    /// Schedule the transient timeout for this generation.
    Deadline(u64),
}

/// The one owner of the bar content.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct StatusModel {
    content: StatusContent,
    generation: u64,
}

impl StatusModel {
    /// Create a summary-only model.
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// The current content.
    #[must_use]
    pub(crate) const fn content(&self) -> &StatusContent {
        &self.content
    }

    /// Whether the live content is a drag count.
    #[must_use]
    pub(crate) fn is_drag(&self) -> bool {
        matches!(&self.content, StatusContent::Transient { message, .. } if message.is_drag())
    }

    /// Whether the live content is a progress line.
    fn is_progress(&self) -> bool {
        matches!(&self.content, StatusContent::Transient { message, .. } if message.is_progress())
    }

    /// Apply one event and return its effects.
    ///
    /// The bar settings decide which messages are timed at all.
    pub(crate) fn transition(&mut self, event: StatusEvent, settings: StatusBarSettings) -> Vec<StatusEffect> {
        match event {
            // The summary is read from the live listing at paint time, and a
            // transient keeps priority, so a summary change needs no effect.
            StatusEvent::SummaryChanged => Vec::new(),
            StatusEvent::TransientShown(message) => {
                if self.is_progress() && matches!(message, StatusMessage::Navigation { .. }) {
                    self.generation = self.generation.saturating_add(1);
                    return Vec::new();
                }
                self.generation = self.generation.saturating_add(1);
                let deadline = message.deadline_ms(settings);
                self.content = StatusContent::Transient { message, generation: self.generation };
                deadline.map_or_else(|| vec![StatusEffect::Repaint], |_| vec![StatusEffect::Deadline(self.generation)])
            }
            StatusEvent::TransientExpired(generation) => {
                if matches!(
                    &self.content,
                    StatusContent::Transient {
                        message: StatusMessage::Navigation { .. },
                        generation: current,
                    } if *current == generation
                ) {
                    self.content = StatusContent::Summary;
                    vec![StatusEffect::Repaint]
                } else {
                    Vec::new()
                }
            }
            StatusEvent::TransientCleared => {
                if matches!(self.content, StatusContent::Transient { .. }) {
                    self.content = StatusContent::Summary;
                    vec![StatusEffect::Repaint]
                } else {
                    Vec::new()
                }
            }
            StatusEvent::ProgressUpdated(message) => match &self.content {
                StatusContent::Transient { message: live, .. } if live.is_drag() => Vec::new(),
                StatusContent::Transient { generation, .. } => {
                    self.content = StatusContent::Transient { message, generation: *generation };
                    vec![StatusEffect::Repaint]
                }
                StatusContent::Summary => {
                    self.content = StatusContent::Transient { message, generation: self.generation };
                    vec![StatusEffect::Repaint]
                }
            },
            StatusEvent::ProgressTick(frame) => {
                if let StatusContent::Transient { message: StatusMessage::Progress { frame: current, .. }, .. } =
                    &mut self.content
                {
                    *current = frame;
                    vec![StatusEffect::Repaint]
                } else {
                    Vec::new()
                }
            }
            StatusEvent::ProgressFinished => {
                if matches!(&self.content, StatusContent::Transient { message: StatusMessage::Progress { .. }, .. }) {
                    self.content = StatusContent::Summary;
                    vec![StatusEffect::Repaint]
                } else {
                    Vec::new()
                }
            }
            StatusEvent::SettingsChanged => vec![StatusEffect::Repaint],
        }
    }

    /// Format the current content for one bar width.
    ///
    /// A line wider than the content width is truncated at the right, which
    /// keeps the leading numbers, and loses its alignment before the cut.
    pub(crate) fn line(
        &self,
        app: &App,
        summary: &StatusSummary<'_>,
        settings: StatusBarSettings,
        size_units: SizeUnits,
        width: u16,
    ) -> (String, Alignment, StatusTone) {
        let (text, tone) = match self.content() {
            StatusContent::Transient { message, .. } => (message.text(), StatusTone::Transient),
            StatusContent::Summary => (format_summary(summary, settings, size_units), StatusTone::Summary),
        };
        if width == 0 {
            return (String::new(), Alignment::Left, tone);
        }
        if label::width_of(app, &text) <= u32::from(width) {
            return (text, settings.align(), tone);
        }
        (label::truncate_right(app, &text, width), Alignment::Left, tone)
    }
}

/// The live inputs for one summary line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StatusSummary<'a> {
    /// The number of selected entries.
    pub(crate) selected: usize,
    /// The selected byte sum.
    pub(crate) selected_bytes: u64,
    /// The visible entry total.
    pub(crate) total: usize,
    /// Selected folder count, or the visible folder count when nothing is selected.
    pub(crate) folders: usize,
    /// Selected file count, or the visible file count when nothing is selected.
    pub(crate) files: usize,
    /// Hidden entries in the open folder; `None` outside a real folder.
    pub(crate) hidden: Option<u64>,
    /// The live sort mode label.
    pub(crate) sort: &'a str,
    /// Whether the live sort is descending.
    pub(crate) descending: bool,
    /// The live view label.
    pub(crate) view: &'a str,
    /// The current location name.
    pub(crate) location: &'a str,
}

/// Turn one summary and its settings into a single line.
///
/// The content toggles append in a fixed order. An empty result falls back to
/// the location name so the bar is never a blank row.
#[must_use]
pub(crate) fn format_summary(
    summary: &StatusSummary<'_>,
    settings: StatusBarSettings,
    size_units: SizeUnits,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    match settings.count() {
        CountStyle::None => {}
        CountStyle::Selected => parts.push(format!("{} selected", summary.selected)),
        CountStyle::SelectedOfTotal => parts.push(format!("{} selected of {}", summary.selected, summary.total)),
    }
    if settings.count().shows() && settings.show_breakdown() {
        let breakdown = format!(", {}, {}", plural(summary.folders, "folder"), plural(summary.files, "file"));
        if let Some(last) = parts.last_mut() {
            last.push_str(&breakdown);
        }
    }
    if settings.show_size() && summary.selected > 0 {
        parts.push(format!("({})", format_size(summary.selected_bytes, size_units)));
    }
    if settings.show_hidden()
        && let Some(hidden) = summary.hidden
    {
        parts.push(format!("{hidden} hidden"));
    }
    if settings.show_sort() {
        parts.push(format!("{} {}", summary.sort, if summary.descending { '↓' } else { '↑' }));
    }
    if settings.show_view() {
        parts.push(summary.view.to_owned());
    }
    if parts.is_empty() { summary.location.to_owned() } else { parts.join(" ") }
}

#[cfg(test)]
mod tests {
    use super::{
        ProgressStage, StatusContent, StatusEffect, StatusEvent, StatusMessage, StatusModel, StatusSummary, StatusTone,
        format_summary,
    };
    use crate::config::SizeUnits;
    use crate::config::status_bar::{CountStyle, StatusBarSettings, StatusClick, StatusSurface};
    use crate::config::writer::ConfigChange;
    use opentui::testing::TestApp;

    fn summary() -> StatusSummary<'static> {
        StatusSummary {
            selected: 3,
            selected_bytes: 5120,
            total: 12,
            folders: 2,
            files: 1,
            hidden: Some(4),
            sort: "name",
            descending: false,
            view: "Grid",
            location: "Projects",
        }
    }

    fn bar() -> StatusBarSettings {
        StatusBarSettings::default()
    }

    fn enabled() -> StatusBarSettings {
        StatusBarSettings::default()
            .apply(&ConfigChange::StatusBarShowHidden(true))
            .apply(&ConfigChange::StatusBarShowBreakdown(true))
            .apply(&ConfigChange::StatusBarShowSort(true))
            .apply(&ConfigChange::StatusBarShowView(true))
    }

    #[test]
    fn the_default_line_keeps_the_selection_summary() {
        let compact = SizeUnits::Compact;
        assert_eq!(format_summary(&summary(), StatusBarSettings::default(), compact), "3 selected (5.0K)");
        assert_eq!(
            format_summary(
                &summary(),
                StatusBarSettings::default().apply(&ConfigChange::StatusBarCount(CountStyle::SelectedOfTotal)),
                compact
            ),
            "3 selected of 12 (5.0K)"
        );
        assert_eq!(
            format_summary(
                &summary(),
                StatusBarSettings::default().apply(&ConfigChange::StatusBarCount(CountStyle::None)),
                compact
            ),
            "(5.0K)"
        );
    }

    #[test]
    fn every_information_toggle_appends_its_own_part() {
        assert_eq!(
            format_summary(&summary(), enabled(), SizeUnits::Compact),
            "3 selected, 2 folders, 1 file (5.0K) 4 hidden name ↑ Grid"
        );
    }

    #[test]
    fn bytes_print_the_exact_sum() {
        let settings = StatusBarSettings::default();
        assert_eq!(format_summary(&summary(), settings, SizeUnits::Bytes), "3 selected (5120 B)");
        assert_eq!(format_summary(&summary(), settings, SizeUnits::Binary), "3 selected (5.0 KiB)");
        assert_eq!(format_summary(&summary(), settings, SizeUnits::Decimal), "3 selected (5.1 KB)");
    }

    #[test]
    fn an_empty_selection_formats_zero_counts_without_a_size() {
        let empty = StatusSummary { selected: 0, selected_bytes: 0, ..summary() };
        assert_eq!(format_summary(&empty, StatusBarSettings::default(), SizeUnits::Compact), "0 selected");
    }

    #[test]
    fn all_content_off_falls_back_to_the_location() {
        let settings = StatusBarSettings::default()
            .apply(&ConfigChange::StatusBarCount(CountStyle::None))
            .apply(&ConfigChange::StatusBarShowSize(false));
        assert!(!settings.has_content());
        assert_eq!(format_summary(&summary(), settings, SizeUnits::Compact), "Projects");
    }

    #[test]
    fn a_transient_overlays_and_reclaims_the_summary() {
        let mut model = StatusModel::new();
        let effects = model
            .transition(StatusEvent::TransientShown(StatusMessage::Navigation { target: "Target".to_owned() }), bar());
        assert_eq!(effects, vec![StatusEffect::Deadline(1)]);
        model.transition(StatusEvent::SummaryChanged, bar());
        assert_eq!(
            model.content(),
            &StatusContent::Transient {
                message: StatusMessage::Navigation { target: "Target".to_owned() },
                generation: 1
            }
        );

        assert_eq!(model.transition(StatusEvent::TransientExpired(1), bar()), vec![StatusEffect::Repaint]);
        assert_eq!(model.content(), &StatusContent::Summary);
    }

    #[test]
    fn an_older_generation_cannot_expire_a_newer_message() {
        let mut model = StatusModel::new();
        model.transition(StatusEvent::TransientShown(StatusMessage::Navigation { target: "One".to_owned() }), bar());
        model.transition(StatusEvent::TransientShown(StatusMessage::Navigation { target: "Two".to_owned() }), bar());

        assert_eq!(model.transition(StatusEvent::TransientExpired(1), bar()), Vec::new());
        assert!(matches!(
            model.content(),
            StatusContent::Transient { message: StatusMessage::Navigation { target }, .. } if target == "Two"
        ));
        assert_eq!(model.transition(StatusEvent::TransientExpired(2), bar()), vec![StatusEffect::Repaint]);
    }

    #[test]
    fn clearing_an_absent_transient_does_nothing() {
        let mut model = StatusModel::new();
        assert_eq!(model.transition(StatusEvent::TransientCleared, bar()), Vec::new());
    }

    #[test]
    fn a_long_line_truncates_at_the_right_and_drops_to_left() {
        let app = TestApp::new(120, 24);
        let model = StatusModel::new();
        let settings =
            StatusBarSettings::default().apply(&ConfigChange::StatusBarAlign(crate::config::Alignment::Center));
        let (text, align, tone) = model.line(&app, &summary(), settings, SizeUnits::Compact, 8);
        assert_eq!(text, "3 selec…");
        assert_eq!(align, crate::config::Alignment::Left);
        assert_eq!(tone, StatusTone::Summary);
        assert!(crate::shell::label::width_of(&app, &text) <= 8);
    }

    #[test]
    fn settings_keep_every_other_key() {
        let settings = enabled()
            .apply(&ConfigChange::StatusBarClick(StatusClick::ClearSelection))
            .apply(&ConfigChange::StatusBarSurface(StatusSurface::Raised))
            .apply(&ConfigChange::StatusBarCount(CountStyle::Selected));
        assert_eq!(settings.click(), StatusClick::ClearSelection);
        assert_eq!(settings.surface(), StatusSurface::Raised);
        assert_eq!(settings.count(), CountStyle::Selected);
    }

    fn progress(stage: ProgressStage) -> StatusMessage {
        StatusMessage::Progress { stage, frame: 0 }
    }

    fn reading(entries: usize, location: &str) -> ProgressStage {
        ProgressStage::Reading { entries, location: location.to_owned() }
    }

    fn live_generation(model: &StatusModel) -> u64 {
        match model.content() {
            StatusContent::Transient { generation, .. } => *generation,
            StatusContent::Summary => panic!("expected a live message"),
        }
    }

    fn live_progress(model: &StatusModel) -> (&ProgressStage, u8) {
        match model.content() {
            StatusContent::Transient { message: StatusMessage::Progress { stage, frame }, .. } => (stage, *frame),
            other => panic!("expected live progress, got {other:?}"),
        }
    }

    #[test]
    fn a_progress_update_starts_a_live_message_without_a_deadline() {
        let mut model = StatusModel::new();
        let effects = model.transition(StatusEvent::ProgressUpdated(progress(ProgressStage::Stats)), bar());
        assert_eq!(effects, vec![StatusEffect::Repaint]);
        assert!(matches!(model.content(), StatusContent::Transient { message: StatusMessage::Progress { .. }, .. }));
        assert_eq!(live_generation(&model), 0);
        assert_eq!(live_progress(&model), (&ProgressStage::Stats, 0));

        assert_eq!(model.transition(StatusEvent::SummaryChanged, bar()), Vec::new());
        assert!(
            matches!(model.content(), StatusContent::Transient { message: StatusMessage::Progress { .. }, .. }),
            "progress survives a summary change"
        );
    }

    #[test]
    fn a_second_progress_update_replaces_the_stage_and_keeps_the_generation() {
        let mut model = StatusModel::new();
        model.transition(StatusEvent::ProgressUpdated(progress(reading(3, "one"))), bar());
        let generation = live_generation(&model);
        let effects = model.transition(
            StatusEvent::ProgressUpdated(StatusMessage::Progress {
                stage: ProgressStage::Walking { visited: 9, hits: 2 },
                frame: 5,
            }),
            bar(),
        );
        assert_eq!(effects, vec![StatusEffect::Repaint]);
        assert_eq!(live_generation(&model), generation);
        assert_eq!(live_progress(&model), (&ProgressStage::Walking { visited: 9, hits: 2 }, 5));
    }

    #[test]
    fn a_tick_changes_the_frame_and_only_touches_progress() {
        let mut model = StatusModel::new();
        assert_eq!(model.transition(StatusEvent::ProgressTick(3), bar()), Vec::new());

        model.transition(StatusEvent::ProgressUpdated(progress(ProgressStage::Stats)), bar());
        assert_eq!(model.transition(StatusEvent::ProgressTick(3), bar()), vec![StatusEffect::Repaint]);
        assert_eq!(live_progress(&model), (&ProgressStage::Stats, 3));

        let mut navigation = StatusModel::new();
        navigation
            .transition(StatusEvent::TransientShown(StatusMessage::Navigation { target: "Target".to_owned() }), bar());
        assert_eq!(navigation.transition(StatusEvent::ProgressTick(3), bar()), Vec::new());
    }

    #[test]
    fn progress_replaces_navigation_and_navigation_cannot_replace_progress() {
        let mut model = StatusModel::new();
        model.transition(StatusEvent::TransientShown(StatusMessage::Navigation { target: "One".to_owned() }), bar());
        model.transition(StatusEvent::ProgressUpdated(progress(ProgressStage::Stats)), bar());
        let generation = live_generation(&model);

        let effects = model
            .transition(StatusEvent::TransientShown(StatusMessage::Navigation { target: "Two".to_owned() }), bar());
        assert_eq!(effects, Vec::new(), "a navigation over progress neither repaints nor arms a deadline");
        assert_eq!(live_generation(&model), generation, "the progress generation is untouched");
        assert_eq!(live_progress(&model), (&ProgressStage::Stats, 0));
    }

    #[test]
    fn finishing_progress_leaves_a_drag_and_clearing_a_transient_ends_progress() {
        let mut drag = StatusModel::new();
        drag.transition(StatusEvent::TransientShown(StatusMessage::Drag { count: 2 }), bar());
        assert_eq!(drag.transition(StatusEvent::ProgressUpdated(progress(ProgressStage::Stats)), bar()), Vec::new());
        assert_eq!(drag.transition(StatusEvent::ProgressFinished, bar()), Vec::new());
        assert!(matches!(drag.content(), StatusContent::Transient { message: StatusMessage::Drag { count: 2 }, .. }));

        let mut finished = StatusModel::new();
        finished.transition(StatusEvent::ProgressUpdated(progress(ProgressStage::Stats)), bar());
        assert_eq!(finished.transition(StatusEvent::ProgressFinished, bar()), vec![StatusEffect::Repaint]);
        assert_eq!(finished.content(), &StatusContent::Summary);

        let mut cleared = StatusModel::new();
        cleared.transition(StatusEvent::ProgressUpdated(progress(ProgressStage::Stats)), bar());
        assert_eq!(cleared.transition(StatusEvent::TransientCleared, bar()), vec![StatusEffect::Repaint]);
        assert_eq!(cleared.content(), &StatusContent::Summary);
    }

    #[test]
    fn an_expired_navigation_generation_does_not_disturb_progress() {
        let mut model = StatusModel::new();
        model.transition(StatusEvent::TransientShown(StatusMessage::Navigation { target: "One".to_owned() }), bar());
        model.transition(StatusEvent::ProgressUpdated(progress(ProgressStage::Stats)), bar());
        assert_eq!(live_generation(&model), 1);

        assert_eq!(model.transition(StatusEvent::TransientExpired(1), bar()), Vec::new());
        assert_eq!(live_progress(&model), (&ProgressStage::Stats, 0));

        model.transition(StatusEvent::TransientShown(StatusMessage::Navigation { target: "Two".to_owned() }), bar());
        assert_eq!(model.transition(StatusEvent::TransientExpired(1), bar()), Vec::new());
        assert_eq!(model.transition(StatusEvent::TransientExpired(2), bar()), Vec::new());
        assert_eq!(live_progress(&model), (&ProgressStage::Stats, 0));
    }

    #[test]
    fn each_progress_stage_formats_its_line() {
        assert_eq!(
            StatusMessage::Progress { stage: reading(1204, "/usr/lib"), frame: 0 }.text(),
            "⠋ Reading /usr/lib… 1204 items"
        );
        assert_eq!(
            StatusMessage::Progress { stage: ProgressStage::Walking { visited: 4102, hits: 37 }, frame: 1 }.text(),
            "⠙ Searching… 37 matches in 4102 folders"
        );
        assert_eq!(StatusMessage::Progress { stage: ProgressStage::Stats, frame: 2 }.text(), "⠹ Reading file details…");
    }

    #[test]
    fn a_long_progress_line_truncates_through_the_bar() {
        let app = TestApp::new(120, 24);
        let mut model = StatusModel::new();
        model.transition(
            StatusEvent::ProgressUpdated(StatusMessage::Progress {
                stage: reading(usize::MAX, &"deep/".repeat(40)),
                frame: 0,
            }),
            bar(),
        );
        let settings =
            StatusBarSettings::default().apply(&ConfigChange::StatusBarAlign(crate::config::Alignment::Center));
        let (text, align, tone) = model.line(&app, &summary(), settings, SizeUnits::Compact, 24);
        assert!(crate::shell::label::width_of(&app, &text) <= 24);
        assert!(text.ends_with('…'));
        assert_eq!(align, crate::config::Alignment::Left);
        assert_eq!(tone, StatusTone::Transient);
    }

    #[test]
    fn a_drag_clear_leaves_progress_to_its_owner() {
        // Progress is not a drag, so the gesture-end clear must not touch it.
        let mut progress_only = StatusModel::new();
        progress_only.transition(StatusEvent::ProgressUpdated(progress(ProgressStage::Stats)), bar());
        assert!(!progress_only.is_drag());
        // A generic clear still ends it; that is the settings path, not a gesture.
        assert_eq!(progress_only.transition(StatusEvent::TransientCleared, bar()), vec![StatusEffect::Repaint]);
        assert_eq!(progress_only.content(), &StatusContent::Summary);

        // Progress outranks a navigation transient, a drag outranks progress,
        // and clearing the drag lets the next progress update paint again.
        let mut model = StatusModel::new();
        model.transition(StatusEvent::TransientShown(StatusMessage::Navigation { target: "Nav".to_owned() }), bar());
        model.transition(StatusEvent::ProgressUpdated(progress(ProgressStage::Stats)), bar());
        assert!(!model.is_drag());
        assert_eq!(live_progress(&model), (&ProgressStage::Stats, 0));

        model.transition(StatusEvent::TransientShown(StatusMessage::Drag { count: 1 }), bar());
        assert!(model.is_drag());
        assert_eq!(
            model.transition(
                StatusEvent::ProgressUpdated(progress(ProgressStage::Walking { visited: 1, hits: 1 })),
                bar()
            ),
            Vec::new(),
            "a drag outranks progress"
        );
        assert!(model.is_drag(), "progress cannot replace a drag");

        assert_eq!(model.transition(StatusEvent::TransientCleared, bar()), vec![StatusEffect::Repaint]);
        assert_eq!(model.content(), &StatusContent::Summary);
        assert_eq!(
            model.transition(StatusEvent::ProgressUpdated(progress(ProgressStage::Stats)), bar()),
            vec![StatusEffect::Repaint]
        );
        assert_eq!(live_progress(&model), (&ProgressStage::Stats, 0));
    }
}
