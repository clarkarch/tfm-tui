//! The one owner of post-processing filters and their overlay layer.
//!
//! ## States
//!
//! - [`PostLook::Off`]: no filter is attached and the layer is hidden.
//! - [`PostLook::Still`]: one filter frozen at its first frame; Distortion is
//!   posed with one deterministic glitch so static mode is not a no-op.
//! - [`PostLook::Animated`]: one filter fed real time, with a traveling
//!   brightness wave when the effect itself is static.
//!
//! ## Paint layer
//!
//! The filter attaches to a full-screen unfilled [`View`] mounted first under
//! the shell root, beneath the notice, workspace, terminal drawer, and drag
//! ghost, while later floating panels, dialogs, and toasts paint over it. A
//! widget filter transforms the finished frame in its painted area, so this
//! layer covers everything on screen, including siblings painted after it.
//! When `transparent-bg = "force"` clears the canvas cells, the filter gives
//! transparent cell backgrounds a translucent tint of the resting icon base
//! before applying the effect; writing the background directly keeps its
//! alpha, so effects remain visible without making the terminal background
//! opaque. Opaque modes apply no backing tint.
//!
//! ## Invariants
//!
//! - Attached filters are exactly [`filters`] of the current settings: same
//!   count, same order, and no handle left behind after a change.
//! - [`Still`] reports `animated() == false`, so an animated effect cannot
//!   advance while the frame loop is off.
//! - [`Motion`] reports `animated() == true`. It captures whether to modulate
//!   when it is built and never re-reads the inner flag.
//! - Removing a filter drops the animate step's weak reference, so it stops
//!   on the next tick.
//! - The overlay layer is shown exactly while an effect is selected.
//! - An active effect gives the icon runtime the same color matrix and
//!   transparent backing alpha, so raster backgrounds follow the filter.

use super::super::ShellRuntime;
use crate::config::{FUN_INTENSITY_DEFAULT, FunSettings, PostEffect, PostLook, TransparentBg};
use crate::icons::runtime::PostTint;
use opentui::post::{
    AsciiArt, Bloom, ChromaticAberration, Clouds, ColorMatrix, CrtRollingBar, Distortion, Filter, FilterId, Flames,
    Noise, Scanlines, Surface,
};
use opentui::prelude::{App, Color as OpenColor, View, Widget};
use std::time::Duration;

/// The translucent backing alpha at the reference intensity.
const LAYER_ALPHA_REFERENCE: u16 = 128;
/// The translucent backing alpha at full intensity, leaving terminal transparency visible.
const LAYER_ALPHA_MAX: u16 = 192;
/// The seed that keeps static Distortion poses reproducible.
const DISTORTION_SEED: u64 = 0x5446_4d21_4449_5354;

/// The attached filters for one settings snapshot.
pub(in crate::shell::runtime) struct PostProcessing {
    settings: FunSettings,
    backing: Option<OpenColor>,
    ids: Vec<FilterId>,
    layer: View,
}

impl PostProcessing {
    /// Attach the filters for `settings` to the overlay layer.
    pub(in crate::shell::runtime) fn new(_app: &App, settings: FunSettings, layer: View) -> Self {
        Self { settings, backing: None, ids: attach(&layer, settings, None), layer }
    }

    /// Re-attach when the settings or backing tint changed. An equal value is a no-op.
    pub(in crate::shell::runtime) fn sync(&mut self, settings: FunSettings, backing: Option<OpenColor>) {
        if settings == self.settings && backing == self.backing {
            return;
        }
        for id in self.ids.drain(..) {
            self.layer.remove_filter(id);
        }
        self.ids = attach(&self.layer, settings, backing);
        self.settings = settings;
        self.backing = backing;
    }
}

/// Apply the live post-processing settings to the overlay layer and icons.
pub(in crate::shell::runtime) fn sync(runtime: &mut ShellRuntime, app: &App) {
    if refresh(runtime) {
        runtime.repaint_icon_surfaces(app);
    }
}

/// Refresh the overlay layer, filter backing tint, and icon color transform
/// for the current theme and background mode, returning whether the icon tint
/// changed.
pub(in crate::shell::runtime) fn refresh(runtime: &mut ShellRuntime) -> bool {
    let settings = runtime.state.fun();
    let active = !matches!(settings.look(), PostLook::Off);
    let base = runtime.resting_icon_base(runtime.published_theme.surface_base.bumped());
    let force = runtime.state.transparent_bg() == TransparentBg::Force;
    let alpha = layer_alpha(settings.intensity());
    let backing = (active && force).then(|| OpenColor::rgba(base.red(), base.green(), base.blue(), alpha));
    runtime.post.sync(settings, backing);
    runtime.view.set_post_layer(active);
    let tint = active.then(|| {
        let matrix = icon_matrix(settings.effect(), settings.intensity());
        let backdrop = (force && alpha > 0).then_some((base, alpha));
        PostTint::new(matrix, backdrop)
    });
    runtime.icon_runtime.set_post_tint(tint)
}

fn attach(layer: &View, settings: FunSettings, backing: Option<OpenColor>) -> Vec<FilterId> {
    filters_with_backing(settings, backing).into_iter().map(|filter| layer.add_filter(filter)).collect()
}

/// The filter list for one settings snapshot: empty when off, one otherwise.
#[cfg(test)]
fn filters(settings: FunSettings) -> Vec<Box<dyn Filter>> {
    filters_with_backing(settings, None)
}

fn filters_with_backing(settings: FunSettings, backing: Option<OpenColor>) -> Vec<Box<dyn Filter>> {
    match settings.look() {
        PostLook::Off => Vec::new(),
        PostLook::Still(effect) => {
            let inner: Box<dyn Filter> = if matches!(effect, PostEffect::Distortion) {
                Box::new(StaticDistortion::new(distortion_chance(settings.intensity())))
            } else {
                build(effect, settings.intensity())
            };
            vec![Box::new(Still::new(inner, backing))]
        }
        PostLook::Animated(effect) => {
            vec![Box::new(Motion::new(build(effect, settings.intensity()), settings.intensity(), backing))]
        }
    }
}

/// Give transparent cells the overlay layer's backing tint before the effect.
///
/// Writing the background directly keeps its alpha, unlike a translucent view
/// fill that `OpenTUI` blends over its opaque backdrop.
fn apply_backing(surface: &mut Surface<'_>, backing: Option<OpenColor>) {
    let Some(color) = backing else { return };
    for y in 0..surface.height() {
        for x in 0..surface.width() {
            if surface.bg(x, y).is_some_and(|bg| bg.a == 0) {
                surface.set_bg(x, y, color);
            }
        }
    }
}

/// The translucent backing alpha for an intensity: 0 off, 128 at 50, 192 at 100.
fn layer_alpha(intensity: u8) -> u8 {
    let value = u16::from(intensity);
    let reference = u16::from(FUN_INTENSITY_DEFAULT);
    let alpha = if value <= reference {
        (value * LAYER_ALPHA_REFERENCE + reference / 2) / reference
    } else {
        let span = u16::from(100_u8) - reference;
        LAYER_ALPHA_REFERENCE + ((value - reference) * (LAYER_ALPHA_MAX - LAYER_ALPHA_REFERENCE) + span / 2) / span
    };
    u8::try_from(alpha.min(u16::from(u8::MAX))).unwrap_or(u8::MAX)
}

/// A filter frozen at its first frame.
struct Still {
    inner: Box<dyn Filter>,
    backing: Option<OpenColor>,
}

impl Still {
    fn new(inner: Box<dyn Filter>, backing: Option<OpenColor>) -> Self {
        Self { inner, backing }
    }
}

impl Filter for Still {
    fn apply(&mut self, surface: &mut Surface<'_>, _elapsed: Duration) {
        apply_backing(surface, self.backing);
        self.inner.apply(surface, Duration::ZERO);
    }

    fn animated(&self) -> bool {
        false
    }
}

/// A filter fed real time, with a traveling brightness wave when the inner
/// filter is inherently static.
struct Motion {
    inner: Box<dyn Filter>,
    modulate: bool,
    clock: Duration,
    intensity: u8,
    backing: Option<OpenColor>,
}

impl Motion {
    fn new(inner: Box<dyn Filter>, intensity: u8, backing: Option<OpenColor>) -> Self {
        let modulate = !inner.animated();
        Self { inner, modulate, clock: Duration::ZERO, intensity, backing }
    }
}

impl Filter for Motion {
    fn apply(&mut self, surface: &mut Surface<'_>, elapsed: Duration) {
        apply_backing(surface, self.backing);
        self.inner.apply(surface, elapsed);
        if !self.modulate {
            return;
        }
        self.clock = self.clock.saturating_add(elapsed);
        let amplitude = f32::from(self.intensity) / f32::from(FUN_INTENSITY_DEFAULT) * 0.25;
        let phase = self.clock.as_secs_f32() * 2.0;
        surface.color_matrix_weighted(&ColorMatrix::gain(1.0 + amplitude), |x, _| {
            let column = f32::from(u16::try_from(x).unwrap_or(u16::MAX));
            (column * 0.3 + phase).sin()
        });
    }

    fn animated(&self) -> bool {
        true
    }
}

/// Aspect-corrected radial vignette with a broad, smooth edge falloff.
///
/// `OpenTUI`'s `Vignette` normalizes the squared radius by `cx² + cy²`, so on
/// a wide terminal the top and bottom mid-edges barely darken and the center
/// reads as a bright oval spotlight. Normalizing each axis separately, using a
/// smoothstep falloff, and keeping a modest reference strength makes every
/// edge darken evenly and reads as a vignette.
struct Vignette {
    strength: f32,
    key: Option<(u32, u32, u32)>,
    levels: Vec<f32>,
    weights: Vec<f32>,
}

impl Vignette {
    fn new(strength: f32) -> Self {
        Self { strength, key: None, levels: Vec::new(), weights: Vec::new() }
    }

    fn compute(&mut self, width: u32, height: u32, strength: f32) {
        let center_x = cells_f32(width.saturating_sub(1)) / 2.0;
        let center_y = cells_f32(height.saturating_sub(1)) / 2.0;
        self.levels.clear();
        self.levels.reserve(usize::try_from(width.saturating_mul(height)).unwrap_or_default());
        for y in 0..height {
            let ny = if center_y > 0.0 { (cells_f32(y) - center_y) / center_y } else { 0.0 };
            for x in 0..width {
                let nx = if center_x > 0.0 { (cells_f32(x) - center_x) / center_x } else { 0.0 };
                let radius = f32::midpoint(nx * nx, ny * ny).sqrt().min(1.0);
                let falloff = smoothstep(0.15, 1.0, radius);
                self.levels.push(falloff * strength);
            }
        }
        self.key = Some((width, height, strength.to_bits()));
    }
}

impl Filter for Vignette {
    fn apply(&mut self, surface: &mut Surface<'_>, _elapsed: Duration) {
        let strength = self.strength.clamp(0.0, 1.0);
        let (width, height) = (surface.width(), surface.height());
        if self.key != Some((width, height, strength.to_bits())) {
            self.compute(width, height, strength);
        }
        self.weights.clear();
        self.weights.extend_from_slice(&self.levels);
        let width_usize = usize::try_from(width).unwrap_or_default();
        if width_usize > 0 {
            for y in 0..height {
                let row = usize::try_from(y).unwrap_or_default().saturating_mul(width_usize);
                let mut x = 0_u32;
                while x < width {
                    if !surface.is_grapheme(x, y) {
                        x = x.saturating_add(1);
                        continue;
                    }
                    let start = x;
                    while x < width && surface.is_grapheme(x, y) {
                        x = x.saturating_add(1);
                    }
                    let middle = usize::try_from(start.saturating_add((x - start) / 2)).unwrap_or_default();
                    let level = self.levels.get(row.saturating_add(middle)).copied().unwrap_or(0.0);
                    for column in start..x {
                        let index = row.saturating_add(usize::try_from(column).unwrap_or_default());
                        if let Some(weight) = self.weights.get_mut(index) {
                            *weight = level;
                        }
                    }
                }
            }
        }
        let weights = &self.weights;
        let mut index = 0_usize;
        surface.color_matrix_weighted(&BLACKEN, |_, _| {
            let weight = weights.get(index).copied().unwrap_or(0.0);
            index = index.saturating_add(1);
            weight
        });
    }
}

/// The matrix that fades RGB toward black while keeping alpha.
const BLACKEN: ColorMatrix = ColorMatrix::new([[0.0; 4], [0.0; 4], [0.0; 4], [0.0, 0.0, 0.0, 1.0]]);

/// A rainbow over bright text, with a luminance threshold that also reaches
/// themed foregrounds rather than only pure white.
struct RainbowText {
    speed: f64,
    saturation: f64,
    value: f64,
    repeats: f64,
    time: f64,
}

impl RainbowText {
    fn new(speed: f64, saturation: f64, value: f64, repeats: f64) -> Self {
        Self { speed, saturation, value, repeats, time: 0.0 }
    }
}

impl Filter for RainbowText {
    fn apply(&mut self, surface: &mut Surface<'_>, elapsed: Duration) {
        let speed = self.speed.max(0.0);
        let saturation = self.saturation.clamp(0.0, 1.0);
        let value = self.value.clamp(0.0, 1.0);
        let repeats = self.repeats.max(0.1);
        self.time += elapsed.as_secs_f64() * 1000.0 * speed;
        let angle = 25.0 * std::f64::consts::PI / 180.0;
        let (cos, sin) = (angle.cos(), angle.sin());
        let reach = f64::from(surface.width()) * cos + f64::from(surface.height()) * sin;
        if reach <= 0.0 {
            return;
        }
        for y in 0..surface.height() {
            for x in 0..surface.width() {
                let Some(fg) = surface.fg(x, y) else { continue };
                let channels = [fg.r, fg.g, fg.b].map(|channel| f64::from(channel) / 255.0);
                if channels.iter().any(|channel| *channel < 0.6) {
                    continue;
                }
                let projection = f64::from(x) * cos + f64::from(y) * sin;
                let hue = (projection / reach * repeats + self.time * 0.1).rem_euclid(1.0);
                let [red, green, blue] = hsv_to_rgb(hue, saturation, value);
                surface.set_fg(x, y, OpenColor::rgba(byte(red), byte(green), byte(blue), fg.a));
            }
        }
    }

    fn animated(&self) -> bool {
        true
    }
}

/// `OpenTUI` Distortion with a guaranteed first pose and bounded silent gaps.
struct DistortionFilter {
    inner: Distortion,
    chance: f64,
    first: bool,
    wait: Duration,
}

impl DistortionFilter {
    fn new(chance: f64) -> Self {
        let mut inner = Distortion::default();
        inner.glitch_chance_per_second = chance;
        let inner = inner.seed(DISTORTION_SEED);
        Self { inner, chance, first: true, wait: Duration::ZERO }
    }

    fn warmup(chance: f64) -> Duration {
        if chance > 0.0 { Duration::from_secs_f64(1.0 / chance) } else { Duration::ZERO }
    }
}

impl Filter for DistortionFilter {
    fn apply(&mut self, surface: &mut Surface<'_>, elapsed: Duration) {
        let forward = if self.first {
            self.first = false;
            self.wait = Duration::ZERO;
            Self::warmup(self.chance)
        } else {
            self.wait = self.wait.saturating_add(elapsed);
            if !self.inner.is_glitching() && self.wait.as_secs_f64() * self.chance >= 1.0 {
                std::mem::take(&mut self.wait)
            } else {
                elapsed
            }
        };
        self.inner.apply(surface, forward);
        if self.inner.is_glitching() {
            self.wait = Duration::ZERO;
        }
    }

    fn animated(&self) -> bool {
        true
    }
}

/// A deterministic first-frame Distortion pose for static mode.
struct StaticDistortion {
    chance: f64,
    seed: u64,
}

impl StaticDistortion {
    fn new(chance: f64) -> Self {
        Self { chance, seed: DISTORTION_SEED }
    }
}

impl Filter for StaticDistortion {
    fn apply(&mut self, surface: &mut Surface<'_>, _elapsed: Duration) {
        let mut inner = Distortion::default();
        inner.glitch_chance_per_second = self.chance;
        let mut inner = inner.seed(self.seed);
        inner.apply(surface, DistortionFilter::warmup(self.chance));
    }

    fn animated(&self) -> bool {
        true
    }
}

/// Map one effect and the intensity to its `OpenTUI` filter.
///
/// Intensity 50 is the reference look, roughly the `OpenTUI` example defaults.
/// Effects that read it scale from a no-op at 0 to their reference at 50 and
/// their strongest bounded value at 100; parameters with no natural bound grow
/// linearly through 100.
fn build(effect: PostEffect, intensity: u8) -> Box<dyn Filter> {
    match effect {
        // `look()` never holds `None` in `Still` or `Animated`; the identity
        // keeps this match total.
        PostEffect::None => Box::new(ColorMatrix::IDENTITY),
        PostEffect::Sepia
        | PostEffect::Grayscale
        | PostEffect::Invert
        | PostEffect::Technicolor
        | PostEffect::Solarization
        | PostEffect::Synthwave
        | PostEffect::Greenscale
        | PostEffect::Protanopia
        | PostEffect::Deuteranopia
        | PostEffect::Tritanopia
        | PostEffect::Achromatopsia
        | PostEffect::ProtanopiaAid
        | PostEffect::DeuteranopiaAid
        | PostEffect::TritanopiaAid
        | PostEffect::Brightness
        | PostEffect::Gain
        | PostEffect::Saturation => Box::new(matrix_or_identity(effect, intensity)),
        PostEffect::Scanlines => Box::new(Scanlines::new(f64::from(scanline_strength(intensity)), 2)),
        PostEffect::Noise => Box::new(Noise::new(f64::from(scaled(0.15, intensity)))),
        PostEffect::ChromaticAberration => Box::new(ChromaticAberration::new(f64::from(scaled(1.0, intensity)))),
        PostEffect::AsciiArt => Box::new(AsciiArt::default()),
        PostEffect::Bloom => Box::new(Bloom::new(0.6, f64::from(bounded(intensity, 0.2, 0.5)), 2)),
        PostEffect::Vignette => Box::new(Vignette::new(bounded(intensity, 0.5, 1.0))),
        PostEffect::Distortion => Box::new(DistortionFilter::new(distortion_chance(intensity))),
        PostEffect::Clouds => Box::new(Clouds::new(0.08, 0.001, 0.6, f64::from(bounded(intensity, 0.7, 1.0)))),
        PostEffect::Flames => Box::new(Flames::new(0.03, 0.02, f64::from(bounded(intensity, 0.8, 1.0)))),
        PostEffect::CrtRollingBar => {
            Box::new(CrtRollingBar::new(3.0, 0.15, f64::from(bounded(intensity, 0.3, 1.0)), 0.3))
        }
        PostEffect::RainbowText => Box::new(RainbowText::new(0.01, f64::from(bounded(intensity, 0.8, 1.0)), 1.0, 2.0)),
    }
}

fn matrix_or_identity(effect: PostEffect, intensity: u8) -> ColorMatrix {
    match matrix_for(effect, intensity) {
        Some(matrix) => matrix,
        None => ColorMatrix::IDENTITY,
    }
}

/// The cell color matrix for effects that can transform a color directly.
fn matrix_for(effect: PostEffect, intensity: u8) -> Option<ColorMatrix> {
    let strength = scaled(0.5, intensity).min(1.0);
    match effect {
        PostEffect::Sepia => Some(ColorMatrix::SEPIA.strength(strength)),
        PostEffect::Grayscale => Some(ColorMatrix::GRAYSCALE.strength(strength)),
        PostEffect::Invert => Some(ColorMatrix::INVERT.strength(strength)),
        PostEffect::Technicolor => Some(ColorMatrix::TECHNICOLOR.strength(strength)),
        PostEffect::Solarization => Some(ColorMatrix::SOLARIZATION.strength(strength)),
        PostEffect::Synthwave => Some(ColorMatrix::SYNTHWAVE.strength(strength)),
        PostEffect::Greenscale => Some(ColorMatrix::GREENSCALE.strength(strength)),
        PostEffect::Protanopia => Some(ColorMatrix::PROTANOPIA_SIMULATION.strength(strength)),
        PostEffect::Deuteranopia => Some(ColorMatrix::DEUTERANOPIA_SIMULATION.strength(strength)),
        PostEffect::Tritanopia => Some(ColorMatrix::TRITANOPIA_SIMULATION.strength(strength)),
        PostEffect::Achromatopsia => Some(ColorMatrix::ACHROMATOPSIA.strength(strength)),
        PostEffect::ProtanopiaAid => Some(ColorMatrix::PROTANOPIA_COMPENSATION.strength(strength)),
        PostEffect::DeuteranopiaAid => Some(ColorMatrix::DEUTERANOPIA_COMPENSATION.strength(strength)),
        PostEffect::TritanopiaAid => Some(ColorMatrix::TRITANOPIA_COMPENSATION.strength(strength)),
        PostEffect::Brightness => Some(ColorMatrix::brightness(scaled(0.15, intensity))),
        PostEffect::Gain => Some(ColorMatrix::gain(1.0 - scaled(0.4, intensity))),
        PostEffect::Saturation => Some(ColorMatrix::saturation(1.0 + scaled(1.0, intensity))),
        PostEffect::Scanlines => Some(ColorMatrix::gain(scanline_strength(intensity))),
        _ => None,
    }
}

/// The icon color transform for the active effect. Effects without a direct
/// color matrix use identity here; alpha rendering still matches their
/// filtered cell backgrounds.
fn icon_matrix(effect: PostEffect, intensity: u8) -> ColorMatrix {
    if matches!(effect, PostEffect::AsciiArt) {
        return ColorMatrix::gain(0.0);
    }
    matrix_or_identity(effect, intensity)
}

fn scaled(reference: f32, intensity: u8) -> f32 {
    reference * f32::from(intensity) / f32::from(FUN_INTENSITY_DEFAULT)
}

/// Linear from a no-op at 0 to `reference` at 50, then to `ceiling` at 100.
fn bounded(intensity: u8, reference: f32, ceiling: f32) -> f32 {
    let value = f32::from(intensity);
    let default = f32::from(FUN_INTENSITY_DEFAULT);
    if value <= default {
        reference * value / default
    } else {
        reference + (ceiling - reference) * (value - default) / (100.0 - default)
    }
}

fn scanline_strength(intensity: u8) -> f32 {
    1.0 - bounded(intensity, 0.2, 0.5)
}

fn distortion_chance(intensity: u8) -> f64 {
    f64::from(scaled(0.5, intensity).min(1.0))
}

fn cells_f32(value: u32) -> f32 {
    f32::from(u16::try_from(value).unwrap_or(u16::MAX))
}

fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    let span = edge1 - edge0;
    let t = if span > 0.0 { ((value - edge0) / span).clamp(0.0, 1.0) } else { 0.0 };
    t * t * (3.0 - 2.0 * t)
}

fn hsv_to_rgb(hue: f64, saturation: f64, value: f64) -> [f64; 3] {
    let wrapped = hue.rem_euclid(1.0) * 6.0;
    let sector = wrapped.floor();
    let fraction = wrapped - sector;
    let p = value * (1.0 - saturation);
    let q = value * (1.0 - fraction * saturation);
    let t = value * (1.0 - (1.0 - fraction) * saturation);
    if sector < 1.0 {
        [value, t, p]
    } else if sector < 2.0 {
        [q, value, p]
    } else if sector < 3.0 {
        [p, value, t]
    } else if sector < 4.0 {
        [p, q, value]
    } else if sector < 5.0 {
        [t, p, value]
    } else {
        [value, p, q]
    }
}

fn byte(value: f64) -> u8 {
    if !value.is_finite() || value <= 0.0 {
        return 0;
    }
    if value >= 1.0 {
        return 255;
    }
    let rounded = (value * 255.0).round();
    let mut out = 0_u8;
    while f64::from(out) < rounded && out < u8::MAX {
        out = out.saturating_add(1);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Motion, PostProcessing, Still, build, filters, layer_alpha};
    use crate::config::{FunSettings, PostEffect};
    use opentui::post::{Filter, Surface};
    use opentui::prelude::{Color as OpenColor, Length, Text, View};
    use opentui::testing::TestApp;
    use opentui::widget::{Container, Widget};
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    /// Records the elapsed time it is handed, and declares its own animated flag.
    struct Probe {
        seen: Rc<Cell<Duration>>,
        animated: bool,
    }

    impl Filter for Probe {
        fn apply(&mut self, _surface: &mut Surface<'_>, elapsed: Duration) {
            self.seen.set(self.seen.get() + elapsed);
        }

        fn animated(&self) -> bool {
            self.animated
        }
    }

    fn probe(animated: bool) -> (Box<dyn Filter>, Rc<Cell<Duration>>) {
        let seen = Rc::new(Cell::new(Duration::ZERO));
        (Box::new(Probe { seen: Rc::clone(&seen), animated }), seen)
    }

    fn mounted_layer(app: &TestApp) -> View {
        let layer = View::new(app)
            .absolute()
            .position(opentui::prelude::Edge::Left, 0u32)
            .position(opentui::prelude::Edge::Top, 0u32)
            .width(Length::Percent(100.0))
            .height(Length::Percent(100.0))
            .fill(false);
        app.root().add(&layer);
        layer
    }

    fn rendered_with(effect: PostEffect, animated: bool, elapsed: Duration) -> Vec<opentui::testing::Cell> {
        let app = TestApp::new(32, 6);
        let content = View::new(&app).grow(1.0).column().bg(OpenColor::rgb(80, 110, 140));
        for row in 0..6 {
            let text = Text::new(&app, format!("row{row} MMMMMMMM")).fg(OpenColor::rgb(220, 220, 230)).height(1);
            content.child(&text);
        }
        app.root().add(&content);
        let layer = mounted_layer(&app);
        let settings = FunSettings::new(effect, animated, 50);
        let _post = PostProcessing::new(&app, settings, layer);
        let _ = app.render();
        if !elapsed.is_zero() {
            app.idle(elapsed);
        }
        app.render().cells
    }

    #[test]
    fn off_attaches_nothing_and_every_effect_attaches_one() {
        assert!(filters(FunSettings::default()).is_empty());
        for effect in PostEffect::ALL {
            if effect == PostEffect::None {
                continue;
            }
            assert_eq!(filters(FunSettings::new(effect, false, 50)).len(), 1, "{effect:?}");
        }
    }

    #[test]
    fn static_mode_never_reports_animated_and_animated_mode_always_does() {
        for effect in PostEffect::ALL {
            if effect == PostEffect::None {
                continue;
            }
            let still = filters(FunSettings::new(effect, false, 50));
            assert!(!still[0].animated(), "{effect:?} static");
            let motion = filters(FunSettings::new(effect, true, 50));
            assert!(motion[0].animated(), "{effect:?} animated");
        }
    }

    #[test]
    fn a_still_forwards_zero_time_and_motion_forwards_the_real_time() {
        let app = TestApp::new(20, 2);
        let (inner, still_seen) = probe(true);
        app.root().add_filter(Still::new(inner, None));
        app.advance(Duration::from_millis(50));
        app.render();
        assert_eq!(still_seen.get(), Duration::ZERO, "an animated effect cannot advance while frozen");

        let (inner, motion_seen) = probe(false);
        app.root().add_filter(Motion::new(inner, 50, None));
        app.idle(Duration::from_millis(100));
        assert!(motion_seen.get() > Duration::ZERO, "motion receives frame time");
    }

    #[test]
    fn motion_modulates_only_an_inherently_static_filter() {
        let (static_inner, _) = probe(false);
        assert!(Motion::new(static_inner, 50, None).modulate);
        let (animated_inner, _) = probe(true);
        assert!(!Motion::new(animated_inner, 50, None).modulate);
    }

    #[test]
    fn sync_is_a_no_op_for_equal_settings_and_removes_every_id_when_off() {
        let app = TestApp::new(20, 2);
        let layer = mounted_layer(&app);
        let effect = FunSettings::new(PostEffect::Sepia, false, 50);
        let mut post = PostProcessing::new(&app, effect, layer.clone());
        assert_eq!(post.ids.len(), 1, "one effect attaches one filter");
        let attached = post.ids.clone();

        post.sync(effect, None);
        assert_eq!(post.ids, attached, "an equal value keeps the same handles");

        post.sync(FunSettings::default(), None);
        assert!(post.ids.is_empty(), "off drops every handle");
        for id in attached {
            assert!(!layer.remove_filter(id), "the old handle is no longer attached");
        }

        post.sync(effect, None);
        let live = post.ids.clone();
        for id in live {
            assert!(layer.remove_filter(id), "each stored handle names a live filter");
        }
    }

    #[test]
    fn every_effect_builds_without_panicking_at_both_intensity_ends() {
        for effect in PostEffect::ALL {
            for intensity in [0, 100] {
                let _ = build(effect, intensity);
            }
        }
    }

    #[test]
    fn vignette_darkens_every_edge_evenly_and_keeps_the_center_bright() {
        let app = TestApp::new(41, 11);
        let content = View::new(&app).grow(1.0).bg(OpenColor::rgb(200, 200, 200));
        app.root().add(&content);
        let layer = mounted_layer(&app);
        let settings = FunSettings::new(PostEffect::Vignette, false, 50);
        let _post = PostProcessing::new(&app, settings, layer);
        let frame = app.render();
        let rgb = |x: u32, y: u32| {
            let cell = frame.cell(x, y).expect("cell exists");
            u16::from(cell.bg.r) + u16::from(cell.bg.g) + u16::from(cell.bg.b)
        };
        let corner = rgb(0, 0);
        let top_middle = rgb(20, 0);
        let left_middle = rgb(0, 5);
        let center = rgb(20, 5);
        assert!(corner < top_middle, "corners darken more than edge midpoints: {corner} < {top_middle}");
        assert!(top_middle < center, "the top edge darkens toward the center: {top_middle} < {center}");
        assert!(
            top_middle.abs_diff(left_middle) <= 12,
            "wide edges darken evenly, not as a spotlight: top {top_middle}, left {left_middle}"
        );
        assert!(center > 590, "the center stays nearly untouched: {center}");
    }

    #[test]
    fn static_distortion_shows_a_frozen_glitch_instead_of_a_no_op() {
        let frame = rendered_with(PostEffect::Distortion, false, Duration::ZERO);
        let plain = rendered_with(PostEffect::None, false, Duration::ZERO);
        assert_ne!(frame, plain, "static Distortion poses its glitch");
        let repeated = rendered_with(PostEffect::Distortion, false, Duration::from_millis(300));
        assert_eq!(frame, repeated, "static Distortion keeps one frozen pose");
    }

    #[test]
    fn every_static_effect_animates_in_animated_mode() {
        for effect in PostEffect::ALL {
            if effect == PostEffect::None || effect.is_animated() {
                continue;
            }
            let first = rendered_with(effect, true, Duration::ZERO);
            let later = rendered_with(effect, true, Duration::from_millis(120));
            assert_ne!(first, later, "{effect:?} moves in animated mode");
        }
    }

    #[test]
    fn every_inherently_animated_effect_changes_over_time() {
        for effect in PostEffect::ALL {
            if !effect.is_animated() {
                continue;
            }
            let first = rendered_with(effect, true, Duration::ZERO);
            let mut changed = false;
            for _ in 0..20 {
                let later = rendered_with(effect, true, Duration::from_millis(100));
                if later != first {
                    changed = true;
                    break;
                }
            }
            assert!(changed, "{effect:?} visibly animates");
        }
    }

    #[test]
    fn rainbow_text_colors_bright_themed_text_not_only_pure_white() {
        let frame = rendered_with(PostEffect::RainbowText, false, Duration::ZERO);
        let themed = frame.iter().any(|cell| cell.symbol == "M" && cell.fg.r != cell.fg.g && cell.fg.g != cell.fg.b);
        assert!(themed, "themed bright text takes rainbow colors");
    }

    #[test]
    fn layer_alpha_keeps_transparency_at_every_intensity() {
        assert_eq!(layer_alpha(0), 0);
        assert_eq!(layer_alpha(50), 128);
        assert_eq!(layer_alpha(100), 192);
        for intensity in 0..=100 {
            assert!(layer_alpha(intensity) < 255, "transparent mode stays see-through at {intensity}");
        }
    }
}
