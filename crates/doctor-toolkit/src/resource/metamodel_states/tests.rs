use super::*;
use crate::resource::metamodel::tests::sample;

fn whens(m: &MetaModel) -> Vec<(String, String)> {
    (0..m.states.len())
        .map(|s| {
            let when: Vec<String> = m.when(s).iter().map(When::to_string).collect();
            (m.states[s].name.clone(), when.join(", "))
        })
        .collect()
}

fn new(name: &str, like: usize, when: &[&str]) -> NewState {
    NewState {
        name: name.into(),
        like,
        when: when.iter().map(|w| When::parse(w).unwrap()).collect(),
        seed: "test".into(),
    }
}

/// One state without conditions.
fn plain() -> MetaModel {
    let mut m = MetaModel::parse(&sample()).unwrap();
    m.states[0].conditions.clear();
    m.states[0].name = "State".into();
    m.compact();
    assert!(m.variables.is_empty());
    m
}

/// Intact 50–100, destroyed 0–49, and the transition between them.
fn destructible() -> MetaModel {
    let mut m = plain();
    m.set_when(0, &[When::new(HEALTH, 50.0, 100.0)]).unwrap();
    m.add_state(&new("State_destroyed", 0, &["health=0-49"]))
        .unwrap();
    m.add_transition("Transition", &[0], &[1], 0, &[], "test")
        .unwrap();
    m
}

fn round_trip(m: &MetaModel) {
    let data = m.encode().unwrap();
    assert_eq!(&MetaModel::parse(&data).unwrap(), m);
}

#[test]
fn a_condition_is_read_from_text() {
    assert_eq!(
        When::parse("health=1-50").unwrap(),
        When::new(HEALTH, 1.0, 50.0)
    );
    assert_eq!(
        When::parse(" bldgState = 2 ").unwrap(),
        When::new("bldgState", 2.0, 2.0)
    );
    assert_eq!(When::parse("distance=40-").unwrap().to, f64::INFINITY);
    for wrong in [
        "health",
        "=1",
        "health=5-1",
        "health=a",
        "health=-1",
        "health=nan",
    ] {
        assert!(When::parse(wrong).is_err(), "{wrong}");
    }
}

#[test]
fn a_damaged_state_takes_its_values_from_the_intact_one() {
    let mut m = destructible();
    let i = m
        .add_state(&new("State_damaged", 0, &["health=30-70"]))
        .unwrap();
    let notes = m.make_room(i, &[0, 1], HEALTH).unwrap();
    assert_eq!(notes.len(), 2);
    assert_eq!(
        whens(&m),
        [
            ("State".into(), "health 71..100".into()),
            ("State_destroyed".into(), "health 0..29".into()),
            ("Transition".into(), String::new()),
            ("State_damaged".into(), "health 30..70".into()),
        ]
    );
    round_trip(&m);
}

#[test]
fn a_state_with_values_on_both_sides_is_split() {
    let mut m = plain();
    let i = m.add_state(&new("mid", 0, &["distance=40-80"])).unwrap();
    m.make_room(i, &[0], DISTANCE).unwrap();
    assert_eq!(
        whens(&m),
        [
            ("State".into(), "distance 0..40".into()),
            ("mid".into(), "distance 40..80".into()),
            ("State_2".into(), "distance 80..10000".into()),
        ]
    );
    assert!(m.state_problems().is_empty());
    let guids: HashSet<_> = m.states.iter().map(|s| s.guid.0).collect();
    assert_eq!(guids.len(), 3);
    round_trip(&m);
}

#[test]
fn a_state_that_would_vanish_is_an_error() {
    let mut m = destructible();
    let i = m.add_state(&new("x", 0, &["health=50-100"])).unwrap();
    let e = m.make_room(i, &[0, 1], HEALTH).unwrap_err().to_string();
    assert!(e.contains("`State`"), "{e}");
}

#[test]
fn an_own_part_leaves_the_other_states_theirs() {
    let mut m = plain();
    let i = m.add_state(&new("b", 0, &["health=0-0"])).unwrap();
    assert_eq!(m.states[0].parts, m.states[i].parts);
    let mut resource = m.resources[0].clone();
    resource.id = Hash32(77);
    m.resources.push(resource);
    assert!(m.swap_resource(i, 0, 1, "test"));
    assert!(!m.swap_resource(i, 0, 1, "test"));
    assert_ne!(m.states[0].parts, m.states[i].parts);
    let used = |s: usize| {
        let part = &m.parts[m.states[s].parts[0]];
        part.properties
            .iter()
            .find_map(|&p| match m.properties[p].value {
                PropValue::Resource(r) => Some(r),
                _ => None,
            })
    };
    assert_eq!((used(0), used(i)), (Some(0), Some(1)));
    round_trip(&m);
}

#[test]
fn removing_a_state_renumbers_the_masks_and_gives_its_values_away() {
    let mut m = destructible();
    let i = m.add_state(&new("damaged", 0, &["health=30-70"])).unwrap();
    m.make_room(i, &[0, 1], HEALTH).unwrap();
    // Damaged (3) to destroyed (1).
    m.add_transition("T2", &[i], &[1], 0, &[], "test").unwrap();
    // Without the first state, its transition goes too.
    let notes = m.remove_state(0).unwrap();
    assert!(notes.iter().any(|n| n.contains("Transition")), "{notes:?}");
    assert_eq!(
        whens(&m),
        [
            ("State_destroyed".into(), "health 0..29".into()),
            ("damaged".into(), "health 30..100".into()),
            ("T2".into(), String::new()),
        ]
    );
    let masks: Vec<u32> = (m.states[2].conditions.iter())
        .map(|&c| m.conditions[c].value)
        .collect();
    assert_eq!(masks, [0b10, 0b01]);
    round_trip(&m);
    m.remove_state(0).unwrap();
    assert_eq!(whens(&m), [("damaged".into(), "health 0..100".into())]);
    let e = m.remove_state(0).unwrap_err().to_string();
    assert!(e.contains("only state"), "{e}");
}

#[test]
fn names_and_values_are_checked() {
    let mut m = destructible();
    for wrong in ["", "state", "a@b", "a#2", "a+b", "a=b"] {
        assert!(m.add_state(&new(wrong, 0, &[])).is_err(), "{wrong}");
    }
    assert!(m.add_state(&new("a", 0, &["noSuch=1"])).is_err());
    assert!(m.add_state(&new("a", 0, &["health=1.5-2"])).is_err());
    assert!(m.add_state(&new("a", 0, &["isDriving=2"])).is_err());
    assert_eq!(m.states.len(), 3);
    m.rename_state(0, "whole").unwrap();
    assert!(m.rename_state(0, "Transition").is_err());
    assert_eq!(m.states[0].name, "whole");
    assert!(m.set_when(2, &[]).is_err());
    m.set_when(0, &[When::new(DISTANCE, 0.0, 5.0)]).unwrap();
    let d = m.states[0].conditions[1];
    let own = m.conditions[d].clone();
    m.conditions.push(Condition {
        operator: OP_GT,
        ..own
    });
    m.states[0].conditions = vec![d];
    assert_eq!(m.state_problems().len(), 1);
}
