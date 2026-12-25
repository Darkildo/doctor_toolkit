use std::sync::Arc;

use super::check::{Params, check};
use super::people::{Errand, people};
use super::*;
use crate::game::GameInstance;
use crate::resource::graph::graph_flags;
use crate::workspace::Workspace;

fn guid(n: u8) -> Guid {
    Guid([n; 16])
}

/// A line of nodes 10 m apart along X from `x`, at the height `y`.
fn line(n: u8, x: f32, y: f32, count: usize) -> Graph {
    let mut g = Graph::new(guid(n), graph_flags::GROUND_PATHING);
    for k in 0..count {
        g.add_node([x + 10.0 * k as f32, y, 0.0], 1.0).unwrap();
        if k > 0 {
            g.add_link(k - 1, k, 0).unwrap();
            g.add_link(k, k - 1, 0).unwrap();
        }
    }
    g
}

#[test]
fn a_way_goes_along_the_graphs() {
    let mut a = line(1, 0.0, 0.0, 4);
    let b = line(2, 40.0, 0.0, 4);
    let apart = Nets::of(vec![(0, a.clone()), (1, b.clone())]);
    assert_eq!(apart.counts(), (2, 8, 2));
    let (from, to) = ([1.0, 0.2, 0.5], [69.0, 0.0, -0.5]);
    assert_eq!(apart.way(from, to).name(), "not_joined");
    assert!(apart.way(from, [29.0, 0.0, 0.0]).is_ok());

    // A link from the end of one into the other joins them, one way.
    a.neighbours.push(guid(2));
    a.nodes[3]
        .neighbour_links
        .push(crate::resource::graph::NeighbourLink {
            neighbour: 0,
            node: 0,
            length: 10.0,
            flags: 0,
            properties: None,
        });
    let joined = Nets::of(vec![(0, a), (1, b)]);
    assert_eq!(joined.counts(), (2, 8, 1));
    let Reach::Way { length } = joined.way(from, to) else {
        panic!("{:?}", joined.way(from, to));
    };
    assert!((60.0..72.0).contains(&length), "{length}");
    assert_eq!(joined.way(to, from).name(), "one_way");
}

#[test]
fn a_place_off_the_graph_and_on_another_floor_is_told() {
    let nets = Nets::of(vec![(0, line(1, 0.0, 0.0, 4)), (0, line(2, 0.0, 8.0, 4))]);
    assert!(nets.place([15.0, 0.5, 3.0]).is_ok());
    // Two floors: the nearer one counts.
    let up = nets.place([15.0, 7.5, 0.0]).unwrap();
    assert!((up[0].above - 0.5).abs() < 1e-4);
    let off = nets.place([15.0, 0.0, 40.0]).unwrap_err();
    assert!(matches!(off, Reach::OffGraph { nearest: Some(n) } if (n.distance - 39.0).abs() < 0.1));
    let high = nets.place([15.0, 20.0, 0.0]).unwrap_err();
    assert_eq!(high.name(), "other_height");
    assert!(high.text().contains("12.0 m lower"), "{}", high.text());
    let none = Nets::of(Vec::new()).place([0.0; 3]).unwrap_err();
    assert_eq!(none, Reach::OffGraph { nearest: None });
}

#[test]
fn a_graph_in_two_streams_is_one() {
    let nets = Nets::of(vec![(0, line(1, 0.0, 0.0, 4)), (1, line(1, 0.0, 0.0, 4))]);
    assert_eq!(nets.counts(), (1, 4, 1));
}

#[test]
fn nobody_sends_without_objects() {
    assert_eq!(people(&[]), people::People::default());
    assert_eq!(
        (Errand::Post.name(), Errand::Scene.name()),
        ("post", "scene")
    );
}

/// The points of most venues of the cities are on the graphs.
#[test]
fn people_walk_to_the_venues_of_the_game() {
    let Ok(root) = std::env::var("EARS_GF2_DIR") else {
        return;
    };
    let game = GameInstance::open(&root).unwrap();
    let index = game.build_index(|_| ()).0;
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::create(dir.path().join("ws"), &game).unwrap();
    let mut far = Vec::new();
    let mut count = 0;
    for (level, city) in crate::level::venues::all_venue_tables(&game, &ws).unwrap() {
        // The maps of the network game have no graphs, and no people.
        if !level.starts_with("gf2/") {
            continue;
        }
        let people = super::check::LevelPeople::load(&game, &index, Some(&ws), &level).unwrap();
        for v in &city.table.venues {
            count += 1;
            if let Some(r) = people.place(v.point_b).reach {
                far.push(format!("{level} {} kind {}: {}", v.id, v.kind, r.text()));
            }
        }
    }
    println!("{count} venues");
    assert!(count > 100);
    assert!(far.len() * 3 < count, "{}\n{}", far.len(), far.join("\n"));
}

/// The rules hold for the characters of the unchanged game.
#[test]
fn the_unchanged_game_has_no_findings() {
    let Ok(root) = std::env::var("EARS_GF2_DIR") else {
        return;
    };
    let game = Arc::new(GameInstance::open(&root).unwrap());
    let index = game.build_index(|_| ()).0;
    let dir = std::env::temp_dir().join(format!("reach-{}", std::process::id()));
    let ws = Workspace::create(&dir, &game).unwrap();
    let params = Params {
        streams: String::new(),
        stand: true,
    };
    let r = check(&game, &index, &ws, &params);
    std::fs::remove_dir_all(&dir).ok();
    let r = r.unwrap();
    println!(
        "graphs {} nodes {} spawns {} posts {} sent {} stood {} off {}",
        r.graphs,
        r.nodes,
        r.spawns,
        r.posts,
        r.sent,
        r.stood,
        r.off_graph.len()
    );
    let found: Vec<String> = r
        .findings
        .iter()
        .map(|f| format!("{}: {}", f.stream, f.text()))
        .collect();
    assert!(r.sent > 300 && r.spawns > 4000, "{r:?}");
    assert!(found.is_empty(), "{}\n{}", found.len(), found.join("\n"));
    // How often the rules are wrong about a place that is played in.
    assert!(r.as_in_game.len() <= 12, "{:#?}", r.as_in_game);
}

/// A guard put into the air is told by the check of the edits, with the post
/// he does not get to; the rest of his city is not.
#[test]
fn a_character_moved_into_the_air_is_told() {
    use crate::level::Location;
    let Ok(root) = std::env::var("EARS_GF2_DIR") else {
        return;
    };
    let game = GameInstance::open(&root).unwrap();
    let index = game.build_index(|_| ()).0;
    let dir = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(dir.path().join("ws"), &game).unwrap();
    let city = super::check::LevelPeople::load(&game, &index, None, "gf2/queens").unwrap();
    let sent = (city.people.sent.iter())
        .find(|s| {
            crate::resource::graph::distance(s.from, s.to) > 20.0
                && !city.groups[s.group].0.contains("global")
        })
        .unwrap();
    let stream = city.groups[sent.group].0.clone();
    let at = game.find_stream(&stream).unwrap();
    let (place, object) = index
        .entries
        .iter()
        .filter(|e| e.stream as usize == at && e.header.type_id == crate::level::TYPE_SIMGROUP)
        .find_map(|e| {
            let data = ws.current_data(&game, at, e.resource as usize).ok()?;
            let g = crate::resource::simgroup::SimGroup::parse(&data).ok()?;
            let object = g.objects.iter().position(|o| o.guid == sent.spawn)?;
            let resource = e.resource as usize;
            Some((
                Location {
                    stream: at,
                    resource,
                },
                object,
            ))
        })
        .unwrap();
    let mut m = [[0.0; 4]; 4];
    for (k, row) in m.iter_mut().enumerate() {
        row[k] = 1.0;
    }
    m[3] = [sent.from[0], sent.from[1] + 30.0, sent.from[2], 1.0];
    crate::level::edit::set_transform(&game, &mut ws, place, object, m).unwrap();
    let before = std::time::Instant::now();
    let told = super::check::findings(&game, &index, &ws).unwrap();
    println!("{:?}: {told:#?}", before.elapsed());
    assert!(told.iter().all(|(s, _)| *s == stream), "{told:#?}");
    assert!(told.iter().any(|(_, t)| t.contains("does not get there")));
    #[cfg(feature = "walk")]
    assert!(told.iter().any(|(_, t)| t.contains("he falls")));
    ws.undo().unwrap();
    assert!(
        super::check::findings(&game, &index, &ws)
            .unwrap()
            .is_empty()
    );
}
