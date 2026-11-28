//! Spaces apart in one physics world (`PhysWorld::set_ref_space`): an online server's
//! players in interiors whose coordinates overlap the played space's (P8).

use crate::*;
use fnv_collide::{CollisionObject, Iso, Motion, Shape};

fn object(motion: Motion, half: f32) -> CollisionObject {
    CollisionObject {
        node: None,
        node_block: 0,
        node_transform: Iso::IDENTITY,
        body_transform: Iso::IDENTITY,
        motion,
        layer: 1,
        mass: 10.0,
        friction: 0.5,
        restitution: 0.0,
        shape: Shape::Box { half_extents: [half; 3] }.into(),
        shell: 0.0,
        material: None,
        wind: false,
    }
}

fn pose(form_id: u32, position: [f32; 3]) -> RefPose {
    RefPose { form_id, position, rotation: [1., 0., 0., 0., 1., 0., 0., 0., 1.], scale: 1.0 }
}

#[test]
fn a_ray_sees_its_own_space_only() {
    let mut w = PhysWorld::new(PhysParams { gravity: 0.0, ..Default::default() });
    // Two floors at the same place: one of the played space, one of space 3.
    w.add_ref(&pose(1, [0.0, 0.0, 0.0]), &[object(Motion::Static, 50.0)]);
    w.add_ref(&pose(2, [0.0, 0.0, 20.0]), &[object(Motion::Static, 50.0)]);
    w.set_ref_space(2, 3);
    w.step();
    let down = |w: &mut PhysWorld, space: u8| w.queries().ray([0.0, 0.0, 500.0], [0.0, 0.0, -1.0], 1000.0, &Filter { space, ..Default::default() }).map(|h| h.owner.key());
    assert_eq!(down(&mut w, 0), Some(Key::Ref(1)), "the played space's floor");
    assert_eq!(down(&mut w, 3), Some(Key::Ref(2)), "space 3's floor");
    assert_eq!(down(&mut w, 5), None, "nothing in an empty space");
}

#[test]
fn a_body_falls_through_another_spaces_floor_and_rests_on_its_own() {
    let mut w = PhysWorld::new(PhysParams::default());
    // Space 0's floor at z 0; space 2's floor lower, at z -400.
    w.add_ref(&pose(10, [0.0, 0.0, 0.0]), &[object(Motion::Static, 100.0)]);
    w.add_ref(&pose(11, [0.0, 0.0, -400.0]), &[object(Motion::Static, 100.0)]);
    w.set_ref_space(11, 2);
    // A box of space 2 dropped from above both.
    w.add_ref(&pose(12, [0.0, 0.0, 300.0]), &[object(Motion::Dynamic, 10.0)]);
    w.set_ref_space(12, 2);
    for _ in 0..300 {
        w.step();
    }
    let z = w.ref_bodies(12)[0].translation[2];
    assert!(z < -250.0 && z > -320.0, "it passed space 0's floor and rests on its own (z {z})");
}
