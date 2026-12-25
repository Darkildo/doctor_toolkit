//! The interface files of the game itself. Set `EARS_GF2_DIR` to the game
//! directory; without it these tests pass without checking anything.

use std::path::PathBuf;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::hash::sdbm;
use doctor_toolkit::resource::apt::Picture;
use doctor_toolkit::resource::apx::AptFile;
use doctor_toolkit::resource::delta;
use doctor_toolkit::resource::flash::{Flash, compile, ops};
use rayon::prelude::*;

fn game() -> Option<GameInstance> {
    let dir = PathBuf::from(std::env::var_os("EARS_GF2_DIR")?);
    Some(GameInstance::open(&dir).unwrap())
}

/// Every `apx` file of the game: `(stream, index, data)`.
fn movies(game: &GameInstance) -> Vec<(String, Vec<u8>)> {
    let apx = sdbm(b"apx");
    (0..game.streams().len())
        .into_par_iter()
        .flat_map_iter(|s| {
            let stream = game.open_stream(s).unwrap();
            let all = &stream.layout().resources;
            let found: Vec<_> = (0..all.len())
                .filter(|&i| all[i].header.type_id == apx)
                .map(|i| {
                    let name = format!("{}:{i}", game.streams()[s].stream_name());
                    (name, stream.resource_data(i).unwrap())
                })
                .collect();
            found
        })
        .collect()
}

#[test]
fn every_movie_is_read_whole_and_written_the_same() {
    let Some(game) = game() else { return };
    let movies = movies(&game);
    assert_eq!(movies.len(), 97);
    let (mut scripts, mut whole, mut compiled, mut shapes) = (0, 0, 0, 0);
    for (name, data) in &movies {
        let flash = Flash::parse(data).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(&flash.to_bytes().unwrap(), data, "{name}");
        flash.verify().unwrap_or_else(|e| panic!("{name}: {e}"));
        shapes += flash.geometries().unwrap().len();
        for script in flash.scripts().unwrap() {
            let text = flash.script_text(script.code).unwrap();
            scripts += 1;
            if text.whole {
                whole += 1;
                match compile::compile(&text.text) {
                    Ok(_) => compiled += 1,
                    Err(e) => eprintln!("{name} {}: {e}", script.code),
                }
            }
        }
    }
    eprintln!("scripts: {scripts}, read whole: {whole}, compiled again: {compiled}");
    assert!(shapes > 1000, "{shapes}");
    assert!(whole * 100 >= scripts * 95);
    assert!(compiled * 100 >= whole * 95);
}

/// Edits every movie takes.
const EDITS: &str = r##"[
    {"op": "clip", "export": "doctor_panel", "at": {"name": "doctor_1", "x": 9, "y": 8}},
    {"op": "box", "at": {"clip": "doctor_panel"}, "size": [9, 9], "colour": "#112233"},
    {"op": "text", "at": {"clip": "doctor_panel", "name": "t"}, "text": "a", "size": [50, 20]},
    {"op": "picture", "at": {"clip": "doctor_panel"}, "image": "x"},
    {"op": "script", "code": "var doctor = \"$one\"; function DoctorTick() { doctor = 3; }"}
]"##;

fn edited(name: &str, data: &[u8]) -> (Vec<u8>, usize) {
    let edits: Vec<ops::Edit> = serde_json::from_str(EDITS).unwrap();
    let mut flash = Flash::parse(data).unwrap();
    for edit in &edits {
        flash
            .apply(edit, &mut |_| {
                Ok(ops::Pixels {
                    width: 8,
                    height: 4,
                    data: vec![0; 32],
                })
            })
            .unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    (flash.to_bytes().unwrap(), edits.len())
}

#[test]
fn every_movie_takes_edits() {
    let Some(game) = game() else { return };
    movies(&game).par_iter().for_each(|(name, data)| {
        let (bytes, count) = edited(name, data);
        let again = Flash::parse(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
        again.verify().unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(again.to_bytes().unwrap(), bytes, "{name}");
        let found = ops::edits_since(data, &bytes).unwrap();
        assert_eq!(found.map(|e| e.len()), Some(count), "{name}");
    });
}

/// The delta of another mod (a picture replaced, a portrait added) applies to
/// an edited movie, and the edits to a movie with the delta.
#[test]
fn edits_and_deltas_of_other_mods_stand_together() {
    let Some(game) = game() else { return };
    let mut portraits = 0;
    for (name, data) in &movies(&game) {
        let mut other = AptFile::parse(data).unwrap();
        if let Some(mut first) = other.textures().unwrap().into_iter().next() {
            first.data.fill(7);
            other.set_texture(0, &first).unwrap();
        }
        let labels = other.frame_labels().unwrap_or_default();
        let face = labels.iter().find(|l| {
            l.name
                .strip_prefix('p')
                .is_some_and(|n| n.parse::<i64>().is_ok())
        });
        if let Some(face) = face {
            let picture = Picture::from_rgba(8, 8, &[9; 256]).unwrap();
            other
                .add_picture(&face.name, &["p77".into()], &picture)
                .unwrap();
            portraits += 1;
        }
        let other = other.to_bytes().unwrap();
        if other == *data {
            continue;
        }
        let Some(delta) = delta::diff_resource(sdbm(b"apx"), data, &other).unwrap() else {
            panic!("{name}: no delta");
        };
        let (mine, count) = edited(name, data);
        let both = delta.apply(&mine).unwrap();
        assert!(both.skipped.is_empty(), "{name}: {:?}", both.skipped);
        for both in [both.data, edited(name, &other).0] {
            let flash = Flash::parse(&both).unwrap_or_else(|e| panic!("{name}: {e}"));
            flash.verify().unwrap_or_else(|e| panic!("{name}: {e}"));
            let kept = flash.journal();
            assert_eq!(kept.len(), count, "{name}");
            let has = flash.exports().unwrap();
            assert!(has.iter().any(|e| e.name == "doctor_panel"), "{name}");
        }
    }
    assert!(portraits > 0);
}

/// Edits of two authors in every movie of the game: each mod is operations,
/// and they stand together in either order.
#[test]
fn edits_of_two_mods_stand_together_in_every_movie() {
    let Some(game) = game() else { return };
    let apx = sdbm(b"apx");
    let pixels = |fill: u8| {
        move |_: &str| {
            Ok(ops::Pixels {
                width: 8,
                height: 4,
                data: vec![fill; 32],
            })
        }
    };
    let made = |name: &str, data: &[u8], edits: &str, fill: u8| {
        let mut flash = Flash::parse(data).unwrap();
        for edit in serde_json::from_str::<Vec<ops::Edit>>(edits).unwrap() {
            (flash.apply(&edit, &mut pixels(fill))).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        let mine = flash.to_bytes().unwrap();
        let document = delta::exact(apx, data, &mine).unwrap();
        (document.unwrap_or_else(|| panic!("{name}: no delta")), mine)
    };
    let replace =
        r##"{"op": "replace_script", "clip": "CLIP", "frame": FRAME, "code": "doctor_was = 1;"},"##;
    let (mut names, mut replaced) = (0, 0);
    for (name, data) in &movies(&game) {
        let flash = Flash::parse(data).unwrap();
        let mut second = EDITS.replace("octor", "ther");
        let first_script = (flash.scripts().unwrap().into_iter()).find(|s| s.event.is_none());
        if let Some(at) = first_script {
            let one = (replace.replace("CLIP", &at.clip.to_string()))
                .replace("FRAME", &(at.frame + 1).to_string());
            second = second.replacen('[', &format!("[{one}"), 1);
            replaced += 1;
        }
        let first = EDITS.replacen(
            '[',
            r##"[{"op": "script", "first": true, "code": "first = 1;"}, {"op": "frames", "add": 1},"##,
            1,
        );
        let (one, alone) = made(name, data, &first, 1);
        let (two, _) = made(name, data, &second, 2);
        let mut sizes = Vec::new();
        for (a, b) in [(&one, &two), (&two, &one)] {
            let once = delta::apply_resource(apx, a, data).unwrap();
            let twice = delta::apply_resource(apx, b, &once.data).unwrap();
            assert_eq!(
                (once.skipped.len(), twice.skipped.len()),
                (0, 0),
                "{name}: {twice:?}"
            );
            assert_eq!(twice.conflicts, [], "{name}");
            let both = Flash::parse(&twice.data).unwrap();
            both.verify().unwrap_or_else(|e| panic!("{name}: {e}"));
            for clip in ["doctor_1", "dther_1"] {
                both.resolve(&clip.into())
                    .unwrap_or_else(|e| panic!("{name}: {e}"));
            }
            sizes.push(both.character_count().unwrap());
        }
        assert_eq!(sizes[0], sizes[1], "{name}");
        // The same names for other things: named, and the first mod stays.
        let (clash, _) = made(name, data, &EDITS.replace("#112233", "#445566"), 3);
        let both = delta::apply_resource(apx, &clash, &alone).unwrap();
        // Its script is the very same one, which is no clash.
        let counts = (both.applied, both.skipped.len(), both.conflicts.len());
        assert_eq!(counts, (1, 1, 1), "{name}");
        assert_eq!(both.data, alone, "{name}");
        names += both.conflicts.len();
    }
    eprintln!("clashes: {names}, replaced scripts: {replaced}");
    assert!(names >= 97 && replaced > 50);
}

/// What the ready additions make on the files of the game: a menu item, HUD
/// elements with a counter and with money, a screen.
#[test]
fn ready_additions_of_two_mods_stand_together() {
    use doctor_toolkit::screens::request::{Request, run};
    use doctor_toolkit::screens::{find, recipes};
    use doctor_toolkit::workspace::Workspace;
    let Some(game) = game() else { return };
    let (index, _) = game.build_index(|_| {});
    let apx = sdbm(b"apx");
    let temp = tempfile::tempdir().unwrap();
    let mut mods = Vec::new();
    for (id, tag, y) in [("one", "shp1", 150), ("two", "shp2", 180)] {
        let mut ws = Workspace::for_game(&game, Some(&temp.path().join(id))).unwrap();
        let requests: Vec<Request> = serde_json::from_value(serde_json::json!([
            {"do": "menu_item", "text": id, "action": {"open": tag}},
            {"do": "hud_element", "name": format!("{id}_hp"), "label": "HP ", "x": 20, "y": y, "shows": "health"},
            {"do": "screen", "tag": tag, "heading": id, "message": format!("open_{id}")},
            {"do": "hud_element", "name": format!("{id}_cash"), "x": 200, "y": y, "shows": "money"}
        ]))
        .unwrap();
        for request in &requests {
            run(&game, &mut ws, &index, request, None).unwrap();
        }
        let of = |title: &str| {
            let movie = find(&game, &ws, &index, None, title).unwrap();
            let base = ws.original_data(&movie.key).unwrap().unwrap();
            let mine = movie.data(&game, &ws).unwrap();
            let document = delta::exact(apx, &base, &mine).unwrap().expect("a delta");
            let targets = delta::Delta::parse(&document).unwrap().targets();
            eprintln!("{id} {title}: {} bytes, {targets:?}", document.len());
            (base, document)
        };
        mods.push([of("basescreen"), of("hud")]);
    }
    for (title, ((base, one), (_, two))) in mods[0].iter().zip(&mods[1]).enumerate() {
        for (a, b) in [(one, two), (two, one)] {
            let once = delta::apply_resource(apx, a, base).unwrap();
            let twice = delta::apply_resource(apx, b, &once.data).unwrap();
            assert_eq!((&twice.skipped, &twice.conflicts), (&vec![], &vec![]));
            let both = Flash::parse(&twice.data).unwrap();
            both.verify().unwrap();
            if title == 0 {
                assert_eq!(recipes::menu_items(&both), 2);
                let tags = recipes::screen_tags(&both).unwrap();
                assert!(tags.contains(&"shp1".into()) && tags.contains(&"shp2".into()));
            } else {
                // The value the game gives has its sign of money already.
                let scripts: String = (both.scripts().unwrap().iter())
                    .map(|s| both.script_text(s.code).unwrap().text)
                    .collect();
                assert!(scripts.contains("one_cash_money = value;"), "{scripts}");
            }
        }
    }
}
