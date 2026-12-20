//! Icon presentation requests.

use super::super::{IconRecipe, IconSettings};
use super::geometry::IconSlotSize;
use crate::theme::Color;

/// One complete request to present an icon in a slot.
#[derive(Clone, Copy, Debug)]
pub struct IconRenderRequest<'a> {
    pub(super) recipe: &'a IconRecipe,
    pub(super) slot: IconSlotSize,
    pub(super) settings: IconSettings,
    pub(super) tint: Color,
    pub(super) background: Color,
    pub(super) in_floating_layer: bool,
}

impl<'a> IconRenderRequest<'a> {
    /// Create one icon presentation request.
    #[must_use]
    pub const fn new(
        recipe: &'a IconRecipe,
        slot: IconSlotSize,
        settings: IconSettings,
        tint: Color,
        background: Color,
        in_floating_layer: bool,
    ) -> Self {
        Self { recipe, slot, settings, tint, background, in_floating_layer }
    }

    /// The icon recipe.
    #[must_use]
    pub const fn recipe(&self) -> &'a IconRecipe {
        self.recipe
    }

    /// The terminal-cell size of the icon slot.
    #[must_use]
    pub const fn slot(&self) -> IconSlotSize {
        self.slot
    }

    /// The presentation settings.
    #[must_use]
    pub const fn settings(&self) -> IconSettings {
        self.settings
    }

    /// The icon tint.
    pub const fn tint(&self) -> Color {
        self.tint
    }

    /// The background behind the icon.
    pub const fn background(&self) -> Color {
        self.background
    }

    /// Whether the icon is inside a floating layer.
    #[must_use]
    pub const fn in_floating_layer(&self) -> bool {
        self.in_floating_layer
    }
}

/// One complete request to present a catalog-backed semantic icon.
#[derive(Clone, Copy, Debug)]
pub struct IconSemanticRequest<'a> {
    pub(super) role_id: &'a str,
    pub(super) slot: IconSlotSize,
    pub(super) settings: IconSettings,
    pub(super) tint: Color,
    pub(super) background: Color,
    pub(super) in_floating_layer: bool,
}

impl<'a> IconSemanticRequest<'a> {
    /// Create one semantic icon presentation request.
    #[must_use]
    pub const fn new(
        role_id: &'a str,
        slot: IconSlotSize,
        settings: IconSettings,
        tint: Color,
        background: Color,
        in_floating_layer: bool,
    ) -> Self {
        Self { role_id, slot, settings, tint, background, in_floating_layer }
    }

    /// The stable semantic role ID.
    #[must_use]
    pub const fn role_id(&self) -> &'a str {
        self.role_id
    }
}
