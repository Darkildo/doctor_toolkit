use super::*;

fn plan() -> DistrictPlan {
    serde_json::from_value(serde_json::json!({
        "level": "gf2/queens",
        "id": "dock",
        "land": [
            { "min": [-60, -40], "max": [60, 40], "height": 6.2 },
            { "min": [60, -40], "max": [100, 40], "height": 6.2, "surface": "grass" },
        ],
        "roads": [{ "points": [[-50, 0], [50, 0]] }],
    }))
    .unwrap()
}

#[test]
fn a_plan_is_checked_before_the_game_is_read() {
    let refused = |change: &dyn Fn(&mut DistrictPlan), says: &str| {
        let mut p = plan();
        change(&mut p);
        let error = p.build_land().unwrap_err().to_string();
        assert!(error.contains(says), "{error}");
    };
    refused(&|p| p.id = "My dock".into(), "needs an id");
    refused(&|p| p.land.clear(), "needs land");
    refused(&|p| p.land[0].max = p.land[0].min, "beyond");
    refused(&|p| p.land[0].bottom = Some(9.0), "ends above");
    refused(&|p| p.land[0].max[0] = 5000.0, "several districts");
    refused(&|p| p.roads[0].points.truncate(1), "needs two points");
    refused(&|p| p.roads[0].points[1] = [300.0, 0.0], "leaves the land");
    refused(&|p| p.lod = Some("far".into()), "not far");
    refused(
        &|p| {
            p.model = Some(LandModel {
                file: "land.glb".into(),
                position: [0.0; 3],
                surface: Surface::Grass,
            });
        },
        "not as both",
    );
    let unknown = serde_json::from_str::<DistrictPlan>(r#"{"level":"a","id":"b","roadz":[]}"#);
    assert!(unknown.unwrap_err().to_string().contains("roadz"));
}

#[test]
fn the_land_has_a_sheet_for_each_surface() {
    let land = plan().build_land().unwrap();
    let list: Vec<_> = land.sheets.iter().map(|(s, _)| *s).collect();
    assert_eq!(list, [Surface::Paving, Surface::Grass, Surface::Road]);
    let (min, max) = land.bounds();
    assert_eq!((min, max[0], max[2]), ([-60.0, -2.0, -40.0], 100.0, 40.0));
    assert!((max[1] - 6.23).abs() < 1e-3, "the road lies on the paving");
    let scene = land
        .scene("dock", [20.0, 6.2, 0.0], |s| s.slug().into())
        .unwrap();
    assert_eq!(scene.parts.len(), 3);
    assert_eq!(scene.materials[2].name, "road");
    assert_eq!(scene.parts[0].geometry.positions[0], [-80.0, 0.0, -40.0]);
}

/// A district needs the ground of a city of the game: the miniature game has
/// none, so what it says there is all that is tested without the game;
/// `tests/corpus/district.rs` makes one on the game.
#[test]
fn another_game_has_no_ground_for_it() {
    let dir = tempfile::tempdir().unwrap();
    crate::testing::write_game(dir.path()).unwrap();
    let game = Arc::new(GameInstance::open(dir.path()).unwrap());
    let (index, _) = game.build_index(|_| {});
    let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();
    let mut p = plan();
    let error = create(&game, &index, &mut ws, &p, &|_| false).unwrap_err();
    assert!(error.to_string().contains("gf2/queens/local"), "{error}");
    p.level = "gf2/town".into();
    let error = create(&game, &index, &mut ws, &p, &|_| false).unwrap_err();
    assert!(error.to_string().contains("not a city"), "{error}");
    assert!(ws.is_empty());
}

#[test]
fn separate_road_permissions_survive_recipe_round_trip() {
    let mut p = plan();
    let original = serde_json::to_value(&p).unwrap();
    assert!(original["roads"][0].get("no_spawn").is_none());
    let land = p.build_land().unwrap();
    for no_traffic in [false, true] {
        for no_spawn in [false, true] {
            let r = &mut p.roads[0];
            r.no_traffic = no_traffic;
            r.no_spawn = no_spawn;
            let stored: Street = serde_json::from_slice(&serde_json::to_vec(r).unwrap()).unwrap();
            let road = driven(&stored, &land).unwrap();
            assert_eq!(road.no_traffic, no_traffic);
            assert_eq!(road.no_spawn, no_spawn);
            assert!(!road.no_chase);
        }
    }
}
