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
    check_streams(&game, &staged, &ws, &made);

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

fn check_streams(
    game: &GameInstance,
    staged: &GameInstance,
    ws: &Workspace,
    made: &doctor_toolkit::level::city::Created,
) {
    let parents = game.stream_parents().unwrap();
    let mut provided = std::collections::HashMap::new();
    for d in &made.districts {
        let stream = staged
            .open_stream(staged.find_stream(&d.stream).unwrap())
            .unwrap();
        let ancestors: Vec<_> = ws
            .load_scope(&parents, &d.stream)
            .into_iter()
            .filter(|name| name != &d.stream)
            .collect();
        for name in &ancestors {
            provided.entry(name.clone()).or_insert_with(|| {
                Provided::of_stream(
                    &staged
                        .open_stream(staged.find_stream(name).unwrap())
                        .unwrap(),
                )
                .unwrap()
            });
        }
        let mut earlier = Provided::default();
        for (i, r) in stream.layout().resources.iter().enumerate() {
            let bytes = stream.resource_data(i).unwrap();
            if matches!(r.header.type_id, TYPE_MESH | TYPE_MATERIAL) {
                for target in references(r.header.type_id, &bytes).unwrap() {
                    assert!(
                        earlier.provides(&target)
                            || ancestors.iter().any(|a| provided[a].provides(&target)),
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

/// Recover the entrance axes from the same deterministic plan, but test
/// actual collision in the staged city, with all neighbouring blocks loaded.
/// The campaign test also checks three lanes at the 14 story locations.
#[cfg(feature = "walk")]
fn check_all_doors(
    project: &Project,
    scene: &doctor_toolkit::level::walk::Scene,
    buildings: usize,
) {
    use doctor_toolkit::level::{block, building_library::Kind};
    let mut doors = 0;
    let mut problems = Vec::new();
    for spec in &project.blocks {
        for lot in block::generate(spec).unwrap().lots {
            let [x, y, z] = lot.entrance();
            let [dx, dz] = lot.facing.direction();
            let label = format!("{}:{}", spec.id, lot.id);
            let point = |d: f32| [x + dx * d, y + 0.1, z + dz * d];
            // An empty lot would be trivially passable. Require a lintel
            // over the opening and solid furniture on the ground floor.
            if scene
                .world
                .cast([x + dx, y + 2.55, z + dz], [-dx, 0., -dz], 1.4)
                .is_none()
            {
                problems.push(format!("{label}: missing lintel at {:?}", lot.entrance()));
            }
            let furnished = lot.building.furnishing.items.iter().any(|item| {
                if item.floor != 0 || item.kind == Kind::Light {
                    return false;
                }
                let [cx, _, cz] = lot.position;
                let (u, v) = (item.x + 0.1, item.z - 0.1);
                let probe = [cx - dz * u - dx * v, y + 2.55, cz + dx * u - dz * v];
                scene.world.below(probe, 2.3).is_some()
            });
            if !furnished {
                problems.push(format!(
                    "{label}: no solid furnishings near {:?}",
                    lot.position
                ));
            }
            // Small interiors only need a few strides. A walk can reach
            // its XZ target on top of furniture, so check foot height too.
            let outside = point(4.);
            let inside = point(-(lot.building.depth / 3.).min(3.));
            for (from, to) in [(outside, inside), (inside, outside)] {
                let w = scene.walk(&Default::default(), from, to);
                if w.outcome != "reached" || w.path.iter().any(|p| (p[1] - y).abs() > 0.2) {
                    problems.push(format!(
                        "{label} {from:?} → {to:?}: {} at {:?}, blocked by {:?}",
                        w.outcome, w.end, w.blocked_by
                    ));
                }
            }
            doors += 1;
        }
    }
    eprintln!("{doors} entrances, {} door walks", 2 * doors);
    assert_eq!(doors, buildings);
    assert_eq!(doors, 159);
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// Full release exercise with every building, both bridges and all streets.
/// Kept out of the default suite because this produces a complete city, then
/// probes over 50,000 points and performs hundreds of walks in both directions.
#[cfg(feature = "walk")]
#[test]
#[ignore = "full Brooklyn build and collision exercise on the stock PC game"]
fn brooklyn_every_crossing_is_passable_both_ways() {
    use doctor_toolkit::level::walk::Scene;
    let dir = super::super::game_dir().expect("set EARS_GF2_DIR to the stock PC game");
    let game = Arc::new(GameInstance::open(dir).unwrap());
    let index = game.build_index(|_| {}).0;
    let temp = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(temp.path().join("city"), &game).unwrap();
    let project = Project::brooklyn().unwrap();
    let started = std::time::Instant::now();
    let made = project.create(&game, &index, &mut ws).unwrap();
    eprintln!(
        "{} buildings, {} edits, {} bytes in {:.2?}",
        made.preview.buildings,
        made.total.count,
        made.total.uncompressed_bytes,
        started.elapsed()
    );
    assert_eq!(made.preview.street_groups, 1);
    assert_eq!(made.preview.crossings.len(), 38);
    assert_eq!(made.districts.len(), 23);
    assert_eq!(ws.new_streams().count(), 23);
    let staged = Arc::new(ws.stage(&game).unwrap());
    check_streams(&game, &staged, &ws, &made);
    check_budgets(&game, &staged, &ws, &made);
    let zones = made
        .districts
        .iter()
        .map(|d| staged.find_stream(&d.stream).unwrap())
        .collect::<Vec<_>>();
    let scene = Scene::around(
        &staged,
        &staged.staged_index(&index),
        Some(&ws),
        &zones,
        [-530., 6., 310.],
        530.,
    )
    .unwrap();
    check_all_doors(&project, &scene, made.preview.buildings);
    let mut samples = 0;
    let mut walks = 0;
    let approaches = project
        .approaches
        .iter()
        .map(|a| a.district.build_land().unwrap())
        .collect::<Vec<_>>();
    for c in made.preview.crossings {
        let [x, y, z] = c.at;
        let position = |along: f32, offset: f32| {
            let [x, z] = if c.axis == 0 {
                [x + along, z + offset]
            } else {
                [x + offset, z + along]
            };
            // A bridge can slope all the way up to the last metre.
            let surface = approaches.iter().find_map(|a| a.height(x, z)).unwrap_or(y);
            [x, surface + 0.12, z]
        };
        // Include both shoulders, both 4 m traffic lanes and the centre.
        for offset in [-5.5, -3., -2., -1., 0., 1., 2., 3., 5.5] {
            for step in -76..=76 {
                let mut pt = position(step as f32 * 0.1, offset);
                let expected = pt[1] - 0.12;
                pt[1] += 2.8;
                let (drop, _) = scene
                    .world
                    .below(pt, 3.2)
                    .unwrap_or_else(|| panic!("no support at {pt:?}"));
                let h = pt[1] - drop;
                assert!(
                    (h - expected).abs() <= 0.12,
                    "gap or step at {pt:?}, height {h}"
                );
                samples += 1;
            }
            let (a, b) = (position(-9., offset), position(9., offset));
            for (from, to) in [(a, b), (b, a)] {
                let walk = scene.walk(&Default::default(), from, to);
                assert_eq!(
                    walk.outcome, "reached",
                    "{from:?} to {to:?} stopped at {:?}",
                    walk.end
                );
                walks += 1;
            }
        }
    }
    eprintln!("{samples} height probes, {walks} walks");
    assert_eq!(ws.head(), 1);
    ws.undo().unwrap();
    assert!(ws.is_empty());
    assert_eq!(ws.new_streams().count(), 0);
    ws.redo().unwrap();
    assert_eq!(ws.len(), made.total.count);
    assert_eq!(ws.new_streams().count(), 23);
}

/// Estimate which outdoor cells can outrank either side of a crossing under
/// PC streaming rules (docs/formats/wgi.md §4). Optional mission/interior
/// cells and storage latency still require an actual drive in the game.
#[cfg(feature = "walk")]
fn check_budgets(
    game: &GameInstance,
    staged: &GameInstance,
    ws: &Workspace,
    made: &doctor_toolkit::level::city::Created,
) {
    use doctor_toolkit::{
        level::{quality, world_grid},
        resource::{
            graph::distance,
            wgi::{Cell, FLAG_ALWAYS, KIND_WORLD, lod},
        },
    };
    let mut sizes = std::collections::HashMap::new();
    for i in 0..game.tocs().len() {
        let toc = game.load_toc(i).unwrap();
        for f in &toc.files {
            sizes.insert(toc.names[f.name].hash, u64::from(f.data_size));
        }
    }
    for stream in ws.new_streams() {
        let file = staged
            .open_stream(staged.find_stream(&stream.name).unwrap())
            .unwrap();
        sizes.insert(stream.hash, file.layout().total_data_size());
    }
    let names = world_grid::stream_names(game, ws).unwrap();
    let grids = world_grid::level_grids(game, ws, &made.preview.level).unwrap();
    let mut checked = 0;
    let budgets = quality::Preview::read(game, ws, &made.preview.level).unwrap();
    for (layer, lod) in [lod::HIGH, lod::MEDIUM].into_iter().enumerate() {
        let request = quality::REQUEST[layer] as f32;
        let retention = request / 18.;
        let limit = u64::from(budgets.current.mb[layer]) << 20;
        let cells = grids
            .iter()
            .find(|g| g.grid.main_lod_mask() == Some(lod))
            .unwrap()
            .grid
            .cells
            .iter()
            .filter(|c| c.kind == KIND_WORLD)
            .collect::<Vec<_>>();
        let mut peak = 0;
        for crossing in &made.preview.crossings {
            for points in predicted_positions(crossing.at, 2 * crossing.axis) {
                let nearest = |cell: &Cell| {
                    if cell.flags & FLAG_ALWAYS != 0 {
                        return 0.;
                    }
                    points
                        .into_iter()
                        .map(|p| distance(p, cell.centre))
                        .fold(f32::INFINITY, f32::min)
                };
                for index in crossing.blocks {
                    let wanted = &made.districts[index].stream;
                    let Some(cell) = cells.iter().find(|c| &names[&c.stream_hash.0] == wanted)
                    else {
                        continue;
                    };
                    let d = nearest(cell);
                    assert!(
                        d <= request,
                        "{wanted} outside loading radius at {points:?}"
                    );
                    // Even if all other cells get the five-point retention bonus.
                    let mut count = 0;
                    let mut bytes = 0;
                    for c in &cells {
                        if nearest(c) <= d + retention {
                            count += 1;
                            bytes += sizes[&c.stream_hash.0];
                        }
                    }
                    assert!(
                        count <= budgets.stream_limit[layer] && bytes <= limit,
                        "{wanted} over budget at {points:?}: {count} cells/{bytes} bytes"
                    );
                    peak = peak.max(bytes);
                    checked += 1;
                }
            }
        }
        eprintln!("WGI {lod} peak to load both sides: {peak} bytes");
    }
    assert_eq!(checked, made.preview.crossings.len() * 2 * 3 * 7 * 2);
}

#[cfg(feature = "walk")]
fn predicted_positions(at: [f32; 3], axis: usize) -> Vec<[[f32; 3]; 3]> {
    let mut samples = Vec::new();
    for direction in [-1., 1.] {
        for speed in [0., 20., 50.] {
            for back in (0..=30).step_by(5) {
                samples.push([0., 0.75, 1.5].map(|t| {
                    let mut pos = at;
                    pos[axis] += direction * (speed * t - back as f32);
                    pos
                }));
            }
        }
    }
    samples
}
