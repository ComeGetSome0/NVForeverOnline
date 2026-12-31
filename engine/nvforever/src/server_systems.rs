//! What an online server without a screen leaves out of every frame
//! (docs/design/online-server.md §26.321).
//!
//! The server is the game's own program: it runs the same plugins a player's game does, and
//! with them hundreds of systems that lay out an interface, choose what a camera sees, pose
//! materials or pick sounds near a listener. Nobody looks or listens there. [`LEFT_OUT`] names
//! them, and [`LeaveOut`] puts a run condition that is never met on each before the first
//! frame. The plugins, their resources and their messages stay, and so do the order of every
//! other system and the points where commands are applied: what is left runs as before.
//!
//! A system may be listed when all of this holds [design]:
//!
//! - what it writes is read only by systems listed here, or by none that the simulation, the
//!   scripts or the network has;
//! - it empties no list or queue that another system fills (it would grow for as long as the
//!   server runs);
//! - what it spawns or despawns is only its own drawing.
//!
//! `presentation::drawn` (§26.55) leaves a whole plugin out where nothing reads its types;
//! `nvf_play::own_player` (§26.21) is for a plugin's own systems that need a player at the
//! screen. This table is for the rest: Bevy's own, and single systems among others that stay.

use bevy::ecs::schedule::{ConditionWithAccess, InternedScheduleLabel, Schedules};
use bevy::prelude::*;

/// A test aid (`nvf_play::online_aid`): `1` leaves nothing out, to compare a server with and
/// without them; anything else is parts of names, by commas, that run all the same.
const KEEP: &str = "NVF_SERVER_TEST_ALL_SYSTEMS";

/// The systems left out, by the full names Bevy knows them by, in groups that say what they
/// do. A `*` at the end stands for anything: a generic system's types.
const LEFT_OUT: &[(&str, &[&str])] = &[
    (
        "poses materials and shapes, and sets how they are drawn",
        &[
            "nvforever::actor_materials::pose",
            "nvforever::actor_materials::pose_player",
            "nvf_assets::material_anim::bind_rig_materials",
            "nvf_assets::material_anim::animate_rig_materials",
            "nvf_assets::nif_material::see_through_casts_no_shadow",
            "nvf_assets::nif_material::apply_blended_cutouts",
            "nvf_assets::morph::play_sequence_morphs",
            "nvforever::smp_physics::rig_candidates",
            "nvforever::smp_physics::simulate",
            "nvforever::stealth_field::apply",
            "nvforever::stealth_field::apply_actors",
            "nvforever::effect_shaders::cover",
            "nvforever::mesh_terrain_blend::apply_variants",
            "nvforever::tree::wind",
            "nvforever::tree::order_leaves",
            "nvforever::terrain::sync_anti_tiling",
            "nvforever::terrain::sync_parallax",
            "nvforever::terrain::sync_parallax_contrast",
            "nvforever::terrain::sync_parallax_depth",
            "nvforever::terrain::sync_height_blend",
        ],
    ),
    (
        "follows a camera: sky, water, shadows, reflections, picture effects",
        &[
            "nvforever::draw_distance::apply_ranges",
            "nvforever::world::face_camera",
            "nvf_play::billboards::face_camera",
            "nvforever::player_body::near_shade_casters",
            "nvforever::sky::sun_casters_over_slice",
            "nvforever::sky::update_clouds",
            "nvforever::sky::update_night_sky",
            "nvforever::sky::sync_smooth_sun",
            "nvforever::sky::sky_behind_the_surface",
            "nvforever::sky::log_sun_cascades",
            "nvforever::shadow_rate::share_mirror_casters",
            "nvforever::cloud_shadows::*",
            "nvforever::reflection::update_reflection",
            "nvforever::reflection::resize_reflection",
            "nvforever::reflection::read_water_pixels",
            "nvforever::water::distant_water",
            "nvforever::water::update_water_sky",
            "nvforever::underwater::underwater_fog",
            "nvforever::fire_volume::spawn_flames",
            "nvforever::fire_volume::follow_emitters",
            "nvforever::poker_view::dress",
            "nvforever::pipboy_arm::show_screen",
            "nvforever::effect_particles::draw",
            "nvforever::effect_particles::build",
            "nvforever::imagespace::update_motion",
            "nvforever::imagespace::tile_menu_blur",
            "nvforever::imagespace::readable_scene_depth",
            "nvforever::post::image_space_glow",
            "nvforever::post::sync_post_effects_preset",
            "nvforever::eye_adapt::follow_target_lum",
            "nvforever::ssao::follow_projection",
            "nvforever::frame_gen::request_dlssg",
            "nvforever::mate_heads::track",
        ],
    ),
    (
        "draws the HUD and the menus",
        &[
            "nvf_play::hud_target::aim",
            "nvf_play::hud::gather",
            "nvf_play::hud::draw",
            "nvf_play::hud::pips",
            "nvf_play::hud::texts",
            "nvf_play::hud::enemy_colours",
            "nvf_play::hud::place_name",
            "nvf_play::hud::armor_row",
            "nvf_play::hud::hide_parts",
            "nvf_play::hud_needs::draw",
            "nvf_play::hud_effects::draw",
            "nvf_play::reticle::draw",
            "nvf_play::xp_meter::draw",
            "nvf_play::rt_vats::draw",
            "nvf_play::quick_loot::draw",
            "nvf_play::grenade_indicator::draw",
            "nvf_play::location_markers::labels",
            "nvf_play::location_markers::draw",
            "nvf_play::world_marks::draw",
            "nvf_play::world_marks::place",
            "nvf_play::vats_mode::draw_previews",
            "nvf_play::vats_mode::draw_labels",
            "nvf_play::weapon_wheel::draw::draw",
            "nvf_play::online::social::draw::draw_wheel",
            "nvf_play::tutorial_menu::draw",
            "nvf_play::tiles::draw::draw",
            "nvf_play::tiles::draw::scroll",
            "nvf_play::tiles::model::animate",
            "nvf_play::tiles::vanilla::hide_hand_built",
            "nvf_play::slots::screen::draw",
            "nvf_play::blackjack::screen::draw",
            "nvf_play::blackjack::screen::fade",
            "nvf_play::caravan::screen::draw",
            "nvf_play::caravan::screen::fade",
            "nvf_play::roulette::screen::draw",
            "nvf_play::lockpick::screen::draw",
            "nvf_play::lockpick::screen::fade",
            "nvf_play::poker::screen::draw",
            "nvf_play::poker::screen::fade",
            "nvf_play::ui_pointer::update_pointer_state",
            "nvf_play::pad::device::automatic",
        ],
    ),
    (
        "picks sounds near a listener",
        &[
            "nvf_play::world_sounds::knocks",
            "nvf_play::world_sounds::water_sources",
            "nvf_play::effect_sounds::play",
            "nvforever::anim_sounds::actor_keys",
            "nvforever::anim_sounds::object_sounds",
            "nvforever::own_sounds::addons",
            "nvforever::own_sounds::projectiles",
            "nvforever::own_sounds::idles",
        ],
    ),
    (
        "Bevy: lays out the interface, its text and its pointer",
        &[
            "bevy_ui::*",
            "bevy_ui_render::*",
            "bevy_app::propagate::update_source<bevy_ui::*",
            "bevy_app::propagate::update_removed_limit<bevy_ui::*",
            "bevy_app::propagate::propagate_inherited<bevy_ui::*",
            "bevy_app::propagate::propagate_output<bevy_ui::*",
            "bevy_text::text::detect_text_needs_rerender",
            "bevy_text::editing::apply_text_edits",
            "bevy_input_focus::dispatch_focused_input<*",
            "bevy_picking::*",
        ],
    ),
    (
        "Bevy: chooses what cameras and lights see",
        &[
            "bevy_camera::visibility::update_frusta",
            "bevy_camera::visibility::range::check_visibility_ranges",
            "bevy_camera::visibility::reset_view_visibility",
            "bevy_camera::visibility::check_visibility_cpu_culling",
            "bevy_camera::visibility::check_visibility_gpu_culling",
            "bevy_camera::visibility::mark_newly_hidden_entities_invisible",
            "bevy_light::check_dir_light_mesh_visibility",
            "bevy_light::check_point_light_mesh_visibility",
            "bevy_light::atmosphere::*",
            "bevy_light::cascade::*",
            "bevy_light::cluster::*",
            "bevy_light::directional_light::*",
            "bevy_light::point_light::*",
            "bevy_light::probe::*",
            "bevy_light::spot_light::*",
        ],
    ),
    (
        "Bevy: follows materials and pictures for the renderer",
        &[
            "bevy_pbr::deferred::*",
            "bevy_pbr::material::*",
            "bevy_pbr::prepass::*",
            "bevy_sprite_render::mesh2d::material::*",
            "bevy_sprite_render::sprite_mesh::*",
            "bevy_mesh::components::mark_2d_meshes_as_changed_if_their_assets_changed",
            "bevy_render::view::window::screenshot::clear_screenshots",
            "bevy_core_pipeline::core_3d::check_msaa",
            "bevy_core_pipeline::oit::check_msaa",
            "bevy_core_pipeline::tonemapping::check_tonemapping_none",
        ],
    ),
    (
        "Bevy: the lines of its debugging views",
        &[
            "bevy_gizmos::start_gizmo_context<*",
            "bevy_gizmos::end_gizmo_context<*",
            "bevy_gizmos::clear_gizmo_context<*",
            "bevy_gizmos::collect_requested_gizmos<*",
            "bevy_gizmos::propagate_gizmos<*",
            "bevy_gizmos::aabb::*",
            "bevy_gizmos::frustum::*",
            "bevy_gizmos::skinned_mesh_bounds::*",
            "bevy_light::gizmos::*",
        ],
    ),
];

/// The run condition of what is left out.
fn never() -> bool {
    false
}

/// Whether `entry` of [`LEFT_OUT`] names the system `name`.
fn names(entry: &str, name: &str) -> bool {
    match entry.strip_suffix('*') {
        Some(start) => name.starts_with(start),
        None => name == entry,
    }
}

/// What [`leave_out`] did.
#[derive(Debug, Default, PartialEq)]
struct Done {
    /// Systems left out, of all in the schedules.
    left_out: usize,
    of: usize,
    /// Entries that name no system.
    unknown: Vec<&'static str>,
}

/// Put [`never`] on every system `table` names, but on those whose name has one of `keep` in it.
/// A system that never runs needs none of its other conditions. Before a schedule first runs:
/// it is built then, and its systems are no longer in its graph.
fn leave_out(world: &mut World, table: &[&'static str], keep: &[String]) -> Done {
    let mut done = Done::default();
    let mut found = vec![false; table.len()];
    let labels: Vec<InternedScheduleLabel> = world.resource::<Schedules>().iter().map(|(_, s)| s.label()).collect();
    for label in labels {
        let Some(mut schedule) = world.resource_mut::<Schedules>().remove(label) else { continue };
        let mut keys = Vec::new();
        for (key, system, _) in schedule.graph().systems.iter() {
            done.of += 1;
            let name = system.name().to_string();
            let mut listed = false;
            for (entry, found) in table.iter().zip(&mut found) {
                if names(entry, &name) {
                    (listed, *found) = (true, true);
                }
            }
            if listed && !keep.iter().any(|k| name.contains(k.as_str())) {
                keys.push(key);
            }
        }
        done.left_out += keys.len();
        for key in keys {
            if let Some(conditions) = schedule.graph_mut().systems.get_conditions_mut(key) {
                conditions.clear();
                conditions.push(ConditionWithAccess::new(Box::new(IntoSystem::into_system(never))));
            }
        }
        world.resource_mut::<Schedules>().insert(schedule);
    }
    done.unknown = table.iter().zip(&found).filter(|(_, found)| !**found).map(|(entry, _)| *entry).collect();
    done
}

/// Leaves out what [`LEFT_OUT`] names; for a server without a screen only. It works once every
/// plugin has added its systems, before the first frame.
pub struct LeaveOut;

impl Plugin for LeaveOut {
    fn build(&self, _: &mut App) {}

    fn cleanup(&self, app: &mut App) {
        let keep: Vec<String> = nvf_play::online_aid(KEEP).map(|v| v.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()).unwrap_or_default();
        if keep.iter().any(|k| k == "1") {
            eprintln!("server: every system runs, those for a screen too ({KEEP})");
            return;
        }
        let table: Vec<&'static str> = LEFT_OUT.iter().flat_map(|(_, systems)| systems.iter().copied()).collect();
        let done = leave_out(app.world_mut(), &table, &keep);
        eprintln!("server: {} of {} systems left out, they are for a screen or for speakers (§26.321){}", done.left_out, done.of, if keep.is_empty() { String::new() } else { format!("; kept by {KEEP}: {}", keep.join(", ")) });
        if !done.unknown.is_empty() {
            eprintln!("server: WARNING: {} entries of server_systems.rs name no system, so what they were for runs: {}", done.unknown.len(), done.unknown.join(", "));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Resource, Default)]
    struct Ran(Vec<&'static str>);

    fn first(mut ran: ResMut<Ran>) {
        ran.0.push("first");
    }
    fn second(mut ran: ResMut<Ran>) {
        ran.0.push("second");
    }
    fn third(mut ran: ResMut<Ran>) {
        ran.0.push("third");
    }
    fn typed<T: Default + Send + 'static>(mut ran: ResMut<Ran>, _own: Local<T>) {
        ran.0.push("typed");
    }

    fn app() -> App {
        let mut app = App::new();
        app.init_resource::<Ran>().add_systems(Update, (first, second.run_if(|| true), third, typed::<u8>).chain());
        app
    }

    fn name_of(function: &str) -> &'static str {
        format!("{}::{function}", module_path!()).leak()
    }

    #[test]
    fn what_is_listed_does_not_run_and_the_rest_keeps_its_order() {
        let mut app = app();
        let gone = name_of("gone");
        let done = leave_out(app.world_mut(), &[name_of("second"), name_of("typed*"), gone], &[]);
        assert_eq!((done.left_out, done.unknown), (2, vec![gone]));
        app.update();
        app.update();
        assert_eq!(app.world().resource::<Ran>().0, ["first", "third", "first", "third"]);
    }

    #[test]
    fn the_test_aid_keeps_a_system_by_a_part_of_its_name() {
        let mut app = app();
        let done = leave_out(app.world_mut(), &[name_of("second"), name_of("third")], &["::sec".to_string()]);
        assert_eq!((done.left_out, done.unknown), (1, vec![]));
        app.update();
        assert_eq!(app.world().resource::<Ran>().0, ["first", "second", "typed"]);
    }

    /// Our own systems in the table are functions of the sources, so one that was renamed or
    /// moved is noticed here and not by a server that is slower again.
    #[test]
    fn our_own_systems_in_the_table_exist() {
        let engine = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut missing = Vec::new();
        for name in LEFT_OUT.iter().flat_map(|(_, systems)| systems.iter()) {
            let path: Vec<&str> = name.trim_end_matches('*').split('<').next().unwrap_or("").split("::").collect();
            let [krate @ ("nvf_play" | "nvf_assets" | "nvforever"), modules @ .., function] = path.as_slice() else { continue };
            let src = engine.join(krate.replace('_', "-")).join("src");
            let file = modules.iter().fold(src, |dir, module| dir.join(module));
            let texts = [file.with_extension("rs"), file.join("mod.rs")].map(|f| std::fs::read_to_string(f).unwrap_or_default());
            // `module::*` is a whole module: that its file is there is enough.
            let has = |t: &String| !t.is_empty() && (function.is_empty() || t.contains(&format!("fn {function}(")) || t.contains(&format!("fn {function}<")));
            if !texts.iter().any(has) {
                missing.push(*name);
            }
        }
        assert!(missing.is_empty(), "no such functions: {missing:?}");
    }

    #[test]
    fn no_system_is_listed_twice() {
        let mut seen = std::collections::HashSet::new();
        for name in LEFT_OUT.iter().flat_map(|(_, systems)| systems.iter()) {
            assert!(seen.insert(*name), "{name}");
        }
    }
}
