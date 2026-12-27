//! Native strategy integration on a private copy of the workspace log.
use doctor_toolkit::{
    game::GameInstance,
    level::{
        city::{Project, campaign::Campaign},
        economy, new_venue, venues,
    },
    workspace::Workspace,
};

#[test]
fn ten_fronts_preserve_stock_venues_and_undo_as_one() {
    let Some(dir) = super::super::game_dir() else {
        return;
    };
    let game = std::sync::Arc::new(GameInstance::open(&dir).unwrap());
    let index = game.build_index(|_| {}).0;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("businesses");
    let mut ws = Workspace::create(&root, &game).unwrap();
    let old = economy::strategy_table(&game, Some(&ws)).unwrap().table;
    let mut project = Project::brooklyn().unwrap();
    project.blocks.retain(|b| {
        matches!(
            b.id.as_str(),
            "bk_market" | "bk_yard" | "bk_square" | "bk_foundry" | "bk_port" | "bk_park"
        )
    });
    project.parking.clear();
    project.approaches.clear();
    let records = venues::city_venues(&game, &ws, &project.level)
        .unwrap()
        .table;
    let recipe = Campaign::brooklyn().unwrap();
    let started = std::time::Instant::now();
    let installed = recipe
        .install(&project, &game, &index, &mut ws, false)
        .unwrap();
    eprintln!(
        "built district and {} shops in {:.2?}",
        installed.businesses.len(),
        started.elapsed()
    );
    assert_eq!(installed.businesses.len(), 10);
    assert_eq!(installed.shelters.len(), 2);
    assert_eq!(installed.missions.len(), 6);
    assert_eq!(ws.head(), 1);
    let mut ws = Workspace::open(&root).unwrap();
    for pin in &recipe.shelters {
        check_shelter(&ws, &format!("{}/new/{}", project.level, pin.block));
    }
    let map = doctor_toolkit::npc::families::influence::Map::read(&game, &ws).unwrap();
    let names = map.localized_names(&game, &index, &ws, "ru");
    let ru = doctor_toolkit::npc::languages(&game, &index)
        .unwrap()
        .iter()
        .any(|l| l.eq_ignore_ascii_case("ru"));
    for b in &recipe.businesses {
        let expected = if ru {
            &b.name.translations["ru"]
        } else {
            &b.name.text
        };
        assert_eq!(names.get(&b.id), Some(expected));
    }
    let journal = doctor_toolkit::level::city::campaign::Journal::read(&game, &index, &ws)
        .unwrap()
        .unwrap();
    let pending = journal.lookup(&[], &Default::default()).unwrap();
    assert!(pending.next.is_none());
    assert_eq!(pending.jobs[0].sites, [710, 711]);
    assert!(pending.jobs[1].sites.is_empty());
    assert_eq!(pending.jobs[1].start, [-535., 6.24, 193.]);
    let flags: Vec<_> = pending
        .jobs
        .iter()
        .enumerate()
        .map(|(i, j)| doctor_toolkit::save::SavedVariable {
            hash: j.variable,
            value: i32::from(i < 2),
        })
        .collect();
    assert_eq!(
        journal.lookup(&flags, &Default::default()).unwrap().next,
        Some("bkyard")
    );
    let mut now = economy::strategy_table(&game, Some(&ws)).unwrap().table;
    let mut city = venues::city_venues(&game, &ws, &project.level)
        .unwrap()
        .table;
    assert_eq!(now.venues().len(), old.venues().len() + 10);
    for b in &installed.businesses {
        let record = city.find(b.id).unwrap();
        let row = now.venue(b.id).unwrap();
        assert_eq!(row.city, record.city);
        assert_eq!(row.owner, record.owner);
        assert_eq!(row.ring, None);
        assert_eq!(row.extra, 0);
        assert_eq!(row.income, b.income);
        assert_eq!(record.point_b, b.entrance);
        assert_eq!(row.guards, b.guards);
        assert!(
            row.neighbours
                .iter()
                .all(|n| *n != b.id && (710..720).contains(n))
        );
        now.remove_venue(b.id);
    }
    assert_eq!(old.to_bytes().unwrap(), now.to_bytes().unwrap());
    city.venues.retain(|v| !(710..720).contains(&v.id));
    assert_eq!(city.to_bytes().unwrap(), records.to_bytes().unwrap());
    assert!(
        recipe
            .install(&project, &game, &index, &mut ws, true)
            .is_err()
    );
    assert_eq!(ws.head(), 1);
    for job in &installed.missions {
        let report = doctor_toolkit::mission::check(&game, &index, Some(&ws), &job.id).unwrap();
        assert!(report.ok(), "{}: {report:?}", job.id);
    }
    #[cfg(feature = "walk")]
    {
        // Two independent 0.7 m capsules can approach, then leave the
        // vault side by side. Exercise both sides of each doorway with
        // the actual merged collision, including bank furniture.
        use doctor_toolkit::level::walk::Scene;
        let staged = std::sync::Arc::new(ws.stage(&game).unwrap());
        let idx = staged.staged_index(&index);
        walk_doors(&project, &staged, &idx, &ws);
        let stream = staged.find_stream("gf2/queens/new/bk_market").unwrap();
        let scene =
            Scene::around(&staged, &idx, Some(&ws), &[stream], [-535., 6.2, 206.], 30.).unwrap();
        for offset in [-0.65, -0.5, 0., 0.5, 0.65] {
            for (a, b) in [
                ([-535. + offset, 6.3, 193.], [-535. + offset, 6.3, 206.]),
                ([-540.5, 6.3, 206. + offset], [-523.5, 6.3, 206. + offset]),
            ] {
                for (from, to) in [(a, b), (b, a)] {
                    let result = scene.walk(&Default::default(), from, to);
                    assert_eq!(
                        result.outcome, "reached",
                        "{from:?} → {to:?}, stopped at {:?}",
                        result.end
                    );
                }
            }
        }
    }
    let issues = new_venue::findings(&game, &index, &ws).unwrap();
    assert!(issues.is_empty(), "{issues:?}");
    let test = new_venue::check(&game, &index, &ws, 710, true).unwrap();
    assert!(test.ok, "{test:?}");
    ws.undo().unwrap();
    assert!(ws.is_empty());
    assert!(ws.new_streams().next().is_none());
    ws.redo().unwrap();
    assert!(new_venue::check(&game, &index, &ws, 719, false).unwrap().ok);
}

fn check_shelter(ws: &Workspace, stream: &str) {
    use doctor_toolkit::{
        hash::string_id,
        level::TYPE_SIMGROUP,
        resource::simgroup::{SimGroup, Value},
    };
    let mut fired = Vec::new();
    let trigger = string_id("TriggerBase");
    for change in ws
        .new_stream_resources(stream)
        .into_iter()
        .filter(|c| !c.removed && c.key.type_id == TYPE_SIMGROUP)
    {
        let data = ws.data(&change.key).unwrap().unwrap();
        let group = SimGroup::parse(&data).unwrap();
        for object in &group.objects {
            let Some(Value::String(event)) = group.attr(object, trigger, 4) else {
                continue;
            };
            if matches!(
                event.as_str(),
                "imsgtransferstolenmoney" | "iMsgPlayerHasEnteredSafehouse"
            ) {
                assert_eq!(object.class, string_id("TriggerBox"));
                assert!(matches!(
                    group.attr(object, trigger, 6),
                    Some(Value::Int(-1))
                ));
                assert!(matches!(
                    group.attr(object, trigger, 8),
                    Some(Value::Int(1))
                ));
                assert!(matches!(
                    group.attr(object, trigger, 10),
                    Some(Value::Float(5.0))
                ));
                assert!(matches!(
                    group.attr(object, string_id("TriggerFilter"), 0),
                    Some(Value::Int(6))
                ));
                fired.push(event.clone());
            }
        }
    }
    fired.sort();
    assert_eq!(
        fired,
        ["iMsgPlayerHasEnteredSafehouse", "imsgtransferstolenmoney"]
    );
}

/// Test the actual collision after merging the building and street meshes.
/// Start six metres outside each door, cross the threshold and reach the
/// owner, health pack or final objective four metres inside. Reverse each
/// path, including the two off-axis paths a companion might take.
#[cfg(feature = "walk")]
fn walk_doors(
    project: &Project,
    staged: &std::sync::Arc<GameInstance>,
    index: &doctor_toolkit::game::ResourceIndex,
    ws: &Workspace,
) {
    use doctor_toolkit::level::walk::Scene;
    let mut doors = 0;
    for block in &project.blocks {
        let stream = staged
            .find_stream(&format!("{}/new/{}", project.level, block.id))
            .unwrap();
        for lot in &block.pins {
            let at = lot.entrance();
            let [x, y, z] = at;
            let [dx, dz] = lot.facing.direction();
            let scene = Scene::around(staged, index, Some(ws), &[stream], at, 22.).unwrap();
            for offset in [-0.5, 0., 0.5] {
                let point = |d: f32| [x + dx * d - dz * offset, y + 0.1, z + dz * d + dx * offset];
                let (a, b) = (point(6.), point(-4.));
                for (from, to) in [(a, b), (b, a)] {
                    let result = scene.walk(&Default::default(), from, to);
                    assert_eq!(
                        result.outcome, "reached",
                        "{}:{} {from:?} → {to:?}, stopped at {:?}",
                        block.id, lot.id, result.end
                    );
                }
            }
            doors += 1;
        }
    }
    assert!(doors >= 14);
}
