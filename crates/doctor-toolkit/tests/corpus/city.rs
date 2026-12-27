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
