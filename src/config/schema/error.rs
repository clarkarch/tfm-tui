//! Validation diagnostics: the typed error every schema row returns.

/// Explain why a value did not match its schema row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValidationError {
    /// The expected value form.
    pub expected: &'static str,
    /// The fallback used for this setting.
    pub fallback: &'static str,
}

impl ValidationError {
    pub(super) fn name() -> Self {
        Self { expected: "a built-in theme name or 'system'", fallback: "'tokyonight'" }
    }

    pub(super) fn mode() -> Self {
        Self { expected: "one of dark, light, system", fallback: "'dark'" }
    }

    pub(super) fn ui_style() -> Self {
        Self { expected: "one of solid, outline", fallback: "'solid'" }
    }

    pub(super) fn transparent_bg() -> Self {
        Self { expected: "one of off, force", fallback: "'off'" }
    }

    pub(super) fn scrim_style() -> Self {
        Self { expected: "one of fill, dim, none", fallback: "'fill'" }
    }

    pub(super) fn scrim_strength() -> Self {
        Self { expected: "an integer from 0 to 80", fallback: "50" }
    }

    pub(super) fn icon_style() -> Self {
        Self { expected: "one of filled, outline", fallback: "'filled'" }
    }

    pub(super) fn icon_mode() -> Self {
        Self { expected: "one of raster, blocks, glyph", fallback: "'raster'" }
    }

    pub(super) fn context_flag(fallback: &'static str) -> Self {
        Self { expected: "true or false", fallback }
    }

    pub(super) fn context_reorder_ms() -> Self {
        Self { expected: "an integer from 0 to 400", fallback: "120" }
    }

    pub(super) fn terminal_height() -> Self {
        Self { expected: "an integer from 4 to 30", fallback: "12" }
    }

    pub(super) fn terminal_enabled() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn terminal_inside_file_view() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn terminal_scrollback() -> Self {
        Self { expected: "an integer from 1 to 64", fallback: "10" }
    }

    pub(super) fn terminal_theme_sync() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn terminal_keep_on_exit() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    pub(super) fn terminal_paste_on_drop() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn terminal_open_at_home() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    pub(super) fn terminal_shell() -> Self {
        Self { expected: "a shell program path or name", fallback: "your login shell" }
    }

    pub(super) fn color() -> Self {
        Self { expected: "a color like #RGB, #RGBA, #RRGGBB or #RRGGBBAA", fallback: "the selected preset value" }
    }

    pub(super) fn browser_view() -> Self {
        Self { expected: "grid or list", fallback: "'grid'" }
    }

    pub(super) fn browser_show_hidden() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    pub(super) fn browser_sort() -> Self {
        Self { expected: "one of name, size, modified, type", fallback: "'name'" }
    }

    pub(super) fn browser_sort_direction() -> Self {
        Self { expected: "one of ascending, descending", fallback: "'ascending'" }
    }

    pub(super) fn browser_zoom() -> Self {
        Self { expected: "an integer from -2 to 4", fallback: "0" }
    }

    pub(super) fn browser_wrap() -> Self {
        Self { expected: "one of none, char, word", fallback: "'none'" }
    }

    pub(super) fn browser_truncate_position() -> Self {
        Self { expected: "one of left, middle, right", fallback: "'right'" }
    }

    pub(super) fn browser_tile_width() -> Self {
        Self { expected: "an integer from 8 to 32", fallback: "20" }
    }

    pub(super) fn browser_tile_height() -> Self {
        Self { expected: "an integer from 3 to 16", fallback: "5" }
    }

    pub(super) fn browser_gap() -> Self {
        Self { expected: "an integer from 0 to 4", fallback: "0" }
    }

    pub(super) fn browser_icon_size() -> Self {
        Self { expected: "an integer from 1 to 8", fallback: "3" }
    }

    pub(super) fn wheel_step() -> Self {
        Self { expected: "an integer from 1 to 20", fallback: "1" }
    }

    pub(super) fn browser_list_row_height() -> Self {
        Self { expected: "an integer from 1 to 4", fallback: "1" }
    }

    pub(super) fn type_to_search() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn search_arrow_navigation() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn recursive_search() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    pub(super) fn match_highlight() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn hidden_muted() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn folder_icons() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn tab_bar() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    pub(super) fn dual_pane() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    pub(super) fn sidebar_enabled() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn sidebar_width() -> Self {
        Self { expected: "an integer from 12 to 48", fallback: "24" }
    }

    pub(super) fn sidebar_section_titles() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    pub(super) fn sidebar_folder_icons() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn sidebar_title_position() -> Self {
        Self { expected: "one of left, middle, right", fallback: "'left'" }
    }

    pub(super) fn sidebar_title() -> Self {
        Self { expected: "one of tfm, files, none", fallback: "'tfm'" }
    }

    pub(super) fn sidebar_show_recent() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn sidebar_show_starred() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn sidebar_show_trash() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn sidebar_show_user_dirs() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn sidebar_show_bookmarks() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn sidebar_show_devices() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn sidebar_show_free_space() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    pub(super) fn double_click_ms() -> Self {
        Self { expected: "an integer from 100 to 2000", fallback: "300" }
    }

    pub(super) fn drag_threshold_cells() -> Self {
        Self { expected: "an integer from 1 to 5", fallback: "1" }
    }

    pub(super) fn loading_delay_ms() -> Self {
        Self { expected: "an integer from 0 to 5000", fallback: "150" }
    }

    pub(super) fn status_enabled() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn status_count() -> Self {
        Self { expected: "one of none, selected, selected-of-total", fallback: "'selected'" }
    }

    pub(super) fn status_show_size() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn status_show_hidden() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    pub(super) fn status_show_breakdown() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    pub(super) fn status_show_sort() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    pub(super) fn status_show_view() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    pub(super) fn status_transient() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn status_transient_navigation() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn status_padding() -> Self {
        Self { expected: "an integer from 0 to 4", fallback: "1" }
    }

    pub(super) fn status_transient_ms() -> Self {
        Self { expected: "an integer from 500 to 10000", fallback: "2500" }
    }

    pub(super) fn status_align() -> Self {
        Self { expected: "one of left, center, right", fallback: "'right'" }
    }

    pub(super) fn status_surface() -> Self {
        Self { expected: "one of file, raised, transparent", fallback: "'transparent'" }
    }

    pub(super) fn size_units() -> Self {
        Self { expected: "one of compact, binary, decimal, bytes", fallback: "'compact'" }
    }

    pub(super) fn status_click() -> Self {
        Self { expected: "one of none, invert-selection, clear-selection", fallback: "'none'" }
    }

    pub(super) fn status_position() -> Self {
        Self { expected: "one of bottom, top", fallback: "'bottom'" }
    }

    pub(super) fn notification_duration() -> Self {
        Self { expected: "an integer from 1000 to 10000", fallback: "3000" }
    }

    pub(super) fn notification_desktop() -> Self {
        Self { expected: "one of auto, always, off", fallback: "'auto'" }
    }

    pub(super) fn notification_verbosity() -> Self {
        Self { expected: "one of all, results, errors", fallback: "'all'" }
    }

    pub(super) fn notification_position() -> Self {
        Self { expected: "one of top-right, top-left, bottom-right, bottom-left", fallback: "'top-right'" }
    }

    pub(super) fn notification_bar_style() -> Self {
        Self { expected: "one of blocks, brackets, pipes, diamonds, chevrons", fallback: "'blocks'" }
    }

    pub(super) fn notification_show_icons() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    pub(super) fn notification_animation() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn animation(key: super::AnimationKey) -> Self {
        Self {
            expected: key.field().expected(),
            fallback: crate::config::animation::default_text(key.surface(), key.field()),
        }
    }

    pub(super) fn keymap_preset() -> Self {
        Self { expected: "one of tfm, explorer, finder, nautilus, dolphin, thunar, yazi", fallback: "'tfm'" }
    }

    pub(super) fn advanced_debug_overlay() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    pub(super) fn behavior_smooth_scrolling() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    pub(super) fn behavior_smooth_scroll_ms() -> Self {
        Self { expected: "an integer from 0 to 800", fallback: "160" }
    }

    pub(super) fn restore_session() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    pub(super) fn resize_edges() -> Self {
        Self { expected: "true or false", fallback: "true" }
    }

    pub(super) fn persist_undo() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    pub(super) fn thumbnail_fit() -> Self {
        Self { expected: "one of fit, crop, stretch", fallback: "'fit'" }
    }

    pub(super) fn advanced_debug_overlay_corner() -> Self {
        Self { expected: "one of top-left, top-right, bottom-left, bottom-right", fallback: "'top-right'" }
    }

    pub(super) fn advanced_log_level() -> Self {
        Self { expected: "one of off, error, warn, info, debug", fallback: "'off'" }
    }

    pub(super) fn advanced_log_console() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    pub(super) fn shortcut_list() -> Self {
        Self { expected: "an array of shortcut strings", fallback: "the preset shortcut" }
    }

    pub(super) fn fun_post_processing() -> Self {
        Self { expected: "one of the post-processing effect names, or none", fallback: "'none'" }
    }

    pub(super) fn fun_animated_effect() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }

    pub(super) fn fun_intensity() -> Self {
        Self { expected: "an integer from 0 to 100", fallback: "50" }
    }

    pub(super) fn fun_icon_effect() -> Self {
        Self {
            expected: "one of none, shadow, glow, outline, bevel, sticker, neon, gradient, reflection, inner-shadow, pixelate, chromatic",
            fallback: "'none'",
        }
    }

    pub(super) fn fun_icon_effect_intensity() -> Self {
        Self { expected: "an integer from 0 to 100", fallback: "50" }
    }

    pub(super) fn fun_icon_effect_direction() -> Self {
        Self {
            expected: "one of up, up-right, right, down-right, down, down-left, left, up-left",
            fallback: "'down-right'",
        }
    }

    pub(super) fn fun_icon_effect_spread() -> Self {
        Self { expected: "an integer from 0 to 100", fallback: "30" }
    }

    pub(super) fn fun_icon_effect_block() -> Self {
        Self { expected: "an integer from 1 to 16", fallback: "2" }
    }

    pub(super) fn fun_icon_effect_rainbow() -> Self {
        Self { expected: "true or false", fallback: "false" }
    }
}
