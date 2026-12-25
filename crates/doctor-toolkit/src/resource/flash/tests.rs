//! What an edited movie holds, on a movie made from nothing. The files of the
//! game are gone through in `tests/screens.rs`.

use super::ops::{At, Edit, Pixels, edits_since, kept_pixels};
use super::*;

fn no_image(_: &str) -> Result<Pixels> {
    Err(Error::InvalidArgument("no image".into()))
}

fn edits(text: &str) -> Vec<Edit> {
    serde_json::from_str(text).unwrap()
}

fn base() -> Flash {
    let mut flash = Flash::empty("sample", 1).unwrap();
    let list = edits(
        r##"[{"op": "clip", "export": "panel", "at": {"name": "panel_1", "x": 20, "y": 30}},
            {"op": "box", "at": {"clip": "panel"}, "size": [100, 40], "colour": "#80102030"},
            {"op": "text", "at": {"clip": "panel", "name": "line", "x": 4, "y": 2}, "text": "$title",
             "variable": "value", "size": [90, 20], "align": "right"},
            {"op": "script", "code": "var n = 1; function Next() { n = n + 1; panel_1.value = \"n \" + n; }"}]"##,
    );
    for edit in &list {
        flash.apply(edit, &mut no_image).unwrap();
    }
    Flash::parse(&flash.to_bytes().unwrap()).unwrap()
}

#[test]
fn an_edited_movie_reads_back() {
    let flash = base();
    flash.verify().unwrap();
    assert_eq!(flash.title(), "sample");
    assert_eq!(flash.exports().unwrap()[0].name, "panel");
    let panel = flash.resolve(&"panel_1".into()).unwrap();
    assert_eq!(panel, flash.resolve(&"panel".into()).unwrap());
    let line = flash.resolve_any(&"panel_1.line".into()).unwrap();
    let characters = flash.characters().unwrap();
    let Some(Character {
        kind: Kind::Text(text),
        ..
    }) = &characters[line as usize]
    else {
        panic!("not a text");
    };
    assert_eq!((text.text.as_str(), text.align), ("$title", 1));
    assert_eq!(text.variable, "value");
    assert_eq!(text.bounds, [-2.0, -2.0, 88.0, 18.0]);
    assert!(matches!(
        &characters[text.font as usize].as_ref().unwrap().kind,
        Kind::Font { name } if name == ops::DEFAULT_FONT
    ));
    let boxes: Vec<_> = (characters.iter().flatten())
        .filter_map(|c| match c.kind {
            Kind::Shape { geometry, .. } => Some(flash.geometry(geometry).unwrap()),
            _ => None,
        })
        .collect();
    assert_eq!(boxes.len(), 1);
    assert_eq!(boxes[0][0].corners.len(), 4);
    // Opened and written again it stays the same.
    let bytes = flash.to_bytes().unwrap();
    assert_eq!(Flash::parse(&bytes).unwrap().to_bytes().unwrap(), bytes);
}

#[test]
fn a_script_reads_back_as_it_was_written() {
    let sources = [
        "var a = 1;\nvar b = a + 2 * 3;\n",
        "function F(x, y) {\n    if (x > y) {\n        return x;\n    } else {\n        return y;\n    }\n}\n",
        "var i = 0;\nwhile (i < 10) {\n    i = i + 1;\n}\n",
        "panel._x = -5;\nthis.gotoAndPlay(\"over\");\n",
        "var t = { a: 1, b: \"two\" };\nvar l = [1, 2, 3];\nt[\"a\"] = l[0];\n",
        "if (a && !b || c == 3) {\n    stop();\n}\n",
    ];
    for source in sources {
        let mut flash = Flash::empty("s", 1).unwrap();
        let script = compile::compile(source).unwrap();
        flash.add_script(0, 0, false, &script).unwrap();
        let flash = Flash::parse(&flash.to_bytes().unwrap()).unwrap();
        flash.verify().unwrap();
        let code = flash.scripts().unwrap()[0].code;
        let text = flash.script_text(code).unwrap();
        assert!(text.whole, "{}", text.text);
        // The same source gives the same instructions.
        let mut again = Flash::empty("s", 1).unwrap();
        let script = compile::compile(&text.text).unwrap_or_else(|e| panic!("{e}\n{}", text.text));
        again.add_script(0, 0, false, &script).unwrap();
        assert_eq!(
            again.to_bytes().unwrap(),
            flash.to_bytes().unwrap(),
            "{source}\n---\n{}",
            text.text
        );
    }
}

#[test]
fn mistakes_in_a_script_are_named_with_their_line() {
    for (source, line) in [
        ("var a = 1;\nvar b = ;\n", "line 2"),
        ("if (a) {\n stop();\n", "line"),
        ("var a = typeof b;", "line 1"),
    ] {
        let error = compile::compile(source).unwrap_err().to_string();
        assert!(error.contains(line), "{error}");
    }
}

#[test]
fn moving_an_instance_changes_nothing_else() {
    let mut flash = base();
    let edit = edits(r#"[{"op": "move", "what": "panel_1", "x": 50, "scale_x": 2}]"#);
    flash.apply(&edit[0], &mut no_image).unwrap();
    let flash = Flash::parse(&flash.to_bytes().unwrap()).unwrap();
    let depth = flash.depth_of(0, "panel_1").unwrap();
    let (_, _, place) = flash.placements(0, depth).unwrap().remove(0);
    assert_eq!(place.matrix, [2.0, 0.0, 0.0, 1.0, 50.0, 30.0]);
    let edit = edits(r#"[{"op": "remove", "what": "panel_1"}]"#);
    let mut flash = flash;
    flash.apply(&edit[0], &mut no_image).unwrap();
    assert!(flash.depth_of(0, "panel_1").is_err());
    flash.verify().unwrap();
}

#[test]
fn edits_of_two_mods_go_into_one_movie() {
    let base = base();
    let bytes = base.to_bytes().unwrap();
    let picture = Pixels {
        width: 4,
        height: 4,
        data: vec![7; 16],
    };
    let with = |list: &str| {
        let mut flash = Flash::parse(&bytes).unwrap();
        for edit in &edits(list) {
            flash.apply(edit, &mut |_| Ok(picture.clone())).unwrap();
        }
        flash.to_bytes().unwrap()
    };
    let a = with(
        r#"[{"op": "picture", "at": {"x": 5, "y": 6, "name": "icon"}, "image": "/a/b.png", "size": [32, 32]}]"#,
    );
    let b = with(r#"[{"op": "clip", "export": "other", "at": {"name": "other_1"}}]"#);
    // The file of the first with the edits of the second.
    let found = edits_since(&bytes, &a).unwrap().unwrap();
    assert_eq!(found.len(), 1);
    assert!(edits_since(&bytes, &b).unwrap().is_some());
    let from = Flash::parse(&a).unwrap();
    let mut both = Flash::parse(&b).unwrap();
    for edit in &found {
        both.apply(edit, &mut |name| kept_pixels(&from, name))
            .unwrap();
    }
    let both = Flash::parse(&both.to_bytes().unwrap()).unwrap();
    both.verify().unwrap();
    assert!(both.depth_of(0, "icon").is_ok() && both.depth_of(0, "other_1").is_ok());
    assert_eq!(both.pixels(1).unwrap(), picture);
    // A file changed by hand is not taken for one with edits.
    let mut foreign = Flash::parse(&a).unwrap();
    let at = foreign.data.len() - 4;
    foreign.data.put(at, 0x55);
    assert!(
        edits_since(&bytes, &foreign.to_bytes().unwrap())
            .unwrap()
            .is_none()
    );
}

#[test]
fn bad_edits_are_refused() {
    let mut flash = base();
    for list in [
        r#"[{"op": "place", "at": {}, "what": "nothing"}]"#,
        r#"[{"op": "box", "at": {"clip": "panel_1.line"}, "size": [1, 1]}]"#,
        r#"[{"op": "box", "at": {"frame": 0}, "size": [1, 1]}]"#,
        r#"[{"op": "box", "at": {"name": "1a"}, "size": [1, 1]}]"#,
        r#"[{"op": "clip", "export": "panel"}]"#,
        r#"[{"op": "script", "code": "delete a;"}]"#,
    ] {
        for edit in &edits(list) {
            assert!(flash.apply(edit, &mut no_image).is_err(), "{list}");
        }
    }
    assert_eq!(At::default().clip, "root");
}
