//! The properties body: hero, identity, metadata, and permission rows.

use super::super::properties::{PropAction, Properties, PropsPhase};
use super::super::runtime::RuntimeEvent;
use crate::fs::path_display;
use crate::fs::props;
use crate::icons::IconSettings;
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::shell::theme_adapter;
use crate::text::truncate_chars as truncate;
use crate::theme::ResolvedTheme;
use opentui::prelude::{
    Alignment, App, AppProxy, Color as OpenColor, Container, Justify, Length, MousePointer, Text, View, Widget,
};

/// The hero slot.
const HERO: IconSlotSize = IconSlotSize::new(12, 6);
/// The label column.
const LABEL_WIDTH: u16 = 10;
/// The description column.
const VALUE_WIDTH: u16 = 28;
/// The centered label-and-description block.
const FIELD_WIDTH: u16 = LABEL_WIDTH + 1 + VALUE_WIDTH;

/// The mounted properties body.
pub(crate) struct PropertiesBody {
    root: View,
    hero: IconView,
    hero_row: View,
    name: Text,
    size: Text,
    rows: View,
    perm_panel: View,
    signature: Vec<String>,
}

/// The rows the body will paint, for the panel height.
pub(crate) fn body_height(properties: &Properties) -> u16 {
    // The hero, name, size, and the blank under them are always mounted.
    let mut rows: u16 = HERO.height() + 3;
    if matches!(properties.phase(), PropsPhase::Gone(_)) {
        return rows.saturating_add(2);
    }
    if properties.is_multi() {
        let len = properties.target().multi().map_or(0, <[std::path::PathBuf]>::len);
        let shown = len.min(6);
        return rows.saturating_add(u16::try_from(shown + usize::from(len > shown)).unwrap_or(u16::MAX));
    }
    if properties.facts().is_none() {
        return rows.saturating_add(1);
    }
    // type, location, modified, accessed.
    rows = rows.saturating_add(4);
    if properties.mode().is_some() {
        // The three class rows and the owner row. The nested choice panel is
        // an overlay, so it adds no flow rows.
        rows = rows.saturating_add(4);
    }
    rows
}

impl PropertiesBody {
    pub(crate) fn new(app: &App) -> Self {
        let root = View::new(app).column().width(Length::Percent(100.0)).grow(1.0);
        let hero_row =
            View::new(app).row().height(HERO.height()).width(Length::Percent(100.0)).justify(Justify::Center);
        let mut hero = IconView::new(app, HERO.width(), HERO.height());
        hero.exempt_from_dim();
        hero_row.add(hero.slot());
        let name = Text::new(app, "")
            .height(1)
            .width(Length::Percent(100.0))
            .align(Alignment::Center)
            .selectable(false)
            .bold();
        let size =
            Text::new(app, "").height(1).width(Length::Percent(100.0)).align(Alignment::Center).selectable(false);
        let rows = View::new(app).column().width(Length::Percent(100.0)).grow(1.0);
        let perm_panel = super::super::nested_menu::panel(app).z_index(20).visible(false);
        root.add(&hero_row);
        root.add(&name);
        root.add(&size);
        root.add(&Self::blank(app));
        root.add(&rows);
        root.add(&perm_panel);
        Self { root, hero, hero_row, name, size, rows, perm_panel, signature: Vec::new() }
    }

    pub(crate) fn root(&self) -> &View {
        &self.root
    }

    pub(crate) fn set_visible(&self, visible: bool) {
        self.root.visible(visible);
    }

    pub(crate) fn color(&self, resolved: &ResolvedTheme, surface: OpenColor) {
        self.root.bg(surface);
        self.hero_row.bg(surface);
        self.name.fg(theme_adapter::to_open_color(resolved.text_base));
        self.size.fg(theme_adapter::to_open_color(resolved.text_muted));
    }

    /// Paints the live dialog. `Ok` means the body drew.
    #[allow(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "body data, theme, and sinks; one paint reads top to bottom"
    )]
    pub(crate) fn sync(
        &mut self,
        app: &App,
        properties: &Properties,
        resolved: &ResolvedTheme,
        surface: OpenColor,
        proxy: &AppProxy,
        icons: &mut IconRuntime,
        icon_settings: IconSettings,
        width: u16,
        ui_style: crate::config::UiStyle,
        size_units: crate::config::SizeUnits,
    ) {
        let multi = properties.target().multi();
        let (title, role) = match (multi, properties.target().single()) {
            (Some(paths), _) => (format!("{} selected", crate::text::plural(paths.len(), "item")), "select-all"),
            (None, Some(path)) => {
                let name = path.file_name().map_or_else(|| path.display().to_string(), path_display::encode);
                (truncate(&name, 44), if properties.target_is_dir() { "folder" } else { "generic-file" })
            }
            (None, None) => (String::new(), "generic-file"),
        };
        let _ = icons.present_semantic(
            &mut self.hero,
            IconSemanticRequest::new(
                role,
                HERO,
                icon_settings,
                resolved.accent,
                theme_adapter::from_open_color(surface),
                true,
            ),
        );
        self.name.set_text(title);
        let muted = theme_adapter::to_open_color(resolved.text_muted);
        let base = theme_adapter::to_open_color(resolved.text_base);
        let accent = theme_adapter::to_open_color(resolved.accent);
        let selected_bg = theme_adapter::to_open_color(resolved.surface_selected);
        let size_text = if multi.is_some() {
            match properties.size() {
                Some(stats) => {
                    format!(
                        "{} · {} files · {} folders",
                        crate::text::format_size(stats.bytes, size_units),
                        stats.files,
                        stats.folders
                    )
                }
                None if properties.capped() => "200k+ items · too large to scan".to_owned(),
                None => "Finding size…".to_owned(),
            }
        } else {
            match properties.phase() {
                PropsPhase::Loading => "Finding size…".to_owned(),
                PropsPhase::Gone(reason) => format!("Missing · {reason}"),
                PropsPhase::Ready => match properties.size() {
                    Some(stats) if properties.target_is_dir() => {
                        format!(
                            "{} · {} files · {} folders",
                            crate::text::format_size(stats.bytes, size_units),
                            stats.files,
                            stats.folders
                        )
                    }
                    Some(stats) => size_with_bytes(stats.bytes, size_units),
                    None if properties.capped() => "200k+ items · too large to scan".to_owned(),
                    None if properties.target_is_dir() => "Finding size…".to_owned(),
                    None => properties
                        .facts()
                        .map_or_else(|| "—".to_owned(), |facts| size_with_bytes(facts.size, size_units)),
                },
            }
        };
        self.size.set_text(size_text);
        self.size.fg(if matches!(properties.phase(), PropsPhase::Gone(_)) {
            theme_adapter::to_open_color(resolved.feedback_error)
        } else {
            muted
        });

        let mut signature = vec![format!("g:{}", properties.generation())];
        signature.push(format!("p:{:?}", properties.phase()));
        signature.push(format!("s:{:?}", properties.size()));
        signature.push(format!("m:{:?}", properties.mode()));
        signature.push(format!("b:{}", properties.bookmarked()));
        signature.push(format!("st:{}", properties.starred()));
        signature.push(format!("sel:{}", properties.selected()));
        signature.push(format!("pop:{:?}", properties.popup()));
        if signature == self.signature {
            return;
        }
        self.signature = signature;
        self.rows.clear();
        self.perm_panel.visible(false);

        if let PropsPhase::Gone(_) = properties.phase() {
            let row = Self::row(app);
            row.add(
                &Text::new(app, "This item no longer exists.").height(1).truncate(true).selectable(false).fg(muted),
            );
            self.rows.add(&row);
            let close = Self::row(app);
            close.mouse_pointer(MousePointer::POINTER);
            let click = proxy.clone();
            close.on_click(move |cx, _| {
                cx.stop_propagation();
                let _ = click.send(RuntimeEvent::State(crate::shell::state::ShellEvent::CloseDialog));
            });
            close.add(&Text::new(app, "Close").height(1).selectable(false).fg(accent));
            self.rows.add(&close);
            return;
        }

        if let Some(paths) = multi {
            let shown = paths.len().min(6);
            for path in paths.iter().take(shown) {
                let row = Self::row(app);
                let name = path.file_name().map_or_else(|| path.display().to_string(), path_display::encode);
                row.add(&Text::new(app, truncate(&name, 42)).height(1).truncate(true).selectable(false).fg(base));
                self.rows.add(&row);
            }
            if paths.len() > shown {
                let row = Self::row(app);
                row.add(
                    &Text::new(app, format!("…and {} more", paths.len() - shown)).height(1).selectable(false).fg(muted),
                );
                self.rows.add(&row);
            }
            return;
        }

        let Some(facts) = properties.facts() else {
            let row = Self::row(app);
            row.add(&Text::new(app, "Reading file details…").height(1).selectable(false).fg(muted));
            self.rows.add(&row);
            return;
        };
        let is_dir = facts.is_dir;
        let mut actions = properties.actions();

        let location = properties
            .target()
            .single()
            .map_or_else(String::new, |path| path.parent().map_or_else(|| "/".to_owned(), path_display::encode_path));
        let type_label = properties.target().single().map_or_else(String::new, |path| props::mime_label(path, is_dir));
        self.field(app, "type", &type_label, base, muted);
        self.field(app, "folder", &location, base, muted);
        self.field(app, "modified", &facts.modified.map_or_else(|| "—".to_owned(), props::format_time), base, muted);
        self.field(app, "accessed", &facts.accessed.map_or_else(|| "—".to_owned(), props::format_time), base, muted);
        if let Some(mode) = properties.mode() {
            let mut class_y = HERO.height() + 3 + 4;
            for class in [
                super::super::properties::PermClass::You,
                super::super::properties::PermClass::Group,
                super::super::properties::PermClass::Others,
            ] {
                let Some(index) = take_action(&mut actions, PropAction::Class(class)) else {
                    continue;
                };
                let words = props::perm_words(mode, class.shift(), is_dir);
                self.field_clickable(
                    app,
                    class.label(),
                    words,
                    index,
                    properties.selected() == index,
                    resolved,
                    surface,
                    proxy,
                );
                if let Some(popup) = properties.popup()
                    && popup.class == class
                {
                    let budget = body_height(properties);
                    self.permission_popup(
                        app,
                        popup,
                        is_dir,
                        class_y,
                        width,
                        budget,
                        resolved,
                        ui_style,
                        selected_bg,
                        proxy,
                    );
                }
                class_y = class_y.saturating_add(1);
            }
            let owner = format!("{}:{}", facts.uid, facts.gid);
            self.field(app, "owner", &format!("{} · {}", props::user_name(facts.uid), owner), base, muted);
        }
    }

    /// The class choices as the shared nested menu beside the open class row.
    #[allow(clippy::too_many_arguments, reason = "the flyout carries its palette and source rows")]
    fn permission_popup(
        &mut self,
        app: &App,
        popup: &super::super::properties::PermPopup,
        is_dir: bool,
        class_y: u16,
        width: u16,
        budget: u16,
        resolved: &ResolvedTheme,
        ui_style: crate::config::UiStyle,
        selected_bg: OpenColor,
        proxy: &AppProxy,
    ) {
        let choices = props::perm_choices(is_dir);
        let panel_width = 24_u16.min(width);
        let height = super::super::nested_menu::height(choices.len(), ui_style);
        // The menu drops under the row it belongs to and stays inside the body.
        let left = width.saturating_sub(panel_width) / 2;
        let top = class_y.saturating_add(1).min(budget.saturating_sub(height));
        self.perm_panel
            .visible(true)
            .position(opentui::prelude::Edge::Left, u32::from(left))
            .position(opentui::prelude::Edge::Top, u32::from(top))
            .width(panel_width)
            .height(height);
        super::super::nested_menu::paint(&self.perm_panel, resolved, ui_style);
        self.perm_panel.clear();
        let muted = theme_adapter::to_open_color(resolved.text_muted);
        let base = theme_adapter::to_open_color(resolved.text_base);
        for (choice, (label, _)) in choices.into_iter().enumerate() {
            let nested = super::super::nested_menu::row(app);
            nested.label.set_text(label.to_owned()).fg(base);
            nested.hint.set_text(String::new()).fg(muted);
            if popup.choice == Some(choice) {
                nested.root.bg(selected_bg);
                nested.label.bg(selected_bg);
                nested.hint.bg(selected_bg);
            }
            let click = proxy.clone();
            nested.root.on_click(move |cx, _| {
                cx.stop_propagation();
                let _ = click.send(RuntimeEvent::PropsChoice(choice));
            });
            self.perm_panel.add(&nested.root);
        }
    }

    fn blank(app: &App) -> View {
        View::new(app).height(1).width(Length::Percent(100.0))
    }

    fn row(app: &App) -> View {
        View::new(app).row().height(1).width(Length::Percent(100.0)).gap(1)
    }

    /// One centered label-and-description row.
    #[allow(clippy::unused_self, reason = "the field pushes its row into the body")]
    fn field(&self, app: &App, label: &str, value: &str, label_fg: OpenColor, value_fg: OpenColor) {
        let row = View::new(app).row().height(1).width(Length::Percent(100.0)).justify(Justify::Center);
        let inner = View::new(app).row().height(1).width(FIELD_WIDTH);
        inner.add(
            &Text::new(app, truncate(label, usize::from(LABEL_WIDTH)))
                .height(1)
                .width(LABEL_WIDTH)
                .selectable(false)
                .fg(label_fg),
        );
        inner.add(
            &Text::new(app, truncate(value, usize::from(VALUE_WIDTH)))
                .height(1)
                .grow(1.0)
                .truncate(true)
                .selectable(false)
                .fg(value_fg),
        );
        row.add(&inner);
        self.rows.add(&row);
    }

    /// One centered clickable row, using the shared option palette.
    #[allow(clippy::too_many_arguments, reason = "one clickable field carries its palette")]
    #[allow(clippy::unused_self, reason = "the field pushes its row into the body")]
    fn field_clickable(
        &self,
        app: &App,
        label: &str,
        value: &str,
        index: usize,
        focused: bool,
        resolved: &ResolvedTheme,
        surface: OpenColor,
        proxy: &AppProxy,
    ) {
        let paint = super::super::option::paint(
            if focused {
                super::super::option::OptionState::Selected
            } else {
                super::super::option::OptionState::Resting
            },
            resolved,
            surface,
        );
        let row = View::new(app).row().height(1).width(Length::Percent(100.0)).justify(Justify::Center);
        let inner = View::new(app).row().height(1).width(FIELD_WIDTH).bg(paint.background).mouse_pointer(paint.pointer);
        let name = Text::new(app, truncate(label, usize::from(LABEL_WIDTH)))
            .height(1)
            .width(LABEL_WIDTH)
            .selectable(false)
            .bg(paint.background)
            .fg(paint.foreground);
        let value = Text::new(app, truncate(value, usize::from(VALUE_WIDTH)))
            .height(1)
            .grow(1.0)
            .truncate(true)
            .selectable(false)
            .bg(paint.background)
            .fg(paint.foreground);
        if paint.dim {
            name.dim();
            value.dim();
        }
        let click = proxy.clone();
        inner.on_click(move |cx, _| {
            cx.stop_propagation();
            let _ = click.send(RuntimeEvent::DialogActivate(index));
        });
        inner.add(&name);
        inner.add(&value);
        row.add(&inner);
        self.rows.add(&row);
    }
}

fn take_action(actions: &mut [PropAction], wanted: PropAction) -> Option<usize> {
    actions.iter().enumerate().find(|(_, action)| **action == wanted).map(|(index, _)| index)
}

/// One file size with the exact byte count when the global format is not bytes.
fn size_with_bytes(bytes: u64, size_units: crate::config::SizeUnits) -> String {
    match size_units {
        crate::config::SizeUnits::Bytes => crate::text::format_size(bytes, size_units),
        _ => format!("{} ({} bytes)", crate::text::format_size(bytes, size_units), bytes),
    }
}
