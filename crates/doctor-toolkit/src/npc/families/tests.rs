use super::*;
use save::CORLEONE;

fn player() -> Catalog {
    Catalog {
        families: vec![Family {
            name: "corleone".into(),
            hash: CORLEONE,
            kind: Kind::Player,
        }],
        people: (1..=8)
            .map(|id| Person {
                sim: Guid([id; 16]),
                template: Guid([id + 8; 16]),
                family: CORLEONE,
                name: format!("Member {id}"),
                designer: format!("NPC_CRW_{id}"),
                rank: Some(1),
                kind: BaseKind::Recruit,
                specialties: 4,
                weapon: None,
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
