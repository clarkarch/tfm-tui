//! Sidebar place and device-probe events.

use super::super::ShellRuntime;
use crate::places::{DeviceProbe, PlaceKey};
use opentui::prelude::Cx;

pub(crate) fn click(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, index: usize) {
    runtime.handle_place_click(cx, index);
}

pub(crate) fn hover(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, key: Option<&PlaceKey>) {
    let effects = runtime.places.transition(crate::places::Event::Hover(key.cloned()));
    runtime.apply_places_effects(cx.app(), effects);
}

pub(crate) fn devices_probed(runtime: &mut ShellRuntime, cx: &mut Cx<'_>, generation: u64, outcome: &DeviceProbe) {
    runtime.apply_device_probe(cx.app(), generation, outcome.clone());
}
