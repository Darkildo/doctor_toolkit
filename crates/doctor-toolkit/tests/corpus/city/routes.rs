//! Independent cold loads of the two northern approach streams. The
//! SimGroup closure includes optional zones that may load *after* a mesh.
use doctor_toolkit::{
    create::{Provided, TYPE_MATERIAL, TYPE_MESH, references},
    game::GameInstance,
    level::city::Project,
    resource::graph::Graph,
    workspace::Workspace,
};
use std::sync::Arc;

#[test]
fn port_and_pier_have_resident_mesh_materials_and_connected_routes() {
    let Some(dir) = super::super::game_dir() else {
        return;
    };
    let game = Arc::new(GameInstance::open(&dir).unwrap());
    let index = game.build_index(|_| {}).0;
    let temp = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(temp.path().join("port"), &game).unwrap();
    let mut project = Project::brooklyn().unwrap();
    project.blocks.retain(|b| b.id == "bk_port");
    project.approaches.retain(|a| a.block == "bk_port");
    project.parking.clear();
    let made = project.create(&game, &index, &mut ws).unwrap();
    assert_eq!(made.districts.len(), 2);
    check_building_maps(&ws, made.preview.buildings);
    let staged = Arc::new(ws.stage(&game).unwrap());
    let parents = game.stream_parents().unwrap();
    for d in &made.districts {
        let stream = staged
            .open_stream(staged.find_stream(&d.stream).unwrap())
            .unwrap();
        let ancestors: Vec<_> = ws
            .load_scope(&parents, &d.stream)
            .into_iter()
            .filter(|name| name != &d.stream)
            .map(|name| {
                Provided::of_stream(
                    &staged
                        .open_stream(staged.find_stream(&name).unwrap())
                        .unwrap(),
                )
                .unwrap()
            })
            .collect();
        let mut earlier = Provided::default();
        for (i, r) in stream.layout().resources.iter().enumerate() {
            let bytes = stream.resource_data(i).unwrap();
            if matches!(r.header.type_id, TYPE_MESH | TYPE_MATERIAL) {
                for target in references(r.header.type_id, &bytes).unwrap() {
                    assert!(
                        earlier.provides(&target) || ancestors.iter().any(|a| a.provides(&target)),
                        "{}[{i}] needs {} before loading",
                        d.stream,
                        target.text()
                    );
                }
            }
            earlier.add(&r.header, Some(&bytes));
        }
        // Check the actual serialized paths. Every local node should be
        // reachable both to and from the crossing, on both networks.
        for key in [&d.roads, &d.pavements] {
            let data = ws.data(key.as_ref().unwrap()).unwrap().unwrap();
            let g = Graph::parse(&data).unwrap();
            let gate = g
                .nodes
                .iter()
                .position(|n| !n.neighbour_links.is_empty())
                .unwrap();
            for reverse in [false, true] {
                let mut links = vec![vec![]; g.nodes.len()];
                for (i, n) in g.nodes.iter().enumerate() {
                    for link in &n.links {
                        let j = link.to as usize;
                        if reverse {
                            links[j].push(i)
                        } else {
                            links[i].push(j)
                        }
                    }
                }
                let mut reached = vec![false; g.nodes.len()];
                let mut todo = vec![gate];
                while let Some(i) = todo.pop() {
                    if !reached[i] {
                        reached[i] = true;
                        todo.extend_from_slice(&links[i]);
                    }
                }
                assert!(
                    reached.iter().all(|v| *v),
                    "{} graph {} disconnected",
                    d.stream,
                    g.guid
                );
            }
        }
    }

    #[cfg(feature = "walk")]
    {
        use doctor_toolkit::level::{TYPE_SIMGROUP, walk::Scene};
        let index = staged.staged_index(&index);
        let mut zones = index
            .entries
            .iter()
            .filter(|e| e.header.type_id == TYPE_SIMGROUP)
            .map(|e| e.stream as usize)
            .filter(|&s| {
                let n = staged.streams()[s].stream_name();
                n.starts_with("gf2/queens/local/genna/") || n.starts_with("gf2/queens/new/")
            })
            .collect::<Vec<_>>();
        zones.sort_unstable();
        zones.dedup();
        let scene =
            Scene::around(&staged, &index, Some(&ws), &zones, [-780., 6., 165.], 95.).unwrap();
        for x in [
            -785.5, -783., -782., -781., -780., -779., -778., -777., -774.5,
        ] {
            let mut last: Option<f32> = None;
            for step in 0..=600 {
                let z = 130. + step as f32 * 0.1;
                let (drop, _) = scene
                    .world
                    .below([x, 12., z], 6.)
                    .unwrap_or_else(|| panic!("no ground at {x},{z}"));
                if let Some(old) = last {
                    assert!(
                        (drop - old).abs() < 0.06,
                        "step at {x},{z}: {old} to {drop}"
                    );
                }
                last = Some(drop);
            }
            let a = [x, 6.65, 135.];
            let b = [x, 6.3, 196.];
            for (p, q) in [(a, b), (b, a)] {
                let walk = scene.walk(&Default::default(), p, q);
                assert_eq!(
                    walk.outcome, "reached",
                    "{p:?} to {q:?} stopped at {:?}",
                    walk.end
                );
            }
        }
    }
    ws.undo().unwrap();
    assert_eq!(ws.new_streams().count(), 0);
    assert_eq!(ws.len(), 0);
}

// Both representations must live in their own map streams even while the
// street itself is unloaded. The terrain is unchanged by these silhouettes.
fn check_building_maps(ws: &Workspace, count: usize) {
    use doctor_toolkit::{
        create::Target,
        resource::mesh::{Model, TYPE_MESH_VOLATILE},
    };
    let mut hud = false;
    let mut city = false;
    for c in ws.changes().filter(|c| c.key.type_id == TYPE_MESH) {
        let map = c.key.stream.starts_with("gf2/queens/global/dons_view/");
        if !map && c.key.stream != "gf2/queens/local" {
            continue;
        }
        let mesh = ws.data(&c.key).unwrap().unwrap();
        if map {
            city |= references(TYPE_MESH, &mesh)
                .unwrap()
                .contains(&Target::Material(doctor_toolkit::hash::crc32(
                    b"dv_building_default",
                )));
            continue;
        }
        let v = ws
            .changes()
            .find(|r| {
                r.key.type_id == TYPE_MESH_VOLATILE
                    && r.key.stream == c.key.stream
                    && r.key.ids[3] == !c.key.ids[3]
            })
            .unwrap();
        let data = ws.data(&v.key).unwrap().unwrap();
        let model = Model::parse(&mesh, &data).unwrap();
        if let Some(r) = model.records.iter().find(|r| r.name == "bk_port_buildings") {
            assert_eq!(model.triangles(r).unwrap().len(), count * 12);
            let vertices = model.vertices(r).unwrap();
            assert!(
                vertices
                    .positions
                    .iter()
                    .all(|[x, _, z]| (-900.0..-760.).contains(x) && (183.0..290.).contains(z))
            );
            let palette = vertices.uv0.unwrap();
            assert!(palette.iter().any(|uv| uv[0] < 0.5));
            assert!(palette.iter().any(|uv| uv[0] > 0.5));
            hud = true;
        }
    }
    assert!(
        city && hud,
        "buildings on HUD map = {hud}, in Don's View = {city}"
    );
}

#[test]
fn live_route_names_real_districts_and_returns_to_the_dock() {
    let source = include_str!("../../../../../examples/cities/brooklyn-route.json");
    let route: doctor_toolkit::live::route::checkpoints::Checkpoints =
        serde_json::from_str(source).unwrap();
    route.validate().unwrap();
    let data: serde_json::Value = serde_json::from_str(source).unwrap();
    let stops = data["stops"].as_array().unwrap();
    assert_eq!(stops[0]["position"], stops.last().unwrap()["position"]);
    let project = Project::brooklyn().unwrap();
    for stop in stops {
        if let Some(id) = stop["district"].as_str() {
            let lines = project
                .blocks
                .iter()
                .find(|b| b.id == id)
                .map(|b| b.district().unwrap())
                .or_else(|| {
                    project
                        .approaches
                        .iter()
                        .find(|a| a.district.id == id)
                        .map(|a| a.district.clone())
                })
                .expect("unknown district");
            let pos = &stop["position"];
            let [x, y, z] = [0, 1, 2].map(|i| pos[i].as_f64().unwrap() as f32);
            let surface = lines.build_land().unwrap().height(x, z).unwrap();
            assert!(
                (surface - y).abs() < 0.1,
                "position outside road surface at {stop}"
            );
        }
    }
}
