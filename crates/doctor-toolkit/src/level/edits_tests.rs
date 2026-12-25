//! What a level shows of a workspace: edits per stream, removals, undo
//! after Apply, the game's side.

use std::sync::Arc;

use super::edits::Side;
use super::{
    Level, LevelAssets, LevelSource, Location, Lookup, Overrides, Scope, ShownAssets,
    TYPE_MATERIAL, TYPE_MESH,
};
use crate::game::GameInstance;
use crate::hash::crc32;
use crate::resource::texture::TYPE_TG4H;
use crate::testing as mini;
use crate::workspace::{ApplyOptions, ResourceEdit, ResourceKey, StorageChoice, Workspace};

const TWIN: &str = "gf2/twin";

/// The miniature game with a second stream that holds copies of the
/// resources of [`mini::LEVEL`], and a workspace.
struct Fixture {
    dir: tempfile::TempDir,
    game: Arc<GameInstance>,
    ws: Workspace,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        mini::write_game(dir.path()).unwrap();
        std::fs::copy(
            dir.path().join(format!("{}.str", mini::LEVEL)),
            dir.path().join(format!("{TWIN}.str")),
        )
        .unwrap();
        let game = Arc::new(GameInstance::open(dir.path()).unwrap());
        let ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();
        Self { dir, game, ws }
    }

    fn stream(&self, name: &str) -> usize {
        self.game.find_stream(name).unwrap()
    }

    /// The level of stream `name` as `side` has it.
    fn level(&self, name: &str, side: Side) -> (Level, LevelAssets) {
        let stream = self.stream(name);
        let lookup = Arc::new(Lookup::new(&self.game.build_index(|_| {}).0));
        let groups: Vec<Location> = lookup
            .in_stream(stream, super::TYPE_SIMGROUP)
            .map(|resource| Location { stream, resource })
            .collect();
        let overrides = Overrides::of(&self.game, Some(&self.ws), side, &groups, None, |s| {
            self.game.open_stream(s).ok().map(Arc::new)
        });
        let scope = Scope::new(&self.game, &self.game.stream_parents().unwrap(), &[stream]);
        let source = Arc::new(LevelSource::new(
            self.game.clone(),
            lookup,
            overrides,
            scope,
        ));
        let assets = LevelAssets::new(&source);
        (Level::load(source, &[stream]).unwrap(), assets)
    }

    fn set(&mut self, stream: &str, index: usize, data: Vec<u8>) {
        let stream = self.stream(stream);
        assert!(
            self.ws
                .set_resource(&self.game, stream, index, data, "edit")
                .unwrap()
        );
    }

    fn key(&self, stream: &str, index: usize) -> ResourceKey {
        let file = self.game.open_stream(self.stream(stream)).unwrap();
        ResourceKey::new(stream, &file.layout().resources[index].header)
    }

    fn remove(&mut self, stream: &str, index: usize) {
        let key = self.key(stream, index);
        self.ws
            .remove_resources(&self.game, "remove", &[key])
            .unwrap();
    }

    fn apply(&mut self) {
        self.ws.apply(&self.game, ApplyOptions::default()).unwrap();
        self.game = Arc::new(GameInstance::open(self.dir.path()).unwrap());
    }
}

/// The first byte of the pixels a level shows, with the texture's version.
fn pixels(level: &Level) -> Option<(u8, u64)> {
    let source = &level.source;
    let texture = source.texture(mini::TEXTURE_HASH)?;
    Some((texture.data[0], source.texture_version(mini::TEXTURE_HASH)))
}

fn wall(assets: &LevelAssets, level: &Level) -> (Option<String>, u64) {
    let hash = crc32(mini::MATERIAL_NAME.as_bytes());
    let material = assets.material(&level.source, hash);
    (
        material.map(|m| format!("{m:?}")),
        assets.material_version(&level.source, hash),
    )
}

#[test]
fn an_edit_belongs_to_the_copy_of_its_stream() {
    let mut f = Fixture::new();
    f.set(mini::LEVEL, mini::TEX_DATA, vec![1; 8]);
    let (level, _) = f.level(mini::LEVEL, Side::Edited);
    let (first, version) = pixels(&level).unwrap();
    assert_eq!(first, 1);
    assert_ne!(version, 0);
    // The other stream keeps its own copy.
    let (twin, _) = f.level(TWIN, Side::Edited);
    assert_eq!(pixels(&twin), Some((0, 0)));

    f.set(TWIN, mini::TEX_DATA, vec![2; 8]);
    let (level, _) = f.level(mini::LEVEL, Side::Edited);
    let (twin, _) = f.level(TWIN, Side::Edited);
    assert_eq!(pixels(&level), Some((1, version)));
    assert_eq!(pixels(&twin).unwrap().0, 2);
    // As in the game: neither.
    let (level, _) = f.level(mini::LEVEL, Side::Game);
    assert_eq!(pixels(&level), Some((0, 0)));
}

#[test]
fn removed_resources_are_not_shown_and_come_back_with_undo() {
    let mut f = Fixture::new();
    let (before, _) = f.level(mini::LEVEL, Side::Edited);
    f.remove(mini::LEVEL, mini::MESH);
    f.remove(mini::LEVEL, mini::MATERIAL);
    f.remove(mini::LEVEL, mini::SIMGROUP);
    let (level, assets) = f.level(mini::LEVEL, Side::Edited);
    // The copy of the other stream is not in scope.
    let mesh = level.source.find(TYPE_MESH, mini::MESH_ID).unwrap();
    assert!(!mesh.in_scope());
    assert_eq!(mesh.stream(), f.stream(TWIN));
    assert_ne!(level.source.mesh_version(mini::MESH_ID), 0);
    assert_eq!(wall(&assets, &level).0, None);
    assert_eq!(level.groups.len(), before.groups.len(), "keeps its place");
    assert!(level.groups[0].objects.is_empty());
    f.remove(TWIN, mini::MESH);
    let (level, _) = f.level(mini::LEVEL, Side::Edited);
    assert_eq!(level.source.find(TYPE_MESH, mini::MESH_ID), None);
    assert!(level.source.mesh(mini::MESH_ID).is_err());

    let (game, assets) = f.level(mini::LEVEL, Side::Game);
    assert!(game.source.mesh(mini::MESH_ID).is_ok());
    assert!(wall(&assets, &game).0.is_some());
    for _ in 0..4 {
        f.ws.undo().unwrap();
    }
    let (level, assets) = f.level(mini::LEVEL, Side::Edited);
    assert!(level.source.overrides.is_empty());
    assert_eq!(level.source.mesh_version(mini::MESH_ID), 0);
    assert_eq!(wall(&assets, &level).1, 0);
    assert_eq!(
        level.groups[0].objects.len(),
        before.groups[0].objects.len()
    );
}

#[test]
fn undo_after_apply_shows_the_originals_at_once() {
    let mut f = Fixture::new();
    let (before, assets) = f.level(mini::LEVEL, Side::Edited);
    let (plain, _) = wall(&assets, &before);
    f.set(mini::LEVEL, mini::TEX_DATA, vec![7; 8]);
    f.set(
        mini::LEVEL,
        mini::MATERIAL,
        mini::material(mini::MATERIAL_NAME, 0x77),
    );
    let mut group = before.groups[0].group.clone();
    group.objects.clear();
    f.set(mini::LEVEL, mini::SIMGROUP, group.encode());
    let stream = f.stream(mini::LEVEL);
    f.remove(mini::LEVEL, mini::MESH);
    f.apply();
    assert_eq!(f.stream(mini::LEVEL), stream);

    // Applied: the edits are shown, and the game's side has the originals.
    let (level, assets) = f.level(mini::LEVEL, Side::Edited);
    assert_eq!(pixels(&level).unwrap().0, 7);
    assert_ne!(wall(&assets, &level).0, plain);
    assert!(level.groups[0].objects.is_empty());
    assert!(
        level
            .source
            .overrides
            .is_group_changed(level.groups[0].location)
    );
    let original = |f: &Fixture, side: Side| {
        let (level, assets) = f.level(mini::LEVEL, side);
        assert_eq!(pixels(&level).unwrap().0, 0);
        assert_eq!(wall(&assets, &level).0, plain);
        let group = &level.groups[0];
        assert_eq!(group.objects, before.groups[0].objects);
        assert!(!level.source.overrides.is_group_changed(group.location));
        // The mesh is not in the file any more: it comes from the original.
        let mesh = level.source.find(TYPE_MESH, mini::MESH_ID).unwrap();
        assert!(mesh.in_scope());
        assert!(level.source.mesh(mini::MESH_ID).is_ok());
    };
    original(&f, Side::Game);
    for _ in 0..4 {
        f.ws.undo().unwrap();
    }
    assert!(f.ws.is_empty());
    original(&f, Side::Edited);
    original(&f, Side::Game);
    f.ws.redo().unwrap();
    let (level, _) = f.level(mini::LEVEL, Side::Edited);
    assert_eq!(pixels(&level).unwrap().0, 7);
}

#[test]
fn an_added_resource_left_in_the_file_is_not_shown_after_undo() {
    let mut f = Fixture::new();
    let hash = crc32(b"new_wall");
    let template = f.key(mini::LEVEL, mini::MATERIAL);
    f.ws.add_resources(
        &f.game,
        "add",
        &[crate::workspace::NewResourceEdit {
            stream: mini::LEVEL.into(),
            header: crate::container::ustream::ResourceHeader {
                mem_policy: crate::hash::sdbm(b"default"),
                alignment: 16,
                type_id: template.type_id,
                ids: [hash; 4],
                data_size: 0,
            },
            data: mini::material("new_wall", mini::TEXTURE_HASH),
            storage: StorageChoice::Keep,
            before: None,
        }],
    )
    .unwrap();
    let shown = |f: &Fixture, side| {
        let (level, assets) = f.level(mini::LEVEL, side);
        assets.material(&level.source, hash).is_some()
    };
    assert!(shown(&f, Side::Edited));
    assert!(!shown(&f, Side::Game));
    f.apply();
    assert!(shown(&f, Side::Edited));
    assert!(!shown(&f, Side::Game));
    f.ws.undo().unwrap();
    assert!(!shown(&f, Side::Edited));
}

#[test]
fn a_new_state_keeps_what_was_read_and_opened() {
    let mut f = Fixture::new();
    let stream = f.stream(mini::LEVEL);
    f.ws.set_resources(
        &f.game,
        "edit",
        stream,
        &[mini::TEX_HEADER, mini::TEX_DATA].map(|index| ResourceEdit {
            index,
            data: match index {
                mini::TEX_DATA => vec![3; 8],
                _ => {
                    let mut header = mini::texture_header();
                    header.name = "changed".into();
                    header.to_bytes().unwrap()
                }
            },
            storage: StorageChoice::Keep,
        }),
    )
    .unwrap();
    let (level, _) = f.level(mini::LEVEL, Side::Edited);
    let old = level.source.overrides.clone();
    let texture = level.source.texture(mini::TEXTURE_HASH).unwrap();
    assert_eq!(
        (texture.header.name.as_str(), texture.data[0]),
        ("changed", 3)
    );

    let mesh = f.game.open_stream(stream).unwrap();
    let mut data = mesh.resource_data(mini::MESH).unwrap();
    *data.last_mut().unwrap() ^= 1;
    f.set(mini::LEVEL, mini::MESH, data);
    let new = Overrides::of(&f.game, Some(&f.ws), Side::Edited, &[], Some(&old), |_| {
        None
    });
    let edit = |o: &Overrides| {
        o.get(TYPE_TG4H, mini::TEXTURE_HASH, stream)
            .unwrap()
            .clone()
    };
    assert!(Arc::ptr_eq(&edit(&old), &edit(&new)));
    assert_eq!(
        new.differing(&old, TYPE_MESH),
        [mini::MESH_ID].into_iter().collect()
    );
    assert!(new.differing(&old, TYPE_TG4H).is_empty());
    assert!(new.differing(&old, TYPE_MATERIAL).is_empty());
    let source = level.source.with_overrides(new);
    assert!(Arc::ptr_eq(
        &source.stream(stream).unwrap(),
        &level.source.stream(stream).unwrap()
    ));
    assert_ne!(source.mesh_version(mini::MESH_ID), 0);
}

/// A model outside of a level is drawn with the edits of its own stream,
/// else with any; a removed copy gives way to another of the game.
#[test]
fn assets_of_a_model_follow_the_edits() {
    use crate::export::gltf::AssetSource;
    let mut f = Fixture::new();
    let index = f.game.build_index(|_| {}).0;
    let mut game = crate::game::GameAssets::new(f.game.clone(), &index);
    let (level, twin) = (f.stream(mini::LEVEL), f.stream(TWIN));
    let wall = crc32(mini::MATERIAL_NAME.as_bytes());
    let hash = mini::TEXTURE_HASH;
    let shown = |f: &Fixture, side| Overrides::of(&f.game, Some(&f.ws), side, &[], None, |_| None);
    f.set(TWIN, mini::TEX_DATA, vec![2; 8]);
    let edited = shown(&f, Side::Edited);
    let mut any = ShownAssets::new(&edited, &mut game, None);
    assert_eq!(any.texture(hash).unwrap().data[0], 2, "the only edit");
    f.set(mini::LEVEL, mini::TEX_DATA, vec![1; 8]);
    let edited = shown(&f, Side::Edited);
    let mut versions = Vec::new();
    for (near, first) in [(level, 1), (twin, 2)] {
        let mut assets = ShownAssets::new(&edited, &mut game, Some(near));
        assert_eq!(assets.texture(hash).unwrap().data[0], first);
        versions.push(assets.texture_version(hash));
        assert_eq!(assets.material_version(wall), 0);
    }
    assert!(versions[0] != 0 && versions[1] != 0 && versions[0] != versions[1]);
    let original = shown(&f, Side::Game);
    let mut assets = ShownAssets::new(&original, &mut game, Some(level));
    assert_eq!(assets.texture(hash).unwrap().data[0], 0);
    assert_eq!(assets.texture_version(hash), 0);

    f.remove(mini::LEVEL, mini::MATERIAL);
    let edited = shown(&f, Side::Edited);
    let mut assets = ShownAssets::new(&edited, &mut game, Some(level));
    assert!(assets.material(wall).is_some(), "the copy of the other");
    assert_ne!(assets.material_version(wall), 0);
    f.remove(TWIN, mini::MATERIAL);
    let edited = shown(&f, Side::Edited);
    let mut assets = ShownAssets::new(&edited, &mut game, Some(level));
    assert!(assets.material(wall).is_none());
    assert_ne!(assets.material_version(wall), 0);
}

#[test]
fn a_group_added_to_a_game_stream_is_shown_and_edited_before_apply() {
    use super::edit;
    let mut f = Fixture::new();
    let (before, _) = f.level(mini::LEVEL, Side::Edited);
    let (index, _) = f.game.build_index(|_| {});
    let from = before
        .groups
        .iter()
        .find(|g| !g.objects.is_empty())
        .unwrap();
    let copied = from.objects.len();
    let made = edit::add_group(
        &f.game,
        &index,
        &mut f.ws,
        mini::LEVEL,
        Some((&from.location.into(), None)),
        &|_| false,
    )
    .unwrap();

    let (level, _) = f.level(mini::LEVEL, Side::Edited);
    assert_eq!(level.groups.len(), before.groups.len() + 1);
    let new = level.groups.last().unwrap();
    assert!(new.location.is_added());
    assert_eq!(new.location.added_key(&f.game, &f.ws), Some(made.key));
    assert_eq!(new.objects.len(), copied);
    // A level that is open takes it up without being loaded again.
    let mut open = before;
    open.set_source(level.source.clone());
    assert!(open.read_added().unwrap());
    assert!(!open.read_added().unwrap());
    assert_eq!(open.groups.last().unwrap().objects.len(), copied);
    // As in the game: not there.
    let (game, _) = f.level(mini::LEVEL, Side::Game);
    assert_eq!(game.groups.len() + 1, level.groups.len());

    // Its objects are edited like those of the file.
    let at = new.location;
    edit::remove(&f.game, &mut f.ws, at, 0).unwrap();
    let (level, _) = f.level(mini::LEVEL, Side::Edited);
    let new = level.groups.last().unwrap();
    assert_eq!((new.location, new.objects.len()), (at, copied - 1));

    // Undone: the open level keeps the place, empty.
    f.ws.undo().unwrap();
    f.ws.undo().unwrap();
    let (level, _) = f.level(mini::LEVEL, Side::Edited);
    let last = open.groups.len() - 1;
    open.set_source(level.source.clone());
    open.reload_group(last).unwrap();
    assert!(open.groups[last].objects.is_empty());

    // Applied: a resource of the file, not shown twice.
    f.ws.redo().unwrap();
    f.apply();
    let (level, _) = f.level(mini::LEVEL, Side::Edited);
    assert_eq!(level.groups.len(), last + 1);
    assert!(level.groups.iter().all(|g| !g.location.is_added()));
}
