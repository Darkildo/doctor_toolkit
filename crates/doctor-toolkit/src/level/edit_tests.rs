//! Edits of several SimGroups and streams: GUIDs of new objects, one
//! operation per action, nothing left behind by an error.

use std::collections::HashSet;
use std::path::Path;

use super::edit::{self, GroupAt, ModelChoice};
use super::navgraph::{self, GraphRef};
use super::{Location, TYPE_SIMGROUP, many, refs};
use crate::container::ustream::{FileHeader, ResourceHeader, Storage, StreamWriter};
use crate::create::{TYPE_GRAPH, TYPE_MESH, TYPE_METAMODEL};
use crate::game::GameInstance;
use crate::io::Endian;
use crate::resource::graph::{Graph, NeighbourLink};
use crate::resource::simgroup::{CLASS_ENTITY, CLASS_SYSTEM_COMMANDS, Guid, SimGroup, Value};
use crate::testing as mini;
use crate::workspace::{ResourceKey, Workspace};

fn none(_: &Guid) -> bool {
    false
}

fn header(type_id: u32, id: u32) -> ResourceHeader {
    ResourceHeader {
        mem_policy: crate::hash::sdbm(b"default"),
        alignment: 16,
        type_id,
        ids: [id; 4],
        data_size: 0,
    }
}

/// The miniature game with a town whose stream [`mini::GLOBALS`] holds
/// `groups` instead.
fn game_with(root: &Path, groups: &[SimGroup]) -> GameInstance {
    mini::write_game(root).unwrap();
    mini::write_extra_streams(root).unwrap();
    mini::write_town(root).unwrap();
    let mut out = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    for (k, g) in groups.iter().enumerate() {
        out.push_resource(
            &header(TYPE_SIMGROUP, 0x61 + k as u32),
            &g.encode(),
            Storage::RefPack,
        )
        .unwrap();
    }
    std::fs::write(root.join(format!("{}.str", mini::GLOBALS)), out.finish()).unwrap();
    GameInstance::open(root).unwrap()
}

/// A group of `n` entities; entity 0 names entity `n - 1` by its GUID.
fn entities(n: u8, tag: u8) -> SimGroup {
    let mut g = SimGroup::empty();
    for k in 0..n {
        let mut guid = *b"\x31\x32\x33\x34\x35\x36\x37\x38DOCTORTK";
        guid[0] = tag;
        guid[1] = k;
        g.push_object(
            CLASS_ENTITY,
            Guid(guid),
            &[(CLASS_SYSTEM_COMMANDS, 4), (CLASS_ENTITY, 4)],
        )
        .unwrap();
    }
    g
}

fn at(game: &GameInstance, stream: &str, resource: usize) -> Location {
    Location {
        stream: game.find_stream(stream).unwrap(),
        resource,
    }
}

/// The SimGroup and the metamodel of the yard of the miniature game.
fn yard(game: &GameInstance) -> (Location, Location) {
    let stream = game.find_stream(mini::YARD).unwrap();
    let file = game.open_stream(stream).unwrap();
    let find = |t: u32| {
        let resource = file
            .layout()
            .resources
            .iter()
            .position(|r| r.header.type_id == t)
            .unwrap();
        Location { stream, resource }
    };
    (find(TYPE_SIMGROUP), find(TYPE_METAMODEL))
}

/// A04-01: two authors make the same edits of the same game.
#[test]
fn independent_workspaces_give_new_objects_and_clones_other_ids() {
    let dir = tempfile::tempdir().unwrap();
    let game = game_with(dir.path(), &[entities(1, 1)]);
    let index = game.build_index(|_| {}).0;
    let (group, model) = yard(&game);
    let make = |folder: &str| {
        let mut ws = Workspace::for_game(&game, Some(&dir.path().join(folder))).unwrap();
        let added = edit::add(
            &game,
            &index,
            &mut ws,
            group,
            (group, 0),
            ModelChoice::Clone(model),
            None,
            &none,
            true,
        )
        .unwrap();
        let copy = edit::duplicate(&game, &mut ws, group, 0, [0.0; 3], &none).unwrap();
        (added.guid, added.model, copy.1)
    };
    let (a, b) = (make("a"), make("b"));
    assert_ne!(a.0, b.0);
    assert_ne!(a.1, b.1);
    assert_ne!(a.2, b.2);
}

/// F01: the same place in two groups, and one group copied twice.
#[test]
fn new_guids_do_not_repeat_inside_a_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let game = game_with(dir.path(), &[entities(2, 1), entities(2, 2)]);
    let index = game.build_index(|_| {}).0;
    let ws_dir = dir.path().join("ws");
    let mut ws = Workspace::for_game(&game, Some(&ws_dir)).unwrap();
    let (first, second) = (at(&game, mini::GLOBALS, 0), at(&game, mini::GLOBALS, 1));
    let mut seen = HashSet::new();
    let mut new = |guid: Guid| assert!(seen.insert(guid), "{guid} twice");
    for group in [first, second] {
        new(edit::duplicate(&game, &mut ws, group, 0, [0.0; 3], &none)
            .unwrap()
            .1);
    }
    for _ in 0..2 {
        let from = GroupAt::Game(first);
        let made = edit::add_group(
            &game,
            &index,
            &mut ws,
            mini::GLOBALS,
            Some((&from, None)),
            &none,
        )
        .unwrap();
        made.guids.iter().for_each(|g| new(g.1));
    }
    // After a removal the group has the length it had before the first copy.
    edit::remove(&game, &mut ws, first, 0).unwrap();
    drop(ws);
    let mut ws = Workspace::open(&ws_dir).unwrap();
    new(edit::duplicate(&game, &mut ws, first, 0, [0.0; 3], &none)
        .unwrap()
        .1);
    // An undone copy may give its GUID to the next one, never to two.
    let undone = edit::duplicate(&game, &mut ws, first, 0, [0.0; 3], &none)
        .unwrap()
        .1;
    ws.undo().unwrap();
    let next = edit::duplicate(&game, &mut ws, first, 0, [0.0; 3], &none)
        .unwrap()
        .1;
    assert_eq!(undone, next, "the same edit gives the same GUID");
    new(next);
}

/// A04-05, F02: the clone holds the edits of the workspace.
#[test]
fn a_clone_starts_from_the_edited_model() {
    let dir = tempfile::tempdir().unwrap();
    let game = game_with(dir.path(), &[entities(1, 1)]);
    let index = game.build_index(|_| {}).0;
    let (group, model) = yard(&game);
    let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();
    let mut data = ws
        .current_data(&game, model.stream, model.resource)
        .unwrap();
    // The metamodel shows its mesh in the state `crate`; any byte of a value
    // does to tell the edit.
    let at = data.len() - 1;
    data[at] ^= 0x01;
    ws.set_resource(&game, model.stream, model.resource, data.clone(), "edit")
        .unwrap();
    let added = edit::add(
        &game,
        &index,
        &mut ws,
        group,
        (group, 0),
        ModelChoice::Clone(model),
        None,
        &none,
        false,
    )
    .unwrap();
    let key = added
        .cloned
        .iter()
        .find(|k| k.type_id == TYPE_METAMODEL)
        .unwrap();
    let clone = ws.data(key).unwrap().unwrap();
    assert_eq!(clone.len(), data.len());
    assert_eq!(clone[at], data[at], "the clone has the edited byte");
    assert!(added.cloned.iter().any(|k| k.type_id == TYPE_MESH));

    // The object and its clones are one operation.
    let label = ws.undo_label().unwrap().to_owned();
    assert!(label.starts_with("Add object"), "{label}");
    ws.undo().unwrap();
    assert_eq!(ws.len(), 1, "only the edit of the model is left");
}

/// F03: an object that cannot show a model leaves no clone behind.
#[test]
fn a_refused_object_records_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut logic = SimGroup::empty();
    logic
        .push_object(0x1234, Guid(*b"LOGICOBJECTTEMPL"), &[(0x1234, 2)])
        .unwrap();
    let game = game_with(dir.path(), &[logic]);
    let index = game.build_index(|_| {}).0;
    let (group, model) = yard(&game);
    let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();
    edit::duplicate(&game, &mut ws, group, 0, [0.0; 3], &none).unwrap();
    let before = ws.manifest().resources.clone();
    let template = at(&game, mini::GLOBALS, 0);
    for position in [None, Some([1.0, 2.0, 3.0])] {
        edit::add(
            &game,
            &index,
            &mut ws,
            group,
            (template, 0),
            ModelChoice::Clone(model),
            position,
            &none,
            false,
        )
        .unwrap_err();
        assert_eq!(ws.operations().len(), 1);
        assert_eq!(ws.manifest().resources, before);
    }
}

/// A04-16, F09.
#[test]
fn removing_from_an_empty_group_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let game = game_with(dir.path(), &[SimGroup::empty()]);
    let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();
    let group = at(&game, mini::GLOBALS, 0);
    for object in [0, 5] {
        let e = edit::remove(&game, &mut ws, group, object).unwrap_err();
        assert!(e.to_string().contains("no object"), "{e}");
    }
    assert!(ws.operations().is_empty());
}

/// F10 and A04-10: references are counted when every object is gone, and
/// those of other groups are found.
#[test]
fn references_to_removed_objects_are_found_in_the_whole_game() {
    let dir = tempfile::tempdir().unwrap();
    // LuaAudioScript.0 is a GUID.
    let class = crate::script::deploy::CLASS_LUA_AUDIO_SCRIPT;
    let slot = (0..4)
        .find(|&i| {
            SimGroup::empty().attr_kind(class, i) == Some(crate::resource::simgroup::Kind::Guid)
        })
        .unwrap();
    let naming = |tag: u8, target: Guid| {
        let mut g = entities(1, tag);
        let guid = Guid([tag; 16].map(|b| b.wrapping_add(7)));
        let mut bytes = guid.0;
        bytes[1] = 0;
        let o = g.push_object(class, Guid(bytes), &[(class, 4)]).unwrap();
        g.set_class_attr(o, class, slot, Some(Value::Guid(target)))
            .unwrap();
        g
    };
    // Group 0: object 1 names object 0. Group 1: its object 1 does too.
    let target = entities(1, 1).objects[0].guid;
    let game = game_with(dir.path(), &[naming(1, target), naming(2, target)]);
    let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();
    let group = GroupAt::Game(at(&game, mini::GLOBALS, 0));

    let all = refs::references_to(&game, &ws, &HashSet::from([target])).unwrap();
    assert_eq!(all.len(), 2, "{all:?}");
    ws.remove_resources(&game, "Remove entire group", &[all[1].key.clone()])
        .unwrap();
    let remaining = refs::references_to(&game, &ws, &HashSet::from([target])).unwrap();
    assert_eq!(remaining, all[..1]);
    ws.undo().unwrap();
    let left =
        many::remove_many(&game, &mut ws, &[(group.clone(), 0), (group.clone(), 1)]).unwrap();
    assert_eq!(left, 0, "nothing is left in the group");
    assert_eq!(refs::removed_objects(&ws).len(), 2);
    let elsewhere = refs::references_to(&game, &ws, &refs::removed_objects(&ws)).unwrap();
    assert_eq!(elsewhere.len(), 1);
    assert_eq!((elsewhere[0].key.ids[0], elsewhere[0].object), (0x62, 1));
    ws.undo().unwrap();
    assert_eq!(many::remove_many(&game, &mut ws, &[(group, 0)]).unwrap(), 1);
}

// ------------------------------------------------------ navigation graphs

/// The miniature game with a second graph (in [`mini::GLOBALS`]) that links
/// to node 2 of the graph of [`mini::NAV`].
fn linked_graphs(root: &Path) -> GameInstance {
    game_with(root, &[]);
    let game = GameInstance::open(root).unwrap();
    let nav = game
        .open_stream(game.find_stream(mini::NAV).unwrap())
        .unwrap();
    let target = Graph::parse(&nav.resource_data(0).unwrap()).unwrap();
    let mut origin = Graph::new(Guid([3; 16]), target.flags);
    origin.add_node([25.0, 0.0, 0.0], 0.5).unwrap();
    origin.neighbours.push(target.guid);
    origin.nodes[0].neighbour_links.push(NeighbourLink {
        neighbour: 0,
        node: 2,
        length: 5.0,
        flags: 0,
        properties: None,
    });
    origin.rebuild_rtree();
    let mut out = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    out.push_resource(
        &header(TYPE_GRAPH, 0x0303_0303),
        &origin.to_bytes().unwrap(),
        Storage::Raw,
    )
    .unwrap();
    std::fs::write(root.join(format!("{}.str", mini::GLOBALS)), out.finish()).unwrap();
    GameInstance::open(root).unwrap()
}

/// The edited graph, the number of its nodes and the node the other graph
/// links to.
fn graphs(game: &GameInstance, ws: &Workspace) -> (GraphRef, usize, Vec<u16>) {
    let streams = [mini::NAV, mini::GLOBALS].map(|s| game.find_stream(s).unwrap());
    let (mut list, failed) = navgraph::graphs_of_streams(game, Some(ws), &streams).unwrap();
    assert!(failed.is_empty(), "{failed:?}");
    let links = &list[1].graph.nodes[0].neighbour_links;
    let linked = links.iter().map(|l| l.node).collect();
    let nodes = list[0].graph.nodes.len();
    (list.swap_remove(0), nodes, linked)
}

/// A04-02, A04-03, F17, F18.
#[test]
fn removing_a_node_is_one_operation_that_names_every_stream() {
    let dir = tempfile::tempdir().unwrap();
    let game = linked_graphs(dir.path());
    let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();
    let (mut g, _, _) = graphs(&game, &ws);
    let map = g.graph.remove_node(0).unwrap();
    let saved = navgraph::save_graph(&game, &mut ws, &g, Some(&map), "remove").unwrap();
    assert_eq!(saved.links, 1);
    assert_eq!(saved.streams, [mini::NAV, mini::GLOBALS]);
    assert_eq!(ws.operations().len(), 1);
    assert_eq!((graphs(&game, &ws).1, graphs(&game, &ws).2), (2, vec![1]));
    ws.undo().unwrap();
    assert_eq!((graphs(&game, &ws).1, graphs(&game, &ws).2), (3, vec![2]));
    ws.redo().unwrap();
    assert_eq!((graphs(&game, &ws).1, graphs(&game, &ws).2), (2, vec![1]));
}

/// F16: a file that holds other nodes.
#[test]
fn an_imported_graph_keeps_the_links_of_its_neighbours() {
    let dir = tempfile::tempdir().unwrap();
    let game = linked_graphs(dir.path());
    let ws_dir = dir.path().join("ws");
    let import =
        |change: &dyn Fn(&mut Graph), map: Option<&[Option<u16>]>| -> crate::Result<Vec<u16>> {
            let _ = std::fs::remove_dir_all(&ws_dir);
            let mut ws = Workspace::for_game(&game, Some(&ws_dir)).unwrap();
            let old = graphs(&game, &ws).0;
            let mut new = old.graph.clone();
            change(&mut new);
            new.repair_derived();
            navgraph::import_graph(&game, &mut ws, &old, new, map, "import")?;
            Ok(graphs(&game, &ws).2)
        };
    // The first node is gone: the link follows by position.
    let first_gone = |g: &mut Graph| {
        g.remove_node(0).unwrap();
    };
    assert_eq!(import(&first_gone, None).unwrap(), [1]);
    // Nodes in another order, as many as before.
    let swapped = |g: &mut Graph| {
        let positions: Vec<_> = g.nodes.iter().map(|n| n.position).collect();
        g.nodes[0].position = positions[2];
        g.nodes[2].position = positions[0];
    };
    assert_eq!(import(&swapped, None).unwrap(), [0]);
    // A moved node keeps its number.
    let moved = |g: &mut Graph| g.nodes[2].position[0] += 1.0;
    assert_eq!(import(&moved, None).unwrap(), [2]);
    // The linked node is not there and the count differs: refused, unless
    // the caller says where it went.
    let last_gone = |g: &mut Graph| {
        g.remove_node(2).unwrap();
    };
    let e = import(&last_gone, None).unwrap_err().to_string();
    assert!(e.contains("neighbour") && e.contains("--renumber"), "{e}");
    assert!(!Workspace::exists(&ws_dir), "nothing was recorded");
    assert_eq!(
        import(&last_gone, Some(&[Some(0), Some(1), None])).unwrap(),
        [] as [u16; 0]
    );
}

/// A04-22: a damaged graph gives an error or a graph, not a panic.
#[test]
fn a_graph_with_nan_positions_is_edited_without_a_panic() {
    let mut g = Graph::new(Guid([1; 16]), 0);
    for i in 0..200u32 {
        g.add_node([(i * 7 % 50) as f32, 0.0, 0.0], 0.5).unwrap();
    }
    for node in g.nodes.iter_mut().step_by(3) {
        node.position[0] = f32::NAN;
    }
    g.remove_node(5).unwrap();
}

// ------------------------------------------------------------ zone copies

fn copy_params(also: Vec<String>) -> super::copy_zone::ZoneCopy {
    super::copy_zone::ZoneCopy {
        from: vec![mini::YARD.into(), mini::GLOBALS.into()],
        to: "gf2/town/copy".into(),
        parent: mini::TOWN.into(),
        level: mini::TOWN.into(),
        offset: [100.0, 0.0, 0.0],
        venue: None,
        prefix: None,
        also,
        owner: None,
        follow: Vec::new(),
    }
}

/// A04-06: objects of one copied stream name objects of another.
/// A04-07: one operation, and nothing after an error.
#[test]
fn a_zone_copy_is_one_operation_and_follows_links_between_groups() {
    let dir = tempfile::tempdir().unwrap();
    let class = crate::script::deploy::CLASS_LUA_AUDIO_SCRIPT;
    let slot = (0..4)
        .find(|&i| {
            SimGroup::empty().attr_kind(class, i) == Some(crate::resource::simgroup::Kind::Guid)
        })
        .unwrap();
    let crate_guid = Guid(*b"\x31\x32\x33\x34\x35\x36\x37\x38DOCTORTK");
    let mut naming = SimGroup::empty();
    let o = naming
        .push_object(class, Guid(*b"NAMESTHECRATE001"), &[(class, 4)])
        .unwrap();
    naming
        .set_class_attr(o, class, slot, Some(Value::Guid(crate_guid)))
        .unwrap();
    let game = game_with(dir.path(), &[naming]);
    let index = game.build_index(|_| {}).0;
    let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();

    let wrong = copy_params(vec![format!("{}#0:9999", mini::GLOBALS)]);
    super::copy_zone::copy_zone(&game, &index, &mut ws, &wrong, &none).unwrap_err();
    assert!(ws.is_empty() && ws.operations().is_empty());

    super::copy_zone::copy_zone(&game, &index, &mut ws, &copy_params(Vec::new()), &none).unwrap();
    assert_eq!(ws.operations().len(), 1);
    let groups: Vec<SimGroup> = ws
        .changes()
        .filter(|c| c.key.type_id == TYPE_SIMGROUP)
        .map(|c| SimGroup::parse(&ws.data(&c.key).unwrap().unwrap()).unwrap())
        .collect();
    let copy = |class: u32| {
        groups
            .iter()
            .flat_map(|g| g.objects.iter().map(move |o| (g, o)))
            .find(|(_, o)| o.class == class)
            .unwrap()
    };
    let (_, new_crate) = copy(CLASS_ENTITY);
    let (g, script) = copy(class);
    assert_ne!(new_crate.guid, crate_guid);
    let named = g
        .object_packets(script)
        .flat_map(|p| &p.attrs)
        .find(|a| a.index == slot)
        .unwrap();
    assert_eq!(named.value, Value::Guid(new_crate.guid));
    ws.undo().unwrap();
    assert!(ws.is_empty());
}

#[test]
fn a_resource_key_names_the_group_of_a_reference() {
    let key = ResourceKey::new("gf2/a", &header(TYPE_SIMGROUP, 1));
    let r = refs::Reference {
        guid: String::new(),
        key,
        object: 3,
        class: "SpawnPoint".into(),
        attribute: "SpawnPoint.0".into(),
    };
    assert_eq!(
        r.to_string(),
        "gf2/a:simgroup:00000001 object 3 (SpawnPoint): SpawnPoint.0"
    );
}
