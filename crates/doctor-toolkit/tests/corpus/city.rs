use doctor_toolkit::{
    game::GameInstance,
    level::{city::Project, new_district},
    workspace::Workspace,
};

#[test]
fn city_project_is_one_undo_step() {
    let Some(dir) = super::game_dir() else { return };
    let game = std::sync::Arc::new(GameInstance::open(&dir).unwrap());
    let (index, _) = game.build_index(|_| {});
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("city");
    let mut ws = Workspace::for_game(&game, Some(&root)).unwrap();
    let project: Project =
        serde_json::from_str(include_str!("../../../../examples/cities/queens-300.json")).unwrap();
    let preview = project.check(&game, &ws).unwrap();
    eprintln!(
        "{} buildings, {} triangles",
        preview.buildings, preview.triangles
    );
    assert!(preview.conflicts.is_empty(), "{preview:?}");
    assert!(ws.changes().next().is_none());
    let made = project.create(&game, &index, &mut ws).unwrap();
    eprintln!(
        "{} edits, {} bytes",
        made.total.count, made.total.uncompressed_bytes
    );
    assert_eq!(made.districts.len(), 4);
    assert_eq!(ws.head(), 1);
    assert_eq!(ws.new_streams().count(), 4);
    assert_eq!(ws.changes().count(), made.total.count);
    assert_eq!(
        ws.changes().map(|c| c.new_size()).sum::<u64>(),
        made.total.uncompressed_bytes
    );
    let mut ws = Workspace::for_game(&game, Some(&root)).unwrap();
    for d in &made.districts {
        for (key, n) in [(&d.roads, 2), (&d.pavements, 4)] {
            let bytes = ws.data(key.as_ref().unwrap()).unwrap().unwrap();
            let graph = doctor_toolkit::resource::graph::Graph::parse(&bytes).unwrap();
            let links: Vec<_> = graph
                .nodes
                .iter()
                .flat_map(|node| &node.neighbour_links)
                .collect();
            assert_eq!(graph.neighbours.len(), 2);
            assert_eq!(links.len(), n);
            assert!(links.iter().all(|l| (0.4..=2.).contains(&l.length)));
        }
        let checked = new_district::check(&game, &index, &ws, &d.stream, false).unwrap();
        assert!(checked.ok, "{checked:?}");
        assert!(
            !d.notes.iter().any(|n| n.contains("unreachable")),
            "{:?}",
            d.notes
        );
    }
    assert_eq!(project.check(&game, &ws).unwrap().conflicts.len(), 4);
    assert!(project.create(&game, &index, &mut ws).is_err());
    ws.undo().unwrap();
    assert!(ws.changes().next().is_none());
    assert!(ws.new_streams().next().is_none());
    // A bad destination on the second graph is discovered during application.
    // The first district must roll back, keeping the previous redo history.
    let mut broken = project.clone();
    broken.blocks.truncate(2);
    for b in &mut broken.blocks {
        b.density = 0;
        b.pins.clear();
    }
    broken.blocks[1].connect = serde_json::from_value(serde_json::json!([{
        "point":[-603.,6.2,187.],
        "graph":"gf2/queens/local/genna/low/zone2:graph:58c92a55.1a8db69f.44574f44.31303936",
        "node":9999
    }]))
    .unwrap();
    assert!(broken.check(&game, &ws).unwrap().conflicts.is_empty());
    assert!(broken.create(&game, &index, &mut ws).is_err());
    assert!(ws.new_streams().next().is_none());
    assert!(ws.changes().next().is_none());
    let mut ws = Workspace::for_game(&game, Some(&root)).unwrap();
    ws.redo().unwrap();
    assert_eq!(ws.new_streams().count(), 4);
}

#[test]
#[cfg(feature = "walk")]
fn queens_approach_reaches_the_market() {
    use doctor_toolkit::{level::walk::Scene, resource::graph::Graph};
    use std::sync::Arc;
    let Some(dir) = super::game_dir() else { return };
    let game = Arc::new(GameInstance::open(&dir).unwrap());
    let (index, _) = game.build_index(|_| {});
    let temp = tempfile::tempdir().unwrap();
    let mut ws = Workspace::for_game(&game, Some(&temp.path().join("city"))).unwrap();
    let mut project = Project::template(true).unwrap();
    let preview = project.check(&game, &ws).unwrap();
    assert!(preview.conflicts.is_empty(), "{preview:?}");
    assert_eq!(preview.crossings.len(), 5);
    project.blocks.retain(|b| b.id == "genna_market");
    let made = project.create(&game, &index, &mut ws).unwrap();
    assert_eq!(made.districts.len(), 2);
    for d in &made.districts {
        assert!(
            !d.notes.iter().any(|n| n.contains("unreachable")),
            "{:?}",
            d.notes
        );
    }
    let island = &made.districts[1];
    let bytes = ws.data(island.roads.as_ref().unwrap()).unwrap().unwrap();
    let graph = Graph::parse(&bytes).unwrap();
    assert_eq!(graph.neighbours.len(), 2);
    let staged = Arc::new(ws.stage(&game).unwrap());
    let idx = staged.staged_index(&index);
    let streams: Vec<_> = made
        .districts
        .iter()
        .map(|d| staged.find_stream(&d.stream).unwrap())
        .collect();
    let scene =
        Scene::around(&staged, &idx, Some(&ws), &streams, [-490., 6.2, 132.], 140.).unwrap();
    for x in [-495.5, -493.1, -492., -490.9, -489.1, -488., -486.9, -484.5] {
        for i in 0..=448 {
            let z = 75. + i as f32 * 0.25;
            let (drop, _) = scene
                .world
                .below([x, 8., z], 3.)
                .unwrap_or_else(|| panic!("no ground at {x},{z}"));
            assert!(
                (1.68..1.9).contains(&drop),
                "ground at {x},{z} drops {drop} m"
            );
            assert!(scene.world.cast([x, 6.35, z], [0., 1., 0.], 2.2).is_none());
        }
    }
    for (x, a, b) in [(-495.5, 75., 187.), (-484.5, 187., 75.)] {
        let walk = scene.walk(&Default::default(), [x, 6.3, a], [x, 6.3, b]);
        assert_eq!(walk.outcome, "reached", "{:?}", walk.end);
    }
    ws.undo().unwrap();
    assert!(ws.new_streams().next().is_none());
}

#[path = "city/brooklyn.rs"]
mod brooklyn;

#[path = "city/routes.rs"]
mod routes;
