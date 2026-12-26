use super::*;
use crate::container::ustream::{FileHeader, Storage, StreamWriter};
use crate::io::Endian;
use crate::{asset_db::Database, testing as mini};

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
