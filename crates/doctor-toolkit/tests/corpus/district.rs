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
    let place = found.items.iter().find(|i| i.what == "place").unwrap();
    if cfg!(feature = "walk") {
        assert_eq!(place.status, Status::Problem, "{place:?}");
    }
}
