//! The logic graph follows every edit, whoever makes it, and edits the
//! objects it shows, not their neighbours.

use doctor_toolkit::hash::string_id;
use doctor_toolkit::level::Location;
use doctor_toolkit::logic_graph::{Category, LogicSchema};
use doctor_toolkit::resource::simgroup::{Guid, SimGroup, Value};
use doctor_toolkit::testing as mini;

use super::BrowserApp;
use super::details::tests::{Fixture, fixture, fixture_with, frame};
use crate::level_view::LevelAction;
use crate::logic_editor::{LogicAction, LogicEditor};

const MARK: &[u8; 8] = b"LOGICTAB";

fn relay() -> u32 {
    string_id("MessageRelay")
}

/// Adds an object that is no relay and hears a message too (the graph
/// leaves out objects without any); returns its class.
fn push_other(g: &mut SimGroup, n: u8) -> u32 {
    let mut guid = [n; 16];
    guid[8..].copy_from_slice(MARK);
    let schema = LogicSchema::gf2();
    for (class, _, category) in schema.classes() {
        let layout = schema.layout(class).unwrap_or_default();
        if category != Category::Logic || class == relay() || layout.is_empty() {
            continue;
        }
        let mut with = SimGroup::parse(&g.encode()).unwrap();
        let o = with.push_object(class, Guid(guid), layout).unwrap();
        let heard = Value::String(format!("msg_{n}"));
        if with.set_class_attr(o, class, 0, Some(heard)).is_ok() {
            *g = SimGroup::parse(&with.encode()).unwrap();
            return class;
        }
    }
    panic!("another class that hears messages");
}

/// Six relays with the GUIDs 1 to 6, each hearing a message of its own.
fn relays() -> SimGroup {
    let mut g = SimGroup::empty();
    let layout = LogicSchema::gf2()
        .layout(relay())
        .expect("a layout")
        .to_vec();
    for n in 0..6u8 {
        let mut guid = [n + 1; 16];
        guid[8..].copy_from_slice(MARK);
        let o = g.push_object(relay(), Guid(guid), &layout).unwrap();
        let heard = Value::String(format!("msg_{}", n + 1));
        g.set_class_attr(o, relay(), 0, Some(heard)).unwrap();
    }
    SimGroup::parse(&g.encode()).unwrap()
}

fn group(app: &BrowserApp, at: Location) -> SimGroup {
    let (game, ws) = (app.game.as_ref().unwrap(), app.workspace.as_ref().unwrap());
    doctor_toolkit::level::edit::current_group(game, ws, at).unwrap()
}

/// The numbers of the relays the workspace has now; 0 is a new object.
fn objects(app: &BrowserApp, at: Location) -> Vec<u8> {
    group(app, at)
        .objects
        .iter()
        .map(|o| {
            if &o.guid.0[8..] == MARK {
                o.guid.0[0]
            } else {
                0
            }
        })
        .collect()
}

struct Tab {
    f: Fixture,
    tab: u64,
}

impl Tab {
    fn open(name: &str) -> Self {
        Self::of(fixture(name))
    }

    fn of(mut f: Fixture) -> Self {
        let game = f.app.game.clone().unwrap();
        let data = relays().encode();
        f.app
            .workspace_mut()
            .unwrap()
            .set_resource(&game, f.group.stream, f.group.resource, data, "relays")
            .unwrap();
        f.app.after_edit(None);
        let scope = format!("group:{}#{}", mini::LEVEL, f.group.resource);
        f.app.open_logic_tab(&scope, None);
        let mut t = Self { f, tab: 0 };
        t.frames();
        t.tab = *t.f.app.logics.keys().next().unwrap();
        assert_eq!(
            t.shown(),
            [1, 2, 3, 4, 5, 6],
            "{}",
            t.editor().status_for_test()
        );
        t
    }

    fn frames(&mut self) {
        for _ in 0..4 {
            frame(&self.f.ctx, &mut self.f.app);
        }
    }

    fn editor(&mut self) -> &mut LogicEditor {
        self.f.app.logics.get_mut(&self.tab).unwrap()
    }

    fn act(&mut self, action: Option<LogicAction>) {
        let ctx = self.f.ctx.clone();
        self.f.app.logic_action(action.expect("an action"), &ctx);
    }

    fn objects(&self) -> Vec<u8> {
        objects(&self.f.app, self.f.group)
    }

    /// The numbers of the relays the graph shows.
    fn shown(&self) -> Vec<u8> {
        self.f.app.logics[&self.tab_id()]
            .guids_for_test()
            .iter()
            .map(|g| u8::from_str_radix(&g[..2], 16).unwrap())
            .collect()
    }

    fn tab_id(&self) -> u64 {
        *self.f.app.logics.keys().next().unwrap()
    }

    fn remove_in_level(&mut self, object: usize) {
        let (id, at) = (self.f.id, self.f.group);
        self.f
            .app
            .level_action(id, LevelAction::Remove { group: at, object });
    }
}

#[test]
fn the_graph_follows_an_edit_of_the_level() {
    let mut t = Tab::open("logic-level");
    t.remove_in_level(0);
    t.frames();
    assert_eq!(t.shown(), [2, 3, 4, 5, 6]);
    let action = t.editor().delete_for_test(&["03"]);
    t.act(action);
    assert_eq!(t.objects(), [2, 4, 5, 6]);
}

#[test]
fn the_graph_follows_edits_written_to_the_game_at_once() {
    let mut t = Tab::open("logic-direct");
    t.f.app.direct = true;
    for (guid, left) in [("01", vec![2, 3, 4, 5, 6]), ("03", vec![2, 4, 5, 6])] {
        let action = t.editor().delete_for_test(&[guid]);
        t.act(action);
        t.frames();
        assert_eq!(t.objects(), left);
        assert_eq!(t.shown(), left);
    }
}

/// The edit was planned on a graph that is older than the workspace (the
/// Details panel is drawn before the graph): nothing else is edited.
#[test]
fn an_edit_of_an_older_graph_is_refused() {
    let mut t = Tab::open("logic-stale");
    let delete = t.editor().delete_for_test(&["03"]);
    let rename = t.editor().set_message_for_test("03", "msg_new");
    t.remove_in_level(0);
    let left = t.objects();
    let before = group(&t.f.app, t.f.group).encode();
    let steps = t.f.app.workspace.as_ref().unwrap().head();
    for action in [delete, rename] {
        t.act(action);
        assert!(t.f.app.status.contains("GUID 0303"), "{}", t.f.app.status);
        assert_eq!(t.objects(), left);
    }
    assert_eq!(group(&t.f.app, t.f.group).encode(), before);
    assert_eq!(t.f.app.workspace.as_ref().unwrap().head(), steps);
    // Read again, the graph edits what it shows.
    t.frames();
    let rename = t.editor().set_message_for_test("03", "msg_new");
    t.act(rename);
    let g = group(&t.f.app, t.f.group);
    let heard = |n: usize| {
        let mut packets = g.object_packets(&g.objects[n]);
        packets.find(|p| p.class.0 == relay()).unwrap().attrs[0].clone()
    };
    assert_eq!(heard(1).value, Value::String("msg_new".into()));
    assert_eq!(heard(0).value, Value::String("msg_2".into()));
}

#[test]
fn the_clipboard_keeps_the_object_that_was_copied() {
    let mut t = Tab::open("logic-clipboard");
    let game = t.f.app.game.clone().unwrap();
    let mut g = group(&t.f.app, t.f.group);
    let other = push_other(&mut g, 7);
    let at = t.f.group;
    t.f.app
        .workspace_mut()
        .unwrap()
        .set_resource(&game, at.stream, at.resource, g.encode(), "a counter")
        .unwrap();
    t.f.app.after_edit(None);
    t.frames();
    // Cut: copied, then removed together with an earlier object.
    let ws = t.f.app.workspace.take();
    t.editor().copy_for_test(&["07"], ws.as_ref());
    t.f.app.workspace = ws;
    let action = t.editor().delete_for_test(&["01", "07"]);
    t.act(action);
    t.frames();
    assert_eq!(t.objects(), [2, 3, 4, 5, 6]);
    let action = t.editor().paste_for_test();
    t.act(action);
    assert_eq!(t.objects(), [2, 3, 4, 5, 6, 0]);
    let pasted = group(&t.f.app, at).objects[5].class;
    assert_eq!(pasted, other);
}

#[test]
fn deleting_leaves_nothing_selected() {
    let mut t = Tab::open("logic-delete");
    t.editor().select_for_test(&["03"]);
    let action = t.editor().delete_for_test(&[]);
    t.act(action);
    t.frames();
    assert_eq!(t.objects(), [1, 2, 4, 5, 6]);
    assert!(t.editor().selection_for_test().is_empty());
    assert!(t.editor().delete_for_test(&[]).is_none());
}

#[test]
fn the_selection_follows_its_objects() {
    let mut t = Tab::open("logic-selection");
    t.editor().select_for_test(&["04", "05"]);
    t.remove_in_level(0);
    t.frames();
    let selected = t.editor().selection_for_test();
    let numbers: Vec<&str> = selected.iter().map(|g| &g[..2]).collect();
    assert_eq!(numbers, ["04", "05"]);
}

/// Several nodes are one step of the history.
#[test]
fn several_nodes_are_removed_and_put_back_together() {
    let mut t = Tab::open("logic-one-step");
    let steps = t.f.app.workspace.as_ref().unwrap().head();
    let action = t.editor().delete_for_test(&["02", "03", "05"]);
    t.act(action);
    assert_eq!(t.objects(), [1, 4, 6]);
    assert_eq!(t.f.app.workspace.as_ref().unwrap().head(), steps + 1);
    t.f.app.undo();
    assert_eq!(t.objects(), [1, 2, 3, 4, 5, 6]);
    t.frames();
    assert_eq!(t.shown(), [1, 2, 3, 4, 5, 6]);
}

/// A script is an object of a SimGroup: Deploy and Remove change what the
/// level and the graph show, and the graph goes on editing what it shows.
#[test]
fn the_graph_follows_a_script_put_into_the_level() {
    use crate::script_editor::{ScriptAction, ScriptEditor};
    // With the stream the game's own scripts are in: the template.
    let mut t = Tab::of(fixture_with("logic-script", |dir| {
        mini::write_extra_streams(dir).unwrap();
    }));
    let graph = ScriptEditor::default().graph().clone();
    let name = graph.chunk_name();
    let chunk = doctor_toolkit::script::compile(&graph).chunk.unwrap();
    let in_level = |t: &Tab| {
        let level = t.f.app.levels[&t.f.id].level().unwrap();
        level.groups[0].objects.len()
    };
    t.f.app.script_action(ScriptAction::Deploy {
        stream: mini::LEVEL.to_owned(),
        graph: Box::new(graph),
        chunk,
    });
    assert_eq!(t.objects().len(), 7, "{}", t.f.app.script_editor.status);
    assert_eq!(in_level(&t), 7);
    t.frames();
    let action = t.editor().delete_for_test(&["03"]);
    t.act(action);
    assert_eq!(t.objects().len(), 6);
    t.f.app.script_action(ScriptAction::Remove {
        stream: mini::LEVEL.to_owned(),
        name,
    });
    assert_eq!(t.objects(), [1, 2, 4, 5, 6]);
    assert_eq!(in_level(&t), 5);
    t.frames();
    assert_eq!(t.shown(), [1, 2, 4, 5, 6]);
}

/// A step that fails half way leaves nothing of itself behind.
#[test]
fn an_operation_of_several_edits_is_all_or_nothing() {
    use super::level::one_operation;
    let mut t = Tab::open("logic-all-or-nothing");
    let game = t.f.app.game.clone().unwrap();
    let at = t.f.group;
    let ws = t.f.app.workspace_mut().unwrap();
    let steps = ws.head();
    let result: Result<(), String> = one_operation(ws, "two edits", |ws| {
        doctor_toolkit::level::edit::remove(&game, ws, at, 0).map_err(|e| e.to_string())?;
        Err("the second edit failed".into())
    });
    assert_eq!(result.unwrap_err(), "the second edit failed");
    assert_eq!(ws.head(), steps);
    assert_eq!(t.objects(), [1, 2, 3, 4, 5, 6]);
}
