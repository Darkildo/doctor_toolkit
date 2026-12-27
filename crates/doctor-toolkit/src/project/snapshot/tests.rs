use super::*;
use crate::container::ustream::{FileHeader, Storage, StreamWriter};
use crate::io::Endian;
use crate::{asset_db::Database, testing as mini};
use std::sync::Arc;

const TEXT: &str = "gf2/text/abcd.str";

fn fixture(dir: &Path) -> Result<(Project, GameInstance)> {
    let path = dir.join("install");
    mini::write_game(&path)?;
    let source = GameInstance::from_database(Database::build(
        &GameInstance::open(path)?,
        &dir.join("base"),
    )?);
    let doc = super::super::NewDocument {
        name: "Test".into(),
        id: Some("test-mod".into()),
        author: "A".into(),
    };
    let project = super::super::create_document(&source, &dir.join("Исходник"), &doc)?;
    let mut ws = project.workspace(&source)?;
    ws.set_string_table(
        &source,
        source.find_stream(mini::TEXT).unwrap(),
        0,
        &mini::sample_table(["Edited", "No"]),
    )?;
    Ok((project, source))
}

fn snapshot(dir: &Path) -> Result<GameInstance> {
    Ok(GameInstance::from_database(Database::build(
        &GameInstance::open(dir.join("install"))?,
        &dir.join("unified"),
    )?))
}

#[test]
fn added_placement_is_left_alone_and_copy_has_one_operation() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (project, source) = fixture(dir)?;
    let input = dir.join("install").join(TEXT);
    fs::copy(&input, input.with_file_name("extra.str")).unwrap();
    let game = snapshot(dir)?;
    let plan = Transfer::preview(project.root(), &game)?;
    let row = &plan.rows()[0];
    assert_eq!(row.status, Match::SameBase);
    assert_eq!(row.other_streams, 1);
    let decision = [row.default_decision()];
    for bad in [
        project.root().join("nested"),
        source.database().unwrap().root().join("copy"),
        game.database().unwrap().root().join("copy"),
        dir.join("install"),
    ] {
        assert!(plan.apply(&decision, &bad).is_err());
    }
    let copy = plan.apply(&decision, &dir.join("Копия"))?;
    assert_eq!(copy.config.project, project.config.project);
    assert_eq!(copy.entries().count(), 1);
    assert!(copy.workspace(&source).is_err());
    let mut ws = copy.workspace(&copy.game(None)?)?;
    assert_eq!(ws.head(), 1);
    assert_eq!(ws.changes().count(), 1);
    assert_eq!(
        ws.change(&row.change.key).unwrap().payload,
        row.change.payload
    );
    ws.undo()?;
    assert!(ws.is_empty());
    assert_eq!(Project::open(project.root())?.workspace(&source)?.head(), 1);
    assert!(plan.apply(&decision, copy.root()).is_err());
    Ok(())
}

#[test]
fn missing_ambiguous_moved_and_changed_require_explicit_resolution() -> Result<()> {
    for expected in [
        Match::Missing,
        Match::Ambiguous,
        Match::Moved,
        Match::ChangedBase,
        Match::AlreadyPresent,
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (project, _) = fixture(dir)?;
        let input = dir.join("install").join(TEXT);
        match expected {
            Match::Missing => fs::remove_file(input).unwrap(),
            Match::Ambiguous | Match::Moved => {
                if expected == Match::Ambiguous {
                    fs::copy(&input, input.with_file_name("alt.str")).unwrap();
                }
                fs::rename(&input, input.with_file_name("extra.str")).unwrap();
            }
            _ => {
                let mut stream = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
                let text = if expected == Match::AlreadyPresent {
                    "Edited"
                } else {
                    "Changed"
                };
                stream.push_resource(
                    &mini::header(b"lh2", [2; 4]),
                    &mini::sample_table([text, "No"]).to_bytes()?,
                    Storage::Raw,
                )?;
                fs::write(input, stream.finish()).unwrap();
            }
        }
        let game = snapshot(dir)?;
        let plan = Transfer::preview(project.root(), &game)?;
        let row = &plan.rows()[0];
        assert_eq!(row.status, expected);
        assert_eq!(
            row.default_decision().is_some(),
            expected == Match::AlreadyPresent
        );
        assert!(plan.validate(&[None]).is_err());
        let out = dir.join("copy");
        let result = plan.apply(&[Some(Decision::Copy)], &out);
        if matches!(expected, Match::Ambiguous | Match::Missing) {
            assert!(result.is_err() && !out.exists());
        } else {
            let copy = result?;
            let ws = copy.workspace(&game)?;
            if expected == Match::AlreadyPresent {
                assert!(ws.is_empty());
            } else {
                let change = ws.change(row.destination.as_ref().unwrap()).unwrap();
                assert_eq!(Some(&change.original), row.base.as_ref());
                assert_eq!(change.payload, row.change.payload);
            }
        }
    }
    Ok(())
}

#[test]
fn stale_preview_and_unbuilt_sources_leave_no_output_or_cache_writes() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (mut project, source) = fixture(dir)?;
    mini::write_extra_streams(&dir.join("install"))?;
    let game = snapshot(dir)?;
    let mut ws = project.workspace(&source)?;
    project.export_workspace(&source, &ws, None)?;
    let cache = project.root().join(".doctor/build.json");
    let before = fs::read(&cache).unwrap();
    let plan = Transfer::preview(project.root(), &game)?;
    let out = dir.join("copy");
    ws.undo()?;
    assert!(plan.apply(&[Some(Decision::Copy)], &out).is_err());
    ws.redo()?;
    let (_, entry, folder) = project.entries().next().unwrap();
    fs::write(project.root().join(folder).join(&entry.files[0]), b"{}").unwrap();
    assert!(plan.apply(&[Some(Decision::Copy)], &out).is_err());
    assert!(!out.exists());
    assert_eq!(fs::read(&cache).unwrap(), before);
    Ok(())
}

#[test]
fn explicit_skip_and_cancellation_do_not_drop_unrelated_edits() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (mut project, source) = fixture(dir)?;
    let mut ws = project.workspace(&source)?;
    ws.set_string_table(
        &source,
        source.find_stream(mini::LEVEL).unwrap(),
        5,
        &mini::sample_table(["New", "Text"]),
    )?;
    project.export_workspace(&source, &ws, None)?;
    fs::remove_file(dir.join("install").join(TEXT)).unwrap();
    let target = snapshot(dir)?;
    let plan = Transfer::preview(project.root(), &target)?;
    let mut choices: Vec<_> = plan.rows().iter().map(Row::default_decision).collect();
    let out = dir.join("copy");
    assert!(plan.apply(&choices, &out).is_err());
    let missing = plan
        .rows()
        .iter()
        .position(|row| row.status == Match::Missing)
        .unwrap();
    assert_eq!(
        plan.unavailable(),
        std::slice::from_ref(&plan.rows()[missing].change.key)
    );
    choices[missing] = Some(Decision::Skip);
    let cancel = work::Work::new();
    cancel.cancel();
    assert!(matches!(
        cancel.run(|| plan.apply(&choices, &out)),
        Err(Error::Cancelled)
    ));
    assert!(!out.exists());
    let copy = plan.apply(&choices, &out)?;
    let result = copy.workspace(&target)?;
    assert_eq!(result.changes().count(), 1);
    assert_eq!(result.changes().next().unwrap().key.stream, mini::LEVEL);
    assert_eq!(project.workspace(&source)?.changes().count(), 2);
    Ok(())
}

fn edit_pairs(project: &Project, game: &GameInstance) -> Result<()> {
    let mut ws = project.workspace(game)?;
    let s = game.find_stream(mini::LEVEL).unwrap();
    let (mesh, _) = mini::quad_mesh("new_quad", mini::MATERIAL_NAME)?;
    ws.set_resource(game, s, mini::MESH, mesh, "new model")?;
    ws.set_resource(game, s, mini::TEX_DATA, vec![1; 8], "new pixels")?;
    Ok(())
}

#[test]
fn unchanged_halves_follow_the_texture_and_non_adjacent_model_both_ways() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (project, source) = fixture(dir)?;
    edit_pairs(&project, &source)?;
    mini::write_extra_streams(&dir.join("install"))?;
    let target = snapshot(dir)?;
    let mut root = project.root().to_path_buf();
    for (name, game) in [("project-unified", &target), ("project-base", &source)] {
        let plan = Transfer::preview(&root, game)?;
        assert_eq!(plan.rows().len(), 3);
        assert_eq!(
            plan.rows().iter().filter(|r| r.partner.is_some()).count(),
            2
        );
        let choices: Vec<_> = plan.rows().iter().map(Row::default_decision).collect();
        let copy = plan.apply(&choices, &dir.join(name))?;
        let mut ws = copy.workspace(game)?;
        let s = game.find_stream(mini::LEVEL).unwrap();
        let mut n = 0;
        for row in plan.rows().iter().filter(|r| r.partner.is_some()) {
            let place = row.placement(&Decision::Copy).unwrap();
            for (change, key, r) in row.parts(place) {
                assert_eq!(Blob::of(&ws.current_data(game, s, r)?), change.payload);
                assert!(copy.entries().any(|(_, entry, _)| entry.keys.contains(key)));
                n += 1;
            }
        }
        assert_eq!(n, 4);
        assert_eq!(ws.head(), 1);
        ws.undo()?;
        assert!(ws.is_empty());
        ws.redo()?;
        root = copy.root().into();
    }
    Ok(())
}

fn write_texture(path: &Path, package: Option<u32>, budget: u32) -> Result<()> {
    let mut stream = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    if let Some(package) = package {
        let mut header = mini::texture_header();
        header.budget_hash = budget;
        stream.push_resource(
            &mini::header(b"tg4h", [0, TYPE_TG4H, package, mini::TEXTURE_HASH]),
            &header.to_bytes()?,
            Storage::Raw,
        )?;
    }
    stream.push_resource(
        &mini::header(b"tg4d", [0, TYPE_TG4D, 7, mini::TEXTURE_HASH]),
        &[0; 8],
        Storage::Raw,
    )?;
    fs::write(path, stream.finish()).unwrap();
    Ok(())
}

#[test]
fn a_pair_the_target_lacks_is_missing_and_a_lone_half_is_incomplete() -> Result<()> {
    let texture = [TYPE_TG4H, TYPE_TG4D];
    let mesh = [TYPE_MESH, TYPE_MESH_VOLATILE];
    for kinds in [texture, mesh] {
        // The half the project edits, and which halves the target keeps.
        for (edited, kept, expected) in [
            (0, [false, false], Match::Missing),
            (1, [false, false], Match::Missing),
            (0, [false, true], Match::IncompletePair),
            (1, [true, false], Match::IncompletePair),
            (1, [false, true], Match::IncompletePair),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path();
            let (project, source) = fixture(dir)?;
            let s = source.find_stream(mini::LEVEL).unwrap();
            let file = source.open_stream(s)?;
            let of = |kind: u32| {
                let mut all = file.layout().resources.iter();
                all.position(|r| r.header.type_id == kind).unwrap()
            };
            let mut data = file.resource_data(of(kinds[edited]))?;
            *data.last_mut().unwrap() ^= 1;
            let mut ws = project.workspace(&source)?;
            ws.set_resource(&source, s, of(kinds[edited]), data, "half")?;
            let mut stream = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
            for (i, resource) in file.layout().resources.iter().enumerate() {
                let half = kinds.iter().position(|&k| k == resource.header.type_id);
                if half.is_none_or(|half| kept[half]) {
                    stream.push_resource(
                        &resource.header,
                        &file.resource_data(i)?,
                        Storage::Raw,
                    )?;
                }
            }
            fs::write(dir.join("install/gf2/level.str"), stream.finish()).unwrap();
            let plan = Transfer::preview(project.root(), &snapshot(dir)?)?;
            let row = plan.rows().iter().find(|r| r.partner.is_some()).unwrap();
            assert_eq!(row.status, expected, "{kinds:?} {edited} {kept:?}");
            assert!(row.default_decision().is_none());
        }
    }
    Ok(())
}

#[test]
fn cannot_copy_one_half_or_cross_texture_packages_and_a_changed_companion_needs_consent()
-> Result<()> {
    for package in [None, Some(99), Some(7)] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (project, source) = fixture(dir)?;
        let index = source.find_stream(mini::LEVEL).unwrap();
        project.workspace(&source)?.set_resource(
            &source,
            index,
            mini::TEX_DATA,
            vec![2; 8],
            "pixels",
        )?;
        write_texture(&dir.join("install/gf2/level.str"), package, 123)?;
        let target = snapshot(dir)?;
        let plan = Transfer::preview(project.root(), &target)?;
        let i = plan
            .rows()
            .iter()
            .position(|row| row.partner.is_some())
            .unwrap();
        let row = &plan.rows()[i];
        let out = dir.join("result");
        let mut choices: Vec<_> = plan.rows().iter().map(Row::default_decision).collect();
        assert!(plan.validate(&choices).is_err());
        let partner = row.partner.as_ref().unwrap();
        choices[i] = Some(Decision::At(partner.key.clone()));
        assert!(plan.validate(&choices).is_err());
        choices[i] = Some(Decision::Copy);
        if package == Some(7) {
            assert_eq!(row.status, Match::ChangedBase);
            let copy = plan.apply(&choices, &out)?;
            let ws = copy.workspace(&target)?;
            assert_eq!(ws.change(&partner.key).unwrap().payload, partner.payload);
            assert_eq!(
                ws.change(&row.change.key).unwrap().payload,
                row.change.payload
            );
        } else {
            assert_eq!(row.status, Match::IncompletePair);
            assert!(plan.apply(&choices, &out).is_err());
            assert!(!out.exists());
            choices[i] = Some(Decision::Skip);
            assert_eq!(
                plan.apply(&choices, &out)?
                    .workspace(&target)?
                    .changes()
                    .count(),
                1
            );
        }
    }
    Ok(())
}

#[test]
fn moved_pairs_require_an_explicit_full_key_and_cannot_collide() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (project, source) = fixture(dir)?;
    let s = source.find_stream(mini::LEVEL).unwrap();
    let mut ws = project.workspace(&source)?;
    let mut header = mini::texture_header();
    header.budget_hash = 123;
    ws.set_resource(&source, s, mini::TEX_HEADER, header.to_bytes()?, "header")?;
    ws.set_resource(&source, s, mini::TEX_DATA, vec![8; 8], "data")?;
    let base = dir.join("install/gf2/level.str");
    fs::copy(&base, base.with_file_name("other.str")).unwrap();
    fs::rename(&base, base.with_file_name("choose.str")).unwrap();
    let target = snapshot(dir)?;
    let plan = Transfer::preview(project.root(), &target)?;
    let i = plan
        .rows()
        .iter()
        .position(|row| row.partner.is_some())
        .unwrap();
    let row = &plan.rows()[i];
    assert_eq!(row.status, Match::Ambiguous);
    assert_eq!(row.placements.len(), 2);
    let mut choices: Vec<_> = plan.rows().iter().map(Row::default_decision).collect();
    choices[i] = Some(Decision::Copy);
    assert!(plan.validate(&choices).is_err());
    let place = row
        .placements
        .iter()
        .find(|p| p.key.stream == "gf2/choose")
        .unwrap();
    choices[i] = Some(Decision::At(place.key.clone()));
    let copy = plan.apply(&choices, &dir.join("mapped"))?;
    let ws = copy.workspace(&target)?;
    for (part, key, _) in row.parts(place) {
        assert_eq!(ws.change(key).unwrap().payload, part.payload);
    }
    assert!(ws.changes().all(|c| c.key.stream != "gf2/other"));
    Ok(())
}

const EXTRA: &str = "gf2/doctor/props";

#[test]
fn structural_group_keeps_pair_removals_additions_and_streams_together() -> Result<()> {
    use crate::workspace::tests::{new_resource, new_stream};
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (project, source) = fixture(dir)?;
    let mut ws = project.workspace(&source)?;
    let level = source.open_stream(source.find_stream(mini::LEVEL).unwrap())?;
    let key = |i: usize| ResourceKey::new(mini::LEVEL, &level.layout().resources[i].header);
    ws.remove_resources(&source, "remove texture and mesh", &[key(0), key(3)])?;
    ws.add_stream(&source, new_stream(EXTRA, true))?;
    let text = mini::sample_table(["one", "two"]).to_bytes()?;
    ws.add_resources(
        &source,
        "add",
        &[
            new_resource(mini::LEVEL, b"lh2", 0xCA, &text),
            new_resource(EXTRA, b"lh2", 0xCB, &text),
            new_resource(
                EXTRA,
                b"material",
                0xCC,
                &mini::material("test", 0xDEADF00D),
            ),
        ],
    )?;
    mini::write_extra_streams(&dir.join("install"))?;
    let game = snapshot(dir)?;
    let plan = Transfer::preview(project.root(), &game)?;
    let group = plan.structure();
    assert!(group.conflict.is_none(), "{:?}", group.conflict);
    assert_eq!(group.affected.len(), 4);
    assert_eq!(group.added.len(), 3);
    assert_eq!(group.streams.len(), 1);
    assert!(
        group
            .dependencies
            .iter()
            .any(|d| d.source == key(2) && d.target.as_ref() == Some(&key(0)))
    );
    assert!(
        group
            .dependencies
            .iter()
            .any(|d| d.source.stream == EXTRA && d.unresolved.is_some())
    );
    assert!(group.coverage.unscanned_records > 0);
    let choices: Vec<_> = plan.rows().iter().map(Row::default_decision).collect();
    let out = dir.join("copy");
    let copy = plan.apply(&choices, &out)?;
    let mut data = copy.workspace(&game)?;
    assert_eq!(data.head(), 1);
    assert!(copy.unbuilt(&data)?.is_empty());
    assert_eq!(data.removed(), ws.removed());
    for c in ws.changes().filter(|c| c.is_added()) {
        let other = data.change(&c.key).unwrap();
        assert_eq!(other.payload, c.payload);
        assert_eq!(other.added, c.added);
    }
    let built = dir.join("output");
    copy.assemble(&game, &data, &built)?;
    assert!(built.join(format!("{EXTRA}.str")).is_file());
    assert_eq!(
        data.new_stream(EXTRA).unwrap().hash,
        ws.new_stream(EXTRA).unwrap().hash
    );
    data.undo()?;
    assert!(data.is_empty());
    data.redo()?;
    assert!(Project::open(&out)?.unbuilt(&data)?.is_empty());
    Ok(())
}

#[test]
fn conflicting_or_cyclic_structure_never_publishes_or_mutates_the_source() -> Result<()> {
    use crate::workspace::tests::{new_resource, new_stream};
    for scenario in ["collision", "removal", "cycle", "pair"] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (project, source) = fixture(dir)?;
        let mut ws = project.workspace(&source)?;
        let install = dir.join("install");
        mini::write_extra_streams(&install)?;
        match scenario {
            "collision" => {
                let text = mini::sample_table(["one", "two"]).to_bytes()?;
                ws.add_resources(
                    &source,
                    "add",
                    &[new_resource(mini::TEXT, b"lh2", 7, &text)],
                )?;
                let mut stream = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
                stream.push_resource(&mini::header(b"lh2", [7; 4]), &text, Storage::Raw)?;
                fs::write(install.join(TEXT), stream.finish()).unwrap();
            }
            "removal" => {
                let key = ws.changes().next().unwrap().key.clone();
                ws.remove_resources(&source, "remove", &[key])?;
                let text = mini::sample_table(["other", "version"]).to_bytes()?;
                let mut stream = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
                stream.push_resource(&mini::header(b"lh2", [2; 4]), &text, Storage::Raw)?;
                fs::write(install.join(TEXT), stream.finish()).unwrap();
            }
            "cycle" => {
                ws.add_stream(&source, new_stream(EXTRA, true))?;
                let mut state = ws.state();
                state.streams[0].parent = EXTRA.into();
                ws.set_state(&state, "cyclic parent")?;
            }
            _ => {
                ws.add_resources(
                    &source,
                    "half",
                    &[new_resource(mini::LEVEL, b"tg4d", 42, &[0; 8])],
                )?;
            }
        }
        let game = snapshot(dir)?;
        let before = ws.state();
        let plan = Transfer::preview(project.root(), &game)?;
        assert!(plan.structure().conflict.is_some(), "{scenario}");
        let choices: Vec<_> = plan.rows().iter().map(Row::default_decision).collect();
        let out = dir.join("copy");
        assert!(plan.apply(&choices, &out).is_err());
        assert!(!out.exists());
        assert_eq!(project.workspace(&source)?.state(), before);
    }
    Ok(())
}

#[test]
fn rehearsal_checks_assembly_and_archive_and_is_bound_to_the_source_folder() -> Result<()> {
    use crate::workspace::tests::{new_resource, new_stream};
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (project, source) = fixture(dir)?;
    let mut ws = project.workspace(&source)?;
    ws.add_stream(&source, new_stream(EXTRA, true))?;
    ws.add_resources(
        &source,
        "added",
        &[new_resource(
            EXTRA,
            b"lh2",
            42,
            &mini::sample_table(["a", "b"]).to_bytes()?,
        )],
    )?;
    mini::write_extra_streams(&dir.join("install"))?;
    // Assembly preserves paths as stored in the destination database.
    let mixed_case = |dir: &Path| {
        let path = dir.join(TEXT);
        fs::rename(&path, path.with_extension("tmp")).unwrap();
        fs::rename(path.with_extension("tmp"), path.with_extension("STR")).unwrap();
    };
    mixed_case(&dir.join("install"));
    let game = snapshot(dir)?;
    let plan = Arc::new(Transfer::preview(project.root(), &game)?);
    let choices = [Some(Decision::Copy)];
    let out = dir.join("checked");
    let checked = plan.review(&choices, &out)?;
    assert!(!out.exists());
    assert_eq!(checked.changes, 2);
    assert_eq!(checked.archive.as_ref().unwrap().resources, 2);
    assert!(checked.assembly.contains(&format!("{EXTRA}.str")));
    assert!(checked.sources.contains_key(&plan.rows()[0].change.key));
    assert!(!checked.matches(&plan, &[Some(Decision::Skip)], &out));
    let other = super::super::create_document(
        &source,
        &dir.join("other"),
        &super::super::NewDocument {
            name: "Test".into(),
            id: Some("test-mod".into()),
            author: "A".into(),
        },
    )?;
    other.workspace(&source)?.set_string_table(
        &source,
        source.find_stream(mini::TEXT).unwrap(),
        0,
        &mini::sample_table(["Edited", "No"]),
    )?;
    let other_plan = Arc::new(Transfer::preview(other.root(), &game)?);
    assert!(!checked.matches(&other_plan, &choices, &out));
    let copy = checked.publish()?;
    assert_eq!(copy.workspace(&game)?.changes().count(), 2);
    assert!(!out.join("transfer.zip").exists());
    // Stage the published project through the same path used by F5.
    let profile = crate::play::profiles::TestProfile {
        story: None,
        name: "test".into(),
        installation: dir.join("install"),
        mods: vec![],
        start: Default::default(),
    };
    let before = crate::workspace::tests::snapshot(&profile.installation);
    let play = tempfile::tempdir().unwrap();
    mini::write_game(play.path())?;
    mini::write_extra_streams(play.path())?;
    mixed_case(play.path());
    let reopened = Project::open(&out)?;
    crate::play::profiles::Review::read(&reopened, &profile)?.stage(&play)?;
    let active = GameInstance::open(play.path())?;
    for edit in reopened.workspace(&game)?.changes() {
        let file = active.open_stream(active.find_stream(&edit.key.stream).unwrap())?;
        let i = edit.key.find_in(file.layout()).unwrap();
        assert_eq!(Blob::of(&file.resource_data(i)?), edit.payload);
    }
    assert_eq!(
        crate::workspace::tests::snapshot(&profile.installation),
        before
    );
    let other = dir.join("cancelled");
    let cancelled = plan.review(&choices, &other)?;
    let task = work::Work::new();
    task.cancel();
    assert!(matches!(
        task.run(|| cancelled.publish()),
        Err(Error::Cancelled)
    ));
    drop(cancelled);
    assert!(!other.exists());
    let other = dir.join("stale");
    let stale = plan.review(&choices, &other)?;
    ws.undo()?;
    assert!(stale.publish().is_err());
    assert!(!other.exists());
    Ok(())
}

/// Not a test of its own: a transfer that dies at a point of its writes.
#[test]
fn transfer_child() {
    let Some(dir) = std::env::var_os("TRANSFER_CHILD") else {
        return;
    };
    let dir = PathBuf::from(dir);
    let target = GameInstance::open_database(dir.join("unified")).unwrap();
    let plan = Arc::new(Transfer::preview(&dir.join("Исходник"), &target).unwrap());
    let choices: Vec<_> = plan.rows().iter().map(Row::default_decision).collect();
    crate::fault::arm_from_env();
    plan.review(&choices, &dir.join("copy")).unwrap();
}

#[test]
fn a_transfer_names_what_a_killed_one_left_and_leaves_it_alone() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (project, _) = fixture(dir)?;
    mini::write_extra_streams(&dir.join("install"))?;
    let target = snapshot(dir)?;
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "project::snapshot::tests::transfer_child",
            "--test-threads=1",
        ])
        .env("TRANSFER_CHILD", dir)
        .env(crate::fault::KILL_AT, "6")
        .output()
        .unwrap();
    assert_eq!(child.status.code(), Some(crate::fault::KILLED), "{child:?}");
    let found = leftovers(dir);
    let [left] = &found[..] else {
        panic!("{found:?}");
    };
    assert!(left.bytes > 0);
    assert!(left.to_string().contains(&left.path.display().to_string()));
    // Of a version without the lock, and folders that only look alike.
    let old = dir.join(".transfer-aB3dE6");
    fs::create_dir_all(old.join("project")).unwrap();
    for other in [".transfer-notes", ".transfer-123456", "transfer-123456"] {
        fs::create_dir(dir.join(other)).unwrap();
    }
    let plan = Arc::new(Transfer::preview(project.root(), &target)?);
    let choices: Vec<_> = plan.rows().iter().map(Row::default_decision).collect();
    let paths = |found: &[Leftover]| found.iter().map(|l| l.path.clone()).collect::<Vec<_>>();
    let mut expected = vec![canonical(&left.path)?, canonical(&old)?];
    expected.sort();
    let checked = plan.review(&choices, &dir.join("copy"))?;
    assert_eq!(paths(&checked.leftovers), expected, "not its own folder");
    let second = plan.review(&choices, &dir.join("another"))?;
    assert_eq!(paths(&second.leftovers), expected, "nor one in use");
    checked.publish()?;
    drop((checked, second));
    assert_eq!(paths(&leftovers(&canonical(dir)?)), expected);
    assert!(expected.iter().all(|path| path.is_dir()));
    Ok(())
}
