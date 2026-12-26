use super::*;
use crate::import::new_states::NewStates;
use crate::resource::hkx::collision::CollisionKind;
use crate::resource::mesh::Model;
use crate::resource::metamodel::MetaModel;
use crate::workspace::ResourceKey;

fn allowed(texts: &[&str]) -> ImportOptions {
    let texts: Vec<String> = texts.iter().map(|t| (*t).to_owned()).collect();
    ImportOptions {
        new_states: NewStates::parse(texts.is_empty(), &texts, &[]).unwrap(),
        ..Default::default()
    }
}

fn metamodel_now(f: &Fixture) -> MetaModel {
    let stream = f.game.find_stream(STREAM).unwrap();
    MetaModel::parse(&f.ws.current_data(&f.game, stream, METAMODEL).unwrap()).unwrap()
}

/// `(state, its conditions, width of its mesh)` as the workspace has them.
fn shown(f: &Fixture) -> Vec<(String, String, f32)> {
    let meta = metamodel_now(f);
    let stream = f.game.find_stream(STREAM).unwrap();
    let file = f.game.open_stream(stream).unwrap();
    let data = |type_id: u32, ids: [u32; 4]| {
        let key = ResourceKey {
            stream: STREAM.into(),
            type_id,
            ids,
        };
        match f.ws.data(&key).unwrap() {
            Some(d) => d.to_vec(),
            None => file
                .resource_data(key.find_in(file.layout()).unwrap())
                .unwrap(),
        }
    };
    (0..meta.states.len())
        .map(|s| {
            let ids = meta.states[s]
                .parts
                .iter()
                .flat_map(|&p| &meta.parts[p].properties)
                .find_map(|&p| match meta.properties[p].value {
                    crate::resource::metamodel::PropValue::Resource(r)
                        if meta.resources[r].type_id.0 == TYPE_MESH =>
                    {
                        Some(meta.resources[r].guid())
                    }
                    _ => None,
                })
                .unwrap();
            let volatile = data(crate::resource::mesh::TYPE_MESH_VOLATILE, ids.map(|i| !i));
            let model = Model::parse(&data(TYPE_MESH, ids), &volatile).unwrap();
            let width = model
                .records
                .iter()
                .flat_map(|r| model.vertices(r).unwrap().positions)
                .map(|p| p[0])
                .fold(0.0, f32::max);
            let when: Vec<String> = meta.when(s).iter().map(ToString::to_string).collect();
            (meta.states[s].name.clone(), when.join(", "), width)
        })
        .collect()
}

fn row(name: &str, when: &str, width: f32) -> (String, String, f32) {
    (name.into(), when.into(), width)
}

/// Nothing is added without a word about it.
#[test]
fn a_new_state_needs_consent() {
    let mut f = Fixture::new();
    let file = objects(&[("pump", 2.0), ("pump@damaged", 3.0)]);
    let e = f.plan(METAMODEL, &file, &Default::default()).unwrap_err();
    assert!(e.to_string().contains("add states"), "{e}");
    // A name that says nothing about when it is shown.
    let open = objects(&[("pump@S_open", 3.0)]);
    let e = f.plan(METAMODEL, &open, &allowed(&[])).unwrap_err();
    assert!(e.to_string().contains("S_open: health=1-50"), "{e}");
    // Conditions for a state nothing is for, and for one there is.
    for (text, words) in [
        ("lod2", "no object"),
        ("S_far: distance=1-2", "already has"),
    ] {
        let e = f.plan(METAMODEL, &file, &allowed(&[text])).unwrap_err();
        assert!(e.to_string().contains(words), "{e}");
    }
    assert_eq!(f.ws.head(), 0);
}

#[test]
fn a_damaged_state_and_a_further_level_are_added() {
    let mut f = Fixture::new();
    let old = widths(&f);
    let file = objects(&[
        ("pump", 2.0),
        ("pump@damaged", 3.0),
        ("pump@lod2", 4.0),
        ("pump@damaged+collision", 3.5),
    ]);
    let plan = f.plan(METAMODEL, &file, &allowed(&[])).unwrap();
    let s = plan.summary.clone();
    assert_eq!(s.new_states.len(), 2, "{s:?}");
    assert_eq!(s.new_states[0].name, "State_damaged");
    assert_eq!(s.new_states[0].shown, "at 1 to 50 % of health");
    assert_eq!(
        s.new_states[1].shown,
        "at 51 to 100 % of health, from 100 to 10000 m from the camera"
    );
    assert!(s.new_states[0].collision.contains("its own"), "{s:?}");
    for near in ["S_near", "S_far"] {
        let changed = &s.new_states[0].changed;
        assert!(changed.iter().any(|c| c.contains(near)), "{s:?}");
    }
    assert!(!warned(&plan, "nothing is drawn"), "{s:?}");
    assert_eq!(s.meshes.len(), 4);
    assert!(
        s.objects
            .iter()
            .all(|o| o.collision || !o.meshes.is_empty()),
        "{s:?}"
    );
    plan.commit(&mut f.ws, &f.game).unwrap();
    assert_eq!(f.ws.head(), 1);
    let far = shown(&f);
    assert_eq!(far[0].2, old[2]);
    assert_eq!(
        far[1..],
        [
            row("S_near", "health 51..100, distance 0..40", 2.0),
            row("S_far", "health 51..100, distance 40..100", 2.0),
            row("State_damaged", "health 1..50", 3.0),
            row("State_lod2", "health 51..100, distance 100..10000", 4.0),
        ]
    );

    // Imported again: the same states with new models, nothing twice.
    let added = |f: &Fixture| f.ws.changes().filter(|c| c.is_added()).count();
    let before = added(&f);
    let again = objects(&[("pump@damaged", 6.0)]);
    let plan = f.plan(METAMODEL, &again, &Default::default()).unwrap();
    assert!(plan.summary.new_states[0].updated);
    plan.commit(&mut f.ws, &f.game).unwrap();
    assert_eq!(added(&f), before);
    let now = shown(&f);
    assert_eq!(now[3], row("State_damaged", "health 1..50", 6.0));
    assert_eq!((&now[..3], &now[4]), (&far[..3], &far[4]));

    // Undo takes the whole import back.
    f.ws.undo().unwrap();
    f.ws.undo().unwrap();
    assert_eq!(shown(&f).len(), 3);
    assert_eq!(added(&f), 0);
}

/// A damaged model for the near range only would leave a hole.
#[test]
fn a_hole_between_the_states_is_named() {
    let mut f = Fixture::new();
    let file = objects(&[("pump", 2.0), ("pump@damaged", 3.0)]);
    let plan = |f: &mut Fixture, text| f.plan(METAMODEL, &file, &allowed(&[text])).unwrap();
    let whole = plan(&mut f, "damaged: health=1-50");
    assert!(!warned(&whole, "nothing is drawn"), "{:?}", whole.summary);
    let near = plan(&mut f, "damaged: health=1-50, distance=0-20");
    assert!(warned(&near, "nothing is drawn"), "{:?}", near.summary);
}

#[test]
fn conditions_can_be_given_and_collision_built() {
    let mut f = Fixture::new();
    let file = objects(&[("pump", 2.0), ("p@S_open", 3.0)]);
    let options = ImportOptions {
        collision: Some(CollisionKind::Box),
        ..allowed(&["s_open: bldgState=2, like=S_far"])
    };
    let plan = f.plan(METAMODEL, &file, &options).unwrap();
    let report = &plan.summary.new_states[0];
    assert_eq!(report.like, "S_far");
    assert!(report.shown.contains("bldgState = 2"), "{report:?}");
    // S_far has no collision part.
    assert_eq!(report.collision, "none");
    assert!(warned(&plan, "drawn together"), "{:?}", plan.summary);
    assert!(warned(&plan, "no collision part"), "{:?}", plan.summary);

    let options = ImportOptions {
        collision: Some(CollisionKind::Box),
        ..allowed(&["S_open: health=20-60"])
    };
    let plan = f.plan(METAMODEL, &file, &options).unwrap();
    plan.commit(&mut f.ws, &f.game).unwrap();
    let meta = metamodel_now(&f);
    let of = |s: usize| {
        meta.states[s]
            .parts
            .iter()
            .flat_map(|&p| &meta.parts[p].properties)
            .filter_map(|&p| match meta.properties[p].value {
                crate::resource::metamodel::PropValue::Resource(r) => {
                    Some(meta.resources[r].guid())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let open = meta.state_index("S_open").unwrap();
    assert_eq!(of(open).len(), 2);
    assert!(of(open).iter().all(|r| !of(1).contains(r)));
    // The next import still finds the collision of the game's states.
    let again = objects(&[("pump", 5.0)]);
    let options = ImportOptions {
        collision: Some(CollisionKind::Box),
        ..Default::default()
    };
    let plan = f.plan(METAMODEL, &again, &options).unwrap();
    plan.commit(&mut f.ws, &f.game).unwrap();
    // 3 of the game, the new one, and what is left of both levels below 20 %.
    assert_eq!(metamodel_now(&f).states.len(), 6);
}

#[test]
fn a_new_set_gets_its_new_states_too() {
    let mut f = Fixture::new();
    let file = objects(&[("pump", 2.0), ("pump@lod2", 4.0)]);
    let options = ImportOptions {
        new_name: Some("doctor_pump".into()),
        ..allowed(&["lod2: distance=70-"])
    };
    let plan = f.plan(METAMODEL, &file, &options).unwrap();
    assert_eq!(plan.summary.new_states.len(), 1);
    let id = plan.new_metamodel().unwrap();
    let plan_states = plan.summary.new_states.clone();
    plan.commit(&mut f.ws, &f.game).unwrap();
    let key = |type_id, id: u32| ResourceKey {
        stream: STREAM.into(),
        type_id,
        ids: [id; 4],
    };
    let data = f.ws.data(&key(sdbm(b"metamodel"), id)).unwrap().unwrap();
    let meta = MetaModel::parse(&data).unwrap();
    assert_eq!(meta.states.len(), 4, "{:#?}", plan_states);
    for r in &meta.resources {
        if r.type_id.0 == TYPE_MESH {
            assert!(f.ws.data(&key(TYPE_MESH, r.guid()[3])).unwrap().is_some());
        }
    }
    assert_eq!(metamodel_now(&f).states.len(), 3);
}

/// The file on disk after `apply`: the added state is one of the game's then,
/// and the next import goes over it.
#[test]
fn an_applied_state_is_imported_over() {
    let mut f = Fixture::new();
    let file = objects(&[("pump@damaged", 3.0)]);
    let plan = f.plan(METAMODEL, &file, &allowed(&[])).unwrap();
    assert!(
        plan.summary.states.iter().all(|s| !s.replaced),
        "{:?}",
        plan.summary
    );
    plan.commit(&mut f.ws, &f.game).unwrap();
    f.ws.apply(&f.game, Default::default()).unwrap();
    let game = Arc::new(GameInstance::open(f._dir.path()).unwrap());
    let (index, _) = game.build_index(|_| {});
    f.assets = GameAssets::new(game.clone(), &index);
    (f.game, f.index) = (game, index);
    let stream = f.game.find_stream(STREAM).unwrap();
    let at = (f
        .game
        .open_stream(stream)
        .unwrap()
        .layout()
        .resources
        .iter())
    .position(|r| r.header.type_id == sdbm(b"metamodel"))
    .unwrap();
    let file = objects(&[("pump@State_damaged", 7.0)]);
    let plan = f.plan(at, &file, &Default::default()).unwrap();
    assert!(plan.summary.new_states.is_empty());
    assert_eq!(plan.summary.meshes.len(), 1);
    plan.commit(&mut f.ws, &f.game).unwrap();
    f.ws.apply(&f.game, Default::default()).unwrap();
}

/// A far model made of the near one: over the far mesh of the game, and as a
/// further level.
#[test]
fn a_far_model_is_made_of_the_near_one() {
    let mut f = Fixture::new();
    let file = objects(&[("pump", 2.0)]);
    let options = |made: &[&str]| {
        let made: Vec<String> = made.iter().map(|m| (*m).to_owned()).collect();
        ImportOptions {
            new_states: NewStates::parse(false, &[], &made).unwrap(),
            ..Default::default()
        }
    };
    let plan = f
        .plan(METAMODEL, &file, &options(&["lod1=50", "lod2=20"]))
        .unwrap();
    let s = &plan.summary;
    assert_eq!(s.made_levels.len(), 2, "{s:?}");
    assert_eq!(s.new_states.len(), 1);
    assert_eq!(s.new_states[0].name, "State_lod2");
    plan.commit(&mut f.ws, &f.game).unwrap();
    assert_eq!(metamodel_now(&f).states.len(), 4);
}
