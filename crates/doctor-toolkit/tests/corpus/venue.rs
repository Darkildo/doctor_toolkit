//! New venues on the game: which venues can be a pattern, what every venue
//! of the game has, and a new one of each city that `check` finds whole.

use std::sync::Arc;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::level::new_venue::{self, VenuePlan};
use doctor_toolkit::npc::Status;
use doctor_toolkit::workspace::Workspace;

#[test]
fn venues_of_the_game_and_new_ones_after_them() {
    let Some(dir) = super::game_dir() else { return };
    let game = Arc::new(GameInstance::open(&dir).unwrap());
    let (index, _) = game.build_index(|_| {});
    let temp = tempfile::tempdir().unwrap();
    let mut ws = Workspace::for_game(&game, Some(&temp.path().join("ws"))).unwrap();
    let mut count = 0;
    let mut whole = 0;
    let mut made = Vec::new();
    for (level, first) in [("gf2/queens", 110), ("gf2/miami", 1), ("gf2/cuba", 127)] {
        let list = new_venue::patterns(&game, &index, &ws, level).unwrap();
        count += list.len();
        whole += list.iter().filter(|p| p.problems.is_empty()).count();
        for p in &list {
            // each has its host and its place in Don's View
            assert!(p.host.is_some() && p.marker.is_some(), "{p:?}");
            let clean = p.problems.is_empty();
            eprintln!("{} {:?} {clean} {:?}", p.id, p.name, p.problems);
        }
        let pattern = list.iter().find(|p| p.id == first).unwrap();
        assert_eq!(pattern.problems, Vec::<String>::new());
        let entrance: [f32; 3] =
            std::array::from_fn(|k| pattern.entrance[k] + [150.0, 0.0, 150.0][k]);
        let plan: VenuePlan = serde_json::from_value(serde_json::json!({
            "level": level,
            "like": first,
            "entrance": entrance,
            "name": { "text": "Doctor", "translations": { "ru": "Доктор" } },
        }))
        .unwrap();
        let new = new_venue::create(&game, &index, &mut ws, None, &plan, &|_| false).unwrap();
        assert!(new.marker, "{new:?}");
        made.push(new.id);
    }
    assert_eq!((count, whole > 10), (42, true));
    assert_eq!(ws.operations().len(), made.len());
    for id in made {
        let found = new_venue::check(&game, &index, &ws, id, false).unwrap();
        let bad = found.items.iter().find(|i| i.status == Status::Problem);
        assert!(bad.is_none(), "{id}: {bad:?}");
    }
}
