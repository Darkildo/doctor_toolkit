//! Comparing two mods field by field and settling what they disagree about.

use std::path::{Path, PathBuf};

use super::compare::{ComparedBy, FieldState};
use super::fold::tests::{
    add_crate, edit_group, edit_table, guid, has, info, object, set_text, town, workspace,
};
use super::manager::ModApplyOptions;
use super::reconcile::{Choices, Reconciled};
use super::*;
use crate::resource::lh2::StringTable;
use crate::resource::simgroup::{CLASS_ENTITY, SimGroup, Value};
use crate::testing::{LEVEL, STRINGS, YARD, YARD_SIMGROUP};
use crate::workspace::tests::{game_data, key, snapshot, stream};

fn build(ws: &Workspace, temp: &Path, id: &str, whole: bool) -> PathBuf {
    let out = temp.join(format!("{id}.zip"));
    let info = ModInfo {
        whole_resources: whole,
        ..info(id, "1.0.0")
    };
    build_from_workspace(ws, &info, None, None, &out).unwrap();
    out
}

struct Bench {
    dir: tempfile::TempDir,
    game: GameInstance,
    temp: tempfile::TempDir,
    mods: ModManager,
}

impl Bench {
    fn new() -> Self {
        let (dir, game) = town();
        let mods = ModManager::open(&game).unwrap();
        Self {
            dir,
            game,
            temp: tempfile::tempdir().unwrap(),
            mods,
        }
    }

    /// Installs a mod that changes one resource.
    fn install(
        &mut self,
        id: &str,
        (name, index): (&str, usize),
        whole: bool,
        change: impl FnOnce(&[u8]) -> Vec<u8>,
    ) {
        let dir = self.temp.path().join(format!("ws-{id}"));
        let ws = workspace(&self.game, &dir, name, index, change);
        let file = build(&ws, self.temp.path(), id, whole);
        self.mods.install_file(&self.game, &file, true).unwrap();
    }

    fn reconcile(&mut self, choices: &Choices) -> Result<Reconciled> {
        let out = self.temp.path().join("patch.zip");
        let done = self.mods.reconcile(
            &self.game,
            "one",
            "two",
            choices,
            &info("patch", "1.0.0"),
            &out,
        )?;
        assert_eq!(done.manifest.depends.len(), 2);
        self.mods.install_file(&self.game, &out, true).unwrap();
        assert!(
            self.mods.check(&self.game).unwrap().is_empty(),
            "{:?}",
            self.mods.check(&self.game)
        );
        Ok(done)
    }

    fn apply(&mut self) {
        self.mods
            .apply(&self.game, ModApplyOptions::default())
            .unwrap();
    }
}

fn prefer(id: &str) -> Choices {
    Choices {
        prefer: Some(id.into()),
        ..Choices::default()
    }
}

fn name(group: &mut SimGroup, n: u8, text: &str) {
    let at = object(group, n);
    let value = Some(Value::String(text.into()));
    group.set_class_attr(at, CLASS_ENTITY, 2, value).unwrap();
}

fn names(game: &GameInstance) -> Vec<String> {
    let group = SimGroup::parse(&game_data(game, YARD, YARD_SIMGROUP)).unwrap();
    [1, 2, 3]
        .map(
            |n| match group.objects.iter().position(|o| o.guid == guid(n)) {
                None => "gone".to_owned(),
                Some(at) => match group.attr(&group.objects[at], CLASS_ENTITY, 2) {
                    Some(Value::String(text)) => text.clone(),
                    other => format!("{other:?}"),
                },
            },
        )
        .to_vec()
}

/// Two mods of deltas: each renames a crate of its own, and both the third.
fn two_deltas(bench: &mut Bench) {
    for (id, own) in [("one", 1), ("two", 2)] {
        bench.install(id, (YARD, YARD_SIMGROUP), false, |data| {
            edit_group(data, |group| {
                name(group, own, &format!("own of {id}"));
                name(group, 3, &format!("third of {id}"));
            })
        });
    }
}

#[test]
fn two_mods_are_compared_by_field() {
    let mut bench = Bench::new();
    two_deltas(&mut bench);
    let yard = key(&bench.game, YARD, YARD_SIMGROUP);
    let shared = bench.mods.shared_keys("one", "two").unwrap();
    assert_eq!(shared, std::slice::from_ref(&yard));
    let seen = bench
        .mods
        .compare(&bench.game, &yard, "one", "two")
        .unwrap();
    assert_eq!(seen.by, ComparedBy::Elements);
    assert_eq!((seen.fields.len(), seen.more), (3, 0));
    let field = &seen.fields[0];
    assert_eq!(field.state, FieldState::Differ);
    assert!(field.field.contains(&guid(3).to_string()), "{field:?}");
    assert_eq!(field.original.as_deref(), Some("`crate_3`"));
    assert_eq!(field.first.as_deref(), Some("`third of one`"));
    assert_eq!(field.second.as_deref(), Some("`third of two`"));
    assert_eq!(seen.count(FieldState::First), 1);
    assert_eq!(seen.count(FieldState::Second), 1);
    let other = key(&bench.game, YARD, 0);
    let error = bench.mods.compare(&bench.game, &other, "one", "two");
    assert!(error.unwrap_err().to_string().contains("they share"));
}

#[test]
fn a_patch_gives_each_disputed_element_its_side_in_either_order() {
    let mut bench = Bench::new();
    let pristine = snapshot(bench.dir.path());
    two_deltas(&mut bench);
    let disputes = bench.mods.disputes(&bench.game, "one", "two").unwrap();
    assert_eq!((disputes.places.len(), disputes.merged.len()), (1, 0));
    let place = disputes.places[0].place.clone();
    assert!(place.contains(&format!("#object {}", guid(3))), "{place}");

    // The side of the later mod is there already; no side is an error, and
    // so are a place and a mod that are not in question.
    let refused = |choices: &Choices| {
        let out = bench.temp.path().join("none.zip");
        let info = info("patch", "1.0.0");
        let done = bench
            .mods
            .reconcile(&bench.game, "one", "two", choices, &info, &out);
        assert!(!out.exists());
        done.unwrap_err().to_string()
    };
    let text = refused(&Choices::default());
    assert!(
        text.contains("no side yet") && text.contains(&place),
        "{text}"
    );
    assert!(refused(&prefer("three")).contains("neither of the mods"));
    let mut wrong = prefer("one");
    wrong.places.insert("nothing".into(), "one".into());
    assert!(refused(&wrong).contains("do not disagree about nothing"));

    let mut choices = Choices::default();
    let (at, id) = Choices::parse(&format!("{place}=one")).unwrap();
    choices.places.insert(at, id);
    let done = bench.reconcile(&choices).unwrap();
    assert_eq!(done.settled, [(place, "one".to_owned())]);
    assert!(done.notes.is_empty(), "{:?}", done.notes);
    assert!(done.manifest.resources[0].is_delta());
    let all = ["own of one", "own of two", "third of one"];
    bench.apply();
    assert_eq!(names(&bench.game), all);
    let conflicts = bench.mods.conflicts(&bench.game, true).unwrap();
    assert_eq!(conflicts.len(), 1, "{conflicts:?}");
    assert_eq!(conflicts[0].settled_by.as_deref(), Some("patch"));

    bench.mods.move_mod("two", 0).unwrap();
    assert!(bench.mods.check(&bench.game).unwrap().is_empty());
    bench.apply();
    assert_eq!(names(&bench.game), all);
    bench.mods.unapply(&bench.game, false).unwrap();
    assert_eq!(snapshot(bench.dir.path()), pristine);
}

#[test]
fn the_side_of_the_later_mod_holds_when_the_order_changes() {
    let mut bench = Bench::new();
    two_deltas(&mut bench);
    bench.reconcile(&prefer("two")).unwrap();
    bench.mods.move_mod("two", 0).unwrap();
    bench.apply();
    assert_eq!(
        names(&bench.game),
        ["own of one", "own of two", "third of two"]
    );
}

/// The objects two mods add stand in the order of the mods; the patch is a
/// delta all the same, and fits both orders.
#[test]
fn a_patch_for_mods_that_add_objects_is_a_delta_for_either_order() {
    let mut bench = Bench::new();
    for (id, own) in [("one", 21), ("two", 22)] {
        bench.install(id, (YARD, YARD_SIMGROUP), false, |data| {
            edit_group(data, |group| {
                add_crate(group, own);
                name(group, 3, &format!("third of {id}"));
            })
        });
    }
    let done = bench.reconcile(&prefer("one")).unwrap();
    assert!(done.manifest.resources[0].is_delta(), "{done:?}");
    for turned in [false, true] {
        if turned {
            bench.mods.move_mod("two", 0).unwrap();
            assert!(bench.mods.check(&bench.game).unwrap().is_empty());
        }
        bench.apply();
        assert_eq!(names(&bench.game)[2], "third of one");
        let group = SimGroup::parse(&game_data(&bench.game, YARD, YARD_SIMGROUP)).unwrap();
        assert!(has(&group, 21) && has(&group, 22));
    }
}

#[test]
fn an_object_one_mod_removes_and_the_other_changes_is_one_dispute() {
    for (choice, third) in [("one", "gone"), ("two", "third of two")] {
        let mut bench = Bench::new();
        bench.install("one", (YARD, YARD_SIMGROUP), false, |data| {
            edit_group(data, |group| {
                let at = object(group, 3);
                group.remove_object(at).unwrap();
            })
        });
        bench.install("two", (YARD, YARD_SIMGROUP), false, |data| {
            edit_group(data, |group| name(group, 3, "third of two"))
        });
        let yard = key(&bench.game, YARD, YARD_SIMGROUP);
        let seen = bench
            .mods
            .compare(&bench.game, &yard, "one", "two")
            .unwrap();
        assert_eq!(seen.fields.len(), 1, "{seen:?}");
        assert_eq!(seen.fields[0].first.as_deref(), Some("removed"));
        assert!(seen.differs());
        let out = bench.temp.path().join("patch.zip");
        let info = info("patch", "1.0.0");
        let done = bench
            .mods
            .reconcile(&bench.game, "one", "two", &prefer(choice), &info, &out);
        if choice == "one" {
            // The object is gone in either order: nothing to add to that.
            let error = done.unwrap_err().to_string();
            assert!(error.contains("already has every chosen side"), "{error}");
            continue;
        }
        done.unwrap();
        bench.mods.install_file(&bench.game, &out, true).unwrap();
        bench.apply();
        assert_eq!(names(&bench.game)[2], third);
    }
}

#[test]
fn a_patch_brings_back_what_a_whole_resource_replaced() {
    let mut bench = Bench::new();
    let strings =
        |data: &[u8], text: &str, own: u32| edit_table(data, |table| set_text(table, own, text));
    bench.install("one", (LEVEL, STRINGS), true, |d| {
        strings(d, "of one", 0x101)
    });
    bench.install("two", (LEVEL, STRINGS), true, |d| {
        strings(d, "of two", 0x102)
    });
    let table = key(&bench.game, LEVEL, STRINGS);
    let disputes = bench.mods.disputes(&bench.game, "one", "two").unwrap();
    assert!(disputes.places.is_empty());
    assert_eq!(disputes.merged, [table]);
    let done = bench.reconcile(&Choices::default()).unwrap();
    assert!(done.notes[0].contains("make it again when their order"));
    bench.apply();
    let now = StringTable::parse(&game_data(&bench.game, LEVEL, STRINGS)).unwrap();
    let text = |hash| now.strings[0][now.find(hash).unwrap()].clone();
    assert_eq!([text(0x101), text(0x102)], ["of one", "of two"]);
}

#[test]
fn a_resource_without_elements_goes_to_one_side() {
    let mut bench = Bench::new();
    let write = |at: usize, value: u8| {
        move |data: &[u8]| {
            let mut data = data.to_vec();
            data[at] = value;
            data[0x20] = value;
            data
        }
    };
    let pristine = game_data(&bench.game, LEVEL, 3);
    bench.install("one", (LEVEL, 3), false, write(0x10, 0xaa));
    bench.install("two", (LEVEL, 3), false, write(0x18, 0xbb));
    let mesh = key(&bench.game, LEVEL, 3);
    let seen = bench
        .mods
        .compare(&bench.game, &mesh, "two", "one")
        .unwrap();
    assert_eq!(seen.by, ComparedBy::Bytes);
    let states: Vec<(&str, FieldState)> = seen
        .fields
        .iter()
        .map(|f| (f.field.as_str(), f.state))
        .collect();
    assert_eq!(
        states,
        [
            ("bytes 0x20..0x24", FieldState::Differ),
            ("bytes 0x10..0x14", FieldState::Second),
            ("bytes 0x18..0x1c", FieldState::First),
        ]
    );
    let disputes = bench.mods.disputes(&bench.game, "one", "two").unwrap();
    assert_eq!(disputes.places[0].place, mesh.to_string());
    assert_eq!(disputes.places[0].lost_with_it, 2);
    bench.reconcile(&prefer("one")).unwrap();
    bench.apply();
    assert_eq!(
        game_data(&bench.game, LEVEL, 3),
        write(0x10, 0xaa)(&pristine)
    );
}

#[test]
fn a_removal_and_a_change_are_settled_either_way() {
    for (first_removes, choice) in [(true, "one"), (false, "one"), (true, "two"), (false, "two")] {
        let mut bench = Bench::new();
        let mesh = key(&bench.game, LEVEL, 3);
        let remove = |bench: &mut Bench, id: &str| {
            let dir = bench.temp.path().join(format!("ws-{id}"));
            let mut ws = Workspace::create(dir, &bench.game).unwrap();
            ws.remove_resources(&bench.game, "Remove", std::slice::from_ref(&mesh))
                .unwrap();
            let file = build(&ws, bench.temp.path(), id, false);
            bench.mods.install_file(&bench.game, &file, true).unwrap();
        };
        let change = |bench: &mut Bench, id: &str| {
            bench.install(id, (LEVEL, 3), false, |data| {
                let mut data = data.to_vec();
                data[0x20] = 0xcc;
                data
            });
        };
        if first_removes {
            remove(&mut bench, "one");
            change(&mut bench, "two");
        } else {
            change(&mut bench, "one");
            remove(&mut bench, "two");
        }
        let out = bench.temp.path().join("patch.zip");
        let info = info("patch", "1.0.0");
        let done = bench
            .mods
            .reconcile(&bench.game, "one", "two", &prefer(choice), &info, &out);
        if choice == "one" {
            done.unwrap();
            bench.mods.install_file(&bench.game, &out, true).unwrap();
            assert!(bench.mods.check(&bench.game).unwrap().is_empty());
        } else {
            assert!(done.is_err(), "the later mod wins as it is");
        }
        bench.apply();
        let gone = first_removes == (choice == "one");
        let file = bench.game.open_stream(stream(&bench.game, LEVEL)).unwrap();
        assert_eq!(mesh.find_in(file.layout()).is_none(), gone);
    }
}

#[test]
fn what_no_patch_can_settle_is_said() {
    let mut bench = Bench::new();
    for id in ["one", "two"] {
        bench.install(id, (LEVEL, STRINGS), false, |data| {
            edit_table(data, |table| {
                table.insert(0x7777, &[format!("of {id}")]).unwrap();
            })
        });
    }
    let error = bench.mods.disputes(&bench.game, "one", "two").unwrap_err();
    let text = error.to_string();
    assert!(
        text.contains("Only one of the mods can be used") && text.contains("7777"),
        "{text}"
    );
    // The two are compared all the same.
    let table = key(&bench.game, LEVEL, STRINGS);
    let seen = bench
        .mods
        .compare(&bench.game, &table, "one", "two")
        .unwrap();
    assert!(seen.fields[0].first.as_deref().unwrap().contains("of one"));
    assert!(seen.differs());
}
