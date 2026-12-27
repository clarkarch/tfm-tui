use super::{
    CARDS, FOOTER, HERO_SUBTITLE, HERO_TITLE, HelpCardsLayout, HelpKeySource, HelpWidgets, MOUSE_COLUMNS,
    POSTER_PADDING_X, TIPS, build_help_content, display_key, walk_keys,
};
use crate::config::UiStyle;
use crate::keys::action::Action;
use crate::keys::config::KeyConfig;
use crate::keys::presets::{BindingTable, KeymapPreset};
use crate::shell::layout::{FloatingPanelKind, ShellViewport, floating_panel_layout};
use crate::shell::runtime::MenuKey;
use opentui::prelude::{Container, Theme, Widget};
use opentui::testing::TestApp;

fn table_for(preset: KeymapPreset) -> BindingTable {
    KeyConfig::new(preset, Vec::new()).binding_table()
}

fn mount(app: &TestApp, keys: &KeyConfig, width: u16, height: u16) -> HelpWidgets {
    let theme = Theme::dark();
    let mut help = build_help_content(app, &theme, keys);
    let layout = floating_panel_layout(ShellViewport { width, height }, FloatingPanelKind::Help, UiStyle::Solid);
    help.apply_layout(app, layout.content_width, layout.content_height);
    help.root.visible(true);
    app.root().add(&help.root);
    help
}

#[test]
fn the_cards_keep_the_expected_titles_order_verbs_and_actions() {
    let titles: Vec<&str> = CARDS.iter().map(|card| card.title).collect();
    assert_eq!(titles, ["MOVE", "EDIT", "VIEW", "GO"]);
    let verbs: Vec<Vec<&str>> =
        CARDS.iter().map(|card| card.entries.iter().map(|entry| entry.verb).collect()).collect();
    assert_eq!(
        verbs,
        [
            vec!["Walk around", "Open", "Up a folder", "Find it"],
            vec!["Copy", "Cut", "Paste here", "Duplicate", "Trash", "Rename", "Undo", "Redo"],
            vec!["Hidden files", "Grid or list", "Preview", "Bigger", "Smaller"],
            vec!["Command palette", "New tab", "Close tab", "Next tab", "Other pane", "Terminal here"],
        ]
    );
    let actions = Action::all().collect::<Vec<_>>();
    for card in &CARDS {
        for entry in card.entries {
            if let HelpKeySource::Action(action) = entry.key {
                assert!(actions.contains(&action), "{action:?} is a real action");
            }
        }
    }
}

#[test]
fn mouse_tips_and_footer_copy_are_present_and_fit_the_poster() {
    assert!(MOUSE_COLUMNS.iter().all(|column| !column.is_empty()));
    for column in MOUSE_COLUMNS {
        for row in column {
            assert_ne!(row.key, "");
            assert_ne!(row.verb, "");
        }
    }
    assert_eq!(TIPS.len(), 6);
    assert_eq!(TIPS[0].problem, "icons artifacting/buggy?");
    assert_eq!(TIPS[5].fix, "enable gpm");
    for tip in &TIPS {
        assert_ne!(tip.problem, "");
        assert_ne!(tip.fix, "");
        assert!(!tip.problem.contains('—') && !tip.fix.contains('—'));
    }
    let inner_width = 120usize - usize::from(POSTER_PADDING_X) * 2;
    assert_eq!(inner_width, 116);
    let width = TIPS.iter().map(|tip| tip.problem.chars().count()).max().unwrap_or(0);
    for tip in &TIPS {
        let padded = format!("{:<width$}  {}", tip.problem, tip.fix);
        assert!(padded.chars().count() <= inner_width, "{padded:?} overflows {inner_width}");
    }
    assert_eq!(HERO_TITLE, "Lost? Start here.");
    assert_eq!(HERO_SUBTITLE, "The only ones you need to get started.");
    assert_eq!(FOOTER, "F1 opens or closes this · ↑/↓ or wheel to scroll");
}

#[test]
fn live_keys_follow_presets_overrides_unbinds_and_directions() {
    let yazi = table_for(KeymapPreset::Yazi);
    let copy = CARDS[1].entries[0].key;
    assert_eq!(display_key(copy, &yazi), "Y");
    let walk = CARDS[0].entries[0].key;
    assert_eq!(display_key(walk, &yazi), "←↑↓→");

    let mut config = KeyConfig::default();
    config.set_binding(Action::Copy, vec!["ctrl+shift+c".to_owned()]);
    assert_eq!(display_key(copy, &config.binding_table()), "Ctrl+Shift+C");
    config.set_binding(Action::Copy, Vec::new());
    assert_eq!(display_key(copy, &config.binding_table()), "—");

    let mut directions = KeyConfig::default();
    directions.set_binding(Action::MoveLeft, vec!["h".to_owned()]);
    directions.set_binding(Action::MoveUp, vec!["k".to_owned()]);
    directions.set_binding(Action::MoveDown, vec!["j".to_owned()]);
    directions.set_binding(Action::MoveRight, vec!["l".to_owned()]);
    assert_eq!(walk_keys(&directions.binding_table()), "HKJL");
    directions.set_binding(Action::MoveUp, Vec::new());
    assert_eq!(walk_keys(&directions.binding_table()), "HJL");
}

#[test]
fn the_initial_help_content_uses_the_live_preset() {
    let app = TestApp::new(100, 24);
    let keys = KeyConfig::new(KeymapPreset::Yazi, Vec::new());
    let help = mount(&app, &keys, 100, 24);
    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("Lost? Start here."), "{text}");
    assert!(text.contains("MOVE"), "{text}");
    assert!(text.contains("Find it"), "{text}");
    assert!(text.contains('Y'), "Yazi copy y shows:\n{text}");
    assert!(!text.contains("Ctrl+C"), "the default copy key should not show:\n{text}");
    drop(help);
}

#[test]
fn a_live_keymap_change_repaints_the_open_help_row() {
    let app = TestApp::new(100, 24);
    let mut config = KeyConfig::default();
    let mut help = mount(&app, &config, 100, 24);
    assert!(app.render().text().contains("Ctrl+C"));
    config.set_binding(Action::Copy, vec!["y".to_owned()]);
    help.sync_keys(&app, &config.binding_table());
    let frame = app.render();
    assert!(frame.text().contains('Y'), "the row should repaint:\n{}", frame.text());
    assert!(!frame.text().contains("Ctrl+C"), "the old key should disappear:\n{}", frame.text());
    config.set_binding(Action::Copy, Vec::new());
    help.sync_keys(&app, &config.binding_table());
    assert!(app.render().text().contains("—"), "an unbind shows the dash");
}

#[test]
fn the_poster_renders_hero_cards_mouse_tips_and_pinned_footer() {
    let app = TestApp::new(120, 24);
    let config = KeyConfig::default();
    let help = mount(&app, &config, 120, 24);
    let top = app.render();
    let top_text = top.text();
    assert!(top_text.contains("Lost? Start here."), "{top_text}");
    assert!(top_text.contains("The only ones you need to get started."), "{top_text}");
    for title in ["MOVE", "EDIT", "VIEW", "GO"] {
        assert!(top_text.contains(title), "{title} should render:\n{top_text}");
    }
    assert!(top_text.contains(FOOTER), "the pinned footer shows:\n{top_text}");
    let (_, footer_row) = find(&top, FOOTER);
    assert!(top_text.contains("←↑↓→"), "the walk row shows arrows:\n{top_text}");

    // Scroll through the body to the mouse strip and both tips.
    help.scroll_help(MenuKey::Down);
    let _ = app.render();
    help.scroll_help(MenuKey::End);
    let bottom = app.render();
    let bottom_text = bottom.text();
    assert!(bottom_text.contains("MOUSE"), "MOUSE strip renders:\n{bottom_text}");
    assert!(bottom_text.contains("TIPS"), "TIPS strip renders:\n{bottom_text}");
    assert!(bottom_text.contains(TIPS[0].problem), "first tip renders:\n{bottom_text}");
    assert!(bottom_text.contains(TIPS[TIPS.len() - 1].problem), "last tip renders:\n{bottom_text}");
    assert!(bottom_text.contains(FOOTER), "the footer stays pinned:\n{bottom_text}");
    let (_, scrolled_row) = find(&bottom, FOOTER);
    assert_eq!(footer_row, scrolled_row, "scrolling never moves the footer");
    help.scroll_help(MenuKey::Home);
    let _ = app.render();
    assert!(app.render().text().contains("Lost? Start here."), "Home returns to the top");
}

#[test]
fn a_short_terminal_keeps_the_footer_pinned_and_reachable() {
    let app = TestApp::new(100, 14);
    let config = KeyConfig::default();
    let help = mount(&app, &config, 100, 14);
    let frame = app.render();
    assert!(frame.text().contains(FOOTER), "the footer stays visible:\n{}", frame.text());
    let (_, footer_row) = find(&frame, FOOTER);
    help.scroll_help(MenuKey::End);
    let scrolled = app.render();
    let (_, scrolled_row) = find(&scrolled, FOOTER);
    assert_eq!(footer_row, scrolled_row, "the footer stays pinned on a short terminal");
    assert!(scrolled.text().contains(TIPS[TIPS.len() - 1].problem), "End reaches the last tip");
}

#[test]
fn the_card_grid_uses_the_three_breakpoints() {
    assert_eq!(HelpCardsLayout::for_content_width(104), HelpCardsLayout::Four);
    assert_eq!(HelpCardsLayout::for_content_width(120), HelpCardsLayout::Four);
    assert_eq!(HelpCardsLayout::for_content_width(103), HelpCardsLayout::Two);
    assert_eq!(HelpCardsLayout::for_content_width(56), HelpCardsLayout::Two);
    assert_eq!(HelpCardsLayout::for_content_width(55), HelpCardsLayout::Stacked);
    assert_eq!(HelpCardsLayout::for_content_width(44), HelpCardsLayout::Stacked);

    let keys = KeyConfig::default();
    let row = |frame: &opentui::testing::Capture, title: &str| find(frame, title).1;
    let app = TestApp::new(120, 60);
    let help = mount(&app, &keys, 120, 60);
    let frame = app.render();
    assert_eq!(row(&frame, "MOVE"), row(&frame, "EDIT"), "wide cards share one row");
    assert_eq!(row(&frame, "MOVE"), row(&frame, "VIEW"));
    assert_eq!(row(&frame, "MOVE"), row(&frame, "GO"));
    drop(help);

    let app = TestApp::new(64, 60);
    let help = mount(&app, &keys, 64, 60);
    let frame = app.render();
    assert_eq!(row(&frame, "MOVE"), row(&frame, "EDIT"), "two columns pair MOVE and EDIT");
    assert_eq!(row(&frame, "VIEW"), row(&frame, "GO"), "two columns pair VIEW and GO");
    assert!(row(&frame, "VIEW") > row(&frame, "MOVE"), "the second pair sits below");
    drop(help);

    let app = TestApp::new(48, 60);
    let help = mount(&app, &keys, 48, 60);
    let frame = app.render();
    let rows: Vec<u16> = ["MOVE", "EDIT", "VIEW", "GO"].iter().map(|title| row(&frame, title)).collect();
    assert!(rows.windows(2).all(|pair| pair[0] < pair[1]), "stacked cards follow one another: {rows:?}");
    drop(help);
}

fn find(frame: &opentui::testing::Capture, needle: &str) -> (u16, u16) {
    for y in 0..frame.height {
        if let Some(byte) = frame.row(y).find(needle) {
            let mut start = 0;
            for column in 0..frame.width {
                let cell = frame.cell(column, y).expect("cell");
                let end = start + cell.symbol.len();
                if byte >= start && byte < end {
                    return (u16::try_from(column).expect("column"), u16::try_from(y).expect("row"));
                }
                start = end;
            }
        }
    }
    panic!("{needle:?} should be visible:\n{}", frame.text());
}
