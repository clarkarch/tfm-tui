//! The one owner of root post-processing filters.
//!
//! ## States
//!
//! - [`PostLook::Off`]: no filter is attached.
//! - [`PostLook::Still`]: one filter frozen at its first frame.
//! - [`PostLook::Animated`]: one filter fed real time, with a brightness wave
//!   when the effect itself is static.
//!
//! ## Invariants
//!
//! - Attached filters are exactly [`filters`] of the current settings: same
//!   count, same order, and no handle left behind after a change.
//! - [`Still`] reports `animated() == false` and forwards
//!   [`Duration::ZERO`], so an animated effect cannot advance while the frame
//!   loop is off.
//! - [`Motion`] reports `animated() == true`. It captures whether to modulate
//!   when it is built and never re-reads the inner flag.
//! - Removing a filter drops the animate step's weak reference, so it stops
//!   on the next tick.

use super::super::ShellRuntime;
use crate::config::{FUN_INTENSITY_DEFAULT, FunSettings, PostEffect, PostLook};
use opentui::post::{
    AsciiArt, Bloom, ChromaticAberration, Clouds, ColorMatrix, CrtRollingBar, Distortion, Filter, FilterId, Flames,
    Noise, RainbowText, Scanlines, Surface, Vignette,
};
use opentui::prelude::{App, Widget};
use std::time::Duration;

/// The attached filters for one settings snapshot.
pub(in crate::shell::runtime) struct PostProcessing {
    settings: FunSettings,
    ids: Vec<FilterId>,
}

impl PostProcessing {
    /// Attach the filters for `settings`.
    pub(in crate::shell::runtime) fn new(app: &App, settings: FunSettings) -> Self {
        Self { settings, ids: attach(app, settings) }
    }

    /// Re-attach when the settings changed. An equal value is a no-op.
    pub(in crate::shell::runtime) fn sync(&mut self, app: &App, settings: FunSettings) {
        if settings == self.settings {
            return;
        }
        for id in self.ids.drain(..) {
            app.root().remove_filter(id);
        }
        self.ids = attach(app, settings);
        self.settings = settings;
    }
}

/// Apply the live post-processing settings to the root widget.
pub(in crate::shell::runtime) fn sync(runtime: &mut ShellRuntime, app: &App) {
    runtime.post.sync(app, runtime.state.fun());
}

fn attach(app: &App, settings: FunSettings) -> Vec<FilterId> {
    filters(settings).into_iter().map(|filter| app.root().add_filter(filter)).collect()
}

/// The filter list for one settings snapshot: empty when off, one otherwise.
fn filters(settings: FunSettings) -> Vec<Box<dyn Filter>> {
    match settings.look() {
        PostLook::Off => Vec::new(),
        PostLook::Still(effect) => vec![Box::new(Still::new(build(effect, settings.intensity())))],
        PostLook::Animated(effect) => {
            vec![Box::new(Motion::new(build(effect, settings.intensity()), settings.intensity()))]
        }
    }
}

/// A filter frozen at its first frame: it always receives zero elapsed time.
struct Still {
    inner: Box<dyn Filter>,
}

impl Still {
    fn new(inner: Box<dyn Filter>) -> Self {
        Self { inner }
    }
}

impl Filter for Still {
    fn apply(&mut self, surface: &mut Surface<'_>, _elapsed: Duration) {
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
}

impl Motion {
    fn new(inner: Box<dyn Filter>, intensity: u8) -> Self {
        let modulate = !inner.animated();
        Self { inner, modulate, clock: Duration::ZERO, intensity }
    }
}

impl Filter for Motion {
    fn apply(&mut self, surface: &mut Surface<'_>, elapsed: Duration) {
        self.inner.apply(surface, elapsed);
        if !self.modulate {
            return;
        }
        self.clock = self.clock.saturating_add(elapsed);
        let amplitude = f32::from(self.intensity) / f32::from(FUN_INTENSITY_DEFAULT) * 0.3;
        let phase = self.clock.as_secs_f32() * 2.0;
        surface.color_matrix_weighted(&ColorMatrix::brightness(amplitude), |x, _| {
            let column = f32::from(u16::try_from(x).unwrap_or(u16::MAX));
            (column * 0.2 + phase).sin() * 0.5 + 0.5
        });
    }

    fn animated(&self) -> bool {
        true
    }
}

/// Map one effect and the intensity to its `OpenTUI` filter.
///
/// The mapping is deliberately approximate. Intensity 50 is the reference look,
/// roughly the `OpenTUI` example defaults. Effects that read it scale from a
/// no-op at 0 to their strongest at 100; effects that invert a strength
/// (scanlines) and effects with no strength parameter (ASCII art) say so in
/// their row help.
fn build(effect: PostEffect, intensity: u8) -> Box<dyn Filter> {
    let level = |reference: f32| reference * f32::from(intensity) / f32::from(FUN_INTENSITY_DEFAULT);
    let matrix = |matrix: ColorMatrix| -> Box<dyn Filter> { Box::new(matrix.strength(level(1.0).min(1.0))) };
    match effect {
        // `look()` never holds `None` in `Still` or `Animated`; the identity
        // keeps this match total.
        PostEffect::None => Box::new(ColorMatrix::IDENTITY),
        PostEffect::Sepia => matrix(ColorMatrix::SEPIA),
        PostEffect::Grayscale => matrix(ColorMatrix::GRAYSCALE),
        PostEffect::Invert => matrix(ColorMatrix::INVERT),
        PostEffect::Technicolor => matrix(ColorMatrix::TECHNICOLOR),
        PostEffect::Solarization => matrix(ColorMatrix::SOLARIZATION),
        PostEffect::Synthwave => matrix(ColorMatrix::SYNTHWAVE),
        PostEffect::Greenscale => matrix(ColorMatrix::GREENSCALE),
        PostEffect::Protanopia => matrix(ColorMatrix::PROTANOPIA_SIMULATION),
        PostEffect::Deuteranopia => matrix(ColorMatrix::DEUTERANOPIA_SIMULATION),
        PostEffect::Tritanopia => matrix(ColorMatrix::TRITANOPIA_SIMULATION),
        PostEffect::Achromatopsia => matrix(ColorMatrix::ACHROMATOPSIA),
        PostEffect::ProtanopiaAid => matrix(ColorMatrix::PROTANOPIA_COMPENSATION),
        PostEffect::DeuteranopiaAid => matrix(ColorMatrix::DEUTERANOPIA_COMPENSATION),
        PostEffect::TritanopiaAid => matrix(ColorMatrix::TRITANOPIA_COMPENSATION),
        PostEffect::Brightness => Box::new(ColorMatrix::brightness(level(0.15))),
        PostEffect::Gain => Box::new(ColorMatrix::gain(1.0 - level(0.4))),
        PostEffect::Saturation => Box::new(ColorMatrix::saturation(1.0 + level(1.0))),
        PostEffect::Scanlines => Box::new(Scanlines::new(1.0 - f64::from(level(0.4)), 2)),
        PostEffect::Noise => Box::new(Noise::new(f64::from(level(0.15)))),
        PostEffect::ChromaticAberration => Box::new(ChromaticAberration::new(f64::from(level(2.0)))),
        PostEffect::AsciiArt => Box::new(AsciiArt::default()),
        PostEffect::Bloom => Box::new(Bloom::new(0.6, f64::from(level(0.3)), 2)),
        PostEffect::Vignette => Box::new(Vignette::new(f64::from(level(0.8)).min(1.0))),
        PostEffect::Distortion => {
            let mut distortion = Distortion::default();
            distortion.glitch_chance_per_second = f64::from(level(0.5));
            Box::new(distortion)
        }
        PostEffect::Clouds => Box::new(Clouds::new(0.08, 0.0005, 0.7, f64::from(level(0.8)))),
        PostEffect::Flames => Box::new(Flames::new(0.04, 0.02, f64::from(level(0.9)).clamp(0.0, 1.0))),
        PostEffect::CrtRollingBar => {
            Box::new(CrtRollingBar::new(6.0, 0.15, f64::from(level(0.5)).clamp(0.0, 1.0), 0.4))
        }
        PostEffect::RainbowText => Box::new(RainbowText::new(0.006, f64::from(level(1.0)).clamp(0.0, 1.0), 1.0, 2.0)),
    }
}

#[cfg(test)]
mod tests {
    use super::{Motion, PostProcessing, Still, build, filters};
    use crate::config::{FunSettings, PostEffect};
    use opentui::post::{Filter, Surface};
    use opentui::testing::TestApp;
    use opentui::widget::Widget;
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
        app.root().add_filter(Still::new(inner));
        app.advance(Duration::from_millis(50));
        app.render();
        assert_eq!(still_seen.get(), Duration::ZERO, "an animated effect cannot advance while frozen");

        let (inner, motion_seen) = probe(false);
        app.root().add_filter(Motion::new(inner, 50));
        app.idle(Duration::from_millis(100));
        assert!(motion_seen.get() > Duration::ZERO, "motion receives frame time");
    }

    #[test]
    fn motion_modulates_only_an_inherently_static_filter() {
        let (static_inner, _) = probe(false);
        assert!(Motion::new(static_inner, 50).modulate);
        let (animated_inner, _) = probe(true);
        assert!(!Motion::new(animated_inner, 50).modulate);
    }

    #[test]
    fn sync_is_a_no_op_for_equal_settings_and_removes_every_id_when_off() {
        let app = TestApp::new(20, 2);
        let effect = FunSettings::new(PostEffect::Sepia, false, 50);
        let mut post = PostProcessing::new(&app, effect);
        assert_eq!(post.ids.len(), 1, "one effect attaches one filter");
        let attached = post.ids.clone();

        post.sync(&app, effect);
        assert_eq!(post.ids, attached, "an equal value keeps the same handles");

        post.sync(&app, FunSettings::default());
        assert!(post.ids.is_empty(), "off drops every handle");
        for id in attached {
            assert!(!app.root().remove_filter(id), "the old handle is no longer attached");
        }

        post.sync(&app, effect);
        let live = post.ids.clone();
        for id in live {
            assert!(app.root().remove_filter(id), "each stored handle names a live filter");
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
}
