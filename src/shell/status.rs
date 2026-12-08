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
//! - [`StatusEvent::TransientExpired`] clears only the named generation and
//!   falls back to the summary.
//! - [`StatusEvent::TransientCleared`] closes a live transient early.
//! - [`StatusEvent::SettingsChanged`] reformats the current content.
//!
//! ## Invariants
//!
//! - A transient never becomes the permanent summary.
//! - Only one transient is live and only its generation can expire.
//! - Expiry falls back to the summary so the next sync recomputes live data.
//! - A disabled bar still accepts summary updates.
//! - An all-content-off bar falls back to the location name.
//! - Truncation uses a right ellipsis and drops alignment to left first.

use super::label;
use super::list::human_bytes;
use crate::config::status_bar::{Alignment, CountStyle, SizeFormat, StatusBarSettings};
use opentui::prelude::App;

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
}

impl StatusMessage {
    fn text(&self) -> String {
        match self {
            Self::Navigation { target } => format!("→ {target}"),
            Self::Drag { count } => drag_text(*count),
        }
    }

    /// How long the message lives, when it is timed at all.
    ///
    /// A drag message stays until the gesture ends, so it has no deadline and
    /// arms no timer.
    fn deadline_ms(&self, settings: StatusBarSettings) -> Option<u64> {
        match self {
            Self::Navigation { .. } => Some(u64::from(settings.transient_ms())),
            Self::Drag { .. } => None,
        }
    }

    /// Whether the message is a drag count.
    const fn is_drag(&self) -> bool {
        matches!(self, Self::Drag { .. })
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
    /// One transient message owns the bar until its generation expires.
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

    /// Apply one event and return its effects.
    ///
    /// The bar settings decide which messages are timed at all.
    pub(crate) fn transition(&mut self, event: StatusEvent, settings: StatusBarSettings) -> Vec<StatusEffect> {
        match event {
            StatusEvent::SummaryChanged => {
                if matches!(self.content, StatusContent::Transient { .. }) {
                    Vec::new()
                } else {
                    vec![]
                }
            }
            StatusEvent::TransientShown(message) => {
                self.generation = self.generation.saturating_add(1);
                let deadline = message.deadline_ms(settings);
                self.content = StatusContent::Transient { message, generation: self.generation };
                deadline.map_or_else(|| vec![StatusEffect::Repaint], |_| vec![StatusEffect::Deadline(self.generation)])
            }
            StatusEvent::TransientExpired(generation) => {
                if matches!(&self.content, StatusContent::Transient { generation: current, .. } if *current == generation)
                {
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
        width: u16,
    ) -> (String, Alignment, StatusTone) {
        let (text, tone) = match self.content() {
            StatusContent::Transient { message, .. } => (message.text(), StatusTone::Transient),
            StatusContent::Summary => (format_summary(summary, settings), StatusTone::Summary),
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
pub(crate) fn format_summary(summary: &StatusSummary<'_>, settings: StatusBarSettings) -> String {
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
        let size = match settings.size_format() {
            SizeFormat::Human => human_bytes(summary.selected_bytes),
            SizeFormat::Bytes => format!("{} B", summary.selected_bytes),
        };
        parts.push(format!("({size})"));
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

fn plural(count: usize, word: &str) -> String {
    if count == 1 { format!("{count} {word}") } else { format!("{count} {word}s") }
}

#[cfg(test)]
mod tests {
    use super::{StatusContent, StatusEvent, StatusMessage, StatusModel, StatusSummary, format_summary};
    use crate::config::status_bar::{CountStyle, SizeFormat, StatusBarSettings, StatusClick, StatusSurface};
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
        assert_eq!(format_summary(&summary(), StatusBarSettings::default()), "3 selected (5.0 KiB)");
        assert_eq!(
            format_summary(
                &summary(),
                StatusBarSettings::default().apply(&ConfigChange::StatusBarCount(CountStyle::SelectedOfTotal))
            ),
            "3 selected of 12 (5.0 KiB)"
        );
        assert_eq!(
            format_summary(
                &summary(),
                StatusBarSettings::default().apply(&ConfigChange::StatusBarCount(CountStyle::None))
            ),
            "(5.0 KiB)"
        );
    }

    #[test]
    fn every_information_toggle_appends_its_own_part() {
        assert_eq!(
            format_summary(&summary(), enabled()),
            "3 selected, 2 folders, 1 file (5.0 KiB) 4 hidden name ↑ Grid"
        );
    }

    #[test]
    fn bytes_print_the_exact_sum() {
        let settings = StatusBarSettings::default().apply(&ConfigChange::StatusBarSizeFormat(SizeFormat::Bytes));
        assert_eq!(format_summary(&summary(), settings), "3 selected (5120 B)");
    }

    #[test]
    fn an_empty_selection_formats_zero_counts_without_a_size() {
        let empty = StatusSummary { selected: 0, selected_bytes: 0, ..summary() };
        assert_eq!(format_summary(&empty, StatusBarSettings::default()), "0 selected");
    }

    #[test]
    fn all_content_off_falls_back_to_the_location() {
        let settings = StatusBarSettings::default()
            .apply(&ConfigChange::StatusBarCount(CountStyle::None))
            .apply(&ConfigChange::StatusBarShowSize(false));
        assert!(!settings.has_content());
        assert_eq!(format_summary(&summary(), settings), "Projects");
    }

    #[test]
    fn a_transient_overlays_and_reclaims_the_summary() {
        let mut model = StatusModel::new();
        let effects = model
            .transition(StatusEvent::TransientShown(StatusMessage::Navigation { target: "Target".to_owned() }), bar());
        assert_eq!(effects, vec![super::StatusEffect::Deadline(1)]);
        model.transition(StatusEvent::SummaryChanged, bar());
        assert_eq!(
            model.content(),
            &StatusContent::Transient {
                message: StatusMessage::Navigation { target: "Target".to_owned() },
                generation: 1
            }
        );

        assert_eq!(model.transition(StatusEvent::TransientExpired(1), bar()), vec![super::StatusEffect::Repaint]);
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
        assert_eq!(model.transition(StatusEvent::TransientExpired(2), bar()), vec![super::StatusEffect::Repaint]);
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
        let (text, align, tone) = model.line(&app, &summary(), settings, 8);
        assert_eq!(text, "3 selec…");
        assert_eq!(align, crate::config::Alignment::Left);
        assert_eq!(tone, super::StatusTone::Summary);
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
}
