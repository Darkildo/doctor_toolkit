use super::check::{self, Facts, Level};
use super::create::{Script, Start, attach, create};
use super::edit::{Editor, NodeName, Speech, Texts, TreeEdit, Voices, apply};
use super::run::{Run, State, Step};
use super::*;
use crate::game::GameInstance;
use crate::resource::dlg::{KIND_END, PLAYER_OPTIONS};
use crate::testing::{self, dialogue as mini};
use crate::workspace::Workspace;

fn game() -> (tempfile::TempDir, GameInstance, Catalog) {
    let dir = tempfile::tempdir().unwrap();
    testing::write_game(dir.path()).unwrap();
    mini::write_dialogues(dir.path()).unwrap();
    let game = GameInstance::open(dir.path()).unwrap();
    let catalog = Catalog::build(&game, &|_, _| {}).unwrap();
    (dir, game, catalog)
}

fn codes(issues: &[check::Issue]) -> Vec<&str> {
    issues.iter().map(|i| i.code).collect()
}

fn edits(json: serde_json::Value) -> Vec<TreeEdit> {
    serde_json::from_value(json).unwrap()
}

/// The tree after `edits`, with names `new1`, `new2`, … for strings and events.
fn edited(
    tree: Dialogue,
    edits: &[TreeEdit],
) -> crate::Result<(Dialogue, BTreeMap<String, usize>)> {
    let mut n = 0;
    let mut fresh = |_: &str| {
        n += 1;
        format!("new{n}")
    };
    let mut editor = Editor::new(tree, &mut fresh);
    for e in edits {
        editor.edit(e)?;
    }
    let named = editor.named();
    let tree = editor.tree;
    assert_eq!(Dialogue::parse(&tree.to_bytes()?)?, tree);
    assert_eq!(tree.nodes.last().unwrap().kind, KIND_END);
    assert!(tree.is_numbered());
    Ok((tree, named))
}

#[test]
fn a_list_of_edits_reads_as_the_tree_was_before_it() {
    let (tree, named) = edited(
        mini::sample_dialogue(),
        &edits(serde_json::json!([
            {"do": "line", "speaker": 2, "speech": {"event": "F2F_HELLO"}, "as": "joke"},
            {"do": "option", "choice": 3, "text": "Tell me a joke", "to": "joke"},
            {"do": "link", "from": {"node": "joke"}, "to": 3},
            {"do": "condition", "on": {"node": "start"}, "variable": 0x0E, "then": 4, "as": "met"},
            {"do": "flag", "on": {"node": 0}, "flag": 2},
            {"do": "set", "on": {"node": 4}, "variable": 0x23, "as": "result"},
        ])),
    )
    .unwrap();
    assert_eq!(named["met"], 0);
    let choice = tree
        .nodes
        .iter()
        .position(|n| n.kind == KIND_CHOICE)
        .unwrap();
    assert_eq!(tree.option_label(choice, PLAYER_OPTIONS[2]), Some("new1"));
    assert_eq!(tree.nodes[choice].children[2], Some(named["joke"]));
    assert_eq!(tree.nodes[named["joke"]].children, [Some(choice)]);
    // Met before: straight to the player's answer.
    assert_eq!(
        tree.nodes[0].children,
        [Some(1), tree.nodes[choice].children[0]]
    );
    assert!(check::check(&tree, Facts::default()).is_empty());

    // The conversation: the joke, the choice again, then yes.
    let mut run = Run::start(&tree, BTreeMap::new());
    assert!(matches!(run.state, State::Line { .. }));
    run.next(&tree);
    assert_eq!(run.state, State::Choice { node: choice });
    assert!(run.choose(&tree, 4).is_err());
    run.choose(&tree, 2).unwrap();
    assert_eq!(
        run.state,
        State::Line {
            node: named["joke"]
        }
    );
    run.next(&tree);
    run.choose(&tree, 0).unwrap();
    run.next(&tree);
    assert_eq!(run.state, State::Ended);
    assert_eq!(run.variables[&0x23], 1);
    assert!(
        run.log
            .iter()
            .any(|s| matches!(s, Step::Set { variable: 0x0E, .. }))
    );
    // The flag is read back in the next conversation.
    let again = Run::start(&tree, run.variables.clone());
    assert_eq!(again.log[0], Step::Test { node: 0, met: true });
}

#[test]
fn options_have_places_and_an_order() {
    let base = mini::sample_dialogue();
    let (tree, _) = edited(
        base.clone(),
        &edits(serde_json::json!([
            {"do": "option", "choice": 3, "text": {"en": "A", "ru": "А"}, "place": 3},
            {"do": "move_option", "choice": 3, "place": 1, "to": 0},
        ])),
    )
    .unwrap();
    assert_eq!(tree.option_label(3, 0), Some("hud_no"));
    assert_eq!(tree.option_label(3, 1), Some("hud_yes"));
    assert_eq!(tree.option_label(3, 4), Some("new1"));
    assert_eq!(tree.nodes[3].children[..2], [Some(5), Some(4)]);
    // Without a target an option ends the conversation.
    assert_eq!(tree.nodes[3].children[4], Some(5));
    for bad in [
        serde_json::json!([{"do": "option", "choice": 3, "text": "x", "place": 0}]),
        serde_json::json!([{"do": "option", "choice": 2, "text": "x"}]),
        serde_json::json!([{"do": "option", "choice": 3}]),
        serde_json::json!([{"do": "option", "choice": 3, "text": " "}]),
        serde_json::json!([
            {"do": "option", "choice": 3, "text": "x"},
            {"do": "option", "choice": 3, "text": "y"},
            {"do": "option", "choice": 3, "text": "z"},
        ]),
    ] {
        assert!(edited(base.clone(), &edits(bad.clone())).is_err(), "{bad}");
    }
    let (tree, _) = edited(
        base,
        &edits(serde_json::json!([{"do": "remove_option", "choice": 3, "place": 0}])),
    )
    .unwrap();
    assert_eq!(tree.option_label(3, 0), None);
    let issues = check::check(&tree, Facts::default());
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!((issues[0].code, issues[0].node), ("unreachable", Some(4)));
    // Pruning takes the answer nobody gives any more.
    let (tree, _) = edited(tree, &[TreeEdit::Prune]).unwrap();
    assert_eq!(tree.nodes.len(), 5);
    assert!(check::check(&tree, Facts::default()).is_empty());
}

#[test]
fn removing_a_node_repairs_what_led_to_it() {
    let base = mini::sample_dialogue();
    // A choice goes with its labels; the line before it leads on.
    let (tree, _) = edited(
        base.clone(),
        &edits(serde_json::json!([{"do": "remove", "node": 3}, {"do": "remove", "node": 2, "to": "end"}])),
    )
    .unwrap();
    assert_eq!(tree.nodes.len(), 4);
    assert!(tree.labels.is_empty());
    assert_eq!(tree.nodes[1].children, [Some(3)]);
    let gone = edits(serde_json::json!([{"do": "remove", "node": 3}, {"do": "remove", "node": 3}]));
    let error = edited(base.clone(), &gone).unwrap_err().to_string();
    assert!(error.contains("removed by this edit"), "{error}");
    for node in [0, 5] {
        let edit = TreeEdit::Remove {
            node: node.into(),
            to: Some(2.into()),
        };
        assert!(edited(base.clone(), &[edit]).is_err());
    }
}

/// A choice in a dialogue that has none, by a speaker who has no line.
#[test]
fn a_dialogue_without_a_choice_gets_one() {
    let mut base = mini::sample_dialogue();
    base.remove_node(4).unwrap();
    base.remove_node(3).unwrap();
    base.animations.truncate(2);
    base.groups.truncate(2);
    let (tree, named) = edited(
        base,
        &edits(serde_json::json!([
            {"do": "choice", "on": {"node": 2}, "seconds": 10, "timeout": "end", "as": "menu",
             "options": [{"text": "Again", "to": 2}, {"label": "hud_no"}]},
            {"do": "line", "on": {"node": "menu", "branch": 1}, "speaker": 1,
             "speech": {"say": "No, thanks."}},
        ])),
    )
    .unwrap();
    let menu = named["menu"];
    assert_eq!(
        tree.nodes[menu].children,
        [Some(2), Some(4), None, Some(5), None]
    );
    assert_eq!(tree.nodes[menu].word(0), Some(10.0f32.to_bits()));
    // The player has no clips here: those of the NPC, for the player.
    let line = &tree.nodes[4];
    assert_eq!(line.word(dlg::LINE_ANIM_SPEAKER), Some(2));
    assert_eq!(tree.animations[2].name, "f2f_npc_talk");
    assert_eq!(tree.animations[2].flags, 0x40042);
    assert!(check::check(&tree, Facts::default()).is_empty());
}

#[test]
fn checks_find_what_is_broken() {
    let codes = |d: &Dialogue| -> Vec<(&'static str, Level)> {
        check::check(d, Facts::default())
            .into_iter()
            .map(|i| (i.code, i.level))
            .collect()
    };
    let base = mini::sample_dialogue();
    assert!(codes(&base).is_empty());
    // Clips that are not there, a circle.
    let mut d = base.clone();
    d.nodes[2].payload.as_mut().unwrap()[dlg::LINE_ANIM_SPEAKER] = 999;
    assert_eq!(codes(&d), [("no_clips", Level::Error)]);
    let mut d = base.clone();
    d.nodes[2].children[0] = Some(1);
    assert!(codes(&d).contains(&("endless", Level::Error)));
    // Both answers lead back to the question.
    let mut d = base.clone();
    d.nodes[3].children = vec![Some(2), Some(2)];
    assert_eq!(codes(&d)[0], ("no_exit", Level::Error));
    // An answer that only sets something and asks again.
    let (d, _) = edited(
        base.clone(),
        &edits(serde_json::json!([
            {"do": "option", "choice": 3, "text": "Buy"},
            {"do": "set", "on": {"node": 3, "branch": 2}, "variable": 0x27, "as": "buy"},
            {"do": "link", "from": {"node": "buy", "branch": 0}, "to": 3}
        ])),
    )
    .unwrap();
    assert_eq!(codes(&d), [("unseen_answer", Level::Warning)]);
    // No opening, an unknown variable, an option without a text.
    let mut d = base.clone();
    d.nodes[0].payload.as_mut().unwrap()[2] = 0x77;
    d.nodes[3].children[2] = Some(5);
    assert_eq!(
        codes(&d),
        [
            ("unknown_variable", Level::Warning),
            ("no_opening", Level::Warning),
            ("no_label", Level::Warning)
        ]
    );
    // An old issue stays old when the nodes move.
    let old = check::check(&d, Facts::default());
    let (moved, _) = edited(
        d,
        &edits(serde_json::json!([{"do": "set", "on": {"node": "start"}, "variable": 0x49}])),
    )
    .unwrap();
    let new = check::new_issues(check::check(&moved, Facts::default()), &old);
    assert!(new.is_empty(), "{new:?}");
}

#[test]
fn a_list_of_many_dialogues_names_lost_nodes_in_one_line() {
    let mut d = mini::sample_dialogue();
    d.nodes[0].children.fill(None);
    let issues = check::check(&d, Facts::default());
    let lost = issues.iter().filter(|i| i.code == "unreachable").count();
    assert!(lost > 1, "{issues:?}");
    let lines = check::lines(&issues);
    let told: Vec<_> = lines
        .iter()
        .filter(|l| l.contains("nobody gets to"))
        .collect();
    assert_eq!(told.len(), 1, "{lines:?}");
    assert!(told[0].starts_with(&format!("{lost} nodes")), "{told:?}");
    assert!(
        !lines.iter().any(|l| l.contains("never reached")),
        "{lines:?}"
    );
}

#[test]
fn an_edit_records_the_tree_the_texts_and_the_voice_at_once() {
    let (_dir, game, catalog) = game();
    let mut ws = Workspace::for_game(&game, None).unwrap();
    let d = catalog.find("00c0ffee").unwrap().clone();
    let languages = language_strings(&game, None, &catalog.languages);
    assert_eq!(languages.len(), 2);
    let before = load(&game, None, &d).unwrap();
    assert_eq!(catalog.check(&d, &before, &languages), []);

    let list = [
        TreeEdit::Line {
            on: None,
            speaker: 2,
            speech: Speech {
                say: Some(Texts::Each(
                    [("en", "A joke."), ("ru", "Шутка.")]
                        .map(|(a, b)| (a.to_owned(), b.to_owned()))
                        .into(),
                )),
                ..Default::default()
            },
            name: Some("joke".into()),
        },
        TreeEdit::Option {
            choice: 3.into(),
            place: None,
            option: super::edit::OptionText {
                text: Some(Texts::All("A joke?".into())),
                label: None,
                to: Some("joke".into()),
            },
        },
    ];
    let done = apply(&game, &mut ws, &catalog, &d, &list, &Voices::new()).unwrap();
    assert_eq!(ws.operations().len(), 1, "one undoable operation");
    assert_eq!(
        (done.strings.len(), done.lines.len(), done.silent.len()),
        (1, 1, 1)
    );
    assert_eq!(done.issues, []);

    let tree = load(&game, Some(&ws), &d).unwrap();
    let joke = done.nodes["joke"];
    assert_eq!(tree.nodes[3].children[2], Some(joke));
    // The catalog with the workspace knows the line and its subtitle.
    assert!(!catalog.is_current(&game, Some(&ws)));
    let after = catalog.updated(&game, Some(&ws)).unwrap();
    assert!(after.is_current(&game, Some(&ws)));
    let event = tree.nodes[joke].word(dlg::LINE_EVENT).unwrap();
    let line = &after.lines(event)[0];
    assert_eq!(after.voices[&mini::NPC_VOICE].places, [line.chv]);
    assert_eq!(after.subtitles[&line.entries[0]], "A joke.");
    let table = after
        .subtitles_of(&game, Some(&ws), &line.entries[0])
        .unwrap()
        .unwrap();
    let ru = speech::language_column(&table, "ru").unwrap();
    assert_eq!(table.strings[ru][0], "Шутка.");
    let languages = language_strings(&game, Some(&ws), &after.languages);
    assert!(
        languages
            .iter()
            .all(|(_, t)| lookup(t, &done.strings[0]).as_deref() == Some("A joke?"))
    );
    let left = after.check(&d, &tree, &languages);
    assert_eq!(codes(&left), ["not_recorded"], "{left:?}");
    assert_eq!(left[0].level, check::Level::Note);
    // The game's own checks of a workspace agree.
    let index = game.build_index(|_| {}).0;
    let report = crate::validate::validate(&game, &index, &ws, &Default::default()).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);

    // A line for the player would go to Dominic's set; a wrong edit records
    // nothing.
    let head = ws.head();
    let bad = edits(serde_json::json!([
        {"do": "option", "choice": 3, "text": "Kept?"},
        {"do": "remove", "node": "nobody"},
    ]));
    let error = apply(&game, &mut ws, &after, &d, &bad, &Voices::new()).unwrap_err();
    assert!(error.to_string().contains("change 2"), "{error}");
    assert_eq!(ws.head(), head);
    ws.undo().unwrap();
    assert_eq!(load(&game, Some(&ws), &d).unwrap(), before);
    let undone = after.updated(&game, Some(&ws)).unwrap();
    assert!(undone.lines(event).is_empty());
    assert_eq!(undone.subtitles, catalog.subtitles);
    assert_eq!(ws.file_changes().count(), 0);
}

/// With the mod written into the game its new line is in the archive `apply`
/// made: the check finds the recording there, with the workspace and without.
#[test]
fn the_recordings_of_an_applied_mod_are_found() {
    let (dir, game, catalog) = game();
    let mut ws = Workspace::for_game(&game, None).unwrap();
    let d = catalog.find("00c0ffee").unwrap().clone();
    let list = edits(serde_json::json!([
        {"do": "line", "on": null, "speaker": 2, "speech": {"say": "A joke."}, "as": "joke"},
        {"do": "option", "choice": 3, "text": "A joke?", "to": "joke"},
    ]));
    let done = apply(&game, &mut ws, &catalog, &d, &list, &Voices::new()).unwrap();
    ws.apply(&game, crate::workspace::ApplyOptions::default())
        .unwrap();
    assert!(!catalog.is_current(&game, None), "the archives changed");

    let game = GameInstance::open(dir.path()).unwrap();
    let fresh = Catalog::build(&game, &|_, _| {}).unwrap();
    for (catalog, ws) in [
        (fresh, None),
        (catalog.updated(&game, None).unwrap(), None),
        (catalog.updated(&game, Some(&ws)).unwrap(), Some(&ws)),
    ] {
        let tree = load(&game, ws, &d).unwrap();
        let event = tree.nodes[done.nodes["joke"]]
            .word(dlg::LINE_EVENT)
            .unwrap();
        let entry = &catalog.lines(event)[0].entries[0];
        assert_eq!(catalog.subtitles[entry], "A joke.");
        assert!(!catalog.read_entry(&game, ws, entry).unwrap().is_empty());
        let languages = language_strings(&game, ws, &catalog.languages);
        // Found, and silent: nobody recorded it.
        let left = catalog.check(&d, &tree, &languages);
        assert_eq!(codes(&left), ["not_recorded"], "{left:?}");
    }
}

fn wav(path: &std::path::Path, seconds: f64) {
    let pcm = testing::tone(seconds, 32_000);
    let data = crate::resource::audio::wav(&pcm.samples, 1, 32_000);
    std::fs::write(path, data).unwrap();
}

/// A line of a dialogue two characters share goes to the voices of both: one
/// recording for all, or one for each.
#[test]
fn a_shared_line_is_said_by_every_voice() {
    let dir = tempfile::tempdir().unwrap();
    testing::write_game(dir.path()).unwrap();
    mini::write_shared_dialogue(dir.path()).unwrap();
    let game = GameInstance::open(dir.path()).unwrap();
    let catalog = Catalog::build(&game, &|_, _| {}).unwrap();
    let d = catalog.find("00c0ffee").unwrap().clone();
    let usages = catalog.usages_of(&d).to_vec();
    let voices = catalog.speaking(&game, &usages, 2);
    let ids: Vec<u32> = voices.iter().map(|v| v.id).collect();
    assert_eq!(ids, [mini::NPC_VOICE, mini::RECRUIT_VOICE]);
    assert_eq!(voices[1].who, [mini::RECRUIT]);
    let of = |catalog: &Catalog, event: u32| -> Vec<Recording> {
        let list = catalog.recordings(&usages, 2, event);
        list.iter().map(|v| v.recording).collect()
    };
    // The recruit has no line for the greeting: the check names him.
    let hello = string_id(mini::EVENT);
    assert_eq!(
        of(&catalog, hello),
        [Recording::Recorded, Recording::NoLine]
    );
    let languages = language_strings(&game, None, &catalog.languages);
    let tree = load(&game, None, &d).unwrap();
    let issues = catalog.check(&d, &tree, &languages);
    assert!(
        issues
            .iter()
            .any(|i| i.text.contains(mini::RECRUIT) && i.level != check::Level::Error),
        "{issues:?}"
    );

    let (one, two) = (dir.path().join("one.wav"), dir.path().join("two.wav"));
    wav(&one, 0.5);
    wav(&two, 1.0);
    let line = |speech: serde_json::Value| {
        edits(serde_json::json!([
            {"do": "line", "on": {"node": "start"}, "speaker": 2, "speech": speech, "as": "new"},
        ]))
    };
    // One for all: one file, two chatter sets. The same words in a file of
    // his own for the recruit: two files. Nothing: silence for both.
    let cases = [
        (serde_json::json!({"say": "Hi.", "audio": one}), 1, 0),
        (
            serde_json::json!({"say": "Hi.", "audio": one, "recordings": {mini::RECRUIT: two}}),
            2,
            0,
        ),
        (
            serde_json::json!({"say": "Hi.", "recordings": {"71000002": two}}),
            2,
            1,
        ),
        (serde_json::json!({"say": "Hi."}), 1, 2),
    ];
    for (k, (speech, files, silent)) in cases.into_iter().enumerate() {
        let at = dir.path().join(format!("ws{k}"));
        let mut ws = Workspace::for_game(&game, Some(&at)).unwrap();
        let done = apply(&game, &mut ws, &catalog, &d, &line(speech), &Voices::new()).unwrap();
        assert_eq!(done.lines.len(), files, "{done:?}");
        assert_eq!(done.voices.len(), 2);
        assert_eq!(ws.file_changes().count(), files);
        assert!(
            !done
                .issues
                .iter()
                .any(|i| i.text.contains(&done.voices[0].event))
        );
        let now = catalog.updated(&game, Some(&ws)).unwrap();
        let event = string_id(&done.voices[0].event);
        let states = of(&now, event);
        let count = states.iter().filter(|r| **r == Recording::Silence).count();
        assert_eq!(count, silent, "{states:?}");
        assert!(!states.contains(&Recording::NoLine) && !states.contains(&Recording::NoFile));
        let tree = load(&game, Some(&ws), &d).unwrap();
        let lines = now.line_voices(&usages, &tree);
        assert!(
            lines
                .iter()
                .any(|l| l.event == done.voices[0].event && l.voices.len() == 2)
        );
        assert_eq!(ws.operations().len(), 1);
    }

    // The silent line is recorded afterwards: his own for one, then the rest.
    let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws3"))).unwrap();
    let mut now = catalog.updated(&game, Some(&ws)).unwrap();
    let tree = load(&game, Some(&ws), &d).unwrap();
    let node = (0..tree.nodes.len())
        .find(|&i| {
            tree.nodes[i]
                .word(dlg::LINE_EVENT)
                .is_some_and(|e| e != hello)
        })
        .unwrap();
    let event = tree.nodes[node].word(dlg::LINE_EVENT).unwrap();
    for (change, expected) in [
        (
            serde_json::json!({"recordings": {mini::RECRUIT: two}}),
            [Recording::Silence, Recording::Recorded],
        ),
        (serde_json::json!({"audio": one}), [Recording::Recorded; 2]),
    ] {
        let mut change = change;
        change["do"] = "record".into();
        change["node"] = node.into();
        let list = edits(serde_json::json!([change]));
        let done = apply(&game, &mut ws, &now, &d, &list, &Voices::new()).unwrap();
        assert_eq!(done.voices.len(), 1, "the other voice stays as it is");
        now = now.updated(&game, Some(&ws)).unwrap();
        assert_eq!(of(&now, event), expected);
        assert_eq!(load(&game, Some(&ws), &d).unwrap(), tree);
        let said = now.recordings(&usages, 2, event);
        assert_eq!(said.len(), 2);
    }
    for line in now.lines(event) {
        assert_eq!(now.subtitles[&line.entries[0]], "Hi.", "the words stay");
    }
    // Both have it now: a common recording has nobody to go to; an unknown
    // name says who there is.
    let head = ws.head();
    for (change, text) in [
        (serde_json::json!({"audio": one}), "every voice"),
        (
            serde_json::json!({"recordings": {"nobody": one}}),
            mini::RECRUIT,
        ),
    ] {
        let mut change = change;
        change["do"] = "record".into();
        change["node"] = node.into();
        let list = edits(serde_json::json!([change]));
        let error = apply(&game, &mut ws, &now, &d, &list, &Voices::new()).unwrap_err();
        assert!(error.to_string().contains(text), "{error}");
    }
    assert_eq!(ws.head(), head);
}

/// Two projects make the same edit: their texts and events have their own
/// names, so the two mods do not overwrite each other.
#[test]
fn two_workspaces_give_different_names() {
    let (dir, game, catalog) = game();
    let d = catalog.find("00c0ffee").unwrap().clone();
    let list = edits(serde_json::json!([
        {"do": "option", "choice": 3, "text": "Mine", "to": "end"},
    ]));
    let mut names = Vec::new();
    for ws in ["one", "two"] {
        let mut ws = Workspace::for_game(&game, Some(&dir.path().join(ws))).unwrap();
        let done = apply(&game, &mut ws, &catalog, &d, &list, &Voices::new()).unwrap();
        names.extend(done.strings);
        let again = apply(
            &game,
            &mut ws,
            &catalog,
            &d,
            &[TreeEdit::Option {
                choice: NodeName::Number(3),
                place: None,
                option: super::edit::OptionText {
                    text: Some(Texts::All("Second".into())),
                    ..Default::default()
                },
            }],
            &Voices::new(),
        )
        .unwrap();
        names.extend(again.strings);
    }
    let count = names.len();
    names.sort();
    names.dedup();
    assert_eq!((count, names.len()), (4, 4));
}

fn script() -> Script {
    serde_json::from_value(serde_json::json!({
        "name": "doctor_guard",
        "clips": "00c0ffee",
        "again": "back",
        "nodes": [
            {"id": "hello", "who": "npc", "say": {"en": "Stop.", "ru": "Стой."}},
            {"id": "menu", "seconds": 20, "timeout": "end", "options": [
                {"text": {"en": "I am a friend", "ru": "Я свой"}, "to": "in"},
                {"text": "Sorry", "to": "away"},
            ]},
            {"id": "in", "who": "npc", "event": "F2F_HELLO", "result": 1, "next": "end"},
            {"id": "away", "who": "player", "say": "I am leaving.", "result": 2, "next": "end"},
            {"id": "back", "who": "npc", "event": "F2F_HELLO"},
        ],
        "start": {"group": "gf2/globals_global#4", "message": "guard_spawned",
                  "npc": mini::CHARACTER.to_string(),
                  "results": ["guard_friend", "guard_away"]},
    }))
    .unwrap()
}

#[test]
fn a_new_dialogue_is_made_whole() {
    let (_dir, game, catalog) = game();
    let index = game.build_index(|_| {}).0;
    let mut ws = Workspace::for_game(&game, None).unwrap();
    let made = create(&game, &index, &mut ws, &catalog, &script(), &|_| false).unwrap();
    assert_eq!(ws.operations().len(), 1);
    assert_eq!(made.recorded.issues, []);
    assert_eq!(
        (made.recorded.lines.len(), made.recorded.strings.len()),
        (2, 2)
    );
    assert_eq!(made.started_by, Some(("gf2/globals_global#4".into(), 1)));

    // As the editor sees it: the staged game with the workspace.
    let staged = ws.stage(&game).unwrap();
    let all = Catalog::build_with(&staged, Some(&ws), &|_, _| {}).unwrap();
    let d = all.find("doctor_guard").unwrap();
    let tree = load(&staged, Some(&ws), d).unwrap();
    // The shape of the game's dialogues.
    assert_eq!(tree.nodes[0].kind, dlg::KIND_IF_EQUAL);
    assert_eq!(tree.nodes[0].payload, Some(vec![0, 0, 0x0E, 0]));
    assert_eq!(
        tree.nodes[0].children,
        [Some(made.recorded.nodes["back"]), Some(1)]
    );
    assert_eq!(tree.nodes.last().unwrap().kind, KIND_END);
    let languages = language_strings(&staged, Some(&ws), &all.languages);
    // Two new lines wait for their recordings, one of each speaker.
    let left = all.check(d, &tree, &languages);
    assert_eq!(codes(&left), ["not_recorded"; 2], "{left:?}");
    // It is known who starts it, and with whose voice.
    let users = all.usages_of(d);
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].npc, Some(mini::CHARACTER));
    assert_eq!(all.voices_of(&users[0]), [mini::NPC_VOICE]);
    let g = crate::level::edit::current_group(
        &staged,
        &ws,
        crate::level::Location {
            stream: users[0].stream,
            resource: users[0].resource,
        },
    )
    .unwrap();
    let value = |attr: u16| g.attr(&g.objects[1], CHANGE_NPC_SETTINGS, attr).cloned();
    assert_eq!(value(0), Some(Value::String("guard_spawned".into())));
    assert_eq!(value(4), Some(Value::String("guard_away".into())));
    assert_eq!(value(27), Some(Value::String(made.path.clone())));
    // The banks of the clips came along.
    let stream = staged.find_stream(&made.stream).unwrap();
    assert_eq!(
        staged.open_stream(stream).unwrap().layout().resources.len(),
        2
    );

    // The conversation runs: the friend's way, then again.
    let mut run = Run::start(&tree, BTreeMap::new());
    run.next(&tree);
    run.choose(&tree, 1).unwrap();
    run.next(&tree);
    assert_eq!(run.state, State::Ended);
    assert_eq!(run.variables.get(&0x27), Some(&1));
    assert_eq!(run.variables.get(&0x23), None);
    let again = Run::start(&tree, run.variables);
    assert_eq!(
        again.state,
        State::Line {
            node: made.recorded.nodes["back"]
        }
    );

    // The same name is taken now; undoing takes everything back.
    let error = create(&staged, &index, &mut ws, &all, &script(), &|_| false).unwrap_err();
    assert!(error.to_string().contains("already"), "{error}");
    ws.undo().unwrap();
    assert!(ws.is_empty(), "nothing is left");
}

#[test]
fn a_dialogue_reads_as_a_text() {
    let (_dir, game, catalog) = game();
    let d = catalog.find("00c0ffee").unwrap();
    let tree = load(&game, None, d).unwrap();
    let languages = language_strings(&game, None, &catalog.languages);
    let (_, ru) = languages.iter().find(|(c, _)| c == "ru").unwrap();
    let texts = read::Texts {
        catalog: &catalog,
        game: &game,
        ws: None,
        strings: Some(ru),
        language: "ru",
    };
    let parts = read::read(&texts, d, &tree);
    let who = catalog.character_name(catalog.usages_of(d)).unwrap();
    // The words are those of the character's own chatter set.
    assert_eq!(
        read::text(&parts),
        format!(
            "   #0 set 0x49 = true  (opening: needed before the first line for the menu to appear)\n   \
             #1 set 0x30 = true  (opening: starts a timer of the conversation (needed for the menu))\n   \
             #2 {who}: Hello, I am the clerk.  [F2F_HELLO]\n   \
             #3 ANSWER\n          left: Да -> #4\n         right: Нет -> #5\n   \
             #4 PLAYER: Hello, I am Dominic.  [F2F_HELLO]\n   \
             #5 END\n"
        )
    );
}

#[test]
fn a_character_gets_another_dialogue() {
    let (_dir, game, catalog) = game();
    let index = game.build_index(|_| {}).0;
    let mut ws = Workspace::for_game(&game, None).unwrap();
    let start = Start {
        group: "gf2/globals_global#4".into(),
        object: Some(0),
        ..Default::default()
    };
    let path = "gf2\\globalfolder\\dlg\\other";
    let (_, users) = attach(&game, &index, &mut ws, path, &start, &|_| false).unwrap();
    assert_eq!(users[0].class, "CommonNPC");
    let results = Start {
        results: vec!["x".into()],
        ..start
    };
    assert!(attach(&game, &index, &mut ws, path, &results, &|_| false).is_err());
    // Nobody tells whose words these are.
    let mut nobody = script();
    nobody.start = None;
    let error = create(&game, &index, &mut ws, &catalog, &nobody, &|_| false).unwrap_err();
    assert!(error.to_string().contains("who speaks"), "{error}");
    assert_eq!(ws.operations().len(), 1, "a failed dialogue leaves nothing");
}

/// An object that is there already gets what makes the player's action
/// "Talk" (26), and keeps what it says itself.
#[test]
fn a_given_object_lets_the_player_talk() {
    use crate::level::edit::{GroupAt, current_group_at, set_group};
    let (_dir, game, catalog) = game();
    let index = game.build_index(|_| {}).0;
    let mut ws = Workspace::for_game(&game, None).unwrap();
    let made = create(&game, &index, &mut ws, &catalog, &script(), &|_| false).unwrap();
    let at = GroupAt::Game(crate::level::Location {
        stream: game.find_stream("gf2/globals_global").unwrap(),
        resource: 4,
    });
    let start = Start {
        group: "gf2/globals_global#4".into(),
        object: Some(1),
        ..Default::default()
    };
    for (own, after) in [(None, 2), (Some(Value::Int(6)), 6)] {
        let mut g = current_group_at(&game, &ws, &at).unwrap();
        g.set_class_attr(1, CHANGE_NPC_SETTINGS, 26, own).unwrap();
        set_group(&game, &mut ws, &at, &g, "Own").unwrap();
        attach(&game, &index, &mut ws, &made.path, &start, &|_| false).unwrap();
        let g = current_group_at(&game, &ws, &at).unwrap();
        assert_eq!(
            g.attr(&g.objects[1], CHANGE_NPC_SETTINGS, 26),
            Some(&Value::Int(after))
        );
    }
}

/// The character who appears with the message a `ChangeNPCSettings` waits for
/// is the one it speaks to; two of them are not known apart.
#[test]
fn the_character_is_the_one_who_appears_with_the_message() {
    use crate::logic_graph::LogicSchema;
    let guid = |n: u8| {
        let mut guid = *b"\0SIMOBJ\0\0\0\0\0\0TST";
        guid[0] = n;
        Guid(guid)
    };
    let text = |s: &str| Some(Value::String(s.into()));
    let mut group = SimGroup::empty();
    let mut add = |class: u32, id: u8, attrs: &[(u16, Option<Value>)]| {
        let layout = LogicSchema::gf2().layout(class).unwrap();
        let at = group.push_object(class, guid(id), layout).unwrap();
        for (attr, value) in attrs {
            group
                .set_class_attr(at, class, *attr, value.clone())
                .unwrap();
        }
    };
    let path = text("gf2\\globalfolder\\dlg\\shop");
    add(SIM_NPC, 1, &[(1, Some(Value::Guid(guid(9))))]);
    add(NPC_REQUESTER, 2, &[(1, Some(Value::Guid(guid(1))))]);
    let point = [(0, Some(Value::Guid(guid(2)))), (6, text("Shop_spawned"))];
    add(SPAWN_POINT, 3, &point);
    add(
        CHANGE_NPC_SETTINGS,
        4,
        &[(0, text("shop_spawned")), (27, path.clone())],
    );
    add(CHANGE_NPC_SETTINGS, 5, &[(0, text("other")), (27, path)]);
    let read = |group: &SimGroup| {
        let mut scan = Scan::default();
        usages_of(&group.encode(), 0, 0, &mut scan).unwrap();
        let spawned: Vec<_> = scan.usages.iter().map(|(_, u)| u.spawned).collect();
        (spawned, scan.people)
    };
    assert_eq!(
        read(&group),
        (vec![Some(guid(1)), None], vec![(guid(1), guid(9))])
    );
    let layout = LogicSchema::gf2().layout(NPC_REQUESTER).unwrap();
    let other = group.push_object(NPC_REQUESTER, guid(6), layout).unwrap();
    group
        .set_class_attr(other, NPC_REQUESTER, 1, Some(Value::Guid(guid(7))))
        .unwrap();
    let layout = LogicSchema::gf2().layout(SPAWN_POINT).unwrap();
    let point = group.push_object(SPAWN_POINT, guid(8), layout).unwrap();
    for (attr, value) in [(0, Some(Value::Guid(guid(6)))), (6, text("shop_spawned"))] {
        group
            .set_class_attr(point, SPAWN_POINT, attr, value)
            .unwrap();
    }
    assert_eq!(read(&group).0, [None, None]);
}
