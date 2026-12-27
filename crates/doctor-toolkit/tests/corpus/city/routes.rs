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
