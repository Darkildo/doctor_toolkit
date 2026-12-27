use super::*;
use save::CORLEONE;

fn player() -> Catalog {
    Catalog {
        families: vec![Family {
            name: "corleone".into(),
            hash: CORLEONE,
            kind: Kind::Player,
        }],
        guns: vec![],
        people: (1..=8)
            .map(|id| Person {
                sim: Guid([id; 16]),
                template: Guid([id + 8; 16]),
                family: CORLEONE,
                name: format!("Member {id}"),
                designer: format!("NPC_CRW_{id}"),
                dialogue: None,
                rank: Some(1),
                kind: BaseKind::Recruit,
                specialties: 4,
                weapon: None,
                licence: Some(1),
            })
            .collect(),
    }
}

#[test]
fn places_follow_the_story_and_promotions_swap_ranks() {
    let source = player();
    let mut tree = source.draft(CORLEONE);
    assert!(tree.members.is_empty());
    for (i, p) in source.people[..7].iter().enumerate() {
        assert_eq!(tree.add(p), Some(i));
        assert_eq!(tree.add(p), None);
    }
    assert_eq!(tree.add(&source.people[7]), None);
    assert_eq!(tree.members[3].place, Some(4));
    assert_eq!(tree.members[4].place, Some(3));
    assert_eq!(tree.check(&source, Some(6)).len(), 2);
    assert!(tree.move_to(0, 6));
    assert_eq!(tree.members[0].rank, 5);
    assert_eq!(tree.members[6].rank, 3);
    assert!(tree.check(&source, Some(8)).is_empty());
    for m in &mut tree.members[..4] {
        m.active = true;
    }
    let issues = tree.check(&source, None);
    assert_eq!(
        issues,
        vec![Finding {
            member: Some(3),
            problem: Problem::InvalidCrew
        }]
    );
}

#[test]
fn loops_duplicates_and_missing_references_are_explicit() {
    let source = player();
    let mut tree = source.draft(CORLEONE);
    tree.add(&source.people[0]);
    tree.add(&source.people[1]);
    tree.members[0].superior = Some(source.people[1].sim);
    tree.members[1].superior = Some(source.people[0].sim);
    assert_eq!(
        tree.check(&source, None)
            .iter()
            .filter(|f| f.problem == Problem::Cycle)
            .count(),
        2
    );
    tree.remove(1);
    assert!(tree.members[0].superior.is_none());
    tree.members[0].superior = Some(Guid([10; 16]));
    tree.members.push(tree.members[0].clone());
    tree.members[1].rank = 5;
    let issues = tree.check(&source, None);
    for expected in [
        Problem::WrongRank,
        Problem::DuplicatePlace,
        Problem::Duplicate,
        Problem::MissingSuperior,
    ] {
        assert!(issues.iter().any(|f| f.problem == expected));
    }
}

#[test]
fn drafts_round_trip_and_do_not_replace_save_files() {
    let source = player();
    let mut tree = source.draft(CORLEONE);
    tree.add(&source.people[3]);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tree.json");
    tree.export(&path).unwrap();
    assert_eq!(tree, Tree::load(&path).unwrap());
    let mut legacy = serde_json::to_value(&tree).unwrap();
    let m = &mut legacy["members"][0];
    m.as_object_mut().unwrap().remove("licence");
    m["specialties"] = serde_json::json!(0x105);
    std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    let loaded = Tree::load(&path).unwrap();
    assert_eq!(loaded.members[0].specialties, 4);
    assert_eq!(loaded.members[0].licence, None);
    assert!(tree.export(&dir.path().join("GF2-EN-autosave")).is_err());
    let data = save::build("Example", "Queens", 10, 0, &[]).unwrap();
    std::fs::write(&path, &data).unwrap();
    assert!(tree.export(&path).is_err());
    assert!(read_save(&path).is_err());
    assert_eq!(std::fs::read(path).unwrap(), data);
}

#[test]
fn replacing_a_superior_preserves_their_post_and_reports() {
    let source = player();
    let mut tree = source.draft(CORLEONE);
    tree.add(&source.people[0]);
    tree.add(&source.people[1]);
    assert!(tree.move_to(0, 4));
    tree.members[1].superior = Some(source.people[0].sim);
    assert!(!tree.replace(0, &source.people[1]));
    assert!(tree.replace(0, &source.people[2]));
    assert_eq!(tree.members[1].superior, Some(source.people[2].sim));
    assert_eq!(tree.members[0].place, Some(4));
    assert!(tree.check(&source, Some(8)).is_empty());
}

#[test]
fn starting_properties_keep_unknown_bits_and_reject_invalid_licences() {
    use crate::npc::crew_values;
    for level in 1..=3 {
        let (crew, message, flags) = crew_values(0x8000_0109, 0x8100_000B, 0x40, level).unwrap();
        assert_eq!(crew, 0x8000_0141);
        assert_eq!(message, "iMsgRecruitedMedic");
        assert_eq!(flags & !0x18, 0x8100_0003);
        assert_eq!(recruit::licence(flags), Some(level));
    }
    assert_eq!(recruit::licence(0x18), None);
    assert_eq!(crew_values(0x101, 3, 0xC0, 1).unwrap().1, "");
    for (mask, level) in [(0, 1), (u32::MAX, 1), (4, 0), (4, 255)] {
        assert!(crew_values(0x101, 3, mask, level).is_err());
    }
}

#[test]
fn draft_responsibility_survives_replacement_and_reports_demotion_or_duplicates() {
    let source = player();
    let mut t = source.draft(CORLEONE);
    t.add(&source.people[0]);
    t.add(&source.people[1]);
    assert!(!t.assign_venue(7, Some(0)));
    assert!(t.move_to(0, 4));
    assert!(t.move_to(1, 5));
    assert!(t.assign_venue(7, Some(0)));
    assert!(!t.assign_venue(7, Some(0)));
    assert!(t.assign_venue(7, Some(1)));
    assert!(t.replace(1, &source.people[2]));
    assert_eq!(t.curator(7), Some(1));
    assert!(t.check(&source, None).is_empty());
    t.members[0].venues.push(7);
    assert!(
        t.check(&source, None)
            .iter()
            .any(|f| f.problem == Problem::DuplicateVenue)
    );
    assert!(t.assign_venue(7, Some(0)));
    assert!(t.move_to(0, 1));
    assert!(
        t.check(&source, None)
            .iter()
            .any(|f| f.problem == Problem::CuratorRank)
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("roles.json");
    t.export(&path).unwrap();
    assert_eq!(Tree::load(&path).unwrap(), t);
    assert!(t.assign_venue(7, None));
    assert_eq!(t.curator(7), None);
}
