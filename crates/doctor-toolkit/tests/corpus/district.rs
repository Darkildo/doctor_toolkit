//! New districts on the game: one in each city, found whole by the check.

use std::sync::Arc;

use doctor_toolkit::create::{self, Target};
use doctor_toolkit::game::GameInstance;
use doctor_toolkit::level::new_district::{self, DistrictPlan};
use doctor_toolkit::level::new_venue;
use doctor_toolkit::npc::Status;
use doctor_toolkit::resource::graph::{Graph, graph_flags};
use doctor_toolkit::resource::material_table::BUILT_IN;
use doctor_toolkit::workspace::Workspace;

fn check_minimap(game: &GameInstance, ws: &Workspace, level: &str, names: &[&str]) {
    use doctor_toolkit::{
        level::{TYPE_MESH, TYPE_MESH_VOLATILE},
        resource::{mesh::Model, mesh_image::MeshImage},
    };
    let stream = format!("{level}/local");
    let s = game.find_stream(&stream).unwrap();
    let file = game.open_stream(s).unwrap();
    let read = |ty| {
        let key = &ws
            .changes()
            .find(|c| c.key.stream == stream && c.key.type_id == ty)
            .expect("a minimap edit")
            .key;
        let before = file
            .resource_data(key.find_in(file.layout()).unwrap())
            .unwrap();
        let after = ws.data(key).unwrap().unwrap();
        (before, after)
    };
    let (a, b) = read(TYPE_MESH);
    let (av, bv) = read(TYPE_MESH_VOLATILE);
    let orig = MeshImage::parse(&a, &av).unwrap();
    let next = MeshImage::parse(&b, &bv).unwrap();
    assert!(next.records.starts_with(&orig.records));
    assert!(next.vertex_buffers.starts_with(&orig.vertex_buffers));
    assert!(next.index_buffers.starts_with(&orig.index_buffers));
    let model = Model::parse(&b, &bv).unwrap();
    for name in names {
        assert!(
            model
                .records
                .iter()
                .any(|r| r.name.starts_with(&format!("district_{name}_")))
        );
    }
    for r in &model.records[orig.records.len()..] {
        assert!(
            names
                .iter()
                .any(|name| r.name.starts_with(&format!("district_{name}_")))
        );
        let vertices = model.vertices(r).unwrap();
        assert!(!model.triangles(r).unwrap().is_empty());
        assert_eq!(r.material_hash, model.records[0].material_hash);
        let uv = vertices.uv0.unwrap();
        assert_eq!(uv.len(), vertices.positions.len());
        assert!(uv.iter().all(|v| *v == uv[0]));
        for point in vertices.positions {
            for (axis, x) in point.iter().enumerate() {
                assert!((model.aabb_min[axis]..=model.aabb_max[axis]).contains(x));
            }
        }
    }
}

#[test]
fn a_new_district_in_every_city() {
    let Some(dir) = super::game_dir() else { return };
    let game = Arc::new(GameInstance::open(&dir).unwrap());
    let (index, _) = game.build_index(|_| {});
    let temp = tempfile::tempdir().unwrap();
    let mut ws = Workspace::for_game(&game, Some(&temp.path().join("ws"))).unwrap();
    for (n, level) in ["gf2/queens", "gf2/miami", "gf2/cuba"]
        .into_iter()
        .enumerate()
    {
        let plan: DistrictPlan = serde_json::from_value(serde_json::json!({
            "level": level,
            "id": "corpus",
            "land": [
                { "min": [2000, 0], "max": [2120, 100], "height": 8 },
                { "min": [2120, 0], "max": [2160, 100], "height": 8, "surface": "grass" },
            ],
            "roads": [
                { "points": [[2010, 50], [2110, 50]] },
                { "points": [[2060, 50], [2060, 90]], "lanes": 2 },
            ],
        }))
        .unwrap();
        let made = new_district::create(&game, &index, &mut ws, &plan, &|_| false).unwrap();
        assert_eq!(ws.operations().len(), n + 1, "one operation");
        let found = new_district::check(&game, &index, &ws, &made.stream, false).unwrap();
        let bad: Vec<_> = found
            .items
            .iter()
            .filter(|i| i.status == Status::Problem)
            .collect();
        assert!(bad.is_empty(), "{level}: {bad:?}");
        for (key, kind) in [
            (&made.roads, graph_flags::VEHICULAR),
            (
                &made.pavements,
                graph_flags::GROUND_PATHING | graph_flags::PED,
            ),
            (&made.ground, graph_flags::GROUND_PATHING),
        ] {
            let data = ws.data(key.as_ref().unwrap()).unwrap().unwrap();
            assert_eq!(Graph::parse(&data).unwrap().flags, kind);
        }
        // Whatever its models, meshes and materials name is in the stream or
        // in one loaded before it.
        let staged = ws.stage(&game).unwrap();
        let at = staged.find_stream(&made.stream).unwrap();
        let mut missing = create::check_references(&staged, at).unwrap();
        missing.retain(|m| {
            !BUILT_IN
                .iter()
                .any(|(_, h)| m.target == Target::Texture(*h))
        });
        assert!(missing.is_empty(), "{level}: {missing:?}");
        check_minimap(&game, &ws, level, &["corpus"]);
        // The big map of the city shows it too, in materials of its own.
        let map = ws
            .changes()
            .map(|c| c.key.stream.clone())
            .find(|s| s.starts_with(level) && s.contains("/dons_view/"))
            .unwrap();
        let at = staged.find_stream(&map).unwrap();
        let missing = create::check_references(&staged, at).unwrap();
        let ours = missing.iter().find(|m| format!("{m:?}").contains("corpus"));
        assert!(ours.is_none(), "{level}: {ours:?}");
        let mut second = plan;
        second.id = "second".into();
        for piece in &mut second.land {
            piece.min[0] += 200.;
            piece.max[0] += 200.;
        }
        second.roads.clear();
        new_district::create(&game, &index, &mut ws, &second, &|_| false).unwrap();
        check_minimap(&game, &ws, level, &["corpus", "second"]);
        ws.undo().unwrap();
        check_minimap(&game, &ws, level, &["corpus"]);
    }
    // A venue on the new land stands on it, not on the bed of the sea.
    let plan = serde_json::from_value(serde_json::json!({
        "level": "gf2/miami",
        "like": 135,
        "entrance": [2030, 8, 30],
        "name": { "text": "Doctor" },
    }))
    .unwrap();
    let made = new_venue::create(&game, &index, &mut ws, None, &plan, &|_| false).unwrap();
    let found = new_venue::check(&game, &index, &ws, made.id, true).unwrap();
    let ground = found.items.iter().find(|i| i.what == "ground").unwrap();
    if cfg!(feature = "walk") {
        assert_eq!(ground.status, Status::Ok, "{ground:?}");
    }
    // Land where the city has its own is found out: a place of venue 110.
    let plan: DistrictPlan = serde_json::from_value(serde_json::json!({
        "level": "gf2/queens",
        "id": "over",
        "land": [{ "min": [-330, -200], "max": [-270, -170], "height": 6 }],
    }))
    .unwrap();
    let made = new_district::create(&game, &index, &mut ws, &plan, &|_| false).unwrap();
    let found = new_district::check(&game, &index, &ws, &made.stream, true).unwrap();
    check_minimap(&game, &ws, "gf2/queens", &["corpus", "over"]);
    ws.undo().unwrap();
    check_minimap(&game, &ws, "gf2/queens", &["corpus"]);
    let place = found.items.iter().find(|i| i.what == "place").unwrap();
    if cfg!(feature = "walk") {
        assert_eq!(place.status, Status::Problem, "{place:?}");
    }
    for _ in 0..4 {
        ws.undo().unwrap();
    }
    assert!(ws.changes().next().is_none());
}

#[test]
fn block_with_buildings_and_turning_doors_is_one_undo_step() {
    use doctor_toolkit::level::{
        TYPE_SIMGROUP,
        block::{self, BlockSpec, Facing},
        block_apply,
        building_access::{Entrance, Leaf},
        building_library::Layout,
    };
    use doctor_toolkit::resource::graph::TYPE_GRAPH;
    use doctor_toolkit::resource::simgroup::SimGroup;

    let Some(dir) = super::game_dir() else { return };
    let game = Arc::new(GameInstance::open(&dir).unwrap());
    let (index, _) = game.build_index(|_| {});
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("ws");
    let mut ws = Workspace::for_game(&game, Some(&path)).unwrap();
    let mut spec = BlockSpec {
        density: 100,
        ..Default::default()
    };
    let mut lot = block::generate(&spec)
        .unwrap()
        .lots
        .into_iter()
        .find(|l| matches!(l.facing, Facing::East | Facing::West))
        .unwrap();
    lot.building.access = Entrance {
        leaf: Leaf::Closed,
        trigger: true,
        navigation: true,
    };
    lot.building.furnishing = Layout::Guard.fit(&lot.building);
    spec.pins.push(lot.clone());
    let plan = block::generate(&spec).unwrap();
    let made = block_apply::create(&game, &index, &mut ws, &plan).unwrap();
    assert_eq!(ws.head(), 1);
    let checked = new_district::check(&game, &index, &ws, &made.stream, false).unwrap();
    assert!(checked.ok, "{checked:?}");
    let resources = ws.new_stream_resources(&made.stream);
    let group = resources
        .iter()
        .find(|c| c.key.type_id == TYPE_SIMGROUP)
        .unwrap();
    let data = ws.data(&group.key).unwrap().unwrap();
    let g = SimGroup::parse(&data).unwrap();
    assert_eq!(g.objects.len(), plan.lots.len() + 4);
    let [x, y, z] = lot.entrance();
    let [dx, dz] = lot.facing.direction();
    let door = g
        .objects
        .iter()
        .find(|o| o.class_name() == Some("Door"))
        .unwrap();
    let m = g.transform(door).unwrap();
    assert_eq!([m[2][0], m[2][2]], [-dx, -dz]);
    assert!((m[3][0] - x - 0.09 * dx).abs() < 0.001);
    assert!((m[3][1] - y - 0.05).abs() < 0.001);
    assert!((m[3][2] - z - 0.09 * dz).abs() < 0.001);
    let indoor = resources
        .iter()
        .find(|c| {
            c.key.type_id == TYPE_GRAPH
                && ![&made.ground, &made.pavements, &made.roads]
                    .iter()
                    .any(|k| k.as_ref() == Some(&c.key))
        })
        .unwrap();
    let graph = Graph::parse(&ws.data(&indoor.key).unwrap().unwrap()).unwrap();
    let start = graph.nodes[0].position;
    assert!((start[0] - x + 0.9 * dx).abs() < 0.001);
    assert!((start[2] - z + 0.9 * dz).abs() < 0.001);
    let staged = ws.stage(&game).unwrap();
    let at = staged.find_stream(&made.stream).unwrap();
    let mut missing = create::check_references(&staged, at).unwrap();
    missing.retain(|m| {
        !BUILT_IN
            .iter()
            .any(|(_, h)| m.target == Target::Texture(*h))
    });
    assert!(missing.is_empty(), "{missing:?}");

    let count = ws.changes().count();
    let overlap = block::generate(&BlockSpec {
        id: "second".into(),
        ..spec.clone()
    })
    .unwrap();
    assert!(block_apply::create(&game, &index, &mut ws, &overlap).is_err());
    assert_eq!(ws.head(), 1);
    assert_eq!(ws.changes().count(), count);
    ws.undo().unwrap();
    assert_eq!(ws.changes().count(), 0);
    assert!(ws.new_stream(&made.stream).is_none());
    ws.redo().unwrap();
    assert_eq!(ws.changes().count(), count);
    ws.undo().unwrap();
    // Failure after creating the new stream must preserve the redo chain.
    if cfg!(feature = "walk") {
        let occupied = block::generate(&BlockSpec {
            min: [-330., -200.],
            size: [64., 64.],
            height: 6.,
            ..Default::default()
        })
        .unwrap();
        assert!(block_apply::create(&game, &index, &mut ws, &occupied).is_err());
        assert_eq!(ws.head(), 0);
        assert_eq!(ws.changes().count(), 0);
        assert!(ws.new_stream(&made.stream).is_none());
        assert!(ws.redo_label().is_some());
    }
    let stream = "gf2/queens/local/genna/high/terrain_04";
    spec.density = 0;
    let single = block::generate(&spec).unwrap();
    let items = block_apply::apply(&game, &index, &mut ws, &single, stream).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(ws.head(), 1);
    // The old pivot is outside the moved lot, but its rear wall still
    // intersects the new house. The check must use the mesh extents.
    spec.id = "shifted".into();
    spec.pins[0].position[0] -= dx * lot.building.depth * 0.9;
    let shifted = block::generate(&spec).unwrap();
    let [min, max] = shifted.lots[0].bounds();
    assert!(lot.position[0] < min[0] || lot.position[0] > max[0]);
    let conflict = block_apply::apply(&game, &index, &mut ws, &shifted, stream).unwrap_err();
    assert!(
        conflict.to_string().contains("overlaps object"),
        "{conflict}"
    );
    assert_eq!(ws.head(), 1);
    ws.undo().unwrap();
    assert_eq!(ws.changes().count(), 0);
}

#[cfg(feature = "walk")]
#[test]
fn queens_district_joins_both_graphs_and_detects_a_broken_return() {
    use doctor_toolkit::level::{
        block::BlockSpec,
        navgraph,
        new_district::connections::{Support, scan},
        roads,
    };
    let Some(dir) = super::game_dir() else { return };
    let game = Arc::new(GameInstance::open(&dir).unwrap());
    let (index, _) = game.build_index(|_| {});
    let temp = tempfile::tempdir().unwrap();
    let mut ws = Workspace::for_game(&game, Some(&temp.path().join("ws"))).unwrap();
    let mut offshore = BlockSpec::default().district().unwrap();
    let remote = scan(&game, &index, &ws, &offshore).unwrap();
    eprintln!(
        "offshore: cars {:?}, pedestrians {:?}",
        remote.cars.first(),
        remote.people.first()
    );
    assert!(remote.cars[0].restricted);
    assert_eq!(remote.people[0].support, Support::TooFar);
    assert!(matches!(remote.cars[0].support, Support::Gap(_)));
    offshore.connect.push(remote.cars[0].connection.clone());
    let refused = new_district::create(&game, &index, &mut ws, &offshore, &|_| false).unwrap_err();
    assert!(
        refused.to_string().contains("no supporting ground"),
        "{refused}"
    );
    assert_eq!(ws.head(), 0);
    // A graph-attachment fixture alongside the Heidi junction. It deliberately
    // ignores overlap with the game land and never writes an overlay.
    let mut spec = BlockSpec {
        min: [-283., 80.],
        size: [80., 80.],
        ..Default::default()
    };
    let near = scan(&game, &index, &ws, &spec.district().unwrap()).unwrap();
    for sites in [&near.cars, &near.people] {
        eprintln!("near Heidi: {:?}", sites.first());
        let chosen = sites
            .iter()
            .find(|c| c.support == Support::Sampled)
            .expect("a supported route by the junction");
        spec.connect.push(chosen.connection.clone());
    }
    let plan = spec.district().unwrap();
    let mut duplicate = plan.clone();
    duplicate.connect.push(plan.connect[1].clone());
    assert!(new_district::create(&game, &index, &mut ws, &duplicate, &|_| false).is_err());
    assert_eq!(ws.head(), 0);
    let made = new_district::create(&game, &index, &mut ws, &plan, &|_| false).unwrap();
    assert_eq!(ws.head(), 1);
    let checked = new_district::check(&game, &index, &ws, &made.stream, false).unwrap();
    assert!(checked.ok, "{:?}", checked.items);
    let (_, mut city) = roads::open_graph(&game, &ws, &spec.connect[0].graph).unwrap();
    let local = Graph::parse(&ws.data(made.roads.as_ref().unwrap()).unwrap().unwrap()).unwrap();
    let slot = city
        .graph
        .neighbours
        .iter()
        .position(|g| *g == local.guid)
        .unwrap();
    let to = spec.connect[0].node.unwrap() as usize;
    city.graph.nodes[to]
        .neighbour_links
        .retain(|l| l.neighbour as usize != slot);
    navgraph::save_graph(&game, &mut ws, &city, None, "break a return link").unwrap();
    let broken = new_district::check(&game, &index, &ws, &made.stream, false).unwrap();
    assert!(
        !broken.ok
            && broken
                .items
                .iter()
                .any(|it| it.text.contains("missing return link")),
        "{:?}",
        broken.items
    );
    ws.undo().unwrap();
    ws.undo().unwrap();
    assert_eq!(ws.head(), 0);
}

#[test]
#[cfg(feature = "walk")]
fn queens_causeway_has_two_lanes_and_a_walkable_shore() {
    use doctor_toolkit::level::{TYPE_SIMGROUP, walk::Scene};
    let Some(dir) = super::game_dir() else { return };
    let game = Arc::new(GameInstance::open(&dir).unwrap());
    let (index, _) = game.build_index(|_| {});
    let temp = tempfile::tempdir().unwrap();
    let mut ws = Workspace::for_game(&game, Some(&temp.path().join("ws"))).unwrap();
    let plan: DistrictPlan =
        serde_json::from_str(include_str!("plans/queens-causeway.json")).unwrap();
    let made = new_district::create(&game, &index, &mut ws, &plan, &|_| false).unwrap();
    assert!(
        made.notes
            .iter()
            .any(|text| text.contains("two-way city link")
                && !text.contains("no return")
                && !text.contains("unreachable"))
    );
    assert!(made.notes.iter().any(|text| text.contains("NO_TRAFFIC")));
    let checked = new_district::check(&game, &index, &ws, &made.stream, true).unwrap();

    let staged = Arc::new(ws.stage(&game).unwrap());
    let staged_index = staged.staged_index(&index);
    let mut streams: Vec<_> = staged_index
        .entries
        .iter()
        .filter(|e| {
            e.header.type_id == TYPE_SIMGROUP
                && staged.streams()[e.stream as usize]
                    .stream_name()
                    .starts_with("gf2/queens/local/genna/")
        })
        .map(|e| e.stream as usize)
        .collect();
    streams.dedup();
    streams.push(staged.find_stream(&made.stream).unwrap());
    let scene = Scene::around(
        &staged,
        &staged_index,
        Some(&ws),
        &streams,
        [-560., 7., 45.],
        130.,
    )
    .unwrap();
    for z in [41.9, 43., 44.1, 45.9, 47., 48.1, 39.5, 50.5] {
        let mut last = None::<f32>;
        for i in 0..=408 {
            let x = -610. + i as f32 * 0.25;
            let (drop, _) = scene
                .world
                .below([x, 10., z], 5.)
                .unwrap_or_else(|| panic!("no ground at {x},{z}"));
            let ground = 10. - drop;
            assert!((6.1..=7.8).contains(&ground), "height {ground} at {x},{z}");
            if let Some(y) = last {
                assert!(
                    (ground - y).abs() <= 0.08,
                    "step from {y} to {ground} at {x},{z}"
                );
            }
            assert!(
                scene
                    .world
                    .cast([x, ground + 0.12, z], [0., 1., 0.], 2.2)
                    .is_none(),
                "overhead obstruction at {x},{ground},{z}"
            );
            last = Some(ground);
        }
    }
    for (a, b, z) in [(-610., -508., 39.5), (-508., -610., 50.5)] {
        let walk = scene.walk(&Default::default(), [a, 7., z], [b, 7., z]);
        assert_eq!(
            walk.outcome, "reached",
            "walk from {a} ended at {:?}",
            walk.end
        );
    }
    assert!(checked.ok, "{:?}", checked.items);
    ws.undo().unwrap();
    assert_eq!(ws.head(), 0);
}
