//! Menus, screens and the HUD on the miniature game.

use std::path::PathBuf;

use super::recipes::*;
use super::request::{Request, Shoot, check_movies, run, shoot};
use super::*;
use crate::resource::flash::ops::At;
use crate::resource::simgroup::{SimGroup, Value as SimValue};
use crate::testing as mini;

struct Fixture {
    dir: PathBuf,
    game: GameInstance,
    index: ResourceIndex,
    ws: Workspace,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn fixture(name: &str) -> Fixture {
    let dir = std::env::temp_dir().join(format!("dt-screens-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    mini::write_game(&dir).unwrap();
    mini::write_languages(&dir).unwrap();
    mini::write_extra_streams(&dir).unwrap();
    mini::write_interface(&dir).unwrap();
    let game = GameInstance::open(&dir).unwrap();
    let (index, errors) = game.build_index(|_| {});
    assert!(errors.is_empty(), "{errors:?}");
    let ws = Workspace::for_game(&game, Some(&dir.join("ws"))).unwrap();
    Fixture {
        dir,
        game,
        index,
        ws,
    }
}

impl Fixture {
    fn run(&mut self, request: &Request) -> Result<Done> {
        let before = self.ws.head();
        let done = run(&self.game, &mut self.ws, &self.index, request, None);
        let recorded = usize::from(done.is_ok());
        assert_eq!(self.ws.head(), before + recorded, "one operation or none");
        done
    }

    fn flash(&self, title: &str) -> Flash {
        find(&self.game, &self.ws, &self.index, None, title)
            .unwrap()
            .open(&self.game, &self.ws)
            .unwrap()
    }

    fn scripts(&self, title: &str) -> String {
        let flash = self.flash(title);
        (flash.scripts().unwrap().iter())
            .map(|s| flash.script_text(s.code).unwrap().text)
            .collect()
    }

    /// The hints of the game: message, message that ends it, hash, pause.
    fn hints(&self) -> Vec<(String, String, u32, bool)> {
        let e = (self.index.entries.iter())
            .find(|e| e.header.type_id == sdbm(b"simgroup") && e.header.ids == [0x72; 4])
            .unwrap();
        let data = (self.ws)
            .current_data(&self.game, e.stream as usize, e.resource as usize)
            .unwrap();
        let group = SimGroup::parse(&data).unwrap();
        (group.objects.iter())
            .map(|o| {
                let text = |n| match group.attr(o, 0x3CA8_2421, n) {
                    Some(SimValue::String(s)) => s.clone(),
                    _ => String::new(),
                };
                let hash = match group.attr(o, 0x3CA8_2421, 2) {
                    Some(SimValue::Hash(h)) => h.0,
                    _ => 0,
                };
                let pause = group.attr(o, 0x3CA8_2421, 3) == Some(&SimValue::Int(1));
                (text(0), text(1), hash, pause)
            })
            .collect()
    }

    fn no_problems(&self) {
        let found = check_movies(&self.game, &self.ws, &self.index, None).unwrap();
        assert!(!found.is_empty());
        for (movie, mut problems) in found {
            // The miniature game has only two strings.
            problems.retain(|p| !p.what.contains("$pause_button_"));
            assert_eq!(problems, [], "{}", movie.title);
        }
    }
}

#[test]
fn items_of_the_pause_menu_stand_in_one_list() {
    let mut f = fixture("menu");
    let item = |text: &str| {
        Request::MenuItem(MenuItem {
            text: text.into(),
            action: Action::Open("shop".into()),
        })
    };
    let done = f.run(&item("Shop \"A\"")).unwrap();
    assert_eq!(done.movies, ["basescreen", MENU_MOVIE]);
    assert!(done.notes[0].contains("shop"), "{:?}", done.notes);
    let second = f.run(&item("$yes")).unwrap();
    assert_eq!(second.movies, ["basescreen"], "the menu movie is there");
    let scripts = f.scripts("basescreen");
    assert_eq!(scripts.matches("dm_items[dm_items.length] = ").count(), 2);
    assert_eq!(menu_items(&f.flash("basescreen")), 2);
    let menu = f.flash(MENU_MOVIE);
    menu.verify().unwrap();
    assert!(f.scripts(MENU_MOVIE).contains("OnLoadMovieScreen"));
    // Undone one at a time.
    f.ws.undo().unwrap();
    assert_eq!(menu_items(&f.flash("basescreen")), 1);
    f.ws.undo().unwrap();
    assert!(find(&f.game, &f.ws, &f.index, None, MENU_MOVIE).is_err());
    assert!(f.ws.is_empty());
}

#[test]
fn a_counter_of_the_hud_follows_messages() {
    let mut f = fixture("hud");
    let element = HudElement {
        name: "reputation".into(),
        label: "Rep ".into(),
        shows: Shown::Counter {
            start: 5,
            changes: vec![
                CounterChange {
                    message: "my_quest_done".into(),
                    by: 10,
                    set: false,
                },
                CounterChange {
                    message: "my_reset".into(),
                    by: 0,
                    set: true,
                },
            ],
        },
        x: 20.0,
        y: 150.0,
        size: [120.0, 20.0],
        height: 14.0,
        colour: "#FFCC00".into(),
        align: Align::Left,
        background: Some("#80000000".into()),
    };
    let request = Request::HudElement(element);
    let done = f.run(&request).unwrap();
    assert!(done.notes.iter().any(|n| n.contains("not saved")));
    let hints = f.hints();
    assert_eq!(hints.len(), 3);
    assert_eq!(hints[1].0, "my_quest_done");
    assert_eq!(hints[1].1, "iMsgRunningTick");
    assert!(!hints[1].3 && hints[1].2 < 1 << 31 && hints[1].2 != hints[2].2);
    let scripts = f.scripts("hud");
    assert!(scripts.contains(&hints[1].2.to_string()), "{scripts}");
    assert!(scripts.contains("reputation_tick"));
    f.no_problems();
    let error = f.run(&request).unwrap_err().to_string();
    assert!(error.contains("reputation"), "{error}");
    // The picture has the box where it was put.
    let what = Shoot {
        movie: "hud",
        stream: None,
        clip: "root",
        frame: 1,
        scale: 1.0,
        language: None,
    };
    let shot = shoot(&f.game, &f.ws, &f.index, &what).unwrap();
    let placed = shot.info["instances"].as_array().unwrap();
    let mine = placed.iter().find(|i| i["name"] == "reputation").unwrap();
    assert_eq!(mine["bounds"], json!([20.0, 150.0, 140.0, 170.0]));
    let (w, h, rgba) = crate::resource::pixels::decode_png(&shot.png).unwrap();
    assert_eq!((w, h), (640, 480));
    let alpha = |x: usize, y: usize| rgba[4 * (y * w + x) + 3];
    assert_eq!((alpha(30, 160), alpha(10, 160)), (128, 0));
}

#[test]
fn a_screen_opens_by_its_tag_and_by_a_message() {
    let mut f = fixture("screen");
    let screen = NewScreen {
        tag: "shop".into(),
        movie: String::new(),
        heading: "Shop".into(),
        text: "Two\nlines".into(),
        buttons: vec![
            Button {
                text: "Again".into(),
                action: Action::Open("shop".into()),
            },
            Button {
                text: "Back".into(),
                action: Action::Close,
            },
        ],
        background: "#D0000000".into(),
        message: Some("open_shop".into()),
    };
    let request = Request::Screen(screen.clone());
    let done = f.run(&request).unwrap();
    assert_eq!(done.movies, ["basescreen", "screen_shop", "hud"]);
    let tags = screen_tags(&f.flash("basescreen")).unwrap();
    assert_eq!(tags, ["slct", "hudd", "shop"]);
    let hints = f.hints();
    assert_eq!(hints[1].0, "open_shop");
    assert_eq!(hints[1].1, "iMsgAptScreenHidden");
    assert!(hints[1].3);
    f.no_problems();
    // A field and a function of one name but for the capital letters: the
    // field hides the function, seen in the game with `leave`.
    let hidden = Edit::Text {
        at: At {
            frame: 2,
            name: "leave".into(),
            ..At::default()
        },
        text: "Back".into(),
        variable: String::new(),
        size: [120.0, 24.0],
        font: "Aachen Std Bold".into(),
        height: 14.0,
        colour: "#FFFFFF".into(),
        align: Align::Left,
        wrap: false,
    };
    let movie = find(&f.game, &f.ws, &f.index, None, "screen_shop").unwrap();
    edit(&f.game, &mut f.ws, &movie, &[hidden], None).unwrap();
    let found = check_movies(&f.game, &f.ws, &f.index, Some(&movie)).unwrap();
    let mut said = found.iter().flat_map(|(_, problems)| problems);
    assert!(
        said.any(|p| p.error && p.what.contains("`Leave`")),
        "{found:?}"
    );
    f.ws.undo().unwrap();
    f.no_problems();
    assert!(f.run(&request).is_err(), "the tag is taken");
    for bad in ["Shop", "sho", "1abc"] {
        let screen = NewScreen {
            tag: bad.into(),
            ..screen.clone()
        };
        assert!(f.run(&Request::Screen(screen)).is_err(), "{bad}");
    }
    // It is written into the game and found there again.
    f.ws.apply(&f.game, Default::default()).unwrap();
    let game = GameInstance::open(&f.dir).unwrap();
    let (index, _) = game.build_index(|_| {});
    let movie = find(&game, &f.ws, &index, None, "screen_shop").unwrap();
    assert_eq!(movie.key.stream, GAME_STREAM);
    let edits = vec![Edit::Remove {
        clip: "root".into(),
        what: "heading".into(),
    }];
    edit(&game, &mut f.ws, &movie, &edits, None).unwrap();
    f.ws.apply(&game, Default::default()).unwrap();
}

#[test]
fn words_of_a_field_are_strings_of_every_language() {
    let mut f = fixture("words");
    let request = |name: &str, text: &str| Request::Words {
        movie: "hud".into(),
        stream: None,
        what: "money.value".into(),
        name: name.into(),
        words: [("en".to_owned(), text.to_owned())].into(),
    };
    f.run(&request("my_money", "Cash")).unwrap();
    let words = words_of(&f.game, &f.ws, &f.index, "$my_money").unwrap();
    assert_eq!(words["en"], "Cash");
    let flash = f.flash("hud");
    let id = flash.resolve_any(&"money.value".into()).unwrap() as usize;
    assert!(matches!(
        &flash.characters().unwrap()[id],
        Some(Character { kind: Kind::Text(t), .. }) if t.text == "$my_money"
    ));
    f.run(&request("my_money", "Coins")).unwrap();
    let words = words_of(&f.game, &f.ws, &f.index, "my_money").unwrap();
    assert_eq!(words["en"], "Coins");
    let mut foreign = request("my_money", "Coins");
    if let Request::Words { words, .. } = &mut foreign {
        words.insert("xx".into(), "?".into());
    }
    let error = f.run(&foreign).unwrap_err().to_string();
    assert!(error.contains("`xx`") && error.contains("en"), "{error}");
}

#[test]
fn a_check_names_what_an_edit_broke() {
    let mut f = fixture("check");
    let edits = serde_json::from_str(
        r#"[{"op": "script", "code": "extern.nope_ac = 1; _root.attachMovie(\"nothing\", \"a\", 5); money.gotoAndPlay(\"lost\"); list.push(1);"},
            {"op": "text", "at": {"name": "t"}, "text": "$no_such_string", "size": [10, 10]}]"#,
    )
    .unwrap();
    f.run(&Request::Edit {
        movie: "hud".into(),
        stream: None,
        edits,
    })
    .unwrap();
    let found = check_movies(&f.game, &f.ws, &f.index, None).unwrap();
    let problems = &found[0].1;
    for (error, part) in [
        (true, "extern.nope_ac"),
        (true, "`nothing`"),
        (false, "`lost`"),
        (false, "$no_such_string"),
        (false, "`push`"),
    ] {
        assert!(
            problems
                .iter()
                .any(|p| p.error == error && p.what.contains(part)),
            "{part}: {problems:?}"
        );
    }
    // The check of the workspace tells the same, each once.
    let params = crate::validate::Params::default();
    let report = crate::validate::validate(&f.game, &f.index, &f.ws, &params).unwrap();
    assert!(!report.ok);
    let all = report.errors.iter().chain(&report.warnings);
    let said = all.filter(|p| p.what.contains("lost")).count();
    assert_eq!(said, 1);
}
