//! Package the open database project's private workspace only. Revalidate
//! the project, local database mapping and workspace after the file dialog.
use std::fs;
use std::time::SystemTime;

use doctor_toolkit::workspace::{Workspace, WorkspaceLock};

use super::*;
use crate::app::document::same_folder;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Assembly,
    Mod,
}

#[derive(Clone)]
pub(super) struct Publish {
    game: Arc<GameInstance>,
    project: Arc<Project>,
    stamp: Option<(SystemTime, u64)>,
    pub kind: Kind,
}

pub(super) fn changed() -> Error {
    Error::InvalidArgument(tr("asset_db.changed").to_owned())
}

/// Match the actual project and its local database path, not only its id.
/// A copied or redirected project must be opened explicitly.
pub(in crate::app) fn checked_project(game: &GameInstance, previous: &Project) -> Result<Project> {
    let current = Project::open(previous.root())?;
    if current.config != previous.config || current.folders != previous.folders {
        return Err(changed());
    }
    let bound = current.game(None)?;
    if !same_folder(bound.root(), game.root())
        || bound.database().map(Database::snapshot_sha256)
            != game.database().map(Database::snapshot_sha256)
    {
        return Err(changed());
    }
    Ok(current)
}

impl Publish {
    pub fn new(game: Arc<GameInstance>, project: Arc<Project>, kind: Kind) -> Self {
        let stamp = project
            .workspace_dir()
            .as_deref()
            .and_then(Workspace::stamp);
        Self {
            game,
            project,
            stamp,
            kind,
        }
    }

    pub fn label(&self) -> &'static str {
        tr(match self.kind {
            Kind::Assembly => "asset_db.assemble",
            Kind::Mod => "asset_db.export",
        })
    }

    pub fn run(self, path: &Path) -> Result<Outcome> {
        let mut ws = self.project.workspace(&self.game)?;
        let _lock = WorkspaceLock::of(&mut ws, "Doctor Toolkit GUI")?;
        self.run_locked(path, &ws)
    }

    pub fn matches(&self, app: &BrowserApp) -> bool {
        app.offline()
            && app
                .project_root()
                .is_some_and(|root| same_folder(&root, self.project.root()))
    }

    /// The active editor already owns the workspace lock. Borrow it for the
    /// job, retaining the same stale request checks as standalone publishing.
    pub fn run_locked(self, path: &Path, ws: &Workspace) -> Result<Outcome> {
        let db = self.game.database().ok_or_else(changed)?;
        db.check_output(path)?;
        let project = checked_project(&self.game, &self.project)?;
        let dir = project.workspace_dir().ok_or_else(changed)?;
        if !same_folder(ws.dir(), &dir) {
            return Err(changed());
        }
        if Workspace::stamp(ws.dir()) != self.stamp {
            return Err(changed());
        }
        work::check()?;
        let missing = project.unbuilt(ws)?;
        if !missing.is_empty() {
            return Err(Error::InvalidArgument(trf(
                "asset_db.unbuilt",
                &[("n", &missing.len()), ("file", &missing[0])],
            )));
        }
        work::check()?;
        if !ws.is_saved() {
            return Err(Error::InvalidArgument(
                tr("asset_db.no_saved_changes").into(),
            ));
        }
        let message = match self.kind {
            Kind::Assembly => {
                let report = project.assemble(&self.game, ws, path)?;
                trf(
                    "asset_db.assembled",
                    &[
                        ("path", &path.display()),
                        ("written", &report.written.len()),
                        ("reused", &report.reused.len()),
                        ("removed", &report.removed.len()),
                    ],
                )
            }
            Kind::Mod => {
                if !matches!(fs::symlink_metadata(path),Err(error) if error.kind()==std::io::ErrorKind::NotFound)
                {
                    return Err(Error::InvalidArgument(tr("asset_db.exists").to_owned()));
                }
                let parent = path.parent().ok_or_else(changed)?;
                let real = fs::canonicalize(parent).map_err(|e| Error::io(parent, e))?;
                if real.starts_with(
                    fs::canonicalize(project.root()).map_err(|e| Error::io(project.root(), e))?,
                ) {
                    return Err(Error::InvalidArgument(tr("asset_db.outside").to_owned()));
                }
                let report = project.build_mod_on(&self.game, ws, path, None)?;
                let mut text = trf(
                    "asset_db.exported",
                    &[
                        ("path", &path.display()),
                        ("n", &report.resources),
                        ("size", &human_size(report.file_size)),
                    ],
                );
                for note in report.notes {
                    text.push('\n');
                    text.push_str(&note);
                }
                text
            }
        };
        Ok(Outcome::Message(message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::shell_tests::fixture;
    use doctor_toolkit::testing as mini;

    /// One folder can be written in several ways: through a link, and on
    /// Windows with a short name or in another case.
    #[cfg(unix)]
    #[test]
    fn a_database_opened_by_another_name_of_its_folder_is_the_same() {
        let f = fixture("database-other-name");
        let game = GameInstance::open(f.game_dir()).unwrap();
        let db_path = f.base.join("db");
        Database::build(&game, &db_path).unwrap();
        let link = f.base.join("link");
        std::os::unix::fs::symlink(&db_path, &link).unwrap();
        let game = Arc::new(GameInstance::from_database(Database::open(&link).unwrap()));
        let result = Action::CreateProject(game.clone(), f.base.join("offline"))
            .perform()
            .unwrap();
        let Outcome::Loaded(_, Some(project)) = result else {
            panic!("expected project")
        };
        checked_project(&game, &project).unwrap();
        let mut ws = project.workspace(&game).unwrap();
        let mut table = f.table(f.strings());
        table.strings[0][0] = "Offline export".into();
        ws.set_string_table(&game, game.find_stream(mini::TEXT).unwrap(), 0, &table)
            .unwrap();
        let output = f.base.join("output");
        Publish::new(game, project, Kind::Assembly)
            .run(&output)
            .unwrap();
        assert!(output.join(format!("{}.str", mini::TEXT)).is_file());
    }

    #[test]
    fn database_project_build_and_mod_do_not_touch_game_and_reject_stale_requests() {
        let f = fixture("database-publish");
        let game = GameInstance::open(f.game_dir()).unwrap();
        let db_path = f.base.join("db");
        let db = Database::build(&game, &db_path).unwrap();
        let game = Arc::new(GameInstance::from_database(db));
        let root = f.base.join("offline");
        let result = Action::CreateProject(game.clone(), root.clone())
            .perform()
            .unwrap();
        let Outcome::Loaded(_, Some(project)) = result else {
            panic!("expected project")
        };
        // An equivalent spelling must not invalidate a preview. A different
        // directory with the same snapshot fingerprint must still be rejected.
        let alias = db_path.join("..").join("db");
        let alias_game = GameInstance::from_database(Database::open(&alias).unwrap());
        checked_project(&alias_game, &project).unwrap();
        let other = Database::build(
            &GameInstance::open(f.game_dir()).unwrap(),
            &f.base.join("other"),
        )
        .unwrap();
        assert_eq!(
            other.snapshot_sha256(),
            game.database().unwrap().snapshot_sha256()
        );
        assert!(checked_project(&GameInstance::from_database(other), &project).is_err());
        let request = |kind| Publish::new(game.clone(), project.clone(), kind);
        for kind in [Kind::Assembly, Kind::Mod] {
            let path = f.base.join("no-changes");
            let Err(error) = request(kind).run(&path) else {
                panic!("empty export succeeded")
            };
            assert!(
                error.to_string().contains(tr("asset_db.no_saved_changes")),
                "{error}"
            );
            assert!(!path.exists());
        }
        let before = request(Kind::Assembly);
        let mut ws = project.workspace(&game).unwrap();
        let mut table = f.table(f.strings());
        table.strings[0][0] = "Offline export".into();
        ws.set_string_table(&game, game.find_stream(mini::TEXT).unwrap(), 0, &table)
            .unwrap();

        let output = f.base.join("output");
        assert!(before.run(&output).is_err());
        assert!(!output.exists());
        request(Kind::Assembly).run(&output).unwrap();
        let stream = output.join(format!("{}.str", mini::TEXT));
        let before = fs::read(&stream).unwrap();
        request(Kind::Assembly).run(&output).unwrap();
        assert_eq!(before, fs::read(&stream).unwrap());
        assert_ne!(
            before,
            fs::read(f.game_dir().join(format!("{}.str", mini::TEXT))).unwrap()
        );

        let zip = f.base.join("mod.zip");
        request(Kind::Mod).run(&zip).unwrap();
        assert!(fs::read(&zip).unwrap().starts_with(b"PK"));
        assert!(request(Kind::Mod).run(&zip).is_err());
        assert!(
            request(Kind::Mod)
                .run(&db_path.join("forbidden.zip"))
                .is_err()
        );
        assert!(request(Kind::Mod).run(&root.join("forbidden.zip")).is_err());
        let mut changed = Project::open(&root).unwrap();
        changed.config.project.name = "Another project".into();
        changed.config.write(&root).unwrap();
        assert!(request(Kind::Assembly).run(&output).is_err());
        assert!(request(Kind::Mod).run(&f.base.join("other.zip")).is_err());
        changed.export_workspace(&game, &ws, None).unwrap();
        let exported = Arc::new(Project::open(&root).unwrap());
        let source = root.join(exported.entries().next().unwrap().0);
        std::fs::write(&source, b"unbuilt source").unwrap();
        assert!(!exported.unbuilt(&ws).unwrap().is_empty());
        for kind in [Kind::Assembly, Kind::Mod] {
            let path = f.base.join("unbuilt");
            let result = Publish::new(game.clone(), exported.clone(), kind).run(&path);
            assert!(result.is_err());
            assert!(!path.exists());
        }
        game.database().unwrap().verify().unwrap();
    }
}
