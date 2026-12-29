//! The `OpenTUI` adapter for raster and fallback icon slots.

use super::raster::RgbaPixels;
use crate::config::ScrimShade;
use crate::theme::Color;
use opentui::native::{Context, Image, ImageFit, ImageProtocol};
use opentui::prelude::{Align, Alignment, App, Color as OpenColor, Container, ImageView, Justify, Text, View, Widget};
use std::error::Error;
use std::fmt;

/// The result of mounting one icon into a slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MountOutcome {
    /// The icon was mounted.
    Accepted,
    /// The completion belonged to an older generation.
    Stale,
}

/// The visible presentation in one icon slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconSlotPresentation {
    /// The slot is reserved but empty.
    Empty,
    /// The slot shows the muted waiting placeholder.
    Placeholder,
    /// The slot contains a raster image.
    Raster,
    /// The slot is waiting for a raster replacement.
    Pending,
    /// The slot contains a terminal glyph.
    Glyph(char),
}

enum MountedIcon {
    Empty { generation: u64 },
    Placeholder { generation: u64 },
    Raster { generation: u64, image: Image },
    Glyph { generation: u64, glyph: char },
}

/// Why a raster keeps its full placement opacity while the scrim dims cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum DimExemption {
    /// Follow the render tree's opacity.
    #[default]
    Inherit,
    /// Opaque while the runtime bakes the scrim shade into the pixels.
    Scrim,
    /// Always opaque because the icon sits above the scrim.
    Permanent,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum MountFault {
    #[default]
    None,
    RejectNextRaster,
}

impl MountedIcon {
    fn generation(&self) -> u64 {
        match self {
            Self::Empty { generation }
            | Self::Placeholder { generation }
            | Self::Raster { generation, .. }
            | Self::Glyph { generation, .. } => *generation,
        }
    }
}

/// One fixed-size `OpenTUI` icon slot.
///
/// The adapter owns only framework objects and the mounted presentation. Icon
/// recipes, cache keys, and pixels remain in the domain modules.
///
/// A completion is stale when either the mounted or pending generation is
/// newer, and a glyph mount clears any raster scrim surface left in the slot.
pub struct IconView {
    root: View,
    raster: ImageView,
    fallback: Text,
    context: Context,
    slot: (u16, u16),
    raster_cells: (u16, u16),
    thumbnail_cells: Option<(u16, u16)>,
    thumbnail_fit: ImageFit,
    protocol: ImageProtocol,
    mounted: MountedIcon,
    pending: Option<u64>,
    dim_exemption: DimExemption,
    /// The scrim shade baked into the next thumbnail mount.
    scrim: Option<ScrimShade>,
    #[cfg(test)]
    mount_fault: MountFault,
    /// The last mounted raster, so a test can assert its pixels are not blank.
    #[cfg(test)]
    raster_pixels: Option<RgbaPixels>,
}

impl fmt::Debug for IconView {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("IconView")
            .field("generation", &self.mounted.generation())
            .field("presentation", &self.presentation())
            .finish_non_exhaustive()
    }
}

impl IconView {
    /// Create a fixed-size icon slot.
    #[must_use]
    pub fn new(app: &App, width_cells: u16, height_cells: u16) -> Self {
        let raster = ImageView::new(app)
            .size(width_cells, height_cells)
            .fit(ImageFit::Contain)
            .protocol(ImageProtocol::Auto)
            .visible(false);
        let fallback =
            Text::new(app, "").width(width_cells).height(height_cells).align(Alignment::Center).visible(false);
        // A translucent surface should dim an icon placement instead of deleting it.
        let root = View::new(app)
            .row()
            .width(width_cells)
            .height(height_cells)
            .justify(Justify::Center)
            .align_items(Align::Center)
            .fill_dims_images(true)
            .child(&raster)
            .child(&fallback);

        Self {
            root,
            raster,
            fallback,
            context: app.session().context().clone(),
            slot: (width_cells, height_cells),
            raster_cells: (width_cells, height_cells),
            thumbnail_cells: None,
            thumbnail_fit: ImageFit::Contain,
            protocol: ImageProtocol::Auto,
            mounted: MountedIcon::Empty { generation: 0 },
            pending: None,
            dim_exemption: DimExemption::Inherit,
            scrim: None,
            #[cfg(test)]
            mount_fault: MountFault::None,
            #[cfg(test)]
            raster_pixels: None,
        }
    }

    /// The `OpenTUI` widget that owns the icon slot.
    #[must_use]
    pub fn slot(&self) -> &View {
        &self.root
    }

    /// Force the image protocol every later raster mount uses.
    ///
    /// [`IconView::new`] starts at [`ImageProtocol::Auto`]. The runtime sets
    /// [`ImageProtocol::Blocks`] for `blocks` mode and `Auto` otherwise.
    pub fn set_protocol(&mut self, protocol: ImageProtocol) {
        if self.protocol == protocol {
            return;
        }
        self.protocol = protocol;
        self.raster.protocol(protocol);
    }

    /// The image protocol used by later raster mounts.
    #[cfg(test)]
    pub(crate) fn protocol(&self) -> ImageProtocol {
        self.protocol
    }

    /// Keep the raster fully opaque under a modal scrim dim.
    ///
    /// The scrim dims every image placement it covers, independent of paint
    /// order. Icons inside the floating panel itself must opt out with an
    /// explicit placement opacity, or they render at the scrim's alpha.
    pub fn exempt_from_dim(&mut self) {
        self.dim_exemption = DimExemption::Permanent;
        self.sync_placement_opacity();
    }

    /// Keep the raster opaque only while the runtime shades its pixels itself.
    ///
    /// Workspace icons under a scrim bake the dim into their pixels instead of
    /// letting the scrim alpha-blend them. This drops the override again once
    /// the scrim clears.
    pub fn set_scrim_exempt(&mut self, exempt: bool) {
        let next = if self.dim_exemption == DimExemption::Permanent {
            DimExemption::Permanent
        } else if exempt {
            DimExemption::Scrim
        } else {
            DimExemption::Inherit
        };
        if self.dim_exemption == next {
            return;
        }
        self.dim_exemption = next;
        self.sync_placement_opacity();
    }

    /// Set the scrim shade the next thumbnail mount bakes into its pixels.
    ///
    /// The shared thumbnail cache stays unshaded: only the mounted copy is
    /// darkened, so switching the scrim never rewrites cached pixels.
    pub fn set_scrim_shade(&mut self, shade: Option<ScrimShade>) {
        self.scrim = shade;
    }

    /// Whether this slot currently keeps its raster opaque through a scrim.
    #[cfg(test)]
    #[must_use]
    pub fn is_dim_exempt(&self) -> bool {
        !matches!(self.dim_exemption, DimExemption::Inherit)
    }

    fn sync_placement_opacity(&self) {
        let opacity = match self.dim_exemption {
            DimExemption::Inherit => None,
            DimExemption::Scrim | DimExemption::Permanent => Some(1.0),
        };
        self.raster.placement_opacity(opacity);
    }

    /// Return a thumbnail slot to the scrim's own treatment.
    ///
    /// A thumbnail paints no opaque slot surface, so that paint is cleared. A
    /// thumbnail with a baked shade carries the dim in its pixels exactly like
    /// an icon and opts out of the workspace opacity; without a shade it follows
    /// the scrim like any other cell content.
    fn clear_scrim_paint(&mut self) {
        self.set_scrim_surface(false, None);
        self.set_scrim_exempt(self.scrim.is_some());
    }

    /// Paint an opaque slot background for a scrim-shaded or floating icon.
    ///
    /// A resting row is transparent, so without this the scrim fill blends over
    /// the renderer backdrop and leaves a square behind the icon. The slot
    /// carries the same undimmed surface the raster flattens onto, so the scrim
    /// darkens it exactly like its neighbours. A floating layer sits above the
    /// scrim and keeps its own opaque surface even when no scrim is active.
    pub fn set_scrim_surface(&mut self, visible: bool, surface: Option<Color>) {
        let background = if visible {
            surface.map_or(OpenColor::TRANSPARENT, |color| {
                OpenColor::rgba(color.red(), color.green(), color.blue(), color.alpha())
            })
        } else {
            OpenColor::TRANSPARENT
        };
        self.root.bg(background);
    }

    /// The generation currently mounted in the slot.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.mounted.generation()
    }

    /// The visible presentation in the slot.
    #[must_use]
    pub fn presentation(&self) -> IconSlotPresentation {
        if self.pending.is_some() {
            return IconSlotPresentation::Pending;
        }
        match &self.mounted {
            MountedIcon::Empty { .. } => IconSlotPresentation::Empty,
            MountedIcon::Placeholder { .. } => IconSlotPresentation::Placeholder,
            MountedIcon::Raster { .. } => IconSlotPresentation::Raster,
            MountedIcon::Glyph { glyph, .. } => IconSlotPresentation::Glyph(*glyph),
        }
    }

    /// Whether the slot currently has a raster image.
    #[must_use]
    pub fn has_image(&self) -> bool {
        matches!(self.mounted, MountedIcon::Raster { .. })
    }

    /// Whether a raster replacement is pending for this slot.
    #[must_use]
    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// The mounted raster's exact pixel dimensions.
    #[must_use]
    pub fn raster_size(&self) -> Option<(u32, u32)> {
        let MountedIcon::Raster { image, .. } = &self.mounted else {
            return None;
        };
        image.info().ok().map(|info| (info.width, info.height))
    }

    /// The last mounted raster's pixels, for a content assertion.
    #[cfg(test)]
    pub(crate) fn raster_pixels(&self) -> Option<&RgbaPixels> {
        self.raster_pixels.as_ref()
    }

    /// The raster cell box the slot currently asks for.
    #[cfg(test)]
    pub(crate) fn raster_cells(&self) -> (u16, u16) {
        self.raster_cells
    }

    /// The mounted raster's RGBA bytes, for pixel assertions in tests.
    #[cfg(test)]
    pub(crate) fn mounted_pixels(&self) -> Option<Vec<u8>> {
        let MountedIcon::Raster { image, .. } = &self.mounted else {
            return None;
        };
        image.copy_pixels(opentui::native::PixelFormat::Rgba8).ok()
    }

    /// Resize the raster; the empty and glyph states use the full slot.
    fn resize_raster(&mut self, cells: (u16, u16)) {
        self.raster_cells = cells;
        self.raster.size(u32::from(cells.0), u32::from(cells.1));
    }

    /// Fit the mounted raster into the slot at the terminal's cell aspect.
    ///
    /// A contained raster keeps its ratio inside the box, so art still
    /// letterboxes when a cell is not twice as tall as wide. A cropped or
    /// stretched thumbnail fills the whole reserved box and lets the native
    /// fit crop or scale it.
    fn fit_raster(&mut self) {
        let cells = self.thumbnail_cells.unwrap_or(self.slot);
        if !matches!(self.thumbnail_fit, ImageFit::Contain) {
            self.resize_raster(cells);
            return;
        }
        let (slot_width, slot_height) = cells;
        let (width, height) =
            self.raster.fitted_size(u32::from(slot_width), u32::from(slot_height), self.raster.cell_aspect());
        let width = u16::try_from(width.max(1)).unwrap_or(slot_width);
        let height = u16::try_from(height.max(1)).unwrap_or(slot_height);
        self.resize_raster((width, height));
    }

    /// Reserve a wide thumbnail slot and clear the mounted presentation.
    ///
    /// The empty wide slot stays reserved while the pixels load, so an icon
    /// never flashes before the photo.
    pub fn prepare_thumbnail(
        &mut self,
        width_cells: u16,
        height_cells: u16,
        fit: ImageFit,
        generation: u64,
    ) -> MountOutcome {
        if self.is_stale(generation) {
            return MountOutcome::Stale;
        }
        self.clear_scrim_paint();
        self.thumbnail_cells = Some((width_cells, height_cells));
        self.thumbnail_fit = fit;
        self.root.width(width_cells).height(height_cells);
        self.resize_raster((width_cells, height_cells));
        self.raster.fit(fit);
        self.raster.image(None);
        self.raster.visible(false);
        self.fallback.set_text("");
        self.fallback.visible(false);
        self.pending = None;
        self.mounted = MountedIcon::Empty { generation };
        MountOutcome::Accepted
    }

    /// Show one muted small square in the reserved slot.
    ///
    /// The fallback text is the only visible child, so the wide slot stays
    /// reserved without a semantic icon.
    pub fn show_placeholder(&mut self, tint: Color) {
        self.raster.image(None);
        self.raster.visible(false);
        self.fallback.fg(OpenColor::rgba(tint.red(), tint.green(), tint.blue(), tint.alpha()));
        self.fallback.set_text("\u{25ab}");
        self.fallback.visible(true);
        self.mounted = MountedIcon::Placeholder { generation: self.mounted.generation() };
    }

    /// Reserve a wide slot without clearing the mounted presentation.
    ///
    /// An icon keeps its own square, contained fit inside the wide slot. A
    /// later thumbnail preparation sets the configured fit itself.
    pub fn reserve_thumbnail_slot(&mut self, width_cells: u16, height_cells: u16) {
        self.thumbnail_cells = Some((width_cells, height_cells));
        self.thumbnail_fit = ImageFit::Contain;
        self.root.width(width_cells).height(height_cells);
        self.raster.fit(ImageFit::Contain);
        if self.raster.is_shown() {
            self.fit_raster();
        } else {
            self.resize_raster((width_cells, height_cells));
        }
    }

    /// Mount thumbnail pixels into an already reserved wide slot.
    ///
    /// # Errors
    ///
    /// Return [`IconViewError`] when `OpenTUI` cannot create the native image.
    pub fn mount_thumbnail(
        &mut self,
        pixels: &RgbaPixels,
        fit: ImageFit,
        generation: u64,
    ) -> Result<MountOutcome, IconViewError> {
        if self.is_stale(generation) {
            return Ok(MountOutcome::Stale);
        }
        self.clear_scrim_paint();
        // Shade only the mounted copy; the shared cache keeps the raw pixels.
        let shaded = self.scrim.map(|shade| pixels.shaded(shade.foreground));
        let source = shaded.as_ref().unwrap_or(pixels);
        let image = Image::from_rgba(&self.context, source.width(), source.height(), source.bytes())?;
        self.thumbnail_fit = fit;
        self.raster.fit(fit);
        self.raster.image(Some(image.clone()));
        self.fit_raster();
        self.raster.visible(true);
        self.fallback.set_text("");
        self.fallback.visible(false);
        self.pending = None;
        self.mounted = MountedIcon::Raster { generation, image };
        #[cfg(test)]
        {
            self.raster_pixels = Some(pixels.clone());
        }
        Ok(MountOutcome::Accepted)
    }

    /// Change the thumbnail fit of the mounted raster without remounting it.
    pub fn refit_thumbnail(&mut self, fit: ImageFit) -> MountOutcome {
        if self.thumbnail_cells.is_none() {
            return MountOutcome::Stale;
        }
        self.thumbnail_fit = fit;
        self.raster.fit(fit);
        self.fit_raster();
        MountOutcome::Accepted
    }

    /// Return the slot to its ordinary icon box.
    pub fn restore_icon_slot(&mut self) {
        if self.thumbnail_cells.take().is_none() {
            return;
        }
        self.thumbnail_fit = ImageFit::Contain;
        self.raster.fit(ImageFit::Contain);
        let (width, height) = self.slot;
        self.root.width(width).height(height);
        self.resize_raster((width, height));
    }

    /// Prepare the slot for a raster without showing a terminal glyph.
    ///
    /// A current raster stays visible while a replacement is prepared. An old
    /// raster or any glyph is cleared so the reserved slot never shows a
    /// glyph while a raster is loading.
    pub fn prepare_raster(&mut self, generation: u64) -> MountOutcome {
        if self.is_stale(generation) {
            return MountOutcome::Stale;
        }
        // An old raster or placeholder keeps its pixels until the replacement
        // settles, so a theme, scrim, or resize cannot flash an empty slot.
        if matches!(self.mounted, MountedIcon::Raster { .. } | MountedIcon::Placeholder { .. }) {
            self.pending = Some(generation);
            return MountOutcome::Accepted;
        }

        self.raster.image(None);
        self.raster.visible(false);
        self.fallback.set_text("");
        self.fallback.visible(false);
        self.mounted = MountedIcon::Empty { generation };
        self.pending = Some(generation);
        MountOutcome::Accepted
    }

    /// Reject the next raster mount so the graphics-failure path can be tested.
    #[cfg(test)]
    pub(crate) fn reject_next_raster_mount(&mut self) {
        self.mount_fault = MountFault::RejectNextRaster;
    }

    /// Mount straight-alpha RGBA pixels for one generation.
    ///
    /// # Errors
    ///
    /// Return [`IconViewError`] when `OpenTUI` cannot create the native image.
    pub fn mount_raster(&mut self, pixels: &RgbaPixels, generation: u64) -> Result<MountOutcome, IconViewError> {
        if self.is_stale(generation) {
            return Ok(MountOutcome::Stale);
        }
        #[cfg(test)]
        if self.mount_fault == MountFault::RejectNextRaster {
            self.mount_fault = MountFault::None;
            return Err(IconViewError::Injected);
        }
        self.restore_icon_slot();
        let image = Image::from_rgba(&self.context, pixels.width(), pixels.height(), pixels.bytes())?;
        self.raster.image(Some(image.clone()));
        self.fit_raster();
        self.raster.visible(true);
        self.fallback.set_text("");
        self.fallback.visible(false);
        self.pending = None;
        self.mounted = MountedIcon::Raster { generation, image };
        #[cfg(test)]
        {
            self.raster_pixels = Some(pixels.clone());
        }
        Ok(MountOutcome::Accepted)
    }

    /// Mount one terminal glyph for one generation.
    pub fn mount_glyph(&mut self, glyph: char, generation: u64, tint: Color) -> MountOutcome {
        if self.is_stale(generation) {
            return MountOutcome::Stale;
        }
        self.clear_scrim_paint();
        self.restore_icon_slot();
        self.raster.image(None);
        self.raster.visible(false);
        self.resize_raster(self.slot);
        self.fallback.fg(OpenColor::rgba(tint.red(), tint.green(), tint.blue(), tint.alpha()));
        self.fallback.set_text(glyph.to_string());
        self.fallback.visible(true);
        self.pending = None;
        self.mounted = MountedIcon::Glyph { generation, glyph };
        #[cfg(test)]
        {
            self.raster_pixels = None;
        }
        MountOutcome::Accepted
    }

    /// Clear the icon when the invalidation belongs to the current generation.
    pub fn clear(&mut self, generation: u64) -> MountOutcome {
        if self.is_stale(generation) {
            return MountOutcome::Stale;
        }
        self.restore_icon_slot();
        self.raster.image(None);
        self.raster.visible(false);
        self.resize_raster(self.slot);
        self.fallback.set_text("");
        self.fallback.visible(false);
        self.pending = None;
        self.mounted = MountedIcon::Empty { generation };
        #[cfg(test)]
        {
            self.raster_pixels = None;
        }
        MountOutcome::Accepted
    }

    fn is_stale(&self, generation: u64) -> bool {
        self.mounted.generation() > generation || self.pending.is_some_and(|pending| pending > generation)
    }
}

/// Explain why an `OpenTUI` icon image could not be mounted.
#[derive(Debug)]
pub enum IconViewError {
    /// `OpenTUI` rejected the native image.
    OpenTui(opentui::Error),
    /// The test adapter rejected one raster mount.
    #[cfg(test)]
    Injected,
}

impl fmt::Display for IconViewError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OpenTui(error) => write!(formatter, "cannot mount icon image: {error}"),
            #[cfg(test)]
            Self::Injected => formatter.write_str("cannot mount icon image: injected graphics failure"),
        }
    }
}

impl Error for IconViewError {}

impl From<opentui::Error> for IconViewError {
    fn from(error: opentui::Error) -> Self {
        Self::OpenTui(error)
    }
}

#[cfg(test)]
mod tests {
    use super::{DimExemption, IconSlotPresentation, IconView, MountOutcome};
    use crate::config::{ScrimSettings, ScrimStyle};
    use crate::icons::raster::RgbaPixels;
    use opentui::native::ImageFit;
    use opentui::prelude::{Color as OpenColor, Container, Widget};
    use opentui::testing::TestApp;

    #[test]
    fn a_forced_protocol_replaces_auto_and_still_mounts() {
        let app = TestApp::new(20, 5);
        let mut icon = IconView::new(&app, 2, 2);
        assert_eq!(icon.protocol(), opentui::native::ImageProtocol::Auto, "a new slot starts automatic");
        app.root().add(icon.slot());

        icon.set_protocol(opentui::native::ImageProtocol::Blocks);
        assert_eq!(icon.protocol(), opentui::native::ImageProtocol::Blocks);
        icon.mount_raster(&pixels(), 1).expect("the image should mount");
        let _ = app.render();
        assert_eq!(icon.presentation(), IconSlotPresentation::Raster);
    }

    fn pixels() -> RgbaPixels {
        RgbaPixels::from_rgba(2, 2, [20, 40, 60, 255].repeat(4)).expect("the pixel buffer should be valid")
    }

    fn raster(width: u32, height: u32) -> RgbaPixels {
        let cells = usize::try_from(width.saturating_mul(height)).expect("the raster fits memory");
        RgbaPixels::from_rgba(width, height, [20, 40, 60, 255].repeat(cells)).expect("the pixel buffer should be valid")
    }

    #[test]
    fn a_permanent_exemption_survives_clearing_the_scrim() {
        let app = TestApp::new(20, 5);
        let mut icon = IconView::new(&app, 2, 2);

        icon.set_scrim_exempt(true);
        assert_eq!(icon.dim_exemption, DimExemption::Scrim);

        icon.exempt_from_dim();
        icon.set_scrim_exempt(false);
        assert_eq!(icon.dim_exemption, DimExemption::Permanent, "a floating icon stays opaque after the scrim");

        icon.set_scrim_exempt(true);
        icon.set_scrim_exempt(false);
        assert_eq!(icon.dim_exemption, DimExemption::Permanent);
    }

    #[test]
    fn a_scrim_exemption_returns_to_inheriting() {
        let app = TestApp::new(20, 5);
        let mut icon = IconView::new(&app, 2, 2);

        icon.set_scrim_exempt(true);
        icon.set_scrim_exempt(false);

        assert_eq!(icon.dim_exemption, DimExemption::Inherit);
    }

    #[test]
    fn a_raster_icon_mounts_without_panicking() {
        let app = TestApp::new(20, 5);
        let mut icon = IconView::new(&app, 2, 2);
        app.root().add(icon.slot());

        let outcome = icon.mount_raster(&pixels(), 1).expect("the image should mount");
        assert_eq!(outcome, MountOutcome::Accepted);
        assert_eq!(icon.presentation(), IconSlotPresentation::Raster);
        assert!(icon.has_image());
        let _ = app.render();
    }

    #[test]
    fn a_stale_completion_does_not_replace_a_newer_image() {
        let app = TestApp::new(20, 5);
        let mut icon = IconView::new(&app, 2, 2);
        icon.mount_raster(&pixels(), 2).expect("the image should mount");

        let outcome = icon.mount_raster(&pixels(), 1).expect("the stale image should be ignored");
        assert_eq!(outcome, MountOutcome::Stale);
        assert_eq!(icon.generation(), 2);
    }

    #[test]
    fn a_pending_newer_generation_rejects_an_older_mount() {
        let app = TestApp::new(20, 5);
        let mut icon = IconView::new(&app, 2, 2);
        icon.mount_raster(&pixels(), 1).expect("the image should mount");
        assert_eq!(icon.prepare_raster(2), MountOutcome::Accepted);

        assert_eq!(icon.mount_raster(&pixels(), 1).expect("the late mount is checked"), MountOutcome::Stale);
        assert_eq!(icon.mount_raster(&pixels(), 2).expect("the pending generation mounts"), MountOutcome::Accepted);
        assert_eq!(icon.generation(), 2);
    }

    #[test]
    fn a_glyph_clears_a_stale_scrim_surface() {
        let app = TestApp::new(20, 5);
        let mut icon = IconView::new(&app, 2, 2);
        app.root().add(icon.slot());
        let surface = crate::theme::Color::from_rgb(10, 20, 30);
        let painted = OpenColor::rgba(surface.red(), surface.green(), surface.blue(), surface.alpha());
        icon.set_scrim_surface(true, Some(surface));
        icon.set_scrim_exempt(true);

        assert_eq!(icon.mount_glyph('*', 1, crate::theme::Color::from_rgb(200, 200, 200)), MountOutcome::Accepted);
        let frame = app.render();
        assert!(frame.cells.iter().all(|cell| cell.bg != painted), "a glyph paints no raster slot surface");
    }

    #[test]
    fn clearing_removes_the_mounted_image() {
        let app = TestApp::new(20, 5);
        let mut icon = IconView::new(&app, 2, 2);
        icon.mount_raster(&pixels(), 1).expect("the image should mount");

        assert_eq!(icon.clear(2), MountOutcome::Accepted);
        assert!(!icon.has_image());
        assert_eq!(icon.presentation(), IconSlotPresentation::Empty);
    }

    #[test]
    fn a_wide_raster_fits_the_slot_at_the_cell_aspect() {
        let app = TestApp::new(20, 10);
        let mut icon = IconView::new(&app, 10, 5);
        app.root().add(icon.slot());
        icon.mount_raster(&raster(3, 1), 1).expect("the image should mount");
        let _ = app.render();

        let slot = icon.slot().rect();
        let image = icon.raster.rect();
        assert_eq!(image.width, 10.0, "a wide raster fills the slot width");
        assert!(
            (2.0..=3.0).contains(&image.height),
            "the height follows the 3:1 art at cell aspect 2: {}",
            image.height
        );
        assert!(
            image.screen_x >= slot.screen_x
                && image.screen_x + f64::from(image.width) <= slot.screen_x + f64::from(slot.width)
        );
        assert!(
            image.screen_y >= slot.screen_y
                && image.screen_y + f64::from(image.height) <= slot.screen_y + f64::from(slot.height)
        );
    }

    #[test]
    fn a_tall_raster_gets_a_narrow_box_inside_the_slot() {
        let app = TestApp::new(20, 10);
        let mut icon = IconView::new(&app, 10, 5);
        app.root().add(icon.slot());
        icon.mount_raster(&raster(1, 3), 1).expect("the image should mount");
        let _ = app.render();

        let slot = icon.slot().rect();
        let image = icon.raster.rect();
        assert!(image.height >= 5.0, "a tall raster fills the slot height: {}", image.height);
        assert!(image.width <= 4.0, "the width follows the 1:3 art at cell aspect 2: {}", image.width);
        assert!(
            image.screen_x >= slot.screen_x
                && image.screen_x + f64::from(image.width) <= slot.screen_x + f64::from(slot.width)
        );
        assert!(
            image.screen_y >= slot.screen_y
                && image.screen_y + f64::from(image.height) <= slot.screen_y + f64::from(slot.height)
        );
    }

    #[test]
    fn a_glyph_and_a_clear_restore_the_full_slot_size() {
        let app = TestApp::new(20, 10);
        let mut icon = IconView::new(&app, 10, 5);
        let slot = (10, 5);

        icon.mount_raster(&raster(3, 1), 1).expect("the image should mount");
        assert_ne!(icon.raster_cells(), slot, "the mounted raster takes its fitted box");

        assert_eq!(
            icon.mount_glyph('\u{f024b}', 2, crate::theme::Color::from_rgb(200, 200, 200)),
            MountOutcome::Accepted
        );
        assert_eq!(icon.raster_cells(), slot, "the glyph state frees the whole slot");
        assert!(icon.fallback.is_shown());

        icon.mount_raster(&raster(3, 1), 3).expect("the image should mount");
        assert_eq!(icon.clear(4), MountOutcome::Accepted);
        assert_eq!(icon.raster_cells(), slot, "the empty state frees the whole slot");
    }

    #[test]
    fn a_reserved_wide_slot_keeps_an_icon_square() {
        let app = TestApp::new(20, 5);
        let mut icon = IconView::new(&app, 2, 2);
        icon.mount_raster(&raster(2, 2), 1).expect("the icon should mount");

        icon.reserve_thumbnail_slot(8, 2);
        let (width, height) = icon.raster_cells();
        assert_ne!((width, height), (8, 2), "the icon does not fill the wide slot");
        assert_eq!(width, height * 2, "a square icon keeps its 2:1 cell box");

        icon.prepare_thumbnail(8, 2, ImageFit::Fill, 2);
        icon.mount_thumbnail(&raster(8, 2), ImageFit::Fill, 2).expect("the thumbnail should mount");
        assert_eq!(icon.raster_cells(), (8, 2), "a stretched thumbnail fills the reserved slot");
    }

    #[test]
    fn preparing_a_raster_removes_a_glyph_without_mounting_one() {
        let app = TestApp::new(20, 5);
        let mut icon = IconView::new(&app, 2, 2);
        icon.mount_glyph('\u{f024b}', 1, crate::theme::Color::from_rgb(200, 200, 200));

        assert_eq!(icon.prepare_raster(2), MountOutcome::Accepted);
        assert_eq!(icon.presentation(), IconSlotPresentation::Pending);
        assert!(!icon.has_image(), "the glyph is gone and no raster is mounted yet");
    }

    #[test]
    fn a_placeholder_shows_until_the_settle_mounts() {
        let app = TestApp::new(20, 5);
        let mut icon = IconView::new(&app, 2, 2);
        app.root().add(icon.slot());
        let outcome = icon.prepare_thumbnail(8, 2, ImageFit::Contain, 1);
        assert_eq!(outcome, MountOutcome::Accepted);
        icon.show_placeholder(crate::theme::Color::from_rgb(120, 120, 120));
        assert_eq!(icon.presentation(), IconSlotPresentation::Placeholder);
        assert_eq!(icon.raster_cells(), (8, 2), "the wide box stays reserved");

        icon.mount_thumbnail(&raster(8, 2), ImageFit::Contain, 1).expect("the thumbnail mounts");
        assert_eq!(icon.presentation(), IconSlotPresentation::Raster);
    }

    #[test]
    fn a_thumbnail_clears_a_recycled_slot_scrim_paint() {
        let app = TestApp::new(20, 5);
        let mut icon = IconView::new(&app, 2, 2);
        app.root().add(icon.slot());
        let surface = crate::theme::Color::from_rgb(10, 20, 30);
        let painted = OpenColor::rgba(surface.red(), surface.green(), surface.blue(), surface.alpha());
        icon.set_scrim_surface(true, Some(surface));
        icon.set_scrim_exempt(true);

        icon.prepare_thumbnail(8, 2, ImageFit::Contain, 1);

        assert_eq!(icon.dim_exemption, DimExemption::Inherit, "a thumbnail is dimmed by the scrim");
        let frame = app.render();
        assert!(frame.cells.iter().all(|cell| cell.bg != painted), "a thumbnail paints no slot surface");

        icon.set_scrim_surface(true, Some(surface));
        icon.set_scrim_exempt(true);
        icon.mount_thumbnail(&raster(8, 2), ImageFit::Contain, 1).expect("the thumbnail mounts");
        assert_eq!(icon.dim_exemption, DimExemption::Inherit, "mounting clears it again");
    }

    fn mean_rgb(bytes: &[u8]) -> u32 {
        let total: u32 = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| u32::from(pixel[0]) + u32::from(pixel[1]) + u32::from(pixel[2]))
            .sum();
        let channels = u32::try_from(bytes.len() / 4 * 3).unwrap_or(u32::MAX);
        total / channels.max(1)
    }

    #[test]
    fn a_stronger_scrim_mounts_a_darker_thumbnail() {
        let app = TestApp::new(20, 5);
        let pixels = RgbaPixels::from_rgba(1, 1, vec![200, 120, 60, 255]).expect("the pixel is valid");
        let brightness = |strength| {
            let mut icon = IconView::new(&app, 8, 2);
            icon.set_scrim_shade(ScrimSettings::new(ScrimStyle::Fill, strength).plan().shade());
            icon.prepare_thumbnail(8, 2, ImageFit::Contain, 1);
            icon.mount_thumbnail(&pixels, ImageFit::Contain, 1).expect("the thumbnail mounts");
            mean_rgb(&icon.mounted_pixels().expect("the mounted image keeps its pixels"))
        };

        let light = brightness(10);
        let middle = brightness(50);
        let heavy = brightness(80);
        assert!(heavy < middle && middle < light, "80 < 50 < 10: {heavy} < {middle} < {light}");
    }

    #[test]
    fn a_dimmed_thumbnail_bakes_one_shade_and_skips_the_content_dim() {
        let app = TestApp::new(20, 5);
        let pixels = RgbaPixels::from_rgba(1, 1, vec![200, 200, 200, 255]).expect("the pixel is valid");
        let shade = ScrimSettings::new(ScrimStyle::Dim, 80).plan().shade().expect("dim shades rasters");
        let mut icon = IconView::new(&app, 8, 2);
        icon.set_scrim_shade(Some(shade));
        icon.prepare_thumbnail(8, 2, ImageFit::Contain, 1);
        icon.mount_thumbnail(&pixels, ImageFit::Contain, 1).expect("the thumbnail mounts");

        let bytes = icon.mounted_pixels().expect("the mounted image keeps its pixels");
        // One application: 200 * 51 / 255 rounds to 40. Applying the 20 percent
        // workspace opacity on top would round it to 8.
        assert_eq!(bytes[0], 40, "the shade is baked exactly once");
        assert!(icon.is_dim_exempt(), "the placement opts out of the workspace opacity");
    }
}
