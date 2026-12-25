//! Cars of the game and new ones after each of them.

use std::sync::Arc;

use doctor_toolkit::car::{self, CarSpec};
use doctor_toolkit::game::{GameAssets, GameInstance};
use doctor_toolkit::npc::Status;
use doctor_toolkit::resource::mesh_build::PartGeometry;
use doctor_toolkit::resource::rcb;
use doctor_toolkit::scene::{Scene, SceneMaterial, ScenePart};
use doctor_toolkit::workspace::Workspace;

/// Every car of the game passes the check a new one goes through, but for
/// what the game's own data lacks.
#[test]
fn corpus_cars_of_the_game_pass_the_check() {
    let Some(dir) = super::game_dir() else { return };
    let game = GameInstance::open(&dir).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let ws = Workspace::for_game(&game, Some(&temp.path().join("ws"))).unwrap();
    let cars = car::bases(&game, &ws).unwrap();
    assert!(cars.len() >= 40, "{}", cars.len());
    let mut bad = Vec::new();
    for c in &cars {
        let found = car::check(&game, &ws, &c.guid.to_string()).unwrap();
        for item in found.items {
            if item.status == Status::Problem {
                bad.push(format!("{} {}: {}", c.name, item.what, item.text));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// The place each bone has in the rig the shared animations of doors are made
/// for: one for every car, or the doors, the hood and the trunk hang beside it.
#[derive(Default)]
struct Reference(std::collections::HashMap<u32, [f32; 3]>);

impl Reference {
    /// How many bones the rig adjusts.
    fn agrees(&mut self, name: &str, data: &[u8]) -> usize {
        let places = rcb::animation_reference(data).unwrap();
        for &(bone, at) in &places {
            let known = *self.0.entry(bone).or_insert(at);
            for k in 0..3 {
                assert!(
                    (known[k] - at[k]).abs() < 2e-3,
                    "{name}, bone {bone:08x}: {at:?} instead of {known:?}"
                );
            }
        }
        places.len()
    }
}

/// The rigs of the cars of the game: the globals hold those and the people's.
fn reference_of_the_game(game: &GameInstance) -> Reference {
    let mut reference = Reference::default();
    let stream = game.find_stream("gf2/globals_global").unwrap();
    let file = game.open_stream(stream).unwrap();
    let mut rigs = 0;
    for (i, r) in file.layout().resources.iter().enumerate() {
        if r.header.type_id != rcb::TYPE_RCB {
            continue;
        }
        let data = file.resource_data(i).unwrap();
        let rig = rcb::Rig::parse(&data).unwrap();
        if rig.skeletons[0].bones[0].hash == doctor_toolkit::hash::string_id("vehicle") {
            assert!(reference.agrees(&format!("rig {i}"), &data) > 0);
            rigs += 1;
        }
    }
    assert!(rigs >= 19, "{rigs}");
    reference
}

fn block(name: &str, material: usize, low: [f32; 3], high: [f32; 3]) -> ScenePart {
    let positions: Vec<[f32; 3]> = (0..8)
        .map(|i| [0, 1, 2].map(|k| if i >> k & 1 == 0 { low[k] } else { high[k] }))
        .collect();
    let triangles = [
        [0, 2, 1],
        [1, 2, 3],
        [4, 5, 6],
        [5, 7, 6],
        [0, 1, 4],
        [1, 5, 4],
        [2, 6, 3],
        [3, 6, 7],
        [0, 4, 2],
        [2, 4, 6],
        [1, 3, 5],
        [3, 7, 5],
    ];
    ScenePart {
        name: name.into(),
        object: name.into(),
        material: Some(material),
        geometry: PartGeometry {
            name: name.into(),
            uv0: Some(positions.iter().map(|p| [p[0], p[2]]).collect()),
            positions,
            triangles: triangles.to_vec(),
            ..Default::default()
        },
    }
}

fn van() -> Scene {
    let mut parts = vec![
        block("body", 0, [-0.95, 0.45, -1.9], [0.95, 1.95, 1.9]),
        block("door_fl", 0, [0.95, 0.45, -0.3], [1.0, 1.1, 0.7]),
        block("hood", 1, [-0.6, 1.0, 1.0], [0.6, 1.1, 1.9]),
        block("windshield", 2, [-0.8, 1.1, 0.7], [0.8, 1.9, 0.72]),
    ];
    for (name, x, z) in [
        ("wheel_fl", 0.8, 1.2),
        ("wheel_fr", -0.8, 1.2),
        ("wheel_rl", 0.8, -1.2),
        ("wheel_rr", -0.8, -1.2),
    ] {
        parts.push(block(
            name,
            3,
            [x - 0.1, 0.0, z - 0.4],
            [x + 0.1, 0.8, z + 0.4],
        ));
    }
    let named = |name: &str| SceneMaterial {
        name: name.into(),
        ..Default::default()
    };
    Scene {
        parts,
        materials: vec![
            named("car_body"),
            named("my_paint"),
            named("car_glass"),
            named("tyre"),
        ],
        ..Default::default()
    }
}

/// A new car can be made after every car of the game; the result is
/// complete, and the references of the workspace resolve.
#[test]
fn corpus_a_car_is_made_after_every_car_of_the_game() {
    let Some(dir) = super::game_dir() else { return };
    let game = Arc::new(GameInstance::open(&dir).unwrap());
    let (index, _) = game.build_index(|_| {});
    let temp = tempfile::tempdir().unwrap();
    let mut ws = Workspace::for_game(&game, Some(&temp.path().join("ws"))).unwrap();
    let mut assets = GameAssets::new(game.clone(), &index);
    let mut names: Vec<String> = Vec::new();
    for base in car::bases(&game, &ws).unwrap() {
        if !names.contains(&base.name) {
            names.push(base.name);
        }
    }
    let scene = van();
    let mut reference = reference_of_the_game(&game);
    for (n, name) in names.iter().enumerate() {
        let spec = CarSpec {
            id: format!("test_{n}"),
            base: name.clone(),
            traffic: if n == 0 {
                vec!["gf2/cuba".into()]
            } else {
                Vec::new()
            },
            ..Default::default()
        };
        let made = car::create::create(&game, &index, &mut ws, &mut assets, &scene, &spec, &|_| {
            false
        })
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        eprintln!(
            "{name}: {} parts, {} KB, {} pieces, {:?}",
            made.parts.len(),
            made.weight / 1024,
            made.collision_pieces,
            made.warnings
        );
        let checked = car::check(&game, &ws, &made.id).unwrap();
        assert!(checked.ok, "{name}: {checked:#?}");
        let rig = ws
            .changes()
            .find(|c| c.key.type_id == rcb::TYPE_RCB)
            .map(|c| c.key.clone())
            .unwrap();
        reference.agrees(name, &ws.data(&rig).unwrap().unwrap());
        if n == 0 {
            assert!(!made.traffic.is_empty());
            let report = doctor_toolkit::validate::validate(
                &game,
                &index,
                &ws,
                &doctor_toolkit::validate::Params::default(),
            )
            .unwrap();
            assert!(report.errors.is_empty(), "{:#?}", report.errors);
        }
        ws.undo().unwrap();
        assert!(ws.is_empty() && ws.new_streams().next().is_none());
    }
}
