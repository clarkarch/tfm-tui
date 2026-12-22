//! Per-surface entrance and exit animation settings from `[animations]`.
//!
//! ## Surfaces
//!
//! Every surface owns one [`AnimationSpec`]: the file view, sidebar, top bar,
//! directory bar, tab strip, status bar, menu, context menu, dialog, toast,
//! preview, and terminal. The fields are shared even where a surface ignores
//! one, so a surface never needs a second spec shape.
//!
//! The directory bar is not a separate widget: the top bar is mounted inside
//! it, so `[animations.directory-bar]` is an alias of the top-bar spec. Reading
//! or writing either surface reaches the same one spec, and the crumbs are
//! never animated twice.
//!
//! ## Defaults
//!
//! Content surfaces start disabled. Toast starts enabled with exit on, because
//! its motion already ships. Every other surface starts with exit off. The
//! terminal surface starts disabled and stays that way.
//!
//! ## Clamps
//!
//! - `fade` and `stagger` land in `0..=100` percent.
//! - `slide`, `ms`, and `exit-ms` keep the whole `u16` range; their field type
//!   is the only bound.
//! - The item-count ceiling is not a surface field: one
//!   `[performance] animation-max-items` applies to every adapter.
//! - The terminal is forced off: `enabled` never reads true, and an adapter
//!   ignores its other fields.
//! - A surface with one item clamps stagger to that one item. The engine does
//!   that, not this value type.
//!
//! ## Invariants
//!
//! - A spec field is written only through [`AnimationSettings::set`] or
//!   [`AnimationSettings::reset`], so its clamp always holds.
//! - [`default_text`] prints the same value [`AnimationSpec::for_surface`]
//!   stores, for every surface and field.
//! - A slide direction and an easing name round-trip through their spelling.

/// The number of animation surfaces.
pub const SURFACE_COUNT: usize = 12;
/// The number of animation fields per surface.
pub const FIELD_COUNT: usize = 10;

/// The default fade strength in percent.
pub const FADE_DEFAULT: u8 = 100;
/// The default slide travel in cells.
pub const SLIDE_DEFAULT: u16 = 2;
/// The default stagger spread in percent.
pub const STAGGER_DEFAULT: u8 = 60;
/// The default entrance duration in milliseconds.
pub const MS_DEFAULT: u16 = 160;
/// The default exit duration in milliseconds.
pub const EXIT_MS_DEFAULT: u16 = 100;
/// The inclusive fade range in percent.
pub const FADE_RANGE: (u8, u8) = (0, 100);
/// The inclusive stagger range in percent.
pub const STAGGER_RANGE: (u8, u8) = (0, 100);

// The static text forms of the numeric defaults above. `default_text` must
// return `&'static str`, and the defaults test pins each text to its constant.
const ENABLED_TEXT: &str = "false";
const EXIT_TEXT: &str = "false";
const ENABLED_ON_TEXT: &str = "true";
const FADE_TEXT: &str = "100";
const SLIDE_TEXT: &str = "2";
const SLIDE_DIR_TEXT: &str = "auto";
const STAGGER_TEXT: &str = "60";
const EASE_TEXT: &str = "out-quad";
const MS_TEXT: &str = "160";
const EXIT_MS_TEXT: &str = "100";
const CONTAINER_TEXT: &str = "false";

/// One UI surface that can animate its items.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnimationSurface {
    /// The file view rows and tiles.
    Files,
    /// The places sidebar.
    Sidebar,
    /// The top bar crumbs.
    TopBar,
    /// The directory bar crumbs.
    DirectoryBar,
    /// The tab strip chips.
    TabStrip,
    /// The status bar line.
    StatusBar,
    /// The root and Settings menu rows.
    Menu,
    /// The right-click menu rows.
    ContextMenu,
    /// The dialog rows.
    Dialog,
    /// The toast cards.
    Toast,
    /// The preview header and body rows.
    Preview,
    /// The terminal drawer, which never animates.
    Terminal,
}

impl AnimationSurface {
    /// Every surface in schema order.
    pub const ALL: [Self; SURFACE_COUNT] = [
        Self::Files,
        Self::Sidebar,
        Self::TopBar,
        Self::DirectoryBar,
        Self::TabStrip,
        Self::StatusBar,
        Self::Menu,
        Self::ContextMenu,
        Self::Dialog,
        Self::Toast,
        Self::Preview,
        Self::Terminal,
    ];

    /// The surface's TOML table name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Sidebar => "sidebar",
            Self::TopBar => "top-bar",
            Self::DirectoryBar => "directory-bar",
            Self::TabStrip => "tab-strip",
            Self::StatusBar => "status-bar",
            Self::Menu => "menu",
            Self::ContextMenu => "context-menu",
            Self::Dialog => "dialog",
            Self::Toast => "toast",
            Self::Preview => "preview",
            Self::Terminal => "terminal",
        }
    }

    /// The surface's human label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Files => "Files",
            Self::Sidebar => "Sidebar",
            Self::TopBar => "Top bar",
            Self::DirectoryBar => "Directory bar",
            Self::TabStrip => "Tab strip",
            Self::StatusBar => "Status bar",
            Self::Menu => "Menu",
            Self::ContextMenu => "Right-click",
            Self::Dialog => "Dialog",
            Self::Toast => "Toast",
            Self::Preview => "Preview",
            Self::Terminal => "Terminal",
        }
    }
}

/// One configurable field of an animation spec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnimationField {
    /// The master switch.
    Enabled,
    /// The starting opacity percent.
    Fade,
    /// The travel in cells.
    Slide,
    /// The travel direction.
    SlideDir,
    /// The spread over the item list in percent.
    Stagger,
    /// The easing name.
    Ease,
    /// The entrance duration.
    Ms,
    /// Whether the leaving half runs.
    Exit,
    /// The exit duration.
    ExitMs,
    /// Whether the surface container animates too.
    Container,
}

impl AnimationField {
    /// Every field in schema order.
    pub const ALL: [Self; FIELD_COUNT] = [
        Self::Enabled,
        Self::Fade,
        Self::Slide,
        Self::SlideDir,
        Self::Stagger,
        Self::Ease,
        Self::Ms,
        Self::Exit,
        Self::ExitMs,
        Self::Container,
    ];

    /// The field's TOML key.
    #[must_use]
    pub const fn toml_key(self) -> &'static str {
        match self {
            Self::Enabled => "enabled",
            Self::Fade => "fade",
            Self::Slide => "slide",
            Self::SlideDir => "slide-dir",
            Self::Stagger => "stagger",
            Self::Ease => "ease",
            Self::Ms => "ms",
            Self::Exit => "exit",
            Self::ExitMs => "exit-ms",
            Self::Container => "container",
        }
    }

    /// The field's human label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Enabled => "Enabled",
            Self::Fade => "Fade",
            Self::Slide => "Slide",
            Self::SlideDir => "Slide direction",
            Self::Stagger => "Stagger",
            Self::Ease => "Easing",
            Self::Ms => "Entrance length",
            Self::Exit => "Exit",
            Self::ExitMs => "Exit length",
            Self::Container => "Container",
        }
    }

    /// One line of help for the field.
    #[must_use]
    pub const fn help(self) -> &'static str {
        match self {
            Self::Enabled => "Animate this surface's items.",
            Self::Fade => "Starting opacity percent: 0 is no fade, 100 starts invisible.",
            Self::Slide => "Travel in cells: 0 is no translate. The Settings row steps 0 to 8.",
            Self::SlideDir => "Choose auto, left, right, up, or down.",
            Self::Stagger => "Spread the item starts over this percent of the duration.",
            Self::Ease => "Pick the easing curve.",
            Self::Ms => {
                "Entrance milliseconds; 0 shows the final frame at once. The Settings row steps 0 to 1000 by 20."
            }
            Self::Exit => "Run the leaving half; off drops the old items at once.",
            Self::ExitMs => "Exit milliseconds; 0 drops the old items at once. The Settings row steps 0 to 1000 by 20.",
            Self::Container => "Also animate the surface container: an overlay's panel and its fill scrim.",
        }
    }

    /// The accepted value form, for a validation message.
    #[must_use]
    pub const fn expected(self) -> &'static str {
        match self {
            Self::Enabled | Self::Exit | Self::Container => "true or false",
            Self::Fade | Self::Stagger => "an integer from 0 to 100",
            Self::Slide | Self::Ms | Self::ExitMs => "an integer from 0 to 65535",
            Self::SlideDir => "one of auto, left, right, up, down",
            Self::Ease => "a named easing",
        }
    }
}

/// The direction a slide travels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SlideDir {
    /// Let the surface choose.
    #[default]
    Auto,
    /// Travel left.
    Left,
    /// Travel right.
    Right,
    /// Travel up.
    Up,
    /// Travel down.
    Down,
}

impl SlideDir {
    /// Parse a direction name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "auto" => Some(Self::Auto),
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "up" => Some(Self::Up),
            "down" => Some(Self::Down),
            _ => None,
        }
    }

    /// The config spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Left => "left",
            Self::Right => "right",
            Self::Up => "up",
            Self::Down => "down",
        }
    }
}

/// The easing curve an adapter maps to the framework's easing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Ease {
    /// Constant speed.
    Linear,
    /// Quadratic, accelerating.
    InQuad,
    /// Quadratic, decelerating.
    #[default]
    OutQuad,
    /// Quadratic at both ends.
    InOutQuad,
    /// Exponential, accelerating.
    InExpo,
    /// Exponential, decelerating.
    OutExpo,
    /// Sine at both ends.
    InOutSine,
    /// Bounce at the start.
    InBounce,
    /// Bounce at the end.
    OutBounce,
    /// Overshoot and spring.
    OutElastic,
    /// Circular, accelerating.
    InCirc,
    /// Circular, decelerating.
    OutCirc,
    /// Circular at both ends.
    InOutCirc,
    /// Pull back, then move.
    InBack,
    /// Overshoot, then return.
    OutBack,
    /// Pull back and overshoot.
    InOutBack,
}

impl Ease {
    /// Every easing in name order.
    pub const ALL: [Self; 16] = [
        Self::Linear,
        Self::InQuad,
        Self::OutQuad,
        Self::InOutQuad,
        Self::InExpo,
        Self::OutExpo,
        Self::InOutSine,
        Self::InBounce,
        Self::OutBounce,
        Self::OutElastic,
        Self::InCirc,
        Self::OutCirc,
        Self::InOutCirc,
        Self::InBack,
        Self::OutBack,
        Self::InOutBack,
    ];

    /// Parse an easing name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|ease| ease.as_str() == text)
    }

    /// The config spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::InQuad => "in-quad",
            Self::OutQuad => "out-quad",
            Self::InOutQuad => "in-out-quad",
            Self::InExpo => "in-expo",
            Self::OutExpo => "out-expo",
            Self::InOutSine => "in-out-sine",
            Self::InBounce => "in-bounce",
            Self::OutBounce => "out-bounce",
            Self::OutElastic => "out-elastic",
            Self::InCirc => "in-circ",
            Self::OutCirc => "out-circ",
            Self::InOutCirc => "in-out-circ",
            Self::InBack => "in-back",
            Self::OutBack => "out-back",
            Self::InOutBack => "in-out-back",
        }
    }
}

/// The default value text for one surface field.
#[must_use]
pub const fn default_text(surface: AnimationSurface, field: AnimationField) -> &'static str {
    match field {
        AnimationField::Enabled => {
            if matches!(surface, AnimationSurface::Toast) {
                ENABLED_ON_TEXT
            } else {
                ENABLED_TEXT
            }
        }
        AnimationField::Exit => {
            if matches!(surface, AnimationSurface::Toast) {
                ENABLED_ON_TEXT
            } else {
                EXIT_TEXT
            }
        }
        AnimationField::Fade => FADE_TEXT,
        AnimationField::Slide => SLIDE_TEXT,
        AnimationField::SlideDir => SLIDE_DIR_TEXT,
        AnimationField::Stagger => STAGGER_TEXT,
        AnimationField::Ease => EASE_TEXT,
        AnimationField::Ms => MS_TEXT,
        AnimationField::ExitMs => EXIT_MS_TEXT,
        AnimationField::Container => CONTAINER_TEXT,
    }
}

/// One surface's validated animation settings.
#[allow(clippy::struct_excessive_bools, reason = "enabled and exit are independent switches")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnimationSpec {
    enabled: bool,
    fade: u8,
    slide: u16,
    slide_dir: SlideDir,
    stagger: u8,
    ease: Ease,
    ms: u16,
    exit: bool,
    exit_ms: u16,
    container: bool,
}

impl AnimationSpec {
    /// The default spec for one surface, with every clamp applied.
    #[must_use]
    pub const fn for_surface(surface: AnimationSurface) -> Self {
        let toast = matches!(surface, AnimationSurface::Toast);
        Self {
            enabled: toast,
            fade: FADE_DEFAULT,
            slide: SLIDE_DEFAULT,
            slide_dir: SlideDir::Auto,
            stagger: STAGGER_DEFAULT,
            ease: Ease::OutQuad,
            ms: MS_DEFAULT,
            exit: toast,
            exit_ms: EXIT_MS_DEFAULT,
            container: false,
        }
    }

    /// Whether the animation runs at all.
    #[must_use]
    pub const fn enabled(self) -> bool {
        self.enabled
    }

    /// The starting opacity percent.
    #[must_use]
    pub const fn fade(self) -> u8 {
        self.fade
    }

    /// The travel in cells.
    #[must_use]
    pub const fn slide(self) -> u16 {
        self.slide
    }

    /// The travel direction.
    #[must_use]
    pub const fn slide_dir(self) -> SlideDir {
        self.slide_dir
    }

    /// The spread over the item list in percent.
    #[must_use]
    pub const fn stagger(self) -> u8 {
        self.stagger
    }

    /// The easing curve.
    #[must_use]
    pub const fn ease(self) -> Ease {
        self.ease
    }

    /// The entrance duration.
    #[must_use]
    pub const fn ms(self) -> u16 {
        self.ms
    }

    /// Whether the leaving half runs.
    #[must_use]
    pub const fn exit(self) -> bool {
        self.exit
    }

    /// The exit duration.
    #[must_use]
    pub const fn exit_ms(self) -> u16 {
        self.exit_ms
    }

    /// Whether the surface container also animates.
    #[must_use]
    pub const fn container(self) -> bool {
        self.container
    }

    /// The same spec with a different stagger spread.
    ///
    /// The container is one item, so its adapter runs it with stagger 0 rather
    /// than inheriting the row list's spread.
    #[must_use]
    pub const fn with_stagger(mut self, stagger: u8) -> Self {
        self.stagger = stagger;
        self
    }

    /// Whether a list of `items` entries is small enough to animate.
    ///
    /// The one global ceiling comes from `[performance] animation-max-items`.
    /// `0` means never animate, not "only empty lists".
    #[must_use]
    pub fn runs_for(self, items: usize, max_items: u32) -> bool {
        self.enabled && max_items > 0 && items <= usize::try_from(max_items).unwrap_or(usize::MAX)
    }

    /// One field as a typed value.
    #[must_use]
    pub const fn value(self, field: AnimationField) -> AnimationValue {
        match field {
            AnimationField::Enabled => AnimationValue::Enabled(self.enabled),
            AnimationField::Fade => AnimationValue::Fade(self.fade),
            AnimationField::Slide => AnimationValue::Slide(self.slide),
            AnimationField::SlideDir => AnimationValue::SlideDir(self.slide_dir),
            AnimationField::Stagger => AnimationValue::Stagger(self.stagger),
            AnimationField::Ease => AnimationValue::Ease(self.ease),
            AnimationField::Ms => AnimationValue::Ms(self.ms),
            AnimationField::Exit => AnimationValue::Exit(self.exit),
            AnimationField::ExitMs => AnimationValue::ExitMs(self.exit_ms),
            AnimationField::Container => AnimationValue::Container(self.container),
        }
    }
}

/// One typed animation field value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimationValue {
    /// The master switch.
    Enabled(bool),
    /// The starting opacity percent.
    Fade(u8),
    /// The travel in cells.
    Slide(u16),
    /// The travel direction.
    SlideDir(SlideDir),
    /// The spread over the item list in percent.
    Stagger(u8),
    /// The easing curve.
    Ease(Ease),
    /// The entrance duration.
    Ms(u16),
    /// Whether the leaving half runs.
    Exit(bool),
    /// The exit duration.
    ExitMs(u16),
    /// Whether the surface container also animates.
    Container(bool),
}

impl AnimationValue {
    /// The field this value belongs to.
    #[must_use]
    pub const fn field(self) -> AnimationField {
        match self {
            Self::Enabled(_) => AnimationField::Enabled,
            Self::Fade(_) => AnimationField::Fade,
            Self::Slide(_) => AnimationField::Slide,
            Self::SlideDir(_) => AnimationField::SlideDir,
            Self::Stagger(_) => AnimationField::Stagger,
            Self::Ease(_) => AnimationField::Ease,
            Self::Ms(_) => AnimationField::Ms,
            Self::Exit(_) => AnimationField::Exit,
            Self::ExitMs(_) => AnimationField::ExitMs,
            Self::Container(_) => AnimationField::Container,
        }
    }
}

/// One surface field identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AnimationKey {
    surface: AnimationSurface,
    field: AnimationField,
}

impl AnimationKey {
    /// Build one field identity.
    #[must_use]
    pub const fn new(surface: AnimationSurface, field: AnimationField) -> Self {
        Self { surface, field }
    }

    /// The surface.
    #[must_use]
    pub const fn surface(self) -> AnimationSurface {
        self.surface
    }

    /// The field.
    #[must_use]
    pub const fn field(self) -> AnimationField {
        self.field
    }
}

/// Every surface's animation settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnimationSettings {
    files: AnimationSpec,
    sidebar: AnimationSpec,
    top_bar: AnimationSpec,
    tab_strip: AnimationSpec,
    status_bar: AnimationSpec,
    menu: AnimationSpec,
    context_menu: AnimationSpec,
    dialog: AnimationSpec,
    toast: AnimationSpec,
    preview: AnimationSpec,
    terminal: AnimationSpec,
}

impl Default for AnimationSettings {
    fn default() -> Self {
        Self {
            files: AnimationSpec::for_surface(AnimationSurface::Files),
            sidebar: AnimationSpec::for_surface(AnimationSurface::Sidebar),
            top_bar: AnimationSpec::for_surface(AnimationSurface::TopBar),
            tab_strip: AnimationSpec::for_surface(AnimationSurface::TabStrip),
            status_bar: AnimationSpec::for_surface(AnimationSurface::StatusBar),
            menu: AnimationSpec::for_surface(AnimationSurface::Menu),
            context_menu: AnimationSpec::for_surface(AnimationSurface::ContextMenu),
            dialog: AnimationSpec::for_surface(AnimationSurface::Dialog),
            toast: AnimationSpec::for_surface(AnimationSurface::Toast),
            preview: AnimationSpec::for_surface(AnimationSurface::Preview),
            terminal: AnimationSpec::for_surface(AnimationSurface::Terminal),
        }
    }
}

impl AnimationSettings {
    /// One surface's spec.
    #[must_use]
    pub const fn spec(&self, surface: AnimationSurface) -> AnimationSpec {
        match surface {
            AnimationSurface::Files => self.files,
            AnimationSurface::Sidebar => self.sidebar,
            AnimationSurface::TopBar | AnimationSurface::DirectoryBar => self.top_bar,
            AnimationSurface::TabStrip => self.tab_strip,
            AnimationSurface::StatusBar => self.status_bar,
            AnimationSurface::Menu => self.menu,
            AnimationSurface::ContextMenu => self.context_menu,
            AnimationSurface::Dialog => self.dialog,
            AnimationSurface::Toast => self.toast,
            AnimationSurface::Preview => self.preview,
            AnimationSurface::Terminal => self.terminal,
        }
    }

    /// Write one field, applying its clamp.
    pub fn set(&mut self, surface: AnimationSurface, value: AnimationValue) {
        let spec = self.spec_mut(surface);
        match value {
            AnimationValue::Enabled(enabled) => spec.enabled = enabled,
            AnimationValue::Fade(fade) => spec.fade = fade.min(FADE_RANGE.1),
            AnimationValue::Slide(slide) => spec.slide = slide,
            AnimationValue::SlideDir(direction) => spec.slide_dir = direction,
            AnimationValue::Stagger(stagger) => spec.stagger = stagger.min(STAGGER_RANGE.1),
            AnimationValue::Ease(ease) => spec.ease = ease,
            AnimationValue::Ms(ms) => spec.ms = ms,
            AnimationValue::Exit(exit) => spec.exit = exit,
            AnimationValue::ExitMs(exit_ms) => spec.exit_ms = exit_ms,
            AnimationValue::Container(container) => spec.container = container,
        }
        if matches!(surface, AnimationSurface::Terminal) {
            spec.enabled = false;
        }
    }

    /// Restore one field to its surface default.
    pub fn reset(&mut self, key: AnimationKey) {
        let default = AnimationSpec::for_surface(key.surface());
        self.set(key.surface(), default.value(key.field()));
    }

    /// One surface's spec, mutably.
    fn spec_mut(&mut self, surface: AnimationSurface) -> &mut AnimationSpec {
        match surface {
            AnimationSurface::Files => &mut self.files,
            AnimationSurface::Sidebar => &mut self.sidebar,
            AnimationSurface::TopBar | AnimationSurface::DirectoryBar => &mut self.top_bar,
            AnimationSurface::TabStrip => &mut self.tab_strip,
            AnimationSurface::StatusBar => &mut self.status_bar,
            AnimationSurface::Menu => &mut self.menu,
            AnimationSurface::ContextMenu => &mut self.context_menu,
            AnimationSurface::Dialog => &mut self.dialog,
            AnimationSurface::Toast => &mut self.toast,
            AnimationSurface::Preview => &mut self.preview,
            AnimationSurface::Terminal => &mut self.terminal,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AnimationField, AnimationKey, AnimationSettings, AnimationSpec, AnimationSurface, AnimationValue, Ease,
        FADE_DEFAULT, MS_DEFAULT, STAGGER_DEFAULT, SlideDir, default_text,
    };

    #[test]
    fn content_surfaces_start_off_and_toast_starts_on() {
        let settings = AnimationSettings::default();
        for surface in AnimationSurface::ALL {
            let spec = settings.spec(surface);
            if surface == AnimationSurface::Toast {
                assert!(spec.enabled(), "toast keeps its shipped motion");
                assert!(spec.exit(), "toast keeps its shipped fade out");
            } else {
                assert!(!spec.enabled(), "{surface:?} starts off");
                assert!(!spec.exit(), "{surface:?} starts with exit off");
            }
        }
    }

    #[test]
    fn the_terminal_is_forced_off_even_when_configured_on() {
        let mut settings = AnimationSettings::default();
        settings.set(AnimationSurface::Terminal, AnimationValue::Enabled(true));
        assert!(!settings.spec(AnimationSurface::Terminal).enabled());
        assert!(!AnimationSpec::for_surface(AnimationSurface::Terminal).enabled());
    }

    #[test]
    fn every_default_matches_the_spec_value() {
        for surface in AnimationSurface::ALL {
            let spec = AnimationSpec::for_surface(surface);
            for field in AnimationField::ALL {
                let text = default_text(surface, field);
                let value = spec.value(field);
                #[allow(clippy::match_same_arms, reason = "different payload types render the same way")]
                let rendered = match value {
                    AnimationValue::Enabled(value) | AnimationValue::Exit(value) => value.to_string(),
                    AnimationValue::Fade(value) | AnimationValue::Stagger(value) => value.to_string(),
                    AnimationValue::Slide(value) | AnimationValue::Ms(value) | AnimationValue::ExitMs(value) => {
                        value.to_string()
                    }
                    AnimationValue::Container(value) => value.to_string(),
                    AnimationValue::SlideDir(value) => value.as_str().to_owned(),
                    AnimationValue::Ease(value) => value.as_str().to_owned(),
                };
                assert_eq!(text, rendered, "{surface:?}.{field:?}");
            }
        }
        assert_eq!(FADE_DEFAULT, 100);
        assert_eq!(STAGGER_DEFAULT, 60);
        assert_eq!(MS_DEFAULT, 160);
    }

    #[test]
    fn fade_and_stagger_clamp_but_the_wider_fields_do_not() {
        let mut settings = AnimationSettings::default();
        let files = AnimationSurface::Files;
        settings.set(files, AnimationValue::Fade(250));
        settings.set(files, AnimationValue::Stagger(250));
        settings.set(files, AnimationValue::Slide(u16::MAX));
        settings.set(files, AnimationValue::Ms(u16::MAX));
        settings.set(files, AnimationValue::ExitMs(u16::MAX));
        let spec = settings.spec(files);
        assert_eq!(spec.fade(), 100);
        assert_eq!(spec.stagger(), 100);
        assert_eq!(spec.slide(), u16::MAX);
        assert_eq!(spec.ms(), u16::MAX);
        assert_eq!(spec.exit_ms(), u16::MAX);
    }

    #[test]
    fn a_reset_restores_the_surface_default() {
        let mut settings = AnimationSettings::default();
        let toast = AnimationSurface::Toast;
        let key = AnimationKey::new(toast, AnimationField::Enabled);
        settings.set(toast, AnimationValue::Enabled(false));
        assert!(!settings.spec(toast).enabled());
        settings.reset(key);
        assert!(settings.spec(toast).enabled());
        let files = AnimationKey::new(AnimationSurface::Files, AnimationField::Fade);
        settings.set(AnimationSurface::Files, AnimationValue::Fade(10));
        settings.reset(files);
        assert_eq!(settings.spec(AnimationSurface::Files).fade(), FADE_DEFAULT);
    }

    #[test]
    fn directions_and_easings_round_trip() {
        for direction in [SlideDir::Auto, SlideDir::Left, SlideDir::Right, SlideDir::Up, SlideDir::Down] {
            assert_eq!(SlideDir::parse(direction.as_str()), Some(direction));
        }
        assert_eq!(SlideDir::parse("sideways"), None);
        assert_eq!(SlideDir::default(), SlideDir::Auto);
        for ease in Ease::ALL {
            assert_eq!(Ease::parse(ease.as_str()), Some(ease), "{ease:?}");
        }
        assert_eq!(Ease::parse("nope"), None);
        assert_eq!(Ease::default(), Ease::OutQuad);
        assert_eq!(Ease::ALL.len(), 16);
    }

    #[test]
    fn the_global_max_items_gates_the_run_and_zero_never_runs() {
        let mut settings = AnimationSettings::default();
        let files = AnimationSurface::Files;
        assert!(!settings.spec(files).runs_for(0, 500), "the surface is disabled");
        settings.set(files, AnimationValue::Enabled(true));
        assert!(settings.spec(files).runs_for(3, 3));
        assert!(!settings.spec(files).runs_for(4, 3));
        assert!(!settings.spec(files).runs_for(0, 0), "zero means never animate");
        assert!(!settings.spec(files).runs_for(3, 0));
    }
}
