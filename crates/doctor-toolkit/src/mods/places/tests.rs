//! Two mods in one place: the comparison of shapes, and mods of the
//! miniature game.

use super::*;
use crate::mods::build_from_workspace;
use crate::mods::fold::tests::{edit_group, guid, info, town, workspace};
use crate::resource::simgroup::Guid;
use crate::testing::{YARD, YARD_MODEL, YARD_SIMGROUP};
use crate::workspace::tests::{edit, game_data, stream};

/// A box with its corner at `at`.
fn solid(name: &str, at: Point, size: Point) -> Body {
    let corner = |i: usize| -> Point {
        std::array::from_fn(|axis| at[axis] + if i >> axis & 1 == 1 { size[axis] } else { 0.0 })
    };
    let mut triangles = Vec::new();
    for [a, b, c, d] in [
        [0, 1, 5, 4],
        [2, 3, 7, 6],
        [0, 1, 3, 2],
        [4, 5, 7, 6],
        [0, 2, 6, 4],
        [1, 3, 7, 5],
    ] {
        triangles.push([corner(a), corner(b), corner(c)]);
        triangles.push([corner(a), corner(c), corner(d)]);
    }
    let mut guid = Guid([0; 16]);
    guid.0[..name.len()].copy_from_slice(name.as_bytes());
    Body {
        guid,
        ..Body::new("gf2/queens", name.into(), triangles).unwrap()
    }
}

#[test]
fn things_in_one_place_and_things_next_to_each_other() {
    let pier = solid("pier", [100.0, 0.0, -20.0], [80.0, 1.0, 20.0]);
    let houses = solid("houses", [120.0, 0.5, -10.0], [30.0, 8.0, 40.0]);
    let found = clashes(std::slice::from_ref(&pier), &[houses]);
    assert_eq!(found.len(), 1);
    let clash = &found[0];
    assert_eq!(clash.size, [30.0, 10.0]);
    assert!((clash.area - 300.0).abs() < 1.0, "{}", clash.area);
    assert!((clash.center[0] - 135.0).abs() < 0.1 && (clash.center[2] + 5.0).abs() < 0.1);
    assert_eq!(clash.objects, [["pier".to_owned(), "houses".to_owned()]]);

    // An edge in common, a strip of a metre, a bridge above, another city:
    // none of them is one place.
    let none = |other: Body| {
        let name = other.name.clone();
        assert_eq!(clashes(std::slice::from_ref(&pier), &[other]), [], "{name}");
    };
    none(solid("edge", [180.0, 0.0, -20.0], [40.0, 1.0, 20.0]));
    none(solid("strip", [179.0, 0.0, -20.0], [40.0, 1.0, 20.0]));
    none(solid("bridge", [120.0, 6.0, -30.0], [10.0, 1.0, 60.0]));
    none(solid("far", [500.0, 0.0, -20.0], [10.0, 1.0, 10.0]));
    let mut other = solid("miami", [120.0, 0.0, -10.0], [30.0, 8.0, 40.0]);
    other.level = "gf2/miami".into();
    none(other);
    // The same object in both mods is a part they share.
    none(pier.clone());
    // A small thing in somebody's place is one.
    let lamp = solid("lamp", [130.2, 1.0, -8.1], [1.0, 5.0, 1.0]);
    assert_eq!(clashes(&[pier], &[lamp]).len(), 1);
}

#[test]
fn places_far_apart_are_told_one_by_one() {
    let row = |x: f32, name: &str| solid(name, [x, 0.0, 0.0], [10.0, 1.0, 10.0]);
    let ours = [row(0.0, "a"), row(20.0, "b"), row(500.0, "c")];
    let theirs = [row(5.0, "d"), row(25.0, "e"), row(505.0, "f")];
    let found = clashes(&ours, &theirs);
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].objects.len(), 2);
    assert_eq!(found[1].objects, [["c".to_owned(), "f".to_owned()]]);
}

/// The metamodel of the crate with a part for its collision, which the one
/// of the miniature game has not: its property of the mesh made another.
fn solid_crate(model: &[u8]) -> Vec<u8> {
    let mut d = model.to_vec();
    let free = 0x19a;
    let names = b"\0CollisionModel\0CollisionHavok4Part\0";
    assert!(d[free..free + names.len()].iter().all(|b| *b == 0));
    d[free..free + names.len()].copy_from_slice(names);
    let mut put = |at: usize, v: u32| d[at..at + 4].copy_from_slice(&v.to_le_bytes());
    // The second resource: the collision.
    put(0xDC, 0x220);
    put(0xE0, free as u32 + 1);
    put(0xE4, free as u32 + 16);
    d
}

/// Mods that put a crate of the game somewhere: the shape is the game's.
#[test]
fn mods_of_the_game_are_compared_before_they_are_written() {
    let (dir, game) = town();
    let temp = tempfile::tempdir().unwrap();
    let mut mods = ModManager::open(&game).unwrap();
    let at = |id: &str, n: u8, x: f32| {
        let ws_dir = temp.path().join(id);
        let mut ws = workspace(&game, &ws_dir, YARD, YARD_SIMGROUP, |data| {
            edit_group(data, |g| {
                let copy = g.duplicate_object(0, guid(n)).unwrap();
                // The two walls of the crate lying: a floor and a ceiling.
                let mut at = [[0.0; 4]; 4];
                (at[0][0], at[1][2], at[2][1]) = (2.0, 2.0, 1.0);
                at[3] = [x, 0.0, 300.0, 1.0];
                g.set_transform(copy, at).unwrap();
            })
        });
        let model = solid_crate(&game_data(&game, YARD, YARD_MODEL));
        ws.set_resources(&game, "m", stream(&game, YARD), &[edit(YARD_MODEL, model)])
            .unwrap();
        let out = temp.path().join(format!("{id}.zip"));
        build_from_workspace(&ws, &info(id, "1.0"), None, None, &out).unwrap();
        out
    };
    for (id, n, x) in [("a", 50, 1000.0), ("b", 51, 1000.2), ("c", 52, 1040.0)] {
        mods.install_file(&game, &at(id, n, x), true).unwrap();
    }
    let bodies = mods.place_clashes(&game, true).unwrap();
    let pairs: Vec<_> = bodies.iter().map(|c| c.mods.clone()).collect();
    assert_eq!(pairs, [["a".to_owned(), "b".to_owned()]]);
    assert_eq!(bodies[0].level, "gf2/town");
    // Of one mod only; a mod that is off takes no place.
    assert_eq!(mods.place_clashes_of(&game, true, Some("c")).unwrap(), []);
    assert_eq!(
        mods.place_clashes_of(&game, true, Some("a")).unwrap(),
        bodies
    );
    mods.set_enabled("b", false).unwrap();
    assert_eq!(mods.place_clashes(&game, true).unwrap(), []);
    assert_eq!(mods.place_clashes(&game, false).unwrap(), bodies);
    drop(dir);
}
