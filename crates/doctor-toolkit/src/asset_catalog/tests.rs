use super::*;
use crate::{asset_db::Database, resource::pixels::encode_png, testing::write_game};
use std::fs;
use std::path::Path;

fn fixture(dir: &Path, database: bool) -> Result<(GameInstance, Workspace)> {
    let source = dir.join("game");
    write_game(&source)?;
    for name in ["copy", "third", "different"] {
        fs::copy(
            source.join("gf2/level.str"),
            source.join(format!("gf2/{name}.str")),
        )
        .unwrap();
    }
    let mut game = GameInstance::open(&source)?;
    if database {
        game = GameInstance::from_database(Database::build(&game, &dir.join("db"))?);
        fs::remove_dir_all(&source).unwrap();
    }
    let mut ws = Workspace::for_project(&game, &dir.join("ws"))?;
    let i = game.find_stream("gf2/different").unwrap();
    ws.set_resource(&game, i, 1, vec![255; 8], "different pixels")?;
    let mut data = game.open_stream(i)?.resource_data(8)?;
    data[0] ^= 1;
    ws.set_resource(&game, i, 8, data, "different vertices")?;
    Ok((game, ws))
}

fn key(game: &GameInstance, name: &str, r: usize) -> ResourceKey {
    let stream = game.open_stream(game.find_stream(name).unwrap()).unwrap();
    ResourceKey::new(name, &stream.layout().resources[r].header)
}

#[test]
fn groups_pair_pixels_and_vertices_and_resolve_links() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let (game, ws) = fixture(tmp.path(), false)?;
    let catalog = Catalog::build(&game, Some(&ws))?;
    for (r, half) in [(0, 1), (3, 8)] {
        let header = key(&game, "gf2/level", r);
        let id = catalog.group_for(&header).unwrap();
        assert_eq!(catalog.group_for(&key(&game, "gf2/level", half)), Some(id));
        assert_eq!(catalog.groups()[id].placements.len(), 3);
        assert!(
            catalog.groups()[id]
                .placements
                .iter()
                .all(|p| p.companions.len() == 1)
        );
        assert_eq!(catalog.variants(&header).len(), 2);
        assert_ne!(catalog.group_for(&key(&game, "gf2/different", r)), Some(id));
    }
    let index = GameIndex::build(&game, &|_, _| {});
    let texture = key(&game, "gf2/level", 0);
    let material = key(&game, "gf2/level", 2);
    assert!(
        catalog
            .links(catalog.group_for(&texture).unwrap(), &index)
            .used_by
            .contains(&material)
    );
    assert!(
        catalog
            .links(catalog.group_for(&material).unwrap(), &index)
            .uses
            .contains(&texture)
    );
    Ok(())
}

#[test]
fn local_selection_and_all_skip_other_versions_and_undo_together() -> Result<()> {
    for db in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let (game, mut ws) = fixture(tmp.path(), db)?;
        let catalog = Catalog::build(&game, Some(&ws))?;
        let source = key(&game, "gf2/different", 0);
        let id = catalog.group_for(&key(&game, "gf2/level", 0)).unwrap();
        let targets: Vec<_> = catalog.groups()[id]
            .placements
            .iter()
            .map(|p| p.key.clone())
            .collect();
        let head = ws.head();
        assert!(
            catalog
                .preview(&game, &ws, id, std::slice::from_ref(&source), &targets[0])
                .is_err()
        );
        assert!(
            catalog
                .preview(
                    &game,
                    &ws,
                    id,
                    &[targets[0].clone(), targets[0].clone()],
                    &source
                )
                .is_err()
        );
        for count in 1..=targets.len() {
            let plan = catalog.preview(&game, &ws, id, &targets[..count], &source)?;
            assert_eq!(ws.head(), head);
            assert!(plan.apply(&game, &mut ws)?.is_some());
            assert_eq!(ws.head(), head + 1);
            for (i, p) in catalog.groups()[id].placements.iter().enumerate() {
                let pixels = ws.current_data(&game, p.stream, 1)?;
                assert_eq!(pixels, vec![if i < count { 255 } else { 0 }; 8]);
            }
            assert_eq!(
                ws.current_data(&game, game.find_stream(&source.stream).unwrap(), 1)?,
                vec![255; 8]
            );
            ws.undo()?;
            assert_eq!(ws.head(), head);
            assert!(plan.apply(&game, &mut ws).is_err());
        }
        let other = Workspace::for_project(&game, &tmp.path().join("other"))?;
        assert_eq!(
            Catalog::build(&game, Some(&other))?.variants(&source).len(),
            1
        );
    }
    Ok(())
}

#[test]
fn changed_image_or_native_target_invalidates_preview() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let (game, mut ws) = fixture(tmp.path(), false)?;
    let catalog = Catalog::build(&game, Some(&ws))?;
    let targets = [key(&game, "gf2/level", 0), key(&game, "gf2/copy", 0)];
    let id = catalog.group_for(&targets[0]).unwrap();
    let image = tmp.path().join("image.png");
    let bytes = encode_png(4, 4, &[255; 64])?;
    fs::write(&image, &bytes).unwrap();
    let plan = catalog.preview_file(&game, &ws, id, &targets, &image)?;
    let head = ws.head();
    fs::write(&image, b"different image").unwrap();
    assert!(plan.apply(&game, &mut ws).is_err());
    fs::write(&image, &bytes).unwrap();
    fs::copy(
        game.root().join("gf2/text/abcd.str"),
        game.root().join("gf2/copy.str"),
    )
    .unwrap();
    assert!(plan.apply(&game, &mut ws).is_err());
    assert_eq!(ws.head(), head);
    assert_eq!(
        ws.current_data(&game, game.find_stream("gf2/level").unwrap(), 1)?,
        vec![0; 8]
    );
    Ok(())
}

#[test]
fn same_name_hash_in_two_packages_uses_the_right_pixel_data() -> Result<()> {
    use crate::workspace::{NewResourceEdit, StorageChoice};
    let tmp = tempfile::tempdir().unwrap();
    let (game, mut ws) = fixture(tmp.path(), true)?;
    let name = "gf2/level";
    let level = game.open_stream(game.find_stream(name).unwrap())?;
    let addition = |i: usize, data: Vec<u8>| {
        let mut header = level.layout().resources[i].header;
        header.ids[2] ^= 1;
        NewResourceEdit {
            stream: name.into(),
            header,
            data,
            storage: StorageChoice::Keep,
            before: None,
        }
    };
    let head = addition(0, level.resource_data(0)?);
    let pixels = addition(1, vec![255; 8]);
    let extra = ResourceKey::new(name, &head.header);
    let data = ResourceKey::new(name, &pixels.header);
    ws.add_resources(&game, "same name, other package", &[head, pixels])?;
    let catalog = Catalog::build(&game, Some(&ws))?;
    let first = key(&game, name, 0);
    let other = catalog.group_for(&extra).unwrap();
    assert_ne!(catalog.group_for(&first), Some(other));
    assert_eq!(catalog.group_for(&data), Some(other));
    let before = ws.head();
    let plan = catalog.preview(&game, &ws, other, std::slice::from_ref(&extra), &first)?;
    plan.apply(&game, &mut ws)?;
    assert_eq!(ws.head(), before + 1);
    assert_eq!(ws.data(&data)?, Some(vec![0; 8]));
    assert!(ws.data(&key(&game, name, 1))?.is_none());
    ws.undo()?;
    assert_eq!(ws.data(&data)?, Some(vec![255; 8]));
    Ok(())
}

/// Optional read-only check on a full snapshot. This also reports unmatched
/// halves so that changed pairing rules can be checked against a real corpus.
#[test]
#[ignore = "set DOCTOR_TOOLKIT_TEST_DATABASE to a complete asset database"]
fn snapshot_placements_account_for_every_resource() -> Result<()> {
    let path = std::env::var_os("DOCTOR_TOOLKIT_TEST_DATABASE").expect("database path");
    let game = GameInstance::open_database(Path::new(&path))?;
    let catalog = Catalog::build(&game, None)?;
    let mut count = 0;
    for stream in 0..game.streams().len() {
        let file = game.open_stream(stream)?;
        let name = game.streams()[stream].stream_name();
        for r in &file.layout().resources {
            let key = ResourceKey::new(&name, &r.header);
            assert!(catalog.group_for(&key).is_some(), "{key}");
            count += 1;
        }
    }
    let placements = catalog.groups.iter().flat_map(|g| g.placements.iter());
    let orphaned = placements
        .clone()
        .filter(|p| is_half(p.key.type_id))
        .count();
    let halves = placements
        .clone()
        .map(|p| p.companions.len())
        .sum::<usize>();
    let copies = catalog
        .groups
        .iter()
        .filter(|g| g.placements.len() > 1)
        .count();
    let total = placements.count();
    assert_eq!(total + halves, count);
    println!(
        "{} groups, {} placements, {} multi-placement groups, {} paired, {} orphaned, {} resources",
        catalog.groups.len(),
        total,
        copies,
        halves,
        orphaned,
        count
    );
    Ok(())
}

#[test]
fn database_catalog_cache_survives_workspace_edits_and_rebuilds_on_damage() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let (game, mut ws) = fixture(dir.path(), true)?;
    let pristine = Catalog::build(&game, None)?;
    let cache = Cache::for_game(&game, cache::TAG).unwrap();
    let bytes = cache.read().unwrap();
    assert!(
        cache::decode(&game, &bytes)
            .unwrap()
            .iter()
            .all(Option::is_some)
    );
    let copied = key(&game, "gf2/level", 0);
    let modified = key(&game, "gf2/different", 0);
    assert_eq!(pristine.group_for(&copied), pristine.group_for(&modified));
    let reopened = GameInstance::open_database(dir.path().join("db"))?;
    let edited = Catalog::build(&reopened, Some(&ws))?;
    assert_ne!(edited.group_for(&copied), edited.group_for(&modified));
    assert_eq!(cache.read().unwrap(), bytes);
    ws.undo()?;
    ws.undo()?;
    let restored = Catalog::build(&reopened, Some(&ws))?;
    assert_eq!(pristine.groups.len(), restored.groups.len());
    for (a, b) in pristine.groups.iter().zip(restored.groups.iter()) {
        assert_eq!(
            (&a.digest, a.bytes, &a.placements),
            (&b.digest, b.bytes, &b.placements)
        );
    }
    cache.save(&[255, 0, 0, 0]);
    assert_eq!(
        Catalog::build(&reopened, None)?.groups.len(),
        pristine.groups.len()
    );
    assert_eq!(cache.read().unwrap(), bytes);
    Ok(())
}
