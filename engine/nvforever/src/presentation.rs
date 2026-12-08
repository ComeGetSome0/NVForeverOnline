//! What only a drawn frame shows, kept apart from the simulation (docs/design/online-server.md
//! §26.55, stage 8B): a headless game (the online server, a bot, `--headless`) does not add
//! these plugins, so it makes none of their data (shaders, render targets, materials, their
//! systems each frame) rather than making it and taking it off again (`headless_draw` still
//! takes the shapes' meshes and materials off once their bounds are known).
//!
//! A plugin is wrapped in [`drawn`] only when nothing the simulation runs reads what it
//! makes: its types are its own, or read by other plugins wrapped here, or read as `Option`
//! [observed in the code, 2026-12-09]: fog, haze, aerial perspective, underwater caustics,
//! water ripples, the night sky, the map's render, ambient occlusion's lighting, light
//! shadow detail, distant lights, the pipelines' warm-up and disk cache, the sun cascades'
//! anchors, decals, the VATS highlight, refraction counts, and the particles (their
//! emitters' components are still put on by the world, never simulated). The world (cells,
//! references, actors, physics, AI, scripts, combat), the sky's weather and clock, the
//! lights (detection reads the light at an actor), water (swimming), terrain and trees
//! (collision) stay in every game. Eye adaptation stays: the graphics settings' system
//! reads its curve (without it that system would not run on a headless game).
//!
//! The pipelines' warm-up drew every start mesh unculled under the loading screen; on a
//! headless server that kept their bounds from being known, so `headless_draw` left about
//! 3,700 start shapes their meshes and materials [observed: the server's log before and
//! after, 2026-12-09]: without the warm-up they are taken off as every later shape is.
//!
//! A game that draws adds each where it always was, in the same order: nothing changes for
//! single player or a client.

use bevy::prelude::*;
use std::sync::Mutex;

/// Plugin `P`, added in its place when the game draws (`on`), else not at all.
pub struct Drawn<P: Plugin>(Mutex<Option<P>>);

/// `plugin` in its place when `on` (a game that draws).
pub fn drawn<P: Plugin>(on: bool, plugin: P) -> Drawn<P> {
    Drawn(Mutex::new(on.then_some(plugin)))
}

impl<P: Plugin> Plugin for Drawn<P> {
    fn build(&self, app: &mut App) {
        if let Some(p) = self.0.lock().ok().and_then(|mut p| p.take()) {
            app.add_plugins(p);
        }
    }
}

/// A headless game says once what it leaves out.
pub fn tell() {
    eprintln!("presentation: a headless game adds none of fog, haze, aerial perspective, caustics, ripples, the night sky, the map's render, ambient occlusion's lighting, light shadow detail, distant lights, pipeline warm-up and disk cache, cascade anchors, decals, the VATS highlight, refraction counts, particles (§26.55)");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Resource)]
    struct Made;
    struct Maker;
    impl Plugin for Maker {
        fn build(&self, app: &mut App) {
            app.insert_resource(Made);
        }
    }

    #[test]
    fn a_drawn_plugin_is_added_only_to_a_game_that_draws() {
        let mut drawing = App::new();
        drawing.add_plugins(drawn(true, Maker));
        assert!(drawing.world().contains_resource::<Made>() && drawing.is_plugin_added::<Maker>());
        let mut headless = App::new();
        headless.add_plugins(drawn(false, Maker));
        assert!(!headless.world().contains_resource::<Made>() && !headless.is_plugin_added::<Maker>());
    }
}
