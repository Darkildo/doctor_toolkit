//! New conversations of several mods: each adds lines to the one table of
//! speech events, to the voice of the character and to a speech bank.

use std::path::{Path, PathBuf};

use super::super::manager::ModApplyOptions;
use super::super::*;
use super::tests::info;
use crate::dialogue::create::{Script, create};
use crate::dialogue::{Catalog, load};
use crate::hash::sdbm;
use crate::testing::{self, dialogue as mini};
use crate::voice;
use crate::workspace::tests::snapshot;

/// A mod with one new conversation and the speech events of its two lines.
fn conversation(game: &GameInstance, temp: &Path, id: &str) -> (PathBuf, Vec<String>) {
    let script: Script = serde_json::from_value(serde_json::json!({
        "name": id,
        "clips": "00c0ffee",
        "nodes": [
            {"id": "hello", "who": "npc", "say": format!("I am of {id}.")},
            {"id": "menu", "options": [
                {"text": "Go on", "to": "more"}, {"text": "Bye", "to": "end"},
            ]},
            {"id": "more", "who": "npc", "say": format!("More of {id}."), "result": 1, "next": "end"},
        ],
        "start": {"group": "gf2/globals_global#4", "message": format!("{id}_spawned"),
                  "npc": mini::CHARACTER.to_string(), "results": [format!("{id}_done")]},
    }))
    .unwrap();
    let catalog = Catalog::build(game, &|_, _| {}).unwrap();
    let index = game.build_index(|_| {}).0;
    let mut ws = Workspace::for_game(game, Some(&temp.join(format!("ws-{id}")))).unwrap();
    let made = create(game, &index, &mut ws, &catalog, &script, &|_| false).unwrap();
    let events: Vec<String> = made.recorded.lines.into_iter().map(|l| l.0).collect();
    assert_eq!(events.len(), 2);
    let out = temp.join(format!("{id}.zip"));
    let report = build_from_workspace(&ws, &info(id, "1.0"), None, None, &out).unwrap();
    assert_eq!(report.format_version, SHARED_VERSION);
    // The strings of the miniature game are less than a delta of them.
    let whole = |n: &&String| n.contains("is in the mod whole") && !n.contains(":lh2:");
    assert_eq!(report.notes.iter().find(whole), None);
    (out, events)
}

#[test]
fn new_conversations_of_two_mods_are_together_in_any_order() {
    let dir = tempfile::tempdir().unwrap();
    testing::write_game(dir.path()).unwrap();
    mini::write_dialogues(dir.path()).unwrap();
    let pristine = snapshot(dir.path());
    let game = GameInstance::open(dir.path()).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let names = ["doctor_one", "doctor_two"];
    let made = names.map(|id| conversation(&game, temp.path(), id));
    let mut mods = ModManager::open(&game).unwrap();
    for (file, _) in &made {
        mods.install_file(&game, file, true).unwrap();
    }
    for order in [names, [names[1], names[0]]] {
        for (k, id) in order.iter().enumerate() {
            mods.move_mod(id, k).unwrap();
        }
        assert!(mods.check(&game).unwrap().is_empty(), "{order:?}");
        let mut conflicts = mods.conflicts(&game, true).unwrap();
        conflicts.retain(|c| c.key.type_id != sdbm(b"lh2"));
        assert!(conflicts.is_empty(), "{order:?}: {conflicts:?}");
        mods.apply(&game, ModApplyOptions::default()).unwrap();

        let now = GameInstance::open(dir.path()).unwrap();
        let catalog = Catalog::build(&now, &|_, _| {}).unwrap();
        let ws = Workspace::for_game(&now, Some(&temp.path().join("ws-empty"))).unwrap();
        let table = voice::event_table(&now, &ws).unwrap().1;
        assert_eq!(table.validate(), Vec::<String>::new());
        for (id, (_, events)) in names.iter().zip(&made) {
            let dialogue = catalog.find(id).unwrap();
            let tree = load(&now, None, dialogue).unwrap();
            assert_eq!(catalog.usages_of(dialogue).len(), 1, "{id}");
            for event in events {
                let hash = crate::resource::chv::event_hash(event);
                assert!(
                    tree.nodes
                        .iter()
                        .any(|n| n.payload.iter().flatten().any(|&w| w == hash))
                );
                assert!(table.events.iter().any(|e| e.hash == hash), "{event}");
                // The voice has the line, and a bank its sound.
                assert_eq!(catalog.lines(hash).len(), 1, "{event}");
            }
        }
    }
    mods.unapply(&game, false).unwrap();
    assert_eq!(snapshot(dir.path()), pristine);
}
