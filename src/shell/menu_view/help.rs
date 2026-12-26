//! The Help poster: hero, task cards, mouse strip, tips, and pinned footer.
//!
//! ## States
//!
//! One [`HelpWidgets`] is mounted at menu construction and shown or hidden by
//! the parent menu view. Its cards own the current display strings, column
//! width, and card arrangement; its body height is the live scroll viewport.
//!
//! ## Events
//!
//! - `sync_keys` receives the live binding table and updates only rows whose
//!   displayed key text or card column width changed.
//! - `apply_theme` repaints every heading, key, divider, and muted label.
//! - `apply_layout` sizes the scroller and pins the footer, then swaps the
//!   card arrangement at the four-column, two-column, and stacked breakpoints.
//! - `scroll_help` maps keys to `ScrollBox` calls; `reset_scroll` returns to
//!   the top when Help opens.
//!
//! ## Invariants
//!
//! - Every displayed binding comes from the live [`BindingTable`], first
//!   binding only; an unbound row shows `—`.
//! - Every card verb starts at one shared cell inside its card; a remap
//!   re-measures that card's key column.
//! - Every text line stays on one line and clips inside its column.
//! - The footer stays outside the scroller, pinned below the body.
//! - The scroller is non-focusable and owns and clamps its scroll offset.

use super::{App, Container, FlexDirection, Justify, MenuKey, OpenTheme, ScrollBox, Text, View, Widget, WrapMode};
use crate::keys::action::Action;
use crate::keys::config::KeyConfig;
use crate::keys::presets::BindingTable;
use crate::keys::pretty::pretty_shortcut;
use crate::shell::layout::help_body_height;
use opentui::prelude::{Align, Alignment, AsciiFont, Font, Length, Overflow};
use std::cell::Cell;
use std::rc::Rc;

const POSTER_PADDING_X: u16 = 2;
const POSTER_PADDING_Y: u16 = 1;
const KEY_VERB_GAP: u16 = 2;
const CARD_GAP: u16 = 3;
const STACK_GAP: u16 = 1;
const SECTION_GAP_ROWS: u16 = 1;
const FOUR_COLUMN_MIN: u16 = 104;
const TWO_COLUMN_MIN: u16 = 56;
const SCROLL_ROWS: f64 = 3.0;
const UNBOUND: &str = "—";
const HERO_TITLE: &str = "Lost? Start here.";
const HERO_SUBTITLE: &str = "The only ones you need to get started.";
const FOOTER: &str = "F1 opens or closes this · ↑/↓ or wheel to scroll";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HelpKeySource {
    Action(Action),
    Walk,
    Literal(&'static str),
}

#[derive(Debug, Clone, Copy)]
struct HelpEntry {
    key: HelpKeySource,
    verb: &'static str,
}

#[derive(Debug, Clone, Copy)]
struct HelpCardDef {
    title: &'static str,
    entries: &'static [HelpEntry],
}

#[derive(Debug, Clone, Copy)]
struct HelpStaticRow {
    key: &'static str,
    verb: &'static str,
}

#[derive(Debug, Clone, Copy)]
struct HelpTip {
    problem: &'static str,
    fix: &'static str,
}

const MOVE_ENTRIES: [HelpEntry; 4] = [
    HelpEntry { key: HelpKeySource::Walk, verb: "Walk around" },
    HelpEntry { key: HelpKeySource::Action(Action::Open), verb: "Open" },
    HelpEntry { key: HelpKeySource::Action(Action::Parent), verb: "Up a folder" },
    HelpEntry { key: HelpKeySource::Literal("just type"), verb: "Find it" },
];

const EDIT_ENTRIES: [HelpEntry; 8] = [
    HelpEntry { key: HelpKeySource::Action(Action::Copy), verb: "Copy" },
    HelpEntry { key: HelpKeySource::Action(Action::Cut), verb: "Cut" },
    HelpEntry { key: HelpKeySource::Action(Action::Paste), verb: "Paste here" },
    HelpEntry { key: HelpKeySource::Action(Action::Duplicate), verb: "Duplicate" },
    HelpEntry { key: HelpKeySource::Action(Action::Trash), verb: "Trash" },
    HelpEntry { key: HelpKeySource::Action(Action::Rename), verb: "Rename" },
    HelpEntry { key: HelpKeySource::Action(Action::Undo), verb: "Undo" },
    HelpEntry { key: HelpKeySource::Action(Action::Redo), verb: "Redo" },
];

const VIEW_ENTRIES: [HelpEntry; 5] = [
    HelpEntry { key: HelpKeySource::Action(Action::ToggleHidden), verb: "Hidden files" },
    HelpEntry { key: HelpKeySource::Action(Action::SwitchView), verb: "Grid or list" },
    HelpEntry { key: HelpKeySource::Action(Action::TogglePreview), verb: "Preview" },
    HelpEntry { key: HelpKeySource::Action(Action::ZoomIn), verb: "Bigger" },
    HelpEntry { key: HelpKeySource::Action(Action::ZoomOut), verb: "Smaller" },
];

const GO_ENTRIES: [HelpEntry; 6] = [
    HelpEntry { key: HelpKeySource::Action(Action::Palette), verb: "Command palette" },
    HelpEntry { key: HelpKeySource::Action(Action::NewTab), verb: "New tab" },
    HelpEntry { key: HelpKeySource::Action(Action::CloseTab), verb: "Close tab" },
    HelpEntry { key: HelpKeySource::Action(Action::NextTab), verb: "Next tab" },
    HelpEntry { key: HelpKeySource::Action(Action::SwitchPane), verb: "Other pane" },
    HelpEntry { key: HelpKeySource::Action(Action::ToggleTerminal), verb: "Terminal here" },
];

const CARDS: [HelpCardDef; 4] = [
    HelpCardDef { title: "MOVE", entries: &MOVE_ENTRIES },
    HelpCardDef { title: "EDIT", entries: &EDIT_ENTRIES },
    HelpCardDef { title: "VIEW", entries: &VIEW_ENTRIES },
    HelpCardDef { title: "GO", entries: &GO_ENTRIES },
];

const MOUSE_COLUMNS: [&[HelpStaticRow]; 3] = [
    &[
        HelpStaticRow { key: "Click", verb: "Select" },
        HelpStaticRow { key: "Double-click", verb: "Open" },
        HelpStaticRow { key: "Right-click", verb: "More actions" },
    ],
    &[
        HelpStaticRow { key: "Drag select", verb: "Select multiple" },
        HelpStaticRow { key: "Drag", verb: "To other apps" },
        HelpStaticRow { key: "Ctrl+Drag", verb: "Drop onto folder" },
    ],
    &[HelpStaticRow { key: "Wheel", verb: "Scroll" }, HelpStaticRow { key: "Wheel-click", verb: "Close tab" }],
];

const TIPS: [HelpTip; 6] = [
    HelpTip { problem: "icons artifacting/buggy?", fix: "set icon mode to glyph, Settings -> Appearance" },
    HelpTip { problem: "shift+clicks highlights tui not files?", fix: "do alt+click or edit your terminal config" },
    HelpTip { problem: "ghostty eats shift+click?", fix: "set mouse-shift-capture to true" },
    HelpTip { problem: "ctrl+tab dead in kitty?", fix: "set ctrl+tab to no_op in kitty.conf" },
    HelpTip { problem: "icons are boxes?", fix: "install Nerd Font, Meslo works" },
    HelpTip { problem: "mouse doesnt work on tty?", fix: "enable gpm" },
];

/// The responsive card grid arrangement for one poster content width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HelpCardsLayout {
    Four,
    Two,
    Stacked,
}

impl HelpCardsLayout {
    /// The layout for the poster's padded content width.
    pub(super) const fn for_content_width(width: u16) -> Self {
        if width >= FOUR_COLUMN_MIN {
            Self::Four
        } else if width >= TWO_COLUMN_MIN {
            Self::Two
        } else {
            Self::Stacked
        }
    }
}

#[derive(Debug)]
struct HelpRowWidgets {
    root: View,
    key: Text,
    verb: Text,
}

#[derive(Debug)]
struct HelpCardWidgets {
    root: View,
    rows: Vec<HelpRowWidgets>,
    keys: Vec<String>,
    key_width: u16,
    content_width: u16,
}

/// The mounted Help poster widgets.
pub(super) struct HelpWidgets {
    pub(super) root: View,
    scroller: ScrollBox,
    body_height: Cell<u16>,
    wheel_stride: Rc<Cell<u16>>,
    cards_root: View,
    cards_layout: HelpCardsLayout,
    cards: Vec<HelpCardWidgets>,
    headings: Vec<Text>,
    dividers: Vec<Text>,
    hero_mark: AsciiFont,
    hero_title: Text,
    hero_subtitle: Text,
    static_rows: Vec<HelpRowWidgets>,
    footer: Text,
}

impl std::fmt::Debug for HelpWidgets {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("HelpWidgets").finish_non_exhaustive()
    }
}

fn display_key(source: HelpKeySource, table: &BindingTable) -> String {
    match source {
        HelpKeySource::Action(action) => {
            table.get(action).first().map_or_else(|| UNBOUND.to_owned(), |shortcut| pretty_shortcut(shortcut))
        }
        HelpKeySource::Walk => walk_keys(table),
        HelpKeySource::Literal(text) => text.to_owned(),
    }
}

fn walk_keys(table: &BindingTable) -> String {
    let directions = [Action::MoveLeft, Action::MoveUp, Action::MoveDown, Action::MoveRight];
    let keys: String = directions
        .iter()
        .filter_map(|action| table.get(*action).first())
        .map(|shortcut| pretty_shortcut(shortcut))
        .collect();
    if keys.is_empty() { UNBOUND.to_owned() } else { keys }
}

fn measured_width(app: &App, text: &str) -> u16 {
    u16::try_from(crate::shell::label::width_of(app, text)).unwrap_or(u16::MAX)
}

fn max_text_width<'a>(app: &App, texts: impl IntoIterator<Item = &'a str>) -> u16 {
    texts.into_iter().map(|text| measured_width(app, text)).max().unwrap_or(0)
}

fn build_heading(app: &App, theme: &OpenTheme, title: &str) -> (Text, Text) {
    let heading = Text::new(app, title).fg(theme.accent).bold().wrap(WrapMode::None).truncate(true).selectable(false);
    let divider = Text::new(app, "────────").fg(theme.border).wrap(WrapMode::None).truncate(true).selectable(false);
    (heading, divider)
}

fn build_key_verb_row(app: &App, theme: &OpenTheme, key: &str, verb: &str, key_width: u16) -> HelpRowWidgets {
    let key_text = Text::new(app, key)
        .width(key_width)
        .wrap(WrapMode::None)
        .truncate(true)
        .fg(theme.accent)
        .bold()
        .selectable(false);
    let verb_text =
        Text::new(app, verb).grow(1.0).wrap(WrapMode::None).truncate(true).fg(theme.foreground).selectable(false);
    let root = View::new(app)
        .row()
        .height(1)
        .gap(KEY_VERB_GAP)
        .min_width(0.0)
        .overflow(Overflow::Hidden)
        .child(&key_text)
        .child(&verb_text);
    HelpRowWidgets { root, key: key_text, verb: verb_text }
}

fn section_gap(app: &App) -> View {
    View::new(app).width(Length::Percent(100.0)).height(SECTION_GAP_ROWS)
}

struct HeroWidgets {
    root: View,
    mark: AsciiFont,
    title: Text,
    subtitle: Text,
}

struct CardsWidgets {
    root: View,
    cards: Vec<HelpCardWidgets>,
    headings: Vec<Text>,
    dividers: Vec<Text>,
}

struct SectionWidgets {
    root: View,
    heading: Text,
    divider: Text,
    rows: Vec<HelpRowWidgets>,
}

fn build_hero(app: &App, theme: &OpenTheme) -> HeroWidgets {
    let mark = AsciiFont::new(app, Font::BLOCK).selectable(false).set_text("?").colors(&[theme.accent]);
    let title =
        Text::new(app, HERO_TITLE).fg(theme.foreground).bold().wrap(WrapMode::None).truncate(true).selectable(false);
    let subtitle = Text::new(app, HERO_SUBTITLE).fg(theme.muted).wrap(WrapMode::None).truncate(true).selectable(false);
    let copy = View::new(app).column().min_width(0.0).child(&title).child(&subtitle);
    let root = View::new(app)
        .row()
        .width(Length::Percent(100.0))
        .justify(Justify::Center)
        .align_items(Align::Center)
        .gap(2)
        .overflow(Overflow::Hidden)
        .child(&mark)
        .child(&copy);
    HeroWidgets { root, mark, title, subtitle }
}

fn build_cards(app: &App, theme: &OpenTheme, table: &BindingTable) -> CardsWidgets {
    let root = View::new(app).column().width(Length::Percent(100.0));
    let mut cards = Vec::with_capacity(CARDS.len());
    let mut headings = Vec::new();
    let mut dividers = Vec::new();
    for definition in &CARDS {
        let keys: Vec<String> = definition.entries.iter().map(|entry| display_key(entry.key, table)).collect();
        let key_width = max_text_width(app, keys.iter().map(String::as_str));
        let verb_width = max_text_width(app, definition.entries.iter().map(|entry| entry.verb));
        let content_width = key_width.saturating_add(KEY_VERB_GAP).saturating_add(verb_width);
        let (heading, divider) = build_heading(app, theme, definition.title);
        let card_root =
            View::new(app).column().min_width(0.0).overflow(Overflow::Hidden).child(&heading).child(&divider);
        let mut rows = Vec::with_capacity(definition.entries.len());
        for (entry, key) in definition.entries.iter().zip(&keys) {
            let row = build_key_verb_row(app, theme, key, entry.verb, key_width);
            card_root.add(&row.root);
            rows.push(row);
        }
        headings.push(heading);
        dividers.push(divider);
        cards.push(HelpCardWidgets { root: card_root, rows, keys, key_width, content_width });
    }
    CardsWidgets { root, cards, headings, dividers }
}

fn build_mouse(app: &App, theme: &OpenTheme) -> SectionWidgets {
    let (heading, divider) = build_heading(app, theme, "MOUSE");
    let body = View::new(app).row().width(Length::Percent(100.0)).gap(CARD_GAP);
    let mut rows = Vec::new();
    for column in MOUSE_COLUMNS {
        let key_width = max_text_width(app, column.iter().map(|entry| entry.key));
        let verb_width = max_text_width(app, column.iter().map(|entry| entry.verb));
        let content_width = key_width.saturating_add(KEY_VERB_GAP).saturating_add(verb_width);
        let column_root = View::new(app).column().grow(1.0).basis(content_width).min_width(content_width).shrink(0.0);
        for entry in column {
            let row = build_key_verb_row(app, theme, entry.key, entry.verb, key_width);
            column_root.add(&row.root);
            rows.push(row);
        }
        body.add(&column_root);
    }
    let root = View::new(app).column().width(Length::Percent(100.0)).child(&heading).child(&divider).child(&body);
    SectionWidgets { root, heading, divider, rows }
}

fn build_tips(app: &App, theme: &OpenTheme) -> SectionWidgets {
    let (heading, divider) = build_heading(app, theme, "TIPS");
    let body = View::new(app).column().width(Length::Percent(100.0));
    let problem_width = max_text_width(app, TIPS.iter().map(|tip| tip.problem));
    let mut rows = Vec::with_capacity(TIPS.len());
    for tip in &TIPS {
        let row = build_key_verb_row(app, theme, tip.problem, tip.fix, problem_width);
        body.add(&row.root);
        rows.push(row);
    }
    let root = View::new(app).column().width(Length::Percent(100.0)).child(&heading).child(&divider).child(&body);
    SectionWidgets { root, heading, divider, rows }
}

fn build_footer(app: &App, theme: &OpenTheme) -> (Text, View) {
    let footer = Text::new(app, FOOTER)
        .fg(theme.muted)
        .width(Length::Percent(100.0))
        .align(Alignment::Center)
        .wrap(WrapMode::None)
        .truncate(true)
        .selectable(false);
    let row = View::new(app)
        .row()
        .width(Length::Percent(100.0))
        .height(1)
        .shrink(0.0)
        .justify(Justify::Center)
        .child(&footer);
    (footer, row)
}

/// Build the complete Help poster with its first content from the live keys.
pub(super) fn build_help_content(app: &App, theme: &OpenTheme, keys: &KeyConfig) -> HelpWidgets {
    let table = keys.binding_table();
    let root = View::new(app).column().width(Length::Percent(100.0)).visible(false);
    let scroller = ScrollBox::new(app).direction(FlexDirection::Column).width(Length::Percent(100.0)).focusable(false);
    let wheel_stride = Rc::new(Cell::new(1));
    crate::shell::grid::attach_wheel_instant(&scroller, wheel_stride.clone());
    let poster =
        View::new(app).column().width(Length::Percent(100.0)).padding_x(POSTER_PADDING_X).padding_y(POSTER_PADDING_Y);

    let hero = build_hero(app, theme);
    let cards = build_cards(app, theme, &table);
    let mouse = build_mouse(app, theme);
    let tips = build_tips(app, theme);
    poster
        .add(&hero.root)
        .add(&section_gap(app))
        .add(&cards.root)
        .add(&section_gap(app))
        .add(&mouse.root)
        .add(&section_gap(app))
        .add(&tips.root);
    scroller.add(&poster);

    let (footer, footer_row) = build_footer(app, theme);
    root.add(&scroller).add(&footer_row);

    let mut headings = cards.headings;
    headings.push(mouse.heading);
    headings.push(tips.heading);
    let mut dividers = cards.dividers;
    dividers.push(mouse.divider);
    dividers.push(tips.divider);
    let mut static_rows = mouse.rows;
    static_rows.extend(tips.rows);

    let mut help = HelpWidgets {
        root,
        scroller,
        body_height: Cell::new(0),
        wheel_stride,
        cards_root: cards.root,
        cards_layout: HelpCardsLayout::Four,
        cards: cards.cards,
        headings,
        dividers,
        hero_mark: hero.mark,
        hero_title: hero.title,
        hero_subtitle: hero.subtitle,
        static_rows,
        footer,
    };
    help.arrange_cards(app, HelpCardsLayout::Four);
    help
}

impl HelpWidgets {
    /// Repaint every poster color from the current palette.
    pub(super) fn apply_theme(&mut self, theme: &OpenTheme) {
        self.hero_mark.colors(&[theme.accent]);
        self.hero_title.fg(theme.foreground);
        self.hero_subtitle.fg(theme.muted);
        self.footer.fg(theme.muted);
        for heading in &self.headings {
            heading.fg(theme.accent);
        }
        for divider in &self.dividers {
            divider.fg(theme.border);
        }
        for row in &self.static_rows {
            row.key.fg(theme.accent);
            row.verb.fg(theme.foreground);
        }
        for card in &self.cards {
            for row in &card.rows {
                row.key.fg(theme.accent);
                row.verb.fg(theme.foreground);
            }
        }
    }

    /// Apply the poster's geometry and responsive card arrangement.
    pub(super) fn apply_layout(&mut self, app: &App, content_width: u16, content_height: u16) {
        self.root.width(content_width).height(content_height.saturating_sub(2));
        let body = help_body_height(content_height);
        self.body_height.set(body);
        self.scroller.height(body);
        let inner_width = content_width.saturating_sub(POSTER_PADDING_X.saturating_mul(2));
        let layout = HelpCardsLayout::for_content_width(inner_width);
        if layout != self.cards_layout {
            self.arrange_cards(app, layout);
        }
    }

    /// Update every card's displayed keys from the live binding table.
    pub(super) fn sync_keys(&mut self, app: &App, table: &BindingTable) {
        let mut resized = false;
        for (card, definition) in self.cards.iter_mut().zip(CARDS.iter()) {
            let keys: Vec<String> = definition.entries.iter().map(|entry| display_key(entry.key, table)).collect();
            if keys == card.keys {
                continue;
            }
            let width = max_text_width(app, keys.iter().map(String::as_str));
            let verb_width = max_text_width(app, definition.entries.iter().map(|entry| entry.verb));
            let content_width = width.saturating_add(KEY_VERB_GAP).saturating_add(verb_width);
            let width_changed = width != card.key_width;
            let content_changed = content_width != card.content_width;
            for (row, (key, previous)) in card.rows.iter_mut().zip(keys.iter().zip(&card.keys)) {
                if key != previous {
                    row.key.set_text(key.clone());
                }
                if width_changed {
                    row.key.width(width);
                }
            }
            card.keys = keys;
            card.key_width = width;
            card.content_width = content_width;
            resized |= content_changed;
        }
        if resized && self.cards_layout != HelpCardsLayout::Stacked {
            self.arrange_cards(app, self.cards_layout);
        }
    }

    /// Set the cells one wheel notch scrolls.
    pub(super) fn set_wheel_step(&self, step: u16) {
        self.wheel_stride.set(step.max(1));
    }

    /// Return the body to the top when Help opens.
    pub(super) fn reset_scroll(&self) {
        self.scroller.scroll_to(0.0, 0.0);
    }

    /// Route one Help navigation key to the body scroller.
    pub(super) fn scroll_help(&self, key: MenuKey) {
        match key {
            MenuKey::Up => {
                self.scroller.scroll_by(0.0, -SCROLL_ROWS);
            }
            MenuKey::Down => {
                self.scroller.scroll_by(0.0, SCROLL_ROWS);
            }
            MenuKey::PageUp => {
                self.scroller.scroll_by(0.0, -f64::from(self.body_height.get().max(1)));
            }
            MenuKey::PageDown => {
                self.scroller.scroll_by(0.0, f64::from(self.body_height.get().max(1)));
            }
            MenuKey::Home => {
                self.scroller.scroll_to(0.0, 0.0);
            }
            MenuKey::End => {
                self.scroller.scroll_to_bottom();
            }
            MenuKey::Left
            | MenuKey::Right
            | MenuKey::Enter
            | MenuKey::Tab
            | MenuKey::BackTab
            | MenuKey::ShiftUp
            | MenuKey::ShiftDown
            | MenuKey::Insert
            | MenuKey::Backspace
            | MenuKey::Delete
            | MenuKey::Escape
            | MenuKey::Char(_) => {}
        }
    }

    fn arrange_cards(&mut self, app: &App, layout: HelpCardsLayout) {
        self.cards_root.clear();
        match layout {
            HelpCardsLayout::Four => {
                self.cards_root.row().gap(CARD_GAP);
                for card in &self.cards {
                    card.root.grow(1.0).basis(card.content_width).min_width(card.content_width).shrink(0.0);
                    self.cards_root.add(&card.root);
                }
            }
            HelpCardsLayout::Two => {
                self.cards_root.column().gap(STACK_GAP);
                for pair in self.cards.chunks(2) {
                    let row = View::new(app).row().width(Length::Percent(100.0)).gap(CARD_GAP);
                    for card in pair {
                        card.root.grow(1.0).basis(card.content_width).min_width(card.content_width).shrink(0.0);
                        row.add(&card.root);
                    }
                    self.cards_root.add(&row);
                }
            }
            HelpCardsLayout::Stacked => {
                self.cards_root.column().gap(STACK_GAP);
                for card in &self.cards {
                    card.root.grow(0.0).width(Length::Percent(100.0)).min_width(0.0);
                    self.cards_root.add(&card.root);
                }
            }
        }
        self.cards_layout = layout;
    }
}

#[cfg(test)]
mod tests;
