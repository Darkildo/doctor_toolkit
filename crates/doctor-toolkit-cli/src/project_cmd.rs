//! `project` subcommands: a mod as a folder of source files (`docs/project.md`).

use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::mods::ModManager;
use doctor_toolkit::mods::manager::{ModApplyOptions, Payloads};
use doctor_toolkit::navigation::GameIndex;
use doctor_toolkit::navigation::index::default_cache_file;
use doctor_toolkit::project::{
    self, BaseDifference, BuildOptions, EntryState, NewProject, Project, ProjectConfig,
    ProjectStatus, PullOptions, RemovalState,
};
use doctor_toolkit::workspace::{ApplyOptions, Owner, Workspace, WorkspaceLock};

/// Which project and game.
#[derive(Args)]
pub struct Target {
    /// Project folder [default: the current folder]
    #[arg(default_value = ".")]
    project: PathBuf,
    /// Game folder, or the same database at another path [default: the project's source]
    #[arg(long)]
    game: Option<PathBuf>,
    /// Workspace directory [default: from project.toml, else <GAME>/_doctor_toolkit/workspace]
    #[arg(long, value_name = "DIR")]
    workspace_dir: Option<PathBuf>,
}

impl Target {
    pub(crate) fn open(&self) -> Result<(Project, GameInstance, Workspace)> {
        let project = Project::open(&self.project)
            .with_context(|| format!("{} is not a project", self.project.display()))?;
        let game = project.game(self.game.as_deref())?;
        if game.is_database() && self.workspace_dir.is_some() {
            bail!("database projects use the workspace in their own project folder");
        }
        let ws = match &self.workspace_dir {
            Some(dir) => Workspace::for_game(&game, Some(dir))?,
            None => project.workspace(&game)?,
        };
        Ok((project, game, ws))
    }

    /// [`Self::open`] for a change of the workspace: locked and read anew.
    pub(crate) fn open_to_edit(&self) -> Result<(Project, GameInstance, Workspace)> {
        let (project, game, mut ws) = self.open()?;
        if ws.is_saved() {
            crate::workspace_cmd::lock(ws.dir())?;
            ws.reload()?;
        }
        Ok((project, game, ws))
    }
}

#[derive(Subcommand)]
pub enum ProjectCommand {
    /// Make a project: empty, from streams of the game, or from the changes of the workspace
    ///
    /// Without `--logic`, `--stream`, `--from-workspace` and `--move-workspace`: an empty
    /// project with a workspace of its own (`<PROJECT>/workspace`), filled by
    /// editing — the document of the editor.
    ///
    /// Every resource of the chosen streams becomes a file in a common format
    /// (PNG, JSON, Lua, glTF, ...) under `src/<stream>.str/<type>/<name>`;
    /// resources equal in several streams go to `shared/` once. The changes
    /// of a workspace come with the resources it adds and the streams it
    /// creates.
    New {
        /// Installed game directory, or the directory containing assets.index with --database
        game_dir: PathBuf,
        /// Read from a packed snapshot. Keeps edits in the project's own workspace.
        #[arg(long, conflicts_with_all = ["workspace_dir", "from_workspace", "move_workspace"])]
        database: bool,
        /// All editable game logic, scripts, dialogue and text in an isolated project
        #[arg(long,conflicts_with_all=["streams","types","workspace_dir","from_workspace","move_workspace","no_shared","dds","model_format"])]
        logic: bool,
        /// The project folder to make (new or empty)
        project: PathBuf,
        /// Name of the project and its mod [default: the folder name]
        #[arg(long)]
        name: Option<String>,
        /// Mod id [default: made from the name]
        #[arg(long)]
        id: Option<String>,
        #[arg(long, default_value = "")]
        author: String,
        /// Stream to take, e.g. `gf2/frontend` (repeatable)
        #[arg(long = "stream")]
        streams: Vec<String>,
        /// Only resources of this type: a tag such as `tg4h` (repeatable)
        #[arg(long = "type")]
        types: Vec<String>,
        /// Take what the workspace changes, as it has it; the project builds into that workspace
        #[arg(long, conflicts_with = "streams")]
        from_workspace: bool,
        /// Move the workspace into the project as its own (edits and history;
        /// the game's workspace is gone) and write its sources. Refused while
        /// its changes are in the game files: `workspace revert --game` first
        #[arg(long, conflicts_with_all = ["streams", "from_workspace", "types"])]
        move_workspace: bool,
        /// With --move-workspace: do not write sources (`project sources` writes them later)
        #[arg(long, requires = "move_workspace")]
        no_sources: bool,
        /// Workspace directory [default: <GAME_DIR>/_doctor_toolkit/workspace]
        #[arg(long, value_name = "DIR")]
        workspace_dir: Option<PathBuf>,
        /// Textures as DDS instead of PNG
        #[arg(long)]
        dds: bool,
        /// Model format: glb, fbx, obj, usd, usda, usdc or usdz
        #[arg(long, default_value = "glb")]
        model_format: String,
        /// Keep resources equal in several streams in each stream's folder
        #[arg(long)]
        no_shared: bool,
        /// Name files by id only (do not open the game index)
        #[arg(long)]
        no_index: bool,
    },
    /// List the saved builds of test profiles with their sizes and owners
    ///
    /// Builds of a profile that was deleted, and of a project that was moved
    /// or put on another snapshot, stay until they are named with --remove.
    TestBuilds {
        /// Remove the builds of this id, as the list gives it (repeatable); refused for those a profile still opens
        #[arg(long)]
        remove: Vec<String>,
        /// Settings folder of the editor [default: the one it uses]
        #[arg(long)]
        settings: Option<PathBuf>,
    },
    /// Search source text, names, IDs and paths offline, including unbuilt edits
    Search {
        project: PathBuf,
        query: String,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Show what changed since the last build
    Status {
        #[command(flatten)]
        target: Target,
        /// List every entry, also unchanged ones
        #[arg(long)]
        all: bool,
        /// Read every file again instead of trusting its size and times
        #[arg(long)]
        verify: bool,
    },
    /// Build the changed files into the workspace (one undoable operation)
    Build {
        #[command(flatten)]
        target: Target,
        /// Only entries whose path starts with this (repeatable)
        #[arg(long)]
        only: Vec<String>,
        /// Build every entry, changed or not (textures and models are encoded again)
        #[arg(long)]
        force: bool,
        /// Only list what would be built
        #[arg(long)]
        dry_run: bool,
        /// Build files whose resources were edited in the workspace meanwhile
        ///
        /// The files replace those edits; `workspace undo` brings them back.
        /// Without it an entry changed on both sides is a conflict: it is
        /// not built and the command fails.
        #[arg(long)]
        take_files: bool,
        /// Read every file again instead of trusting its size and times
        #[arg(long)]
        verify: bool,
        /// Also write the workspace into the game
        #[arg(long)]
        apply: bool,
    },
    /// Write sources for everything the project's own workspace holds
    ///
    /// New entries under `src/` for the changes that have none yet (resources
    /// replaced and added, the description of the streams the workspace
    /// creates), the workspace's version of the entries that are out of sync
    /// (as `project pull`, models too), and nothing left of what the workspace
    /// no longer adds. Files changed and not built are left as they are.
    Sources {
        #[command(flatten)]
        target: Target,
        /// Name files by id only (do not open the game index); models are
        /// then written without the materials and textures of the game
        #[arg(long)]
        no_index: bool,
    },
    /// Write the workspace's version of out-of-sync entries into their files
    Pull {
        #[command(flatten)]
        target: Target,
        /// Only entries whose path starts with this
        only: Vec<String>,
        /// Take also entries whose files were changed too: those changes are lost
        #[arg(long)]
        take_workspace: bool,
    },
    /// Turn entries kept as raw data into documents to read and edit, or back
    ///
    /// Projects made before 1.7 keep materials, collision, effects and cover
    /// as raw data (`.bin`); as documents (`.json`) they can be read and
    /// edited. What an entry builds does not change. An entry whose document
    /// would not give the same bytes back stays as it is, with the reason.
    Convert {
        #[command(flatten)]
        target: Target,
        /// Only entries whose path starts with this [default: all]
        only: Vec<String>,
        /// `document` or `raw`
        #[arg(long, value_name = "FORM", default_value = "document")]
        to: project::SourceForm,
        /// List every converted entry
        #[arg(long)]
        all: bool,
    },
    /// Rebuild changed STR and TOC files of a database project in an isolated folder
    Assemble {
        #[command(flatten)]
        target: Target,
        /// Empty output folder, or the previous assembly of this project
        #[arg(short, long)]
        output: PathBuf,
        /// Build the project's sources before assembling
        #[arg(long)]
        build: bool,
    },
    /// Build a mod (format 2) of the project's changes in the workspace
    Mod {
        #[command(flatten)]
        target: Target,
        /// The mod file to write
        #[arg(short, long)]
        output: PathBuf,
        /// A PNG or JPEG picture shown in the mod manager
        #[arg(long)]
        preview: Option<PathBuf>,
        /// Build first
        #[arg(long)]
        build: bool,
        /// Go on although files of the project are not built: the mod is
        /// what the workspace has, without them
        #[arg(long, conflicts_with = "build")]
        stale_ok: bool,
    },
    /// Install the project's changes into the mod manager as a mod, last in the load order
    Install {
        #[command(flatten)]
        target: Target,
        /// Build first
        #[arg(long)]
        build: bool,
        /// Go on although files of the project are not built: the mod is
        /// what the workspace has, without them
        #[arg(long, conflicts_with = "build")]
        stale_ok: bool,
    },
    /// Rebase the edits of the project made on other data than its base gives now
    ///
    /// The edits of a project are made on the game with the mods of its
    /// base. When a base mod is updated (`project base` says "changed since
    /// the project was made on it"), an edit still holds what the mod gave
    /// then, and the mod of the project would take the update back. The
    /// command finds such edits and rebases them as one undoable operation:
    /// SimGroups, string tables, the parts database and the world grid by
    /// their operations (what no longer applies is listed by object or
    /// string); any other resource needs `--keep KEY` (yours stays) or
    /// `--take-base KEY` (the base's). Bring the mods of the game to the
    /// base first (`project base --apply`), and record the base again
    /// afterwards (`project base --record`).
    Rebase {
        #[command(flatten)]
        target: Target,
        #[command(flatten)]
        rebase: crate::workspace_cmd::RebaseArgs,
    },
    /// Variants of the mod: groups the player chooses from when installing it
    ///
    /// A group has variants of which the player takes one, or any number:
    /// the colour of a car, how hard the enemies are. What a variant changes
    /// besides the mod is edited in the workspace of the project between
    /// `edit` and `save`, or taken from a mod file. `project install` and the
    /// mod file of the project carry them; release-check tries each.
    #[command(subcommand)]
    Variants(crate::variants_cmd::VariantsCommand),
    /// Show the base of the project — the mods it is made on — and how the game stands against it
    ///
    /// The base is `[base]` of project.toml: the mods of the mod manager the
    /// project is made on, each with the versions the project works with,
    /// the version it was made on and the hash of that version's manifest.
    /// The mod of the project depends on them. Without an option the
    /// command prints the base and what differs in the game.
    Base {
        /// Project folder [default: the current folder]
        #[arg(default_value = ".")]
        project: PathBuf,
        /// Game folder [default: the one the project names]
        #[arg(long)]
        game: Option<PathBuf>,
        /// Take the base from the mods written into the game now (and write project.toml)
        #[arg(long)]
        record: bool,
        /// Fail when the mods of the game differ from the base
        #[arg(long)]
        check: bool,
        /// Bring the mods to the base: save the arrangement they have as a
        /// set, enable the mods of the base in its order (an exclusive base
        /// switches the others off) and write the mods into the game
        #[arg(long)]
        apply: bool,
        /// With --apply: overwrite streams changed by another program
        #[arg(long, requires = "apply")]
        force: bool,
        /// With --apply: write although the game's originals differ from what the mods expect
        #[arg(long, requires = "apply")]
        ignore_compatibility: bool,
    },
}

impl ProjectCommand {
    /// Whether the command can change the files of the game.
    pub fn may_write_game(&self) -> bool {
        matches!(
            self,
            Self::Build { apply: true, .. } | Self::Base { apply: true, .. }
        )
    }
}

pub fn run(command: ProjectCommand) -> Result<()> {
    match command {
        ProjectCommand::New {
            game_dir,
            database,
            logic,
            project,
            name,
            id,
            author,
            streams,
            types,
            from_workspace,
            move_workspace,
            no_sources,
            workspace_dir,
            dds,
            model_format,
            no_shared,
            no_index,
        } => {
            let game = if database {
                GameInstance::open_database(&game_dir)?
            } else {
                GameInstance::open(&game_dir)?
            };
            let new = NewProject {
                name,
                id,
                author,
                streams,
                types,
                from_workspace,
                dds,
                model_format: Some(model_format),
                no_shared,
            };
            if move_workspace {
                return new_from_moved_workspace(
                    &game,
                    &project,
                    new,
                    workspace_dir,
                    no_sources,
                    no_index,
                );
            }
            let empty = !logic && new.streams.is_empty() && !from_workspace;
            if empty && workspace_dir.is_some() {
                bail!(
                    "an empty project has its own workspace in {}; --workspace-dir goes with \
                     --stream, --from-workspace or --move-workspace",
                    project.join(project::document::WORKSPACE_DIR).display()
                );
            }
            // An empty project names no file: the index is not needed.
            let index = if no_index || empty {
                None
            } else {
                Some(open_index(&game))
            };
            let started = Instant::now();
            let (made, report) = if logic {
                let doc = project::NewDocument {
                    name: new.name.unwrap_or_else(|| {
                        project
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned()
                    }),
                    id: new.id,
                    author: new.author,
                };
                project::logic::create(&game, &project, &doc, index.as_ref())?
            } else {
                let ws = if database {
                    Workspace::for_project(&game, &project.join(project::document::WORKSPACE_DIR))?
                } else {
                    Workspace::for_game(&game, workspace_dir.as_deref())?
                };
                project::create_from(&game, &ws, index.as_ref(), &project, &new, workspace_dir)?
            };
            if empty {
                out!(
                    "{}: an empty project {} with its own workspace in {}",
                    made.root().display(),
                    made.config.project.id,
                    made.workspace_dir().unwrap_or_default().display()
                );
                out!(
                    "edit it in the editor (File → Open project) or with --workspace-dir {}; \
                     `doctor-toolkit project sources {}` writes its sources",
                    quote(&made.workspace_dir().unwrap_or_default()),
                    quote(made.root())
                );
                return Ok(());
            }
            out!(
                "{}: {} resource(s) as {} file(s), {} entr{} ({} in shared/), {:.1} MiB in {:.1} s",
                made.root().display(),
                report.resources,
                report.files,
                report.entries,
                if report.entries == 1 { "y" } else { "ies" },
                report.shared,
                report.bytes as f64 / (1 << 20) as f64,
                started.elapsed().as_secs_f64()
            );
            for note in &report.notes {
                out!("  note: {note}");
            }
            Ok(())
        }
        ProjectCommand::TestBuilds { remove, settings } => test_builds(&remove, settings),
        ProjectCommand::Search {
            project,
            query,
            limit,
        } => {
            let project = Project::open(project)?;
            let index = project::logic::SearchIndex::build(&project, None)?;
            let started = Instant::now();
            let hits = index.query(&query, limit);
            let elapsed = started.elapsed();
            for hit in &hits {
                out!(
                    "{}:{}  {}  {}  {}",
                    hit.file,
                    hit.line,
                    hit.key,
                    hit.name,
                    hit.snippet
                );
            }
            out!(
                "{} match(es), {} source file(s), query {:.2} ms",
                hits.len(),
                index.len(),
                elapsed.as_secs_f64() * 1000.
            );
            for (file, why) in index.unread() {
                eprintln!("warning: {file}: {why}");
            }
            Ok(())
        }
        ProjectCommand::Status {
            target,
            all,
            verify,
        } => {
            let (project, game, ws) = target.open()?;
            let status = match verify {
                true => project.status_verified(&ws)?,
                false => project.status(&ws)?,
            };
            print_status(&project, &status, all);
            for warning in project.game_warnings(&game) {
                out!("warning: {warning}");
            }
            if let Some(warning) = project::stale_warning(&project.stale(&game, &ws)?) {
                out!("warning: {warning}");
            }
            Ok(())
        }
        ProjectCommand::Variants(command) => crate::variants_cmd::run(command),
        ProjectCommand::Rebase {
            target,
            rebase: args,
        } => {
            let (project, game, mut ws) = target.open()?;
            if !args.check && ws.is_saved() {
                crate::workspace_cmd::lock(ws.dir())?;
                ws.reload()?;
            }
            crate::workspace_cmd::rebase(&game, &mut ws, Some(&project), &args)?;
            if !args.check
                && project
                    .config
                    .check_base(&game)?
                    .iter()
                    .any(|d| matches!(d, BaseDifference::Changed { .. }))
            {
                out!(
                    "`doctor-toolkit project base {} --record` records the base as the game \
                     has it now",
                    quote(project.root())
                );
            }
            Ok(())
        }
        ProjectCommand::Build {
            target,
            only,
            force,
            dry_run,
            take_files,
            verify,
            apply,
        } => {
            let (project, game, mut ws) = target.open()?;
            if apply && game.is_database() {
                bail!(
                    "the database is read-only. Build without --apply and export with project mod"
                );
            }
            if apply && ws.owner() == Owner::Project {
                // Said before the build, not after it.
                bail!(
                    "the project has its own workspace, which is not written into the game \
                     files by itself: build without --apply, then `doctor-toolkit project \
                     install {}` and `doctor-toolkit mods apply {}`",
                    quote(project.root()),
                    quote(game.root())
                );
            }
            let options = BuildOptions {
                dry_run,
                force,
                only,
                take_files,
                verify,
            };
            build(&project, &game, &mut ws, &options)?;
            if apply && !dry_run {
                let report = ws.apply(&game, ApplyOptions::default())?;
                out!("applied: {} file(s) written", report.written.len());
                for warning in &report.warnings {
                    out!("warning: {warning}");
                }
            }
            Ok(())
        }
        ProjectCommand::Sources { target, no_index } => {
            let (mut project, game, ws) = target.open()?;
            let index = (!no_index).then(|| open_index(&game));
            let started = Instant::now();
            let report = project.export_workspace(&game, &ws, index.as_ref())?;
            print_sources(&project, &report, started);
            Ok(())
        }
        ProjectCommand::Pull {
            target,
            only,
            take_workspace,
        } => {
            let (mut project, game, ws) = target.open()?;
            let options = PullOptions {
                only,
                take_workspace,
            };
            let report = project.pull_with(&game, &ws, &options)?;
            for id in &report.pulled {
                out!("{id}: taken from the workspace");
            }
            for id in &report.removed {
                out!("{id}: removed (the workspace no longer has it)");
            }
            for removal in &report.removals {
                out!("{}", removal.pulled_text());
            }
            for note in &report.notes {
                out!("  note: {note}");
            }
            let left = report.errors.len() + report.conflicts.len();
            for error in report.errors.iter().chain(&report.conflicts) {
                out!("error: {error}");
            }
            if left > 0 {
                bail!("{left} entr(y/ies) are not taken from the workspace");
            }
            if report.pulled.is_empty() && report.removed.is_empty() && report.removals.is_empty() {
                out!("no entry is out of sync with the workspace");
            }
            Ok(())
        }
        ProjectCommand::Convert {
            target,
            only,
            to,
            all,
        } => {
            let mut project = Project::open(&target.project)
                .with_context(|| format!("{} is not a project", target.project.display()))?;
            let game = project.game(target.game.as_deref())?;
            let report = project.convert(Some(&game), to, &only)?;
            if all || report.converted.len() <= 20 {
                for (from, to) in &report.converted {
                    out!("{from} -> {to}");
                }
            }
            for kept in &report.kept {
                out!("kept: {kept}");
            }
            out!(
                "{} entr(y/ies) converted, {} kept as they are",
                report.converted.len(),
                report.kept.len()
            );
            Ok(())
        }
        ProjectCommand::Assemble {
            target,
            output,
            build: build_first,
        } => {
            let (mut project, game, mut ws) = target.open()?;
            let Some(db) = game.database() else {
                bail!("assembly requires a database project");
            };
            db.check_output(&output)?;
            if build_first {
                build(
                    &project,
                    &game,
                    &mut ws,
                    &BuildOptions {
                        verify: true,
                        ..Default::default()
                    },
                )?;
                project = Project::open(project.root())?;
            }
            let left = project.unbuilt(&ws)?;
            if !left.is_empty() {
                bail!(
                    "{} source(s) need a build first (--build)\n{}",
                    left.len(),
                    project::listed(&left)
                );
            }
            let report = project.assemble(&game, &ws, &output)?;
            out!(
                "{}: {} written, {} reused, {} removed",
                output.display(),
                report.written.len(),
                report.reused.len(),
                report.removed.len()
            );
            Ok(())
        }
        ProjectCommand::Mod {
            target,
            output,
            preview,
            build: build_first,
            stale_ok,
        } => {
            let (project, game, ws) = open_to_release(&target, build_first, stale_ok)?;
            let preview = match preview {
                Some(path) => Some(doctor_toolkit::mods::Preview::from_image(
                    std::fs::read(&path).with_context(|| path.display().to_string())?,
                )?),
                None => None,
            };
            // As it is installed: with the mods of its base (or, without a
            // base, the mods written into the game it was made on) as
            // dependencies and their data as the originals.
            let report = project.build_mod_on(&game, &ws, &output, preview.as_ref())?;
            out!(
                "{}: mod {} with {} resource(s) ({} added), {:.1} MiB",
                output.display(),
                project.config.project.id,
                report.resources,
                report.added,
                report.file_size as f64 / (1 << 20) as f64
            );
            if report.variants > 0 {
                out!(
                    "{} variant(s) in {} group(s) for the player to choose from: format {}",
                    report.variants,
                    report.variant_groups,
                    report.format_version
                );
            }
            // The first note of a mod with stale changes is their warning.
            for (i, note) in report.notes.iter().enumerate() {
                match i == 0 && !report.stale.is_empty() {
                    true => out!("warning: {note}"),
                    false => out!("note: {note}"),
                }
            }
            Ok(())
        }
        ProjectCommand::Install {
            target,
            build: build_first,
            stale_ok,
        } => {
            if !Project::open(&target.project)?
                .config
                .game
                .database_sha256
                .is_empty()
            {
                bail!(
                    "database projects export mods with project mod. Install the mod into a separate game"
                );
            }
            let (project, game, ws) = open_to_release(&target, build_first, stale_ok)?;
            let mut mods = ModManager::open(&game)?;
            let report = project.install_into(&game, &mut mods, &ws, Payloads::Copied)?;
            match &report.replaced_version {
                Some(old) => out!(
                    "updated mod {} ({}) from version {old}: {} resource(s), last in the load order",
                    report.id,
                    report.name,
                    report.resources
                ),
                None => out!(
                    "installed mod {} ({}): {} resource(s), last in the load order",
                    report.id,
                    report.name,
                    report.resources
                ),
            }
            for warning in &report.warnings {
                out!("  warning: {warning}");
            }
            for issue in &report.issues {
                if issue.problem.is_notice() {
                    out!("  note: {}", issue.describe());
                } else {
                    out!("  does not fit: {}", issue.describe());
                }
            }
            out!(
                "run `doctor-toolkit mods apply {}` to write the mods into the game",
                quote(game.root())
            );
            Ok(())
        }
        ProjectCommand::Base {
            project,
            game,
            record,
            check,
            apply,
            force,
            ignore_compatibility,
        } => {
            let root = project;
            let project = Project::open(&root)
                .with_context(|| format!("{} is not a project", root.display()))?;
            let game = project.game(game.as_deref())?;
            if game.is_database() {
                bail!("a database snapshot has no installed mod manager");
            }
            if record {
                let recorded = ProjectConfig::record_base(&root, &game)?;
                out!(
                    "recorded the base of {} from the game: {} mod(s)",
                    project.config.project.id,
                    recorded.base.mods.len()
                );
                for id in &recorded.not_written {
                    out!("  left out: {id} is enabled but not written into the game");
                }
            }
            let config = ProjectConfig::read(&root)?;
            if apply {
                let Some(base) = &config.base else {
                    bail!(
                        "the project names no base; `doctor-toolkit project base {} --record` \
                         takes it from the mods in the game",
                        quote(&root)
                    );
                };
                let mut mods = ModManager::open(&game)?;
                let options = ModApplyOptions {
                    force,
                    ignore_compatibility,
                };
                let brought =
                    base.bring(&game, &mut mods, &config.project.name, options, &mut |_| {})?;
                match (&brought.set, brought.saved) {
                    (Some(set), true) => out!(
                        "the arrangement before is saved as the set `{set}` of the mod manager \
                         (to go back: choose the set in the Mods window, then write the mods)"
                    ),
                    (Some(set), false) => {
                        out!("the arrangement before is the set `{set}` of the mod manager")
                    }
                    (None, _) => {}
                }
                out!(
                    "the mods are brought to the base: {} file(s) written",
                    brought.report.written.len()
                );
                for warning in &brought.report.warnings {
                    out!("  warning: {warning}");
                }
            }
            match &config.base {
                Some(base) => {
                    out!(
                        "base of {} ({}): {} mod(s){}",
                        config.project.name,
                        config.project.id,
                        base.mods.len(),
                        if base.exclusive {
                            ", exclusive: no other mod is in the game"
                        } else {
                            ", other mods may be enabled"
                        }
                    );
                    for m in &base.mods {
                        let made_on = match (m.built_on.is_empty(), m.sha256.get(..12)) {
                            (true, _) => String::new(),
                            (false, Some(sha)) => format!(", made on {} ({sha}…)", m.built_on),
                            (false, None) => format!(", made on {}", m.built_on),
                        };
                        out!("  {} {}{made_on}", m.id, m.version);
                    }
                }
                None if config.dependencies.mods.is_empty() => out!(
                    "{} names no base; --record takes it from the mods in the game",
                    config.project.id
                ),
                None => out!(
                    "{} names no base; it needs the mod(s) {} ([dependencies] mods)",
                    config.project.id,
                    config.dependencies.mods.join(", ")
                ),
            }
            let differences = config.check_base(&game)?;
            for difference in &differences {
                out!("differs: {}", difference.describe());
            }
            if config.base.is_some() && differences.is_empty() {
                out!("the game holds the base");
            }
            if differences.iter().any(BaseDifference::brought) && !apply {
                out!(
                    "`doctor-toolkit project base {} --apply` brings the mods to the base",
                    quote(&root)
                );
            }
            if check && !differences.is_empty() {
                bail!(
                    "the mods of the game differ from the base of the project in {} way(s)",
                    differences.len()
                );
            }
            Ok(())
        }
    }
}

/// The index of the game, with its progress on stderr when it takes long.
fn open_index(game: &GameInstance) -> GameIndex {
    let started = Instant::now();
    let (index, _) = GameIndex::open(
        game,
        default_cache_file(game.root()).as_deref(),
        &|done, total| {
            if (done.is_multiple_of(100) || done == total) && started.elapsed().as_millis() > 300 {
                eprint!("\rindexing: {done}/{total} streams");
            }
        },
    );
    if started.elapsed().as_millis() > 300 {
        eprintln!();
    }
    index
}

/// `project new --move-workspace`: an empty project with its own workspace,
/// the workspace of the game (or of `--workspace-dir`) moved into it, and
/// its sources.
fn new_from_moved_workspace(
    game: &GameInstance,
    root: &std::path::Path,
    new: NewProject,
    workspace_dir: Option<PathBuf>,
    no_sources: bool,
    no_index: bool,
) -> Result<()> {
    let from = workspace_dir.unwrap_or_else(|| Workspace::default_dir(game.root()));
    if !Workspace::exists(&from) {
        bail!(
            "there is no workspace in {}; `project new` without --move-workspace makes an empty \
             project",
            from.display()
        );
    }
    // Said before the project folder is made.
    let held = Workspace::open_read_only(&from)?.held_streams(game)?;
    if !held.is_empty() {
        bail!(
            "the workspace has its changes in {} stream(s) of the game; put the originals back \
             first: `doctor-toolkit workspace revert {} --game`",
            held.len(),
            quote(game.root())
        );
    }
    // Said before the project folder is made too; the move takes the lock
    // for itself.
    if let Some(who) = WorkspaceLock::holder(&from) {
        bail!(
            "the workspace in {} is open for writing in {who}; close it there and try again",
            from.display()
        );
    }
    let textures = if new.dds { "dds" } else { "png" };
    let models = new.model_format.clone().unwrap_or_else(|| "glb".into());
    let (mut made, _) = project::create_from(
        game,
        &Workspace::for_game(game, Some(&from))?,
        None,
        root,
        &NewProject {
            streams: Vec::new(),
            from_workspace: false,
            ..new
        },
        None,
    )?;
    // The formats its sources are written in.
    if made.config.build.textures != textures || made.config.build.models != models {
        made.config.build.textures = textures.into();
        made.config.build.models = models;
        made.config.write(made.root())?;
    }
    let adopted = project::adopt_workspace(game, &from, &made)?;
    out!(
        "{}: project {} with the workspace of {} moved into it: {} change(s), {} operation(s) \
         of history",
        made.root().display(),
        made.config.project.id,
        from.display(),
        adopted.changes,
        adopted.operations
    );
    if no_sources {
        return Ok(());
    }
    let ws = made.workspace(game)?;
    let index = (!no_index).then(|| open_index(game));
    let started = Instant::now();
    let report = made.export_workspace(game, &ws, index.as_ref())?;
    print_sources(&made, &report, started);
    Ok(())
}

fn print_sources(project: &Project, report: &project::SourcesReport, started: Instant) {
    for id in &report.added {
        out!("{id}: written");
    }
    for id in &report.pulled {
        out!("{id}: taken from the workspace");
    }
    for id in &report.removed {
        out!("{id}: removed (the workspace no longer has it)");
    }
    for removal in &report.removals {
        out!("{}", removal.pulled_text());
    }
    for stream in &report.streams {
        out!("stream {stream}: described (a stream the project creates)");
    }
    for note in &report.notes {
        out!("  note: {note}");
    }
    out!(
        "{}: {} entr{} written ({} file(s), {:.1} MiB), {} taken from the workspace, {} removed \
         in {:.1} s",
        project.root().display(),
        report.added.len(),
        if report.added.len() == 1 { "y" } else { "ies" },
        report.files,
        report.bytes as f64 / (1 << 20) as f64,
        report.pulled.len(),
        report.removed.len(),
        started.elapsed().as_secs_f64()
    );
}

fn quote(path: &std::path::Path) -> String {
    let text = path.display().to_string();
    if text.contains(' ') {
        format!("\"{text}\"")
    } else {
        text
    }
}

/// The project, its game and its workspace for a mod to be made of: built
/// first with `build_first`, and otherwise — unless `stale_ok` — refused
/// while files of the project are not in the workspace.
fn open_to_release(
    target: &Target,
    build_first: bool,
    stale_ok: bool,
) -> Result<(Project, GameInstance, Workspace)> {
    let (mut project, game, mut ws) = target.open()?;
    if build_first {
        let options = BuildOptions {
            verify: true,
            ..BuildOptions::default()
        };
        build(&project, &game, &mut ws, &options)?;
        // A build takes entries whose files are gone out of the manifests.
        project = Project::open(project.root())?;
    }
    if !stale_ok {
        let left = project.unbuilt(&ws)?;
        if !left.is_empty() {
            bail!(
                "{} source(s) of the project are not in the workspace, and the mod would lack \
                 them:\n{}\nBuild first (`--build`), or go on without them (`--stale-ok`)",
                left.len(),
                project::listed(&left)
            );
        }
    }
    Ok((project, game, ws))
}

/// Builds into the workspace, under its lock (one lock for every command
/// that builds: `build`, `mod --build`, `install --build`).
fn build(
    project: &Project,
    game: &GameInstance,
    ws: &mut Workspace,
    options: &BuildOptions,
) -> Result<()> {
    if !options.dry_run {
        crate::workspace_cmd::lock(ws.dir())?;
        // Read again under the lock: another program may have written it meanwhile.
        ws.reload()?;
    }
    let started = Instant::now();
    let report = project.build(game, ws, options)?;
    for warning in &report.warnings {
        out!("warning: {warning}");
    }
    for built in &report.built {
        if options.dry_run {
            out!("would build {} ({})", built.id, built.notes.join(", "));
            continue;
        }
        out!(
            "built {}: {} resource(s) changed",
            built.id,
            built.changed.len()
        );
        for note in &built.notes {
            out!("  {note}");
        }
    }
    for error in report.errors.iter().chain(&report.conflicts) {
        out!("error: {error}");
    }
    let failed = report.errors.len() + report.conflicts.len();
    out!(
        "{} built, {} up to date, {} failed in {:.2} s",
        report.built.len(),
        report.up_to_date,
        failed,
        started.elapsed().as_secs_f64()
    );
    if let Some(dir) = &report.workspace {
        out!(
            "recorded in workspace {} as one operation; `workspace undo` takes the build back",
            dir.display()
        );
    }
    if failed > 0 && options.dry_run {
        bail!("{failed} file(s) would not build");
    }
    if failed > 0 {
        bail!("{failed} file(s) failed to build");
    }
    Ok(())
}

fn print_status(project: &Project, status: &ProjectStatus, all: bool) {
    let p = &project.config.project;
    out!(
        "{} ({} {}), {} entr{}",
        p.name,
        p.id,
        p.version,
        status.entries.len(),
        if status.entries.len() == 1 {
            "y"
        } else {
            "ies"
        }
    );
    for entry in &status.entries {
        if !all && entry.state == EntryState::Unchanged {
            continue;
        }
        let detail = match &entry.state {
            EntryState::Missing(file) => format!(" ({file})"),
            EntryState::OutOfSync if entry.workspace_edited => {
                " (edited in the workspace; `project pull` takes it)".to_owned()
            }
            EntryState::Conflict => {
                " (the file and the workspace both changed; `project pull --take-workspace` or \
                 `project build --take-files`)"
                    .to_owned()
            }
            _ => String::new(),
        };
        let patch = entry
            .patch
            .as_ref()
            .map_or_else(String::new, |p| format!(" + {p}"));
        out!(
            "  {:<12} {:<10} {}{patch}{detail}",
            entry.state.label(),
            entry.kind.label(),
            entry.id
        );
    }
    for stream in &status.new_streams {
        if all || !stream.built {
            out!(
                "  {:<12} {:<10} {}/stream.toml ({})",
                if stream.built { "built" } else { "modified" },
                "stream",
                stream.dir,
                stream.stream
            );
        }
    }
    for (dir, stream) in &status.removed_streams {
        out!("  {:<12} {:<10} {dir} ({stream})", "removed", "stream");
    }
    for removal in &status.removals {
        if all || removal.state != RemovalState::Same {
            out!(
                "  {:<12} {:<10} {} removes {}",
                removal.state.label(),
                "removal",
                removal.manifest(),
                removal.key
            );
        }
    }
    for file in &status.unknown_files {
        out!("  {:<12} {:<10} {file}", "not built", "unknown");
    }
    for warning in &status.warnings {
        out!("warning: {warning}");
    }
    let count = |s: EntryState| status.count(&s);
    out!(
        "{} unchanged, {} built, {} modified, {} out of sync{}{}",
        count(EntryState::Unchanged),
        count(EntryState::Built),
        count(EntryState::Modified),
        count(EntryState::OutOfSync),
        match count(EntryState::Conflict) {
            0 => String::new(),
            n => format!(", {n} in conflict"),
        },
        if status.to_build() > 0 {
            format!("; `project build` builds {}", status.to_build())
        } else {
            String::new()
        }
    );
}

fn test_builds(remove: &[String], settings: Option<PathBuf>) -> Result<()> {
    use doctor_toolkit::play::profiles::restore::{self, Owner};
    let settings = settings
        .or_else(doctor_toolkit::bridge::config_dir)
        .context("no settings folder; name it with --settings")?;
    for id in remove {
        restore::remove(&settings, id)?;
        out!("removed {id}");
    }
    let found = restore::stored(&settings)?;
    for build in &found {
        let owner = match &build.owner {
            Owner::Profile { name, project } => {
                format!("profile {name} of {}", project.display())
            }
            Owner::Away { name, project } => format!(
                "profile {name}; its project is not in {} any more, or on another snapshot",
                project.display()
            ),
            Owner::Unknown(why) => format!("unknown: {why}"),
            Owner::Nobody => "no profile has it".to_owned(),
        };
        out!("{}  {} bytes  {owner}", build.id, build.bytes);
    }
    out!(
        "{} archive(s) of test builds, {} bytes in {}",
        found.len(),
        found.iter().map(|b| b.bytes).sum::<u64>(),
        settings.display()
    );
    Ok(())
}
