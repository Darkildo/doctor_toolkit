//! Edits of one movie by several mods, on movies made here.

use serde_json::{Value, json};

use super::super::super::{Applied, Delta, apply_resource, exact};
use super::super::{Op, apply as apply_delta};
use super::*;
use crate::testing::{PORTRAIT, portraits};

const APX: u32 = crate::hash::sdbm(b"apx");

/// The movie of the game: a clip with a text, scripts, a frame with a name.
fn game() -> Vec<u8> {
    let mut flash = Flash::empty("hud", 2).unwrap();
    let edits = json!([
        {"op": "clip", "export": "money", "at": {"name": "money", "x": 30, "y": 12}},
        {"op": "text", "at": {"clip": "money", "name": "value"}, "text": "$yes", "size": [80, 20]},
        {"op": "box", "at": {"depth": 9}, "size": [4, 4]},
        {"op": "script", "code": "function Show() { money._visible = true; }"},
        {"op": "script", "code": "ready = 1;"}
    ]);
    make(&mut flash, &edits);
    // The game has no journal.
    forget(&flash.to_bytes().unwrap())
}

/// `data` without what the movie remembers of its edits.
fn forget(data: &[u8]) -> Vec<u8> {
    let mut file = AptFile::parse(data).unwrap();
    let mut cons = file.block(*b"cons").unwrap().data.clone();
    if let Some(at) = cons.windows(14).position(|w| w == b"Doctor edits 1") {
        cons.truncate(at);
    }
    file.set_block(*b"cons", cons).unwrap();
    file.to_bytes().unwrap()
}

fn make(flash: &mut Flash, edits: &Value) {
    let edits: Vec<Edit> = serde_json::from_value(edits.clone()).unwrap();
    for edit in &edits {
        flash.apply(edit, &mut |name| Ok(pixels(name))).unwrap();
    }
}

/// A picture of 4×4 by the first letter of its name.
fn pixels(name: &str) -> Pixels {
    Pixels {
        width: 4,
        height: 4,
        data: vec![name.as_bytes()[0]; 16],
    }
}

/// `base` with these edits, each written on its own, as the editor does.
fn edited(base: &[u8], edits: &Value) -> Vec<u8> {
    let mut data = base.to_vec();
    for edit in edits.as_array().unwrap() {
        let mut flash = Flash::parse(&data).unwrap();
        make(&mut flash, &json!([edit]));
        data = flash.to_bytes().unwrap();
    }
    data
}

/// The document of the mod that makes `mine` of `base`.
fn made(base: &[u8], mine: &[u8]) -> Vec<u8> {
    exact(APX, base, mine).unwrap().expect("a delta")
}

fn document(edits: &Value) -> Vec<u8> {
    let base = game();
    made(&base, &edited(&base, edits))
}

fn on(document: &[u8], base: &[u8]) -> Applied {
    let applied = apply_resource(APX, document, base).unwrap();
    Flash::parse(&applied.data).unwrap().verify().unwrap();
    applied
}

/// Applies the documents one after another; nothing may be left out.
fn all(documents: &[&[u8]]) -> Vec<u8> {
    documents.iter().fold(game(), |data, document| {
        let applied = on(document, &data);
        assert_eq!((applied.skipped, applied.conflicts), (vec![], vec![]));
        applied.data
    })
}

fn targets(document: &[u8]) -> Vec<String> {
    Delta::parse(document).unwrap().targets()
}

fn scripts(data: &[u8]) -> String {
    let flash = Flash::parse(data).unwrap();
    (flash.scripts().unwrap().iter())
        .map(|s| flash.script_text(s.code).unwrap().text)
        .collect()
}

fn element(name: &str, x: i32) -> Value {
    json!([
        {"op": "clip", "export": format!("{name}_clip"), "at": {"name": name, "x": x}},
        {"op": "box", "at": {"clip": format!("{name}_clip")}, "size": [50, 20]},
        {"op": "text", "at": {"clip": format!("{name}_clip")}, "variable": "shown", "size": [50, 20]},
        {"op": "script", "clip": format!("{name}_clip"), "code": format!("_parent.{name}_tick();")},
        {"op": "script", "code": format!(
            "var {name}_count = 0;\nvar {name}_show = Show;\nShow = function () {{ {name}_count = {name}_count + 1; {name}_show(); }};\nfunction {name}_tick() {{ {name}.shown = {name}_count; }}"
        )}
    ])
}

fn item(text: &str, run: &str) -> Value {
    json!([{"op": "script", "code": format!(
        "if (dm_items == undefined) {{ dm_items = []; mFileMap.dmnu = {{ mFile: \"doctormenu\" }}; }}\ndm_items[dm_items.length] = {{ text: \"{text}\", run: function () {{ {run} }} }};"
    )}])
}

fn joined(lists: &[Value]) -> Value {
    lists
        .iter()
        .flat_map(|l| l.as_array().unwrap().clone())
        .collect()
}

#[test]
fn each_thing_a_mod_adds_is_one_operation() {
    let mine = joined(&[
        element("lives", 10),
        item("Shop", "a();"),
        element("score", 90),
        json!([
            {"op": "move", "what": "money", "x": 5},
            {"op": "set_text", "what": "money.value", "text": "$cash"},
            {"op": "box", "at": {}, "size": [9, 9]}
        ]),
    ]);
    let document = document(&mine);
    let mut names = targets(&document);
    let last = names.pop().unwrap();
    assert_eq!(
        names,
        [
            "`lives`",
            "menu item \"Shop\"",
            "`score`",
            "`money`, x",
            "`money.value`, text"
        ]
    );
    assert!(last.starts_with("new box "), "{last}");
    // Nothing in it is a number of the author.
    let text = String::from_utf8(document.clone()).unwrap();
    assert!(!text.contains("\"made\"") && !text.contains("\"base\""));
    let names = Delta::parse(&document).unwrap().names();
    assert_eq!(
        names[0],
        [
            "`lives`",
            "`lives_clip`",
            "`lives_tick`",
            "`lives_count`",
            "`lives_show`"
        ]
    );
}

#[test]
fn two_mods_are_together_in_any_order_and_apart_again() {
    let base = game();
    let one = document(&joined(&[element("lives", 10), item("Shop", "a();")]));
    let two = document(&joined(&[item("Map", "b();"), element("score", 90)]));
    for (first, second) in [(&one, &two), (&two, &one)] {
        let both = all(&[first, second]);
        let flash = Flash::parse(&both).unwrap();
        for name in ["lives", "score", "money"] {
            assert!(flash.resolve(&name.into()).is_ok(), "{name}");
        }
        let text = scripts(&both);
        for part in ["Shop", "Map", "lives_tick", "score_tick"] {
            assert!(text.contains(part), "{part}: {text}");
        }
        // What a mod gives does not depend on the other: again, they are
        // there and nothing is doubled.
        assert_eq!(all(&[first, second, first]), both);
        assert_eq!(on(second, &both).data, both);
    }
    assert_eq!(on(&one, &base).data, all(&[&one]));
}

#[test]
fn one_name_for_two_things_is_named_and_the_first_stays() {
    let mut other = element("lives", 200);
    other[1]["size"] = json!([70, 20]);
    let one = document(&joined(&[element("lives", 10), item("Shop", "a();")]));
    let two = document(&joined(&[other, item("Map", "b();")]));
    let alone = all(&[&one]);
    let both = on(&two, &alone);
    assert_eq!((both.applied, both.skipped.len()), (1, 1));
    assert_eq!(both.skipped[0].target, "`lives`");
    assert_eq!(both.conflicts.len(), 1);
    assert_eq!(both.conflicts[0].target, "`lives`");
    let text = scripts(&both.data);
    assert_eq!(text.matches("function lives_tick").count(), 1);
    assert!(text.contains("Map"));
    // One name in two kinds of things.
    for other in [
        json!([{"op": "script", "code": "function lives_tick() { x(); }"}]),
        json!([{"op": "clip", "export": "lives_clip"}]),
        json!([{"op": "script", "code": "function Lives_Tick() { x(); }"}]),
        json!([{"op": "box", "at": {"name": "lives"}, "size": [1, 1]}]),
        json!([{"op": "script", "code": "var lives_count = 5; while (lives_count > 1) { lives_count--; }"}]),
    ] {
        let both = on(&document(&other), &alone);
        assert_eq!((both.applied, both.conflicts.len()), (0, 1), "{other}");
        assert_eq!(both.data, alone);
    }
}

#[test]
fn a_function_of_the_game_may_be_replaced_twice() {
    let replace = |n: u32| {
        document(
            &json!([{"op": "script", "code": format!("function Show() {{ money._x = {n}; }}")}]),
        )
    };
    let both = on(&replace(2), &all(&[&replace(1)]));
    assert_eq!((both.applied, both.skipped.len()), (1, 0));
    assert_eq!(both.conflicts[0].target, "`Show`");
    // Variables a script is done with are nobody's.
    let passing = |text: &str| {
        document(
            &json!([{"op": "script", "code": format!("var n = 0; while (n < 3) {{ n++; }} trace(\"{text}\");")}]),
        )
    };
    all(&[&passing("a"), &passing("b")]);
}

#[test]
fn one_thing_set_twice_is_that_of_the_later() {
    let set = |x: i32, text: &str, code: &str| {
        document(&json!([
            {"op": "move", "what": "money", "x": x},
            {"op": "set_text", "what": "money.value", "text": text},
            {"op": "script", "first": true, "code": format!("trace(\"{text}\");")},
            {"op": "replace_script", "number": 3, "code": code}
        ]))
    };
    let first = set(1, "one", "ready = 11;");
    let second = set(2, "two", "ready = 22;");
    let both = on(&second, &all(&[&first]));
    assert_eq!(both.skipped, []);
    let named: Vec<&str> = both.conflicts.iter().map(|n| n.target.as_str()).collect();
    assert_eq!(
        named,
        ["`money`, x", "`money.value`, text", "script 2 of frame 1"]
    );
    let text = scripts(&both.data);
    assert!(
        text.contains("ready = 22") && !text.contains("ready = 11"),
        "{text}"
    );
    assert_eq!(text.matches("trace").count(), 2);
    assert_eq!(text.matches("function Show").count(), 1);
    // The same value is no conflict, and another field is not either.
    all(&[&first, &first]);
    let y = document(&json!([{"op": "move", "what": "money", "y": 7}]));
    all(&[&first, &y]);
    // What was taken away cannot be moved; it can be taken away after.
    let gone = document(&json!([{"op": "remove", "what": "money"}]));
    let both = on(&y, &all(&[&gone]));
    assert_eq!((both.applied, both.skipped.len()), (0, 1));
    assert_eq!(both.conflicts[0].target, "`money`");
    let both = on(&gone, &all(&[&y]));
    assert_eq!((both.applied, both.conflicts.len()), (1, 1));
    all(&[&gone, &gone]);
    // Items of one text that do different things are both there.
    let (a, b) = (
        document(&item("Shop", "a();")),
        document(&item("Shop", "b();")),
    );
    let both = on(&b, &all(&[&a]));
    assert_eq!((both.applied, both.conflicts.len()), (1, 1));
    assert_eq!(both.conflicts[0].target, "menu item \"Shop\"");
    assert_eq!(scripts(&both.data).matches("text: \"Shop\"").count(), 2);
}

#[test]
fn numbers_move_with_what_others_added() {
    // Everything by number: a clip without a name, a depth, an added frame.
    let base = game();
    let flash = Flash::parse(&base).unwrap();
    let clip = flash.character_count().unwrap();
    let mine = json!([
        {"op": "clip", "at": {"depth": 9_000}},
        {"op": "box", "at": {"clip": clip.to_string()}, "size": [7, 7]},
        {"op": "text", "at": {"clip": clip.to_string(), "name": "inner"}, "text": "mine", "size": [7, 7]},
        {"op": "move", "what": "#9000", "x": 44},
        {"op": "frames", "add": 2},
        {"op": "label", "frame": 3, "name": "third"},
        {"op": "script", "frame": 3, "code": "stop();"}
    ]);
    let mine = document(&mine);
    let other = document(&json!([
        {"op": "text", "at": {"depth": 9_000}, "text": "other", "size": [5, 5]},
        {"op": "picture", "at": {}, "image": "p"},
        {"op": "frames", "add": 1},
        {"op": "label", "frame": 3, "name": "first"}
    ]));
    let both = on(&mine, &all(&[&other]));
    assert_eq!(both.skipped, []);
    assert_eq!(both.conflicts.len(), 1, "{:?}", both.conflicts);
    assert_eq!(both.conflicts[0].target, "depth 9000");
    let flash = Flash::parse(&both.data).unwrap();
    let characters = flash.characters().unwrap();
    let root = characters[0].as_ref().unwrap().frames().unwrap();
    let labels: Vec<Option<&str>> = root.iter().map(|f| f.label()).collect();
    assert_eq!(labels, [None, None, Some("first"), Some("third"), None]);
    let placed = flash.placements(0, 9_002).unwrap();
    assert_eq!(placed[0].2.matrix[4], 44.0);
    let id = placed[0].2.character.unwrap();
    assert_ne!(id as usize, clip);
    assert_eq!(flash.depth_of(id, "inner").unwrap(), 2);
    assert_eq!(flash.pixels(1).unwrap(), pixels("p"));

    // A number another mod gave is right in the file of the author only.
    let on_top = all(&[&other]);
    let text = Flash::parse(&on_top).unwrap().depth_of(0, "money").is_ok();
    assert!(text);
    let third = edited(&on_top, &json!([{"op": "move", "what": "#9000", "x": 3}]));
    let patch = made(&on_top, &third);
    assert_eq!(on(&patch, &on_top).data, third);
    let elsewhere = on(&patch, &all(&[&mine]));
    assert_eq!((elsewhere.applied, elsewhere.skipped.len()), (0, 1));
    assert!(elsewhere.skipped[0].reason.contains("by a number"));
}

#[test]
fn a_mod_on_top_of_another_changes_what_is_there() {
    let below = all(&[&document(&element("lives", 10))]);
    let mine = edited(
        &below,
        &json!([
            {"op": "move", "what": "lives", "x": 300},
            {"op": "box", "at": {"clip": "lives_clip", "name": "mark"}, "size": [3, 3]}
        ]),
    );
    let patch = made(&below, &mine);
    // A third mod between them.
    let other = on(&document(&element("score", 9)), &below).data;
    let applied = on(&patch, &other);
    assert_eq!((applied.skipped, applied.conflicts), (vec![], vec![]));
    // Without the mod below there is nothing to change.
    let alone = on(&patch, &game());
    assert_eq!((alone.applied, alone.skipped.len()), (0, 2));
    assert_eq!(alone.data, game());
}

#[test]
fn edits_stand_beside_portraits_in_their_order() {
    let base = portraits("hud", &[[0.0, 0.0, 40.0, 40.0]]).unwrap();
    let bytes = base.to_bytes().unwrap();
    let picture = |v: u8| crate::resource::apt::Picture::from_rgba(16, 16, &[v; 1024]).unwrap();
    let man = |data: &[u8], name: &str, v: u8| {
        let mut file = AptFile::parse(data).unwrap();
        file.add_picture(PORTRAIT, &[name.into()], &picture(v))
            .unwrap();
        file.to_bytes().unwrap()
    };
    let mut mine = man(&bytes, "p20", 3);
    mine = edited(&mine, &element("lives", 1));
    mine = man(&mine, "p21", 4);
    mine = edited(
        &mine,
        &json!([
            {"op": "picture", "at": {}, "image": "q"},
            {"op": "label", "name": "start"}
        ]),
    );
    let document = made(&bytes, &mine);
    let names = targets(&document);
    assert_eq!(names[..3], ["frame `p20`", "`lives`", "frame `p21`"]);
    assert_eq!(names.len(), 5);
    let other = made(
        &bytes,
        &man(&edited(&bytes, &item("Shop", "a();")), "p30", 9),
    );
    let mut results = Vec::new();
    for pair in [[&document, &other], [&other, &document]] {
        let mut data = bytes.clone();
        for document in pair {
            let applied = on(document, &data);
            assert_eq!((applied.skipped, applied.conflicts), (vec![], vec![]));
            data = applied.data;
        }
        let file = AptFile::parse(&data).unwrap();
        let textures = file.textures().unwrap();
        for (name, v) in [("p20", 3), ("p21", 4), ("p30", 9)] {
            let shown = file.picture_texture(name).unwrap().unwrap();
            assert_eq!(textures[shown].data, picture(v).data, "{name}");
        }
        results.push(scripts(&data).len());
    }
    assert_eq!(results[0], results[1]);
}

#[test]
fn a_damaged_edit_is_left_out_and_named() {
    let base = game();
    let apply = |ops: Value| {
        let document = json!({"format": 1, "kind": "apx", "ops": ops});
        apply_resource(APX, &serde_json::to_vec(&document).unwrap(), &base)
    };
    let good = json!({"edit": {"op": "box", "at": {"name": "fine"}, "size": [2, 2]}});
    for bad in [
        json!({"op": "box", "at": {"clip": "nowhere"}, "size": [2, 2]}),
        json!({"op": "box", "at": {"frame": 0}, "size": [2, 2]}),
        json!({"op": "box", "at": {"frame": 77}, "size": [2, 2]}),
        json!({"op": "box", "at": {"name": "no name"}, "size": [2, 2]}),
        json!({"op": "box", "at": {"x": 1e30}, "size": [2, 2]}),
        json!({"op": "picture", "at": {}, "image": "#1"}),
        json!({"op": "place", "at": {}, "what": "0"}),
        json!({"op": "place", "at": {"clip": "money"}, "what": "money"}),
        json!({"op": "script", "code": "this is no script"}),
        json!({"op": "script", "code": format!("a = {}1;", "!".repeat(5000))}),
        json!({"op": "script", "clip": "4294967295", "code": "a();"}),
        json!({"op": "replace_script", "number": 0, "code": "a();"}),
        json!({"op": "replace_script", "number": 4_294_967_295u32, "code": "a();"}),
        json!({"op": "frames", "add": 4_294_967_295u32}),
        json!({"op": "remove", "what": "#4294967295"}),
        json!({"op": "set_text", "what": "money", "text": "a"}),
        json!({"op": "set_text", "what": "money.value", "text": "a\u{0}b"}),
        json!({"op": "clip", "frames": 0}),
        json!({"op": "clip", "export": "money"}),
        json!({"op": "label", "name": ""}),
    ] {
        // The good part of the operation goes with the bad one.
        let applied = apply(json!([
            {"op": "edits", "names": ["`bad`"], "edits": [good, {"edit": bad}]},
        ]))
        .unwrap();
        assert_eq!((applied.applied, applied.skipped.len()), (0, 1), "{bad}");
        assert!(!applied.skipped[0].reason.is_empty());
        assert_eq!(applied.data, base, "{bad}");
        let applied = apply(json!([
            {"op": "edits", "names": ["`bad`"], "edits": [{"edit": bad}]},
            {"op": "edits", "names": [], "edits": [good]},
        ]))
        .unwrap();
        assert_eq!((applied.applied, applied.skipped.len()), (1, 1), "{bad}");
        Flash::parse(&applied.data).unwrap().verify().unwrap();
    }
    // The last depth is taken: nothing goes over it.
    let depth = |n: u32| json!({"edit": {"op": "box", "at": {"depth": n}, "size": [2, 2]}});
    let last = apply(json!([
        {"op": "edits", "names": [], "edits": [depth(u32::MAX), good]}
    ]));
    assert_eq!(last.unwrap().skipped.len(), 1);
    // Numbers that are none, and a document of another shape.
    for refused in [
        json!({"edit": {"op": "box", "at": {"x": 1e300}, "size": [2, 2]}}),
        json!({"edit": {"op": "box", "at": {}, "size": [2, 2]}, "more": 1}),
        json!({"edit": {"op": "fly"}}),
        json!({"edit": {"op": "script", "code": " ".repeat(MAX_CODE + 1)}}),
    ] {
        let applied = apply(json!([{"op": "edits", "names": [], "edits": [refused]}]));
        assert!(applied.is_err());
    }
    // A file that is no movie: named, not refused.
    let mut file = AptFile::parse(&base).unwrap();
    file.set_block(*b"cons", b"Apt constant file\x1a\0\0".to_vec())
        .unwrap();
    let broken = file.to_bytes().unwrap();
    let document = document(&item("Shop", "a();"));
    let Delta::Apx(delta) = Delta::parse(&document).unwrap() else {
        panic!("an apx delta");
    };
    assert!(matches!(delta.ops[..], [Op::Edits { .. }]));
    let applied = apply_delta(&delta, &broken).unwrap();
    assert_eq!((applied.applied, applied.skipped.len()), (0, 1));
    assert_eq!(applied.data, broken);
}
