use std::sync::Arc;

use super::*;
use crate::game::GameAssets;
use crate::level::edit;
use crate::resource::hkx::TYPE_HKX;
use crate::resource::mesh::TYPE_MESH;
use crate::resource::mesh_build::PartGeometry;
use crate::resource::partsdb::PartsDb;
use crate::resource::rcb::{self, Rig, TYPE_RCB};
use crate::scene::{Scene, SceneMaterial, ScenePart};
use crate::testing::cars::{CAR, CAR_GUID, CAR_LIST, DISTRICT, WHEELS};
use crate::testing::{self, cars};

struct Mini {
    _dir: tempfile::TempDir,
    game: Arc<GameInstance>,
    index: ResourceIndex,
    ws: Workspace,
}

fn mini() -> Mini {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    testing::write_game(root).unwrap();
    testing::write_languages(root).unwrap();
    testing::write_extra_streams(root).unwrap();
    testing::write_town(root).unwrap();
    cars::write_cars(root).unwrap();
    let game = Arc::new(GameInstance::open(root).unwrap());
    let (index, errors) = game.build_index(|_| {});
    assert!(errors.is_empty(), "{errors:?}");
    let ws = Workspace::for_game(&game, Some(&root.join("ws"))).unwrap();
    Mini {
        _dir: dir,
        game,
        index,
        ws,
    }
}

impl Mini {
    fn create(&mut self, scene: &Scene, spec: &CarSpec) -> Result<Created> {
        let mut assets = GameAssets::new(self.game.clone(), &self.index);
        create::create(
            &self.game,
            &self.index,
            &mut self.ws,
            &mut assets,
            scene,
            spec,
            &|_| false,
        )
    }

    fn contents(&self, stream: &str) -> check::Contents<'_> {
        check::Contents::open(&self.game, &self.ws, stream).unwrap()
    }

    fn template(&self, name: &str) -> (SimGroup, usize) {
        let car = find_base(&self.game, &self.ws, name).unwrap();
        (
            edit::current_group(&self.game, &self.ws, car.at).unwrap(),
            car.object,
        )
    }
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

const NEW_WHEELS: [[f32; 3]; 4] = [
    [0.8, 0.45, 1.25],
    [-0.8, 0.45, 1.25],
    [0.8, 0.45, -1.0],
    [-0.8, 0.45, -1.0],
];

/// A short high car with wheels of 0.45 m.
fn model() -> Scene {
    let mut parts = vec![
        block("body", 0, [-1.0, 0.5, -1.8], [1.0, 2.0, 1.8]),
        block("Door_FL", 1, [0.9, 0.5, -0.2], [1.0, 1.2, 0.8]),
        block("spare", 1, [-0.3, 0.8, -2.0], [0.3, 1.4, -1.8]),
    ];
    for (name, c) in ["wheel_fl", "wheel_fr", "wheel_rl", "wheel_rr"]
        .iter()
        .zip(NEW_WHEELS)
    {
        parts.push(block(
            name,
            1,
            [c[0] - 0.1, 0.0, c[2] - 0.45],
            [c[0] + 0.1, 0.9, c[2] + 0.45],
        ));
    }
    Scene {
        parts,
        materials: vec![
            SceneMaterial {
                name: "car_body".into(),
                ..Default::default()
            },
            SceneMaterial {
                name: "paint".into(),
                base_color_factor: [0.1, 0.4, 0.8, 1.0],
                ..Default::default()
            },
        ],
        points: vec![("BP_seat_FL".into(), [0.45, 0.2, 0.1])],
        ..Default::default()
    }
}

fn spec() -> CarSpec {
    CarSpec {
        id: "bus".into(),
        base: CAR.into(),
        ..Default::default()
    }
}

#[test]
fn a_car_of_the_game_is_a_base_and_complete() {
    let m = mini();
    let all = bases(&m.game, &m.ws).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!((all[0].name.as_str(), all[0].guid), (CAR, CAR_GUID));
    assert_eq!(
        all[0].stream.as_deref(),
        Some(format!("{VEHICLES}/{CAR}").as_str())
    );
    let found = check(&m.game, &m.ws, CAR).unwrap();
    assert!(found.ok, "{found:#?}");
    let lists = traffic_lists(&m.game, &m.ws, &["gf2/town".into()]).unwrap();
    assert_eq!(lists.len(), 1);
    assert_eq!(lists[0].districts, [DISTRICT]);
    assert_eq!(
        (lists[0].cars.as_slice(), lists[0].free),
        (&[CAR.to_owned()][..], 19)
    );
}

#[test]
fn a_new_car_has_all_its_files_and_goes_with_one_undo() {
    let mut m = mini();
    let made = m
        .create(
            &model(),
            &CarSpec {
                mass: Some(1200.0),
                places: vec![Place {
                    stream: testing::YARD.into(),
                    group: None,
                    position: [3.0, 0.0, 4.0],
                    heading: 90.0,
                }],
                traffic: vec!["gf2/town".into()],
                traffic_cells: Some(2),
                ..spec()
            },
        )
        .unwrap();
    assert_eq!(made.stream, format!("{VEHICLES}/bus"));
    assert!((made.wheel_radius - 0.45).abs() < 1e-5);
    assert_eq!(made.wheels, NEW_WHEELS);
    assert_eq!(
        made.parts
            .iter()
            .map(|p| (p.part.as_str(), p.from))
            .collect::<Vec<_>>(),
        [
            ("body", "file"),
            ("door_fl", "file"),
            ("hood", "none"),
            ("wheel_fl", "file"),
            ("wheel_fr", "file"),
            ("wheel_kl", "file"),
            ("wheel_kr", "file"),
        ]
    );
    assert!(
        made.warnings.iter().any(|w| w.contains("`spare`")),
        "{:?}",
        made.warnings
    );

    // The template: its own files, the places of the new wheels.
    let (group, at) = m.template("bus");
    let o = &group.objects[at];
    assert_eq!(o.guid.to_string(), made.template);
    assert_eq!(float(&group, o, class::WHEELS, 0), Some(made.wheel_radius));
    assert_eq!(float(&group, o, class::CHASSIS, 0), Some(1200.0));
    assert_eq!(
        vec3(&group, o, class::WHEELED, 1).map(|p| p.map(|v| (v * 1000.0).round() / 1000.0)),
        Some([0.0, 0.45, 0.125])
    );
    for (i, w) in NEW_WHEELS.iter().enumerate() {
        let top = vec3(&group, o, class::HARDPOINTS, i as u16).unwrap();
        let low = vec3(&group, o, class::HARDPOINTS, i as u16 + 4).unwrap();
        assert!((top[0] - w[0]).abs() + (top[2] - w[2]).abs() < 1e-5);
        assert!((top[1] - 0.6).abs() < 1e-4 && (low[1] - 0.3).abs() < 1e-4);
    }

    // The rig, the collision, the database and its meshes.
    let globals = m.contents(GLOBALS);
    let id = |class, index| {
        guid_of(&group, o, class, index)
            .unwrap()
            .resource_id()
            .unwrap()
    };
    let rig = globals
        .by_id(TYPE_RCB, id(class::ANIMATED, 2))
        .unwrap()
        .unwrap();
    let skeleton = Rig::parse(&rig).unwrap().skeletons.remove(0);
    let places = skeleton.bind_globals();
    assert_eq!(rcb::translation(&places[2]), NEW_WHEELS[0]);
    assert_eq!(rcb::translation(&places[5]), NEW_WHEELS[3]);
    assert_eq!(
        rcb::locators(&rig, 0).unwrap()[0].position,
        [0.45, 0.2, 0.1]
    );
    let hkx = o.links[0].resource_id().unwrap();
    let hkx = globals.by_id(TYPE_HKX, hkx).unwrap().unwrap();
    let body = physics::body_bounds(&hkx).unwrap().unwrap();
    assert!(body.0[1] > 0.4 && body.1[1] < 2.1, "{body:?}");
    let contents = m.contents(&made.stream);
    let ids = contents.ids(create::TYPE_PARTSDB).next().unwrap();
    let db = PartsDb::parse(&contents.data(create::TYPE_PARTSDB, ids).unwrap().unwrap()).unwrap();
    assert_eq!((db.name.as_str(), db.sets[0].name.as_str()), ("bus", "bus"));
    for part in &db.parts {
        for id in part.mesh_ids() {
            assert!(
                contents.by_id(TYPE_MESH, id).unwrap().is_some(),
                "{}",
                part.name
            );
        }
    }

    // It stands in the yard and drives in the district.
    let placed = &made.placed[0];
    assert_eq!(placed.stream, testing::YARD);
    assert_eq!(made.traffic[0].cells, [1, 2]);
    let (list, _) = m.template("bus");
    let list = list.objects.iter().find(|o| o.guid == CAR_LIST).unwrap();
    assert_eq!(
        guid_of(&group, list, class::LIST, 2).map(|g| g.to_string()),
        Some(made.template.clone())
    );

    let found = check(&m.game, &m.ws, "bus").unwrap();
    assert!(found.ok, "{found:#?}");
    let report = crate::validate::validate(
        &m.game,
        &m.index,
        &m.ws,
        &crate::validate::Params::default(),
    )
    .unwrap();
    assert!(report.errors.is_empty(), "{:#?}", report.errors);

    // The name is taken now; one undo takes everything back.
    assert!(m.create(&model(), &spec()).is_err());
    assert_eq!(
        m.ws.undo_label(),
        Some(format!("Create car bus after {CAR}").as_str())
    );
    m.ws.undo().unwrap();
    assert!(m.ws.is_empty() && m.ws.new_streams().next().is_none());
}

#[test]
fn an_applied_car_loads_as_the_game_reads_it() {
    let mut m = mini();
    let made = m.create(&model(), &spec()).unwrap();
    assert!(made.warnings.iter().any(|w| w.contains("nobody drives")));
    m.ws.apply(&m.game, Default::default()).unwrap();
    let game = GameInstance::open(m.game.root()).unwrap();
    let stream = game
        .find_stream(&made.stream)
        .expect("the stream is a file");
    let file = game.open_stream(stream).unwrap();
    // What is used comes before what uses it.
    let order: Vec<u32> = file
        .layout()
        .resources
        .iter()
        .map(|r| r.header.type_id)
        .collect();
    let last = |t| order.iter().rposition(|&x| x == t).unwrap();
    let first = |t| order.iter().position(|&x| x == t).unwrap();
    assert!(last(crate::create::TYPE_MATERIAL) < first(TYPE_MESH));
    assert!(last(TYPE_MESH) < first(create::TYPE_PARTSDB));
    assert!(last(create::TYPE_PARTSDB) < first(TYPE_METAMODEL));

    // Whoever looks at the game of an installed mod has no workspace of it.
    let none = tempfile::tempdir().unwrap();
    let ws = Workspace::for_game(&game, Some(none.path())).unwrap();
    let found = check(&game, &ws, "bus").unwrap();
    assert!(found.ok, "{found:?}");
}

#[test]
fn a_file_without_wheels_keeps_those_of_the_base() {
    let mut m = mini();
    let mut scene = model();
    scene.parts.retain(|p| !p.object.starts_with("wheel"));
    let made = m.create(&scene, &spec()).unwrap();
    assert_eq!(made.wheels, WHEELS);
    assert_eq!(made.wheel_radius, cars::RADIUS);
    assert!(
        made.parts
            .iter()
            .filter(|p| p.part.starts_with("wheel"))
            .all(|p| p.from == "base")
    );
    assert!(check(&m.game, &m.ws, "bus").unwrap().ok);
}

#[test]
fn what_cannot_be_a_car_is_refused_and_nothing_stays() {
    let mut m = mini();
    let mut one_wheel_less = model();
    one_wheel_less.parts.pop();
    let cases: [(Scene, CarSpec, &str); 6] = [
        (one_wheel_less, spec(), "wheel_kr"),
        (Scene::default(), spec(), "no body"),
        (
            model(),
            CarSpec {
                id: "My Car".into(),
                ..spec()
            },
            "not a name",
        ),
        (
            model(),
            CarSpec {
                base: "tank".into(),
                ..spec()
            },
            "no car `tank`",
        ),
        (
            model(),
            CarSpec {
                keep: vec!["wings".into()],
                ..spec()
            },
            "no part `wings`",
        ),
        (
            model(),
            CarSpec {
                traffic: vec!["gf2/level".into()],
                ..spec()
            },
            "no district",
        ),
    ];
    for (scene, spec, text) in cases {
        let error = m.create(&scene, &spec).unwrap_err().to_string();
        assert!(error.contains(text), "{text}: {error}");
        assert!(m.ws.is_empty() && m.ws.new_streams().next().is_none());
    }
}

#[test]
fn a_model_turned_round_is_told() {
    let mut m = mini();
    let mut scene = model();
    for part in &mut scene.parts {
        for p in &mut part.geometry.positions {
            (p[0], p[2]) = (-p[0], -p[2]);
        }
    }
    let made = m.create(&scene, &spec()).unwrap();
    assert!(made.warnings.iter().any(|w| w.contains("faces +Z")));
    assert!(made.warnings.iter().any(|w| w.contains("left is +X")));
}

#[test]
fn density_preview_caps_and_undo_preserve_other_attributes() {
    use super::density::{Caps, Limits, Period, Population, districts};
    let mut m = mini();
    let game = &m.game;
    let ws = &mut m.ws;
    let stream = game.find_stream(DISTRICT).unwrap();
    let at = Location {
        stream,
        resource: 0,
    };
    let mut group = edit::current_group(game, ws, at).unwrap();
    group
        .set_class_attr(
            0,
            class::REGION,
            0,
            Some(Value::String("Working name".into())),
        )
        .unwrap();
    let data = group.encode();
    ws.set_resource(game, stream, 0, data.clone(), "title")
        .unwrap();
    let before = ws.head();
    let caps = Caps {
        cars: Some(12),
        pedestrians: Some(6),
    };
    let preview = districts(game, ws, "gf2/town/local", None, &Period::ALL, caps, false).unwrap();
    assert_eq!(preview.seq, None);
    assert_eq!(ws.head(), before);
    assert_eq!(preview.districts.len(), 3);
    let day = &preview.districts[0];
    assert_eq!(day.title, "Working name");
    assert_eq!(day.before.cars.max, 7);
    assert_eq!(day.before.pedestrians.min, 10);
    assert_eq!(day.after.pedestrians, Limits { min: 6, max: 6 });
    assert_eq!(preview.districts[2].after, preview.districts[2].before);
    assert_eq!(preview.districts[2].after.cars.max, -1);
    let selected = Some(day.guid);
    let period = &[Period::Day];
    assert!(districts(game, ws, "gf2/town/loc", None, period, caps, true).is_err());
    assert!(districts(game, ws, DISTRICT, Some(Guid([0; 16])), period, caps, true).is_err());
    for (cars, pedestrians) in [(14, 1), (0, 1), (1, 31), (1, -1)] {
        let invalid = Caps {
            cars: Some(cars),
            pedestrians: Some(pedestrians),
        };
        assert!(districts(game, ws, DISTRICT, selected, period, invalid, true).is_err());
    }
    assert_eq!(ws.head(), before);
    let report = districts(game, ws, DISTRICT, selected, period, caps, true).unwrap();
    assert!(report.seq.is_some());
    assert_eq!(ws.head(), before + 1);
    let updated = edit::current_group(game, ws, at).unwrap();
    assert_eq!(
        Population::read(&updated, 0, Period::Day).unwrap(),
        day.after
    );
    assert_eq!(
        Population::read(&updated, 0, Period::Night).unwrap(),
        preview.districts[1].before
    );
    for attr in [0, 8, 12, 21, 34] {
        assert_eq!(
            updated.attr(&updated.objects[0], class::REGION, attr),
            group.attr(&group.objects[0], class::REGION, attr)
        );
    }
    assert!(
        districts(game, ws, DISTRICT, selected, period, caps, true)
            .unwrap()
            .seq
            .is_none()
    );
    ws.undo().unwrap();
    assert_eq!(ws.current_data(game, stream, 0).unwrap(), data);
}

#[test]
fn density_rechecks_inheritance_and_cancellation_before_recording() {
    use super::density::{Caps, Period, districts, record_preview};
    let mut m = mini();
    let ws = &mut m.ws;
    let game = &m.game;
    let caps = Caps {
        cars: Some(12),
        pedestrians: None,
    };
    let mut preview = districts(game, ws, DISTRICT, None, &Period::ALL, caps, false).unwrap();
    let guid = preview.districts[0].guid;
    let before = ws.head();
    let record = |ws: &mut Workspace, rows: &[_]| {
        record_preview(game, ws, DISTRICT, guid, &Period::ALL, caps, rows)
    };
    let task = crate::work::Work::new();
    task.cancel();
    assert!(task.run(|| record(ws, &preview.districts)).is_err());
    preview.districts[2].before.cars.max = 0;
    assert!(record(ws, &preview.districts).is_err());
    assert_eq!(ws.head(), before);
}
