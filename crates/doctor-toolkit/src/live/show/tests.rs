use std::time::Duration;

use super::*;
use crate::live::fake::{FakeGame, FakeWorld};
use crate::live::{Config, Endpoint};
use crate::resource::simgroup::{ATTR_SET_MODEL, CLASS_ENTITY};
use crate::testing::{self, LEVEL, MATERIAL_NAME, TEX_DATA, TEX_HEADER, TEXTURE_HASH};
use crate::workspace::ResourceEdit;

struct Bench {
    _dir: tempfile::TempDir,
    game: GameInstance,
    ws: Workspace,
    fake: FakeGame,
}

fn index_of(game: &GameInstance, type_id: u32) -> usize {
    let file = game.open_stream(game.find_stream(LEVEL).unwrap()).unwrap();
    file.layout()
        .resources
        .iter()
        .position(|r| r.header.type_id == type_id)
        .unwrap()
}

impl Bench {
    /// The miniature game, its level loaded in the fake game.
    fn new(writes: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        testing::write_game(dir.path()).unwrap();
        let game = GameInstance::open(dir.path()).unwrap();
        let ws = Workspace::create(dir.path().join("ws"), &game).unwrap();
        let fake = FakeGame::start(Config {
            port: 0,
            token: "tok".into(),
            writes,
            fix_input: true,
            journal: true,
            ..Default::default()
        })
        .unwrap();
        let file = game.open_stream(game.find_stream(LEVEL).unwrap()).unwrap();
        {
            let mut w = fake.world.lock().unwrap();
            w.streams = vec!["gf2\\level.str".into()];
            w.textures = vec![(TEXTURE_HASH, 8)];
            w.loaded.materials = vec![crate::hash::crc32(MATERIAL_NAME.as_bytes())];
            w.loaded.groups = vec![(
                "gf2\\level".into(),
                file.resource_data(index_of(&game, TYPE_SIMGROUP)).unwrap(),
            )];
        }
        Self {
            _dir: dir,
            game,
            ws,
            fake,
        }
    }

    fn with<T>(&self, f: impl FnOnce(&mut FakeWorld) -> T) -> T {
        f(&mut self.fake.world.lock().unwrap())
    }

    fn client(&self) -> Client {
        Client::connect(
            &Endpoint {
                port: self.fake.port,
                token: "tok".into(),
            },
            "test",
            Duration::from_secs(5),
        )
        .unwrap()
    }

    fn show(&self) -> Report {
        show(
            &mut self.client(),
            &self.game,
            &self.ws,
            &Options::default(),
        )
        .unwrap()
    }

    fn set(&mut self, index: usize, data: Vec<u8>) {
        self.ws
            .set_resources(
                &self.game,
                "edit",
                self.game.find_stream(LEVEL).unwrap(),
                &[ResourceEdit {
                    index,
                    data,
                    storage: Default::default(),
                }],
            )
            .unwrap()
            .unwrap();
    }

    fn data(&self, index: usize) -> Vec<u8> {
        let file = self
            .game
            .open_stream(self.game.find_stream(LEVEL).unwrap())
            .unwrap();
        file.resource_data(index).unwrap()
    }

    fn shown(&self) -> Vec<ShowItem> {
        self.with(|w| w.loaded.shown.clone())
    }
}

/// Another model for the first object.
fn other_model(data: &[u8], id: u32) -> Vec<u8> {
    let mut group = SimGroup::parse(data).unwrap();
    group
        .set_class_attr(
            0,
            CLASS_ENTITY,
            ATTR_SET_MODEL,
            Some(Value::Guid(Guid::from_resource_id(id))),
        )
        .unwrap();
    group.encode()
}

#[test]
fn a_texture_of_another_size_with_both_its_halves() {
    let mut b = Bench::new(true);
    let mut header = testing::texture_header();
    (header.width, header.height) = (8, 8);
    header.data_size = 32;
    header.set_param(
        crate::resource::tg4::PARAM_DATA_SIZE,
        crate::resource::tg4::ParamValue::Int(32),
    );
    b.set(TEX_HEADER, header.to_bytes().unwrap());
    b.set(TEX_DATA, vec![7; 32]);
    let r = b.show();
    assert_eq!(r.items.len(), 1, "{r:?}");
    assert_eq!(r.items[0].kind, "texture");
    assert_eq!(r.items[0].keys.len(), 2);
    assert_eq!(r.items[0].state, State::Shown { how: How::InPlace });
    assert!(matches!(
        &b.shown()[..],
        [ShowItem::Texture { name: TEXTURE_HASH, width: 8, height: 8, levels: 1, format: 30, data }]
            if *data == [7; 32]
    ));
    // Nothing new: nothing sent.
    assert_eq!(b.show().items[0].state, State::Already);
    // Only the data changed: the header is that of the game.
    b.ws.undo().unwrap();
    b.ws.undo().unwrap();
    b.set(TEX_DATA, vec![9; 8]);
    b.show();
    assert!(matches!(
        &b.shown()[..],
        [ShowItem::Texture { width: 4, height: 4, data, .. }] if *data == [9; 8]
    ));
}

#[test]
fn a_changed_object_is_made_again_and_taken_back_after_undo() {
    let mut b = Bench::new(true);
    let index = index_of(&b.game, TYPE_SIMGROUP);
    let original = b.data(index);
    b.set(index, other_model(&original, 0x77));
    let r = b.show();
    assert_eq!(
        r.items[0].state,
        State::Shown {
            how: How::Recreated
        },
        "{r:?}"
    );
    let [
        ShowItem::Group {
            loaded, objects, ..
        },
    ] = &b.shown()[..]
    else {
        panic!("{:?}", b.shown());
    };
    assert_eq!(*loaded, group_digest(&original, 0).unwrap());
    let guid = SimGroup::parse(&original).unwrap().objects[0].guid.0;
    assert_eq!(objects, &[(guid, ObjectOp::Remake)]);
    // A second edit is made against the first one.
    b.set(index, other_model(&original, 0x78));
    assert_eq!(
        b.show().items[0].state,
        State::Shown {
            how: How::Recreated
        }
    );
    b.ws.undo().unwrap();
    b.ws.undo().unwrap();
    let r = b.show();
    assert_eq!(r.items[0].state, State::TakenBack, "{r:?}");
    b.with(|w| {
        assert_eq!(
            group_digest(&w.loaded.groups[0].1, 0),
            group_digest(&original, 0)
        );
    });
    assert!(b.show().items.is_empty());
}

#[test]
fn the_objects_of_a_changed_script_are_made_again_each_time() {
    let mut b = Bench::new(true);
    let group = SimGroup::parse(&b.data(index_of(&b.game, TYPE_SIMGROUP))).unwrap();
    let object = &group.objects[0];
    // A script by the id one of its attributes names.
    let named = group
        .object_packets(object)
        .flat_map(|p| &p.attrs)
        .find_map(|a| match &a.value {
            Value::Guid(g) => Some(g.0),
            _ => None,
        })
        .unwrap();
    let ids: [u32; 4] =
        std::array::from_fn(|i| u32::from_le_bytes(named[i * 4..i * 4 + 4].try_into().unwrap()));
    b.with(|w| w.loaded.scripts = vec![ids]);
    let mut script = crate::workspace::tests::new_resource(LEVEL, b"lua", 1, b"x = 1\0");
    script.header.ids = ids;
    b.ws.add_resources(&b.game, "script", &[script]).unwrap();
    let key = b.ws.changes().next().unwrap().key.clone();
    for text in ["x = 2\0", "x = 3\0", "x = 4\0"] {
        let edit = (key.clone(), Some(text.as_bytes().to_vec()));
        b.ws.change_resources_and_added(&b.game, "edit", &[], &[], &[edit])
            .unwrap();
        let r = b.show();
        // One line, that of the script: nothing of the objects is taken back.
        assert_eq!(r.items.len(), 1, "{r:?}");
        assert_eq!(
            r.items[0].state,
            State::Shown {
                how: How::Recreated
            }
        );
        let ShowItem::Group { objects, .. } = b.shown().pop().unwrap() else {
            panic!("{:?}", b.shown());
        };
        assert_eq!(objects, [(object.guid.0, ObjectOp::Remake)]);
    }
}

#[test]
fn an_unknown_version_in_the_game_is_left_alone() {
    let mut b = Bench::new(true);
    let index = index_of(&b.game, TYPE_SIMGROUP);
    let original = b.data(index);
    let foreign = other_model(&original, 0xF00);
    b.with(|w| w.loaded.groups[0].1.clone_from(&foreign));
    b.set(index, other_model(&original, 0x77));
    let r = b.show();
    assert_eq!(
        r.items[0].state,
        State::Later {
            why: Why::OtherVersion
        }
    );
    assert!(b.shown().is_empty());
    b.with(|w| assert_eq!(w.loaded.groups[0].1, foreign));
}

#[test]
fn every_change_says_what_became_of_it() {
    let mut b = Bench::new(true);
    let material = index_of(&b.game, TYPE_MATERIAL);
    let mesh = index_of(&b.game, crate::resource::mesh::TYPE_MESH);
    b.set(material, {
        let mut m = b.data(material);
        *m.last_mut().unwrap() ^= 1;
        m
    });
    b.set(mesh, {
        let mut m = b.data(mesh);
        m.push(0);
        m
    });
    let parts = index_of(&b.game, crate::hash::sdbm(b"partsdb"));
    b.set(parts, {
        let mut m = b.data(parts);
        m.push(0);
        m
    });
    b.with(|w| w.loaded.meshes = vec![[testing::MESH_ID; 4]]);
    let r = b.show();
    let state = |r: &Report, kind: &str| r.items.iter().find(|i| i.kind == kind).unwrap().state;
    assert_eq!(state(&r, "material"), State::Shown { how: How::InPlace });
    assert_eq!(state(&r, "mesh"), State::Shown { how: How::InPlace });
    assert_eq!(state(&r, "partsdb"), State::Later { why: Why::Kind });
    assert_eq!((r.in_game(), r.later()), (2, 1));
    assert!(r.lines().last().unwrap().contains("2 in the game, 1 after"));
    // The level is not loaded any more.
    b.with(|w| w.streams.clear());
    let r = b.show();
    assert!(
        r.items.iter().all(|i| i.state
            == State::Later {
                why: Why::NotLoaded
            }),
        "{r:?}"
    );
    // Only some of them.
    let r = show(
        &mut b.client(),
        &b.game,
        &b.ws,
        &Options {
            only: Some(":mesh:".into()),
        },
    )
    .unwrap();
    assert_eq!(r.items.len(), 1);
}

#[test]
fn refuses_without_writes_level_or_the_known_build() {
    let b = Bench::new(false);
    let try_show = |b: &Bench| {
        show(&mut b.client(), &b.game, &b.ws, &Options::default())
            .unwrap_err()
            .to_string()
    };
    assert!(try_show(&b).contains("writes are off"));
    let b = Bench::new(true);
    b.with(|w| w.state = doctor_toolkit_live::LoopState::Frontend);
    assert!(try_show(&b).contains("no level runs"));
    let b = Bench::new(true);
    b.with(|w| w.wrong_edition = true);
    assert!(try_show(&b).contains("does not know this build"));
    let b = Bench::new(true);
    b.with(|w| w.protocol = 9);
    assert!(try_show(&b).contains("protocol 9"));
}

#[test]
fn objects_are_compared_by_what_they_say() {
    let mut group = SimGroup::parse(&crate::resource::simgroup::sample_group()).unwrap();
    let old = group.clone();
    let guid: [u8; 16] = std::array::from_fn(|i| i as u8 + 1);
    assert!(object_ops(&old, &group).is_empty());
    // A new object moves every record in the file, and only it differs.
    group.duplicate_object(0, Guid(guid)).unwrap();
    let new = SimGroup::parse(&group.encode()).unwrap();
    assert_eq!(object_ops(&old, &new), [(guid, ObjectOp::Add)]);
    assert_eq!(object_ops(&new, &old), [(guid, ObjectOp::Remove)]);
}

#[test]
fn materials_and_models_are_taken_back() {
    let mut b = Bench::new(true);
    b.with(|w| w.loaded.meshes = vec![[testing::MESH_ID; 4]]);
    let game = GameInstance::open(b.game.root()).unwrap();
    for type_id in [TYPE_MATERIAL, TYPE_MESH] {
        let index = index_of(&game, type_id);
        let original = b.data(index);
        b.set(index, {
            let mut d = original.clone();
            *d.last_mut().unwrap() ^= 1;
            d
        });
        assert_eq!(b.show().items[0].state, State::Shown { how: How::InPlace });
        b.ws.undo().unwrap();
        let r = b.show();
        assert_eq!(r.items.len(), 1, "{r:?}");
        assert_eq!(r.items[0].state, State::TakenBack, "{r:?}");
        assert!(b.shown().iter().any(|i| match i {
            ShowItem::Material { data } | ShowItem::Mesh { data, .. } => *data == original,
            _ => false,
        }));
        // Once is enough.
        assert!(b.show().items.is_empty());
    }
}

#[test]
fn a_string_table_gets_the_texts_any_version_has_otherwise() {
    let mut b = Bench::new(true);
    let index = index_of(&b.game, TYPE_LH2);
    b.with(|w| w.loaded.texts = vec![[9; 4]]);
    let mut table = StringTable::parse(&b.data(index)).unwrap();
    let hash = table.hashes[0];
    let before = table.strings[0][0].clone();
    table.strings[0][0] = "Edited".into();
    b.set(index, table.to_bytes().unwrap());
    assert_eq!(b.show().items[0].state, State::Shown { how: How::NextUse });
    let texts = |b: &Bench| match &b.shown()[..] {
        [ShowItem::Strings { ids, entries }] => {
            assert_eq!(*ids, [9; 4]);
            entries.clone()
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(texts(&b), [(hash, 0, b"Edited".to_vec())]);
    // Another text changed: the first one goes with it.
    table.strings[0][1] = "Second".into();
    b.set(index, table.to_bytes().unwrap());
    b.show();
    assert_eq!(texts(&b).len(), 2);
    // Undone: the loaded table keeps nothing of it.
    b.ws.undo().unwrap();
    b.ws.undo().unwrap();
    assert_eq!(b.show().items[0].state, State::TakenBack);
    assert!(
        !texts(&b).iter().any(|e| e.2 == b"Edited")
            && texts(&b)
                .iter()
                .all(|e| e.0 != hash || e.2 == before.as_bytes())
    );
}
