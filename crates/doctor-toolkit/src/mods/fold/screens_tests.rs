//! Menus, HUD elements, screens and texts of several mods in one interface.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::super::compare::{ComparedBy, FieldState};
use super::super::manager::ModApplyOptions;
use super::super::package::ModArchive;
use super::super::reconcile::Choices;
use super::super::*;
use super::tests::info;
use crate::game::ResourceIndex;
use crate::hash::sdbm;
use crate::resource::flash::Flash;
use crate::screens::recipes::menu_items;
use crate::screens::request::Request;
use crate::screens::{find, request};
use crate::testing;
use crate::workspace::tests::snapshot;

const APX: u32 = sdbm(b"apx");

struct Bench {
    dir: tempfile::TempDir,
    temp: tempfile::TempDir,
    game: GameInstance,
    index: ResourceIndex,
    mods: ModManager,
}

impl Bench {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        testing::write_game(dir.path()).unwrap();
        testing::write_languages(dir.path()).unwrap();
        testing::write_extra_streams(dir.path()).unwrap();
        testing::write_interface(dir.path()).unwrap();
        let game = GameInstance::open(dir.path()).unwrap();
        let (index, errors) = game.build_index(|_| {});
        assert!(errors.is_empty(), "{errors:?}");
        let mods = ModManager::open(&game).unwrap();
        Self {
            dir,
            temp: tempfile::tempdir().unwrap(),
            game,
            index,
            mods,
        }
    }

    /// A mod that does `requests` with the interface.
    fn build(&self, id: &str, requests: &Value) -> PathBuf {
        let mut ws =
            Workspace::for_game(&self.game, Some(&self.temp.path().join(format!("ws-{id}"))))
                .unwrap();
        let requests: Vec<Request> = serde_json::from_value(requests.clone()).unwrap();
        for request in &requests {
            request::run(&self.game, &mut ws, &self.index, request, None).unwrap();
        }
        let out = self.temp.path().join(format!("{id}.zip"));
        let report = build_from_workspace(&ws, &info(id, "1.0"), None, None, &out).unwrap();
        let whole = |n: &&String| n.contains("is in the mod whole") && n.contains(":apx:");
        assert_eq!(report.notes.iter().find(whole), None);
        assert_eq!(report.format_version, SHARED_VERSION);
        out
    }

    fn install(&mut self, id: &str, requests: &Value) -> PathBuf {
        let file = self.build(id, requests);
        self.mods.install_file(&self.game, &file, true).unwrap();
        file
    }

    fn apply(&mut self) {
        self.mods
            .apply(&self.game, ModApplyOptions::default())
            .unwrap();
    }

    /// The movie `title` as the game files have it.
    fn flash(&self, title: &str) -> Option<Flash> {
        let game = GameInstance::open(self.dir.path()).unwrap();
        let (index, _) = game.build_index(|_| {});
        let ws = Workspace::for_game(&game, Some(&self.temp.path().join("ws-look"))).unwrap();
        let movie = find(&game, &ws, &index, None, title).ok()?;
        let flash = movie.open(&game, &ws).unwrap();
        flash.verify().unwrap();
        Some(flash)
    }

    fn scripts(&self, title: &str) -> String {
        let flash = self.flash(title).unwrap();
        (flash.scripts().unwrap().iter())
            .map(|s| flash.script_text(s.code).unwrap().text)
            .collect()
    }

    fn keys(&self, first: &str, second: &str) -> Vec<ResourceKey> {
        let mut keys = self.mods.shared_keys(first, second).unwrap();
        keys.retain(|k| k.type_id == APX);
        keys
    }

    /// Conflicts of the interface files as `(mods, elements)`. The movie of
    /// the menu both mods add is the same data.
    fn conflicts(&self) -> Vec<(Vec<String>, Vec<String>)> {
        (self.mods.conflicts(&self.game, true).unwrap().into_iter())
            .filter(|c| c.key.type_id == APX && !c.same_data)
            .map(|c| (c.mods, c.elements))
            .collect()
    }
}

fn menu(text: &str, open: &str) -> Value {
    json!({"do": "menu_item", "text": text, "action": {"open": open}})
}

fn hud(name: &str, y: i32, message: &str) -> Value {
    json!({"do": "hud_element", "name": name, "label": name, "x": 20, "y": y,
           "background": "#80000000",
           "shows": {"counter": {"changes": [{"message": message, "by": 1}]}}})
}

fn screen(tag: &str, message: &str) -> Value {
    json!({"do": "screen", "tag": tag, "heading": tag, "message": message,
           "buttons": [{"text": "Back", "action": "close"}]})
}

fn words(name: &str, text: &str) -> Value {
    json!({"do": "words", "movie": "hud", "what": "money.value", "name": name,
           "words": {"en": text}})
}

#[test]
fn menu_items_hud_elements_and_screens_of_two_mods_are_together() {
    let mut bench = Bench::new();
    let pristine = snapshot(bench.dir.path());
    let one = json!([
        menu("Shop", "shop"),
        hud("lives", 100, "a_life"),
        screen("shop", "open_shop"),
        words("my_money", "Cash")
    ]);
    let two = json!([
        hud("score", 130, "a_point"),
        screen("help", "open_help"),
        menu("Help", "help")
    ]);
    bench.install("one", &one);
    bench.apply();
    let alone = snapshot(bench.dir.path());
    bench.install("two", &two);
    for order in [["one", "two"], ["two", "one"]] {
        bench.mods.move_mod(order[0], 0).unwrap();
        assert!(bench.mods.check(&bench.game).unwrap().is_empty());
        assert_eq!(bench.conflicts(), []);
        bench.apply();
        assert_eq!(menu_items(&bench.flash("basescreen").unwrap()), 2);
        let base = bench.scripts("basescreen");
        for part in ["Shop", "Help", "mFileMap.shop", "mFileMap.help"] {
            assert!(base.contains(part), "{order:?}: {part}");
        }
        let hud = bench.flash("hud").unwrap();
        for name in ["lives", "score", "money"] {
            hud.resolve(&name.into()).unwrap();
        }
        let scripts = bench.scripts("hud");
        for part in ["lives_tick", "score_tick", "shop_show", "help_show"] {
            assert!(scripts.contains(part), "{order:?}: {part}");
        }
        for title in ["doctormenu", "screen_shop", "screen_help"] {
            assert!(bench.flash(title).is_some(), "{title}");
        }
    }
    let keys = bench.keys("one", "two");
    assert_eq!(
        keys.len(),
        3,
        "the base movie, the HUD and the menu: {keys:?}"
    );
    for key in &keys {
        let found = bench.mods.compare(&bench.game, key, "one", "two").unwrap();
        assert!(!found.differs(), "{found:?}");
    }
    // One without the other: the files are as if that was the only one.
    bench.mods.set_enabled("two", false).unwrap();
    bench.apply();
    assert_eq!(snapshot(bench.dir.path()), alone);
    bench.mods.unapply(&bench.game, false).unwrap();
    assert_eq!(snapshot(bench.dir.path()), pristine);
}

#[test]
fn a_name_two_mods_use_is_named_by_compare_and_conflicts() {
    let mut bench = Bench::new();
    bench.install(
        "one",
        &json!([hud("lives", 100, "a_life"), menu("Shop", "shp1")]),
    );
    bench.install(
        "two",
        &json!([hud("lives", 130, "a_point"), menu("Shop", "shp2")]),
    );
    let keys = bench.keys("one", "two");
    let mut named = Vec::new();
    for key in &keys {
        let found = bench.mods.compare(&bench.game, key, "one", "two").unwrap();
        if found.differs() {
            assert_eq!(found.by, ComparedBy::Elements);
            named.extend(
                (found.fields.into_iter())
                    .filter(|f| f.state == FieldState::Differ)
                    .map(|f| f.field),
            );
        }
    }
    named.sort();
    assert_eq!(named, ["`lives`", "menu item \"Shop\""]);
    let conflicts = bench.conflicts();
    let mut elements: Vec<&String> = conflicts.iter().flat_map(|c| &c.1).collect();
    elements.sort();
    assert!(
        conflicts.iter().all(|c| c.0 == ["one", "two"]),
        "{conflicts:?}"
    );
    assert!(elements[0].starts_with("`lives`: the other mod has it already"));
    assert!(elements[1].starts_with("menu item \"Shop\": another mod has an item"));
    // The element left out is told by the check too.
    let issues = bench.mods.check(&bench.game).unwrap();
    let left_out = issues.iter().any(|i| {
        i.mod_id == "two"
            && matches!(&i.problem, manager::Problem::OperationsSkipped { skipped, .. }
                if skipped[0].contains("`lives`"))
    });
    assert!(left_out, "{issues:?}");
    bench.apply();
    assert_eq!(
        bench.scripts("hud").matches("function lives_tick").count(),
        1
    );
    assert_eq!(menu_items(&bench.flash("basescreen").unwrap()), 2);

    // A patch settles it for the side that was left out.
    let out = bench.temp.path().join("patch.zip");
    let choices = Choices {
        prefer: Some("two".into()),
        ..Choices::default()
    };
    let patch = info("patch", "1.0.0");
    let done = (bench.mods)
        .reconcile(&bench.game, "one", "two", &choices, &patch, &out)
        .unwrap();
    // It has the movie whole and says where the other mods have to stand.
    let told = |n: &String| n.contains("put those mods below the patch");
    assert!(done.notes.iter().any(told), "{:?}", done.notes);
    bench.mods.install_file(&bench.game, &out, true).unwrap();
    bench.apply();
    let lives = bench.flash("hud").unwrap();
    let depth = lives.depth_of(0, "lives").unwrap();
    assert_eq!(lives.placements(0, depth).unwrap()[0].2.matrix[5], 130.0);
    bench.install("three", &json!([hud("score", 160, "a_goal")]));
    bench.apply();
    let all = bench.flash("hud").unwrap();
    all.resolve(&"score".into()).unwrap();
    let depth = all.depth_of(0, "lives").unwrap();
    assert_eq!(all.placements(0, depth).unwrap()[0].2.matrix[5], 130.0);
}

#[test]
fn an_edit_that_was_tampered_with_is_left_out_and_listed() {
    let mut bench = Bench::new();
    let file = bench.build(
        "one",
        &json!([menu("Shop", "shop"), hud("lives", 9, "a_life")]),
    );
    let mut archive = ModArchive::open(&file).unwrap();
    let entry = (archive.manifest().resources.iter())
        .find(|r| r.key.type_id == APX && r.is_delta())
        .cloned()
        .unwrap();
    let document = archive.read_payload(&entry.payload).unwrap();
    let base = testing_base(&bench, &entry.key);
    let mut document: Value = serde_json::from_slice(&document).unwrap();
    document["ops"][0]["edits"][0]["edit"]["clip"] = json!("elsewhere");
    let bytes = serde_json::to_vec(&document).unwrap();
    let applied = crate::resource::delta::apply_resource(APX, &bytes, &base).unwrap();
    assert_eq!(applied.skipped.len(), 1);
    assert!(applied.skipped[0].reason.contains("elsewhere"));
    assert_eq!(applied.data, base);
    bench.mods.install_file(&bench.game, &file, true).unwrap();
}

fn testing_base(bench: &Bench, key: &ResourceKey) -> Vec<u8> {
    let path: &Path = &bench.temp.path().join("ws-base");
    let ws = Workspace::for_game(&bench.game, Some(path)).unwrap();
    let movies = crate::screens::movies(&bench.game, &ws, &bench.index);
    let movie = movies.iter().find(|m| m.key == *key).unwrap();
    movie.data(&bench.game, &ws).unwrap()
}
