//! The properties body: hero, identity, metadata, and permission rows.

use super::super::properties::{PropAction, Properties, PropsPhase};
use super::super::runtime::RuntimeEvent;
use crate::fs::path_display;
use crate::fs::props;
use crate::icons::IconSettings;
use crate::icons::runtime::{IconRuntime, IconSemanticRequest, IconSlotSize};
use crate::icons::view::IconView;
use crate::shell::theme_adapter;
use crate::theme::ResolvedTheme;
use opentui::prelude::Justify;
use opentui::prelude::{
    Alignment, App, AppProxy, Color as OpenColor, Container, Length, MousePointer, Text, View, Widget,
};

/// The hero slot.
const HERO: IconSlotSize = IconSlotSize::new(12, 6);
/// The label column.
const LABEL_WIDTH: u16 = 10;

/// The mounted properties body.
pub(crate) struct PropertiesBody {
    root: View,
    hero: IconView,
    hero_row: View,
    name: Text,
    size: Text,
    divider: Text,
    rows: View,
    signature: Vec<String>,
}

fn truncate(text: &str, width: usize) -> String {
    if text.chars().count() > width {
        format!("{}…", text.chars().take(width.saturating_sub(1)).collect::<String>())
    } else {
        text.to_owned()
    }
}

/// The rows the body will paint, for the panel height.
pub(crate) fn body_height(properties: &Properties) -> u16 {
    if matches!(properties.phase(), PropsPhase::Gone(_)) {
        return 2;
    }
    if properties.is_multi() {
        let len = properties.target().multi().map_or(0, <[std::path::PathBuf]>::len);
        let shown = len.min(6);
        return u16::try_from(shown + usize::from(len > shown)).unwrap_or(u16::MAX);
    }
    let Some(facts) = properties.facts() else {
        return 1;
    };
    // The star and bookmark pills, then their blank spacer.
    let mut rows: u16 = 2;
    rows = rows.saturating_add(3);
    if properties.mode().is_some() {
        let classes = 3_u16;
        let popup =
            u16::try_from(properties.popup().map_or(0, |_| props::perm_choices(properties.target_is_dir()).len()))
                .unwrap_or(0);
        rows = rows.saturating_add(classes + popup + 1);
        if !facts.is_dir && (facts.executable || facts.runnable) {
            rows = rows.saturating_add(1);
        }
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
        let divider =
            Text::new(app, "").height(1).width(Length::Percent(100.0)).align(Alignment::Center).selectable(false);
        let rows = View::new(app).column().width(Length::Percent(100.0)).grow(1.0);
        root.add(&hero_row);
        root.add(&name);
        root.add(&size);
        root.add(&divider);
        root.add(&rows);
        Self { root, hero, hero_row, name, size, divider, rows, signature: Vec::new() }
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
        self.divider.fg(theme_adapter::to_open_color(resolved.border_strong));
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
    ) {
        let multi = properties.target().multi();
        let (title, role) = match (multi, properties.target().single()) {
            (Some(paths), _) => (format!("{} items selected", paths.len()), "select-all"),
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
                    format!("{} · {} files · {} folders", props::format_bytes(stats.bytes), stats.files, stats.folders)
                }
                None if properties.capped() => "200k+ entries · too large to scan".to_owned(),
                None => "calculating…".to_owned(),
            }
        } else {
            match properties.phase() {
                PropsPhase::Loading => "calculating…".to_owned(),
                PropsPhase::Gone(reason) => format!("Gone · {reason}"),
                PropsPhase::Ready => match properties.size() {
                    Some(stats) if properties.target_is_dir() => {
                        format!(
                            "{} · {} files · {} folders",
                            props::format_bytes(stats.bytes),
                            stats.files,
                            stats.folders
                        )
                    }
                    Some(stats) => format!("{} ({} bytes)", props::format_bytes(stats.bytes), stats.bytes),
                    None if properties.capped() => "200k+ entries · too large to scan".to_owned(),
                    None if properties.target_is_dir() => "calculating…".to_owned(),
                    None => properties.facts().map_or_else(
                        || "—".to_owned(),
                        |facts| format!("{} ({} bytes)", props::format_bytes(facts.size), facts.size),
                    ),
                },
            }
        };
        self.size.set_text(size_text);
        self.size.fg(if matches!(properties.phase(), PropsPhase::Gone(_)) {
            theme_adapter::to_open_color(resolved.feedback_error)
        } else {
            muted
        });
        self.divider.set_text("─".repeat(38));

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

        if let PropsPhase::Gone(_) = properties.phase() {
            let row = Self::row(app);
            row.add(
                &Text::new(app, "This target no longer exists.").height(1).truncate(true).selectable(false).fg(muted),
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
            row.add(&Text::new(app, "Reading…").height(1).selectable(false).fg(muted));
            self.rows.add(&row);
            return;
        };
        let is_dir = facts.is_dir;
        let mut actions = properties.actions();

        // The star and bookmark controls share one centered row.
        let mut first = true;
        let star_row = Self::row(app);
        star_row.justify(Justify::Center).gap(2);
        for action in [PropAction::Bookmark, PropAction::Star] {
            let Some(index) = take_action(&mut actions, action) else {
                continue;
            };
            let label = match action {
                PropAction::Bookmark => {
                    if properties.bookmarked() {
                        "★ bookmarked"
                    } else {
                        "☆ bookmark"
                    }
                }
                _ => {
                    if properties.starred() {
                        "★ starred"
                    } else {
                        "☆ star"
                    }
                }
            };
            star_row.add(&self.pill(
                app,
                label,
                index,
                properties.selected() == index,
                accent,
                muted,
                base,
                selected_bg,
                proxy,
            ));
            first = false;
        }
        if !first {
            self.rows.add(&star_row);
            self.rows.add(&Self::blank(app));
        }

        let location = properties
            .target()
            .single()
            .map_or_else(String::new, |path| path.parent().map_or_else(|| "/".to_owned(), path_display::encode_path));
        let type_label = properties.target().single().map_or_else(String::new, |path| props::mime_label(path, is_dir));
        self.field(app, "type", &type_label, base, muted);
        self.field(app, "location", &location, base, muted);
        self.field(app, "modified", &facts.modified.map_or_else(|| "—".to_owned(), props::format_time), base, muted);
        self.field(app, "accessed", &facts.accessed.map_or_else(|| "—".to_owned(), props::format_time), base, muted);
        if let Some(mode) = properties.mode() {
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
                    base,
                    muted,
                    selected_bg,
                    proxy,
                );
                if let Some(popup) = properties.popup()
                    && popup.class == class
                {
                    for (choice, (label, _)) in props::perm_choices(is_dir).into_iter().enumerate() {
                        let marker = if popup.choice == Some(choice) { "●" } else { "○" };
                        let row = Self::row(app);
                        row.padding_x(1);
                        let line = Text::new(app, format!("{marker} {label}")).height(1).selectable(false).fg(base);
                        if popup.choice == Some(choice) {
                            line.bg(selected_bg);
                        }
                        let click = proxy.clone();
                        row.mouse_pointer(MousePointer::POINTER);
                        row.on_click(move |cx, _| {
                            cx.stop_propagation();
                            let _ = click.send(RuntimeEvent::PropsChoice(choice));
                        });
                        row.add(&line);
                        self.rows.add(&row);
                    }
                }
            }
            let owner = format!("{}:{}", facts.uid, facts.gid);
            self.field(app, "owner", &format!("{} · {}", props::user_name(facts.uid), owner), base, muted);
            if let Some(index) = take_action(&mut actions, PropAction::Execute) {
                let label = if mode & 0o111 == 0 { "[ ] execute as program" } else { "[x] execute as program" };
                self.field_clickable(
                    app,
                    "",
                    label,
                    index,
                    properties.selected() == index,
                    base,
                    muted,
                    selected_bg,
                    proxy,
                );
            }
        }
    }

    fn blank(app: &App) -> View {
        View::new(app).height(1).width(Length::Percent(100.0))
    }

    fn row(app: &App) -> View {
        View::new(app).row().height(1).width(Length::Percent(100.0)).gap(1)
    }

    #[allow(clippy::unused_self, reason = "the field pushes its row into the body")]
    fn field(&self, app: &App, label: &str, value: &str, base: OpenColor, muted: OpenColor) {
        let row = Self::row(app);
        row.padding_x(1);
        row.add(&Text::new(app, truncate(label, usize::from(LABEL_WIDTH))).height(1).width(LABEL_WIDTH));
        row.add(&Text::new(app, truncate(value, 30)).height(1).truncate(true).selectable(false).fg(base));
        let _ = muted;
        self.rows.add(&row);
    }

    #[allow(clippy::too_many_arguments, reason = "one clickable field carries its palette")]
    #[allow(clippy::unused_self, reason = "the field pushes its row into the body")]
    fn field_clickable(
        &self,
        app: &App,
        label: &str,
        value: &str,
        index: usize,
        focused: bool,
        base: OpenColor,
        muted: OpenColor,
        selected_bg: OpenColor,
        proxy: &AppProxy,
    ) {
        let row = Self::row(app);
        row.padding_x(1).mouse_pointer(MousePointer::POINTER);
        let name = Text::new(app, truncate(label, usize::from(LABEL_WIDTH)))
            .height(1)
            .width(LABEL_WIDTH)
            .selectable(false)
            .fg(muted);
        let value = Text::new(app, truncate(value, 30)).height(1).truncate(true).selectable(false).fg(base);
        if focused {
            name.bg(selected_bg);
            value.bg(selected_bg);
        }
        let click = proxy.clone();
        row.on_click(move |cx, _| {
            cx.stop_propagation();
            let _ = click.send(RuntimeEvent::DialogActivate(index));
        });
        row.add(&name);
        row.add(&value);
        self.rows.add(&row);
    }

    #[allow(
        clippy::too_many_arguments,
        clippy::unused_self,
        reason = "one pill carries its palette and pushes its own row"
    )]
    fn pill(
        &self,
        app: &App,
        label: &str,
        index: usize,
        focused: bool,
        accent: OpenColor,
        muted: OpenColor,
        base: OpenColor,
        selected_bg: OpenColor,
        proxy: &AppProxy,
    ) -> Text {
        let text = Text::new(app, label.to_owned())
            .height(1)
            .padding_x(1)
            .selectable(false)
            .mouse_pointer(MousePointer::POINTER)
            .fg(if focused { accent } else { base });
        if focused {
            text.bg(selected_bg);
        } else {
            let _ = muted;
        }
        let click = proxy.clone();
        text.on_click(move |cx, _| {
            cx.stop_propagation();
            let _ = click.send(RuntimeEvent::DialogActivate(index));
        });
        text
    }
}

fn take_action(actions: &mut [PropAction], wanted: PropAction) -> Option<usize> {
    actions.iter().enumerate().find(|(_, action)| **action == wanted).map(|(index, _)| index)
}
