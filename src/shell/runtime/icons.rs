//! Icon presentation: the graphics capability, the flattening backdrop, and
//! surface repaints.
//!
//! The capability read settles from terminal setup replies, so a startup
//! snapshot sees none of them. Reading the live session after the terminal
//! reports itself is where the runtime learns it can keep straight alpha.

use super::ShellRuntime;
use crate::config::{TransparentBg, UiSettings};
use crate::icons::runtime::{GraphicsSupport, IconRuntime, ProtocolSettlement, graphics_support_for_session};
use crate::theme::Color;
use opentui::native::{Capabilities, ImageProtocol};
use opentui::prelude::App;
use std::ffi::OsString;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// Build the icon runtime with the app's live capabilities, metrics, theme
/// accent, and configured cache mode.
pub(super) fn build_icon_runtime(
    app: &App,
    ui: UiSettings,
    cache_mode: crate::cache::CacheMode,
    accent: Color,
) -> IconRuntime {
    let mut icon_runtime = IconRuntime::new();
    icon_runtime.set_graphics_support(graphics_support_from_app(app));
    icon_runtime.set_transparent_bg(ui.transparent_bg());
    icon_runtime.set_accent(accent);
    icon_runtime.set_cache_root(crate::cache::base_directory().map(|root| root.join("icons")));
    icon_runtime.set_cache_mode(cache_mode);
    let pixel_resolution = app.pixel_resolution().map(|resolution| (resolution.width, resolution.height));
    icon_runtime.set_terminal_metrics(app.size().0, app.size().1, pixel_resolution);
    icon_runtime
}

/// The icon graphics support the live session reports right now.
///
/// The graphics flags settle from terminal setup replies, which only run once
/// `App::run` takes over the terminal, so a startup snapshot sees none of them.
/// Reading the live session lets the caller pick up the real capability after
/// the terminal reports itself.
pub(super) fn graphics_support_from_app(app: &App) -> GraphicsSupport {
    let capabilities = app.session().capabilities().ok();
    // A reported session capability is authoritative over the process TERM,
    // which may describe the runner rather than the session (a headless test
    // session can report no terminal name while the process TERM is dumb).
    // Consult the process only when the session cannot report capabilities.
    let term = if capabilities.is_some() { None } else { std::env::var("TERM").ok() };
    graphics_support_from_parts(term.as_deref(), capabilities.as_ref(), tmux_image_protocol())
}

/// Combine the terminal capability with an explicit passthrough protocol.
pub(super) fn graphics_support_from_parts(
    term: Option<&str>,
    capabilities: Option<&Capabilities>,
    tmux_protocol: Option<ImageProtocol>,
) -> GraphicsSupport {
    let support = graphics_support_for_session(term, capabilities);
    tmux_protocol.map_or(support, |protocol| support.with_protocol(protocol))
}

/// The outer terminal image channel that tmux passthrough can carry.
///
/// `OpenTUI`'s automatic protocol selection falls back to half blocks inside
/// tmux because its graphics query describes the multiplexer rather than the
/// outer terminal. Kitty still exports `KITTY_WINDOW_ID` to panes and Ghostty
/// exports its resource directory. When tmux allows passthrough, forcing the
/// outer Kitty protocol reaches the real terminal through `OpenTUI`'s existing
/// tmux framing. The environment and option are fixed for the session, so the
/// probe runs once.
fn tmux_image_protocol() -> Option<ImageProtocol> {
    static PROTOCOL: OnceLock<Option<ImageProtocol>> = OnceLock::new();
    *PROTOCOL.get_or_init(|| tmux_protocol_from(|key| std::env::var_os(key), tmux_allow_passthrough))
}

/// Select Kitty passthrough from the pane environment and tmux option state.
fn tmux_protocol_from(
    env: impl Fn(&str) -> Option<OsString>,
    allow_passthrough: impl FnOnce() -> bool,
) -> Option<ImageProtocol> {
    let present = |key: &str| env(key).is_some_and(|value| !value.is_empty());
    if !present("TMUX") || present("OPENTUI_IMAGE_PROTOCOL") {
        return None;
    }
    let outer_kitty = present("KITTY_WINDOW_ID") || present("GHOSTTY_RESOURCES_DIR");
    if !outer_kitty || !allow_passthrough() {
        return None;
    }
    Some(ImageProtocol::Kitty)
}

/// Read tmux's live `allow-passthrough` server option.
///
/// The pane environment cannot carry a tmux server option, so one short
/// startup command asks tmux for it. This is the external tmux capability the
/// crate cannot inspect in process; a missing binary or an old tmux without the
/// option leaves the half-block fallback in place.
fn tmux_allow_passthrough() -> bool {
    Command::new("tmux")
        .args(["show-options", "-gv", "allow-passthrough"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|output| output.status.success() && output.stdout.trim_ascii() == b"on")
}

/// Whether the live capability reports an image protocol we can mount.
pub(super) fn reports_graphics(support: GraphicsSupport) -> bool {
    support.supports_kitty_graphics() || support.supports_sixel()
}

/// Classify one folder tree entry into an icon recipe.
///
/// A folder resolves its plain identity role; a file goes through the shared
/// file classifier and falls back to the generic file glyph.
#[allow(clippy::fn_params_excessive_bools, reason = "the entry kind and the folder surface are independent facts")]
pub(super) fn classify_entry(
    catalog: &crate::icons::catalog::Catalog,
    name: &str,
    folder: bool,
    folder_surface: bool,
    icons: crate::icons::IconSettings,
) -> Option<crate::icons::IconRecipe> {
    use crate::fs::listing::{EntryAccess, EntryKind};
    use crate::icons::IconRecipe;
    let style = icons.style();
    if folder {
        let role_id = crate::icons::folder::folder_role(
            crate::icons::FolderKind::Plain,
            EntryAccess::Unknown,
            false,
            folder_surface,
        );
        let role = catalog.role(role_id).ok()?;
        let codepoint = catalog.glyph(role).ok()?.codepoint(style);
        return Some(IconRecipe::Glyph { role: role.clone(), codepoint, style });
    }
    match crate::fs::filetype::FileClassifier::new(catalog)
        .classify(name, EntryKind::File, EntryAccess::Unknown, None, folder_surface, style, false)
        .ok()?
    {
        recipe @ IconRecipe::Glyph { .. } => Some(recipe),
        IconRecipe::ProceduralFile { .. } => {
            let role = catalog.role("generic-file").ok()?;
            let codepoint = catalog.glyph(role).ok()?.codepoint(style);
            Some(IconRecipe::Glyph { role: role.clone(), codepoint, style })
        }
    }
}

impl ShellRuntime {
    /// Settle protocol presentation and repaint every icon surface once.
    ///
    /// The graphics reply, the pixel-resolution report, and the deadline all
    /// call this. The first one settles and repaints; later ones do nothing, so
    /// the handlers can stay unconditional and idempotent.
    /// Settle at the first deadline only once the pixel size is known.
    ///
    /// A raster keyed to the nominal cell misses the box the report replaces,
    /// so settling at the first tick before the report would burn a pass and
    /// pollute the tier. The fallback timer settles a silent terminal anyway.
    pub(super) fn protocol_deadline(&mut self, app: &App) {
        if self.icon_runtime.metrics().has_physical_resolution() {
            self.settle_protocol(app);
        }
    }

    pub(super) fn settle_protocol(&mut self, app: &App) {
        if self.icon_runtime.protocol_settlement() == ProtocolSettlement::Settled {
            return;
        }
        self.icon_runtime.settle();
        self.repaint_icon_surfaces(app);
    }

    /// The surface resting icons flatten onto.
    ///
    /// Force uses the detected terminal background, falling back to the raw
    /// theme estimate until the terminal reports one. Off keeps the style's
    /// surface: the caller passes the Solid base (the nudged canvas for
    /// files, the sidebar chrome for places), and Outline keeps the raw
    /// theme background estimate (TD-021).
    pub(super) fn resting_icon_base(&self, solid_base: Color) -> Color {
        match self.state.transparent_bg() {
            TransparentBg::Force => self.theme.terminal().background().unwrap_or(self.published_theme.surface_base),
            TransparentBg::Off => match self.state.ui_style() {
                crate::config::UiStyle::Solid => solid_base,
                crate::config::UiStyle::Outline => self.published_theme.surface_base,
            },
        }
    }

    /// Re-read the terminal's image capability and feed the icon runtime.
    ///
    /// The startup read happens before terminal setup, so it sees no graphics
    /// flags. The terminal's geometry reports arrive only after setup has
    /// processed its replies, so refreshing on those reports is where the
    /// runtime learns it can keep straight alpha under Force. An unchanged
    /// capability leaves the generation alone.
    pub(super) fn refresh_graphics_support(&mut self, app: &App) {
        self.icon_runtime.set_graphics_support(graphics_support_from_app(app));
        let text_only = self.icon_runtime.graphics_support() == GraphicsSupport::TextOnly;
        let icons = self.state.icons();
        self.thumbs.apply_policy(
            self.state.thumbnails(),
            icons.uses_glyphs(),
            text_only,
            self.state.thumbnail_file_cap(),
        );
    }

    /// Apply one icon cache mode and repaint the icon surfaces once.
    pub(super) fn refresh_icon_cache(&mut self, app: &App, mode: crate::cache::CacheMode) {
        self.icon_runtime.set_cache_mode(mode);
        self.repaint_icon_surfaces(app);
    }

    /// Present the mounted folder preview rows' icons through the runtime.
    pub(super) fn present_preview_icons(&mut self) {
        let resolved = self.published_theme;
        let background = self.resting_icon_base(resolved.surface_raised);
        let settings = self.state.icons();
        let preview = self.view.preview_mut();
        self.icon_runtime.apply_protocol(preview.image_mut(), settings.mode());
        preview.present_folder_icons(&mut self.icon_runtime, settings, resolved.text_base, background);
        preview.present_loading_icon(&mut self.icon_runtime, settings, resolved.text_muted, background);
    }

    /// Re-present every icon surface after a metrics, theme, or setting change.
    pub(super) fn repaint_icon_surfaces(&mut self, app: &App) {
        self.refresh_graphics_support(app);
        self.sync_menu();
        self.sync_file_area(app);
        self.sync_sidebar(app);
        self.sync_top_bar(app);
        // The anchored menu owns its own icon slots, so a raster that settles
        // after it mounts only reaches those slots through its own sync.
        self.sync_context_menu(app);
        // Dialogs own a close icon and settle outside the workspace surface,
        // so they need the same re-sync as every other icon owner.
        self.sync_dialog(app);
        // A settled raster reaches the preview rows through the same pass; the
        // runtime cache makes re-presenting unchanged recipes cheap.
        self.present_preview_icons();
        let settings = self.state.icons();
        self.view.sync_terminal_close(&mut self.icon_runtime, settings);
        self.toasts.invalidate();
        self.sync_toasts(app);
        // A scrim change re-presents every mounted icon, not only the active
        // pane's. Repaint the other visible pane through its own context so its
        // rows, tab strip, top bar, and status follow the same shade; `in_pane`
        // restores the active side afterwards.
        if self.layout.split_visible() {
            let other = self.active_side().other();
            self.in_pane(app, other, true, |this| this.sync_file_area(app));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{graphics_support_from_parts, tmux_protocol_from};
    use crate::icons::runtime::GraphicsSupport;
    use opentui::native::{Capabilities, ImageProtocol};
    use std::ffi::OsString;

    #[test]
    fn a_session_terminal_name_outranks_the_process_term() {
        let headless = Capabilities { terminal_name: "xterm-256color".to_owned(), ..Default::default() };
        let iterm = Capabilities { terminal_name: "iTerm.app".to_owned(), ..Default::default() };
        let without_name = Capabilities::default();

        assert!(matches!(
            graphics_support_from_parts(Some("dumb"), Some(&headless), None),
            GraphicsSupport::RasterCapable { .. }
        ));
        assert!(matches!(
            graphics_support_from_parts(Some("dumb"), Some(&iterm), None),
            GraphicsSupport::RasterCapable { .. }
        ));
        assert_eq!(
            graphics_support_from_parts(Some("dumb"), Some(&without_name), None),
            GraphicsSupport::TextOnly,
            "an unnamed capability falls back to TERM"
        );
        assert_eq!(
            graphics_support_from_parts(Some("dumb"), None, None),
            GraphicsSupport::TextOnly,
            "TERM is consulted when the session reports no capabilities"
        );
        assert_eq!(
            graphics_support_from_parts(
                Some("xterm-256color"),
                Some(&Capabilities { terminal_name: "linux".to_owned(), ..Default::default() }),
                None
            ),
            GraphicsSupport::TextOnly,
            "a reported text-only terminal wins over TERM"
        );

        // The headless session reports capabilities even when its terminal name
        // is empty, so the process TERM must not turn it text-only.
        let app = opentui::testing::TestApp::new(80, 24);
        assert!(app.session().capabilities().is_ok());
        assert!(matches!(super::graphics_support_from_app(&app), GraphicsSupport::RasterCapable { .. }));
    }

    #[test]
    fn tmux_passthrough_needs_kitty_identity_and_the_tmux_option() {
        let kitty_pane = |key: &str| match key {
            "TMUX" => Some(OsString::from("/tmp/tmux-1000/default,1,0")),
            "KITTY_WINDOW_ID" => Some(OsString::from("1")),
            _ => None,
        };

        assert_eq!(tmux_protocol_from(kitty_pane, || true), Some(ImageProtocol::Kitty));
        assert_eq!(tmux_protocol_from(kitty_pane, || false), None);
    }

    #[test]
    fn tmux_passthrough_yields_to_an_explicit_protocol_or_missing_marker() {
        let overridden = |key: &str| match key {
            "TMUX" => Some(OsString::from("/tmp/tmux-1000/default,1,0")),
            "KITTY_WINDOW_ID" => Some(OsString::from("1")),
            "OPENTUI_IMAGE_PROTOCOL" => Some(OsString::from("sixel")),
            _ => None,
        };
        let ordinary_pane = |key: &str| (key == "TMUX").then(|| OsString::from("/tmp/tmux-1000/default,1,0"));
        let ghostty_pane = |key: &str| match key {
            "TMUX" => Some(OsString::from("/tmp/tmux-1000/default,1,0")),
            "GHOSTTY_RESOURCES_DIR" => Some(OsString::from("/usr/share/ghostty")),
            _ => None,
        };

        assert_eq!(tmux_protocol_from(overridden, || true), None);
        assert_eq!(tmux_protocol_from(ordinary_pane, || true), None);
        assert_eq!(tmux_protocol_from(ghostty_pane, || true), Some(ImageProtocol::Kitty));
    }

    #[test]
    fn a_tmux_protocol_becomes_kitty_alpha_capability() {
        let capabilities = Capabilities::default();
        let support =
            graphics_support_from_parts(Some("tmux-256color"), Some(&capabilities), Some(ImageProtocol::Kitty));

        assert_eq!(support.image_protocol(), ImageProtocol::Kitty);
        assert!(support.supports_kitty_graphics());
        assert!(support.supports_alpha_images());
        assert_eq!(
            graphics_support_from_parts(Some("tmux-256color"), Some(&capabilities), None).image_protocol(),
            ImageProtocol::Auto
        );
    }
}
