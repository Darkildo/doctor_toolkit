//! `workspace` subcommands and the workspace/direct choice of the editing commands.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use clap::{Args, Subcommand};

use doctor_toolkit::game::{GameInstance, ResourceIndex};
use doctor_toolkit::navigation::GameIndex;
use doctor_toolkit::navigation::index::default_cache_file;
use doctor_toolkit::project::Project;
use doctor_toolkit::workspace::{
    ApplyOptions, ApplyReport, ChangeState, RebaseRequest, ResourceKey, SemanticDiff, StreamAction,
    StreamState, Workspace, WorkspaceLock, remove,
};

/// The game and its workspace.
#[derive(Args)]
pub struct Target {
    pub game_dir: PathBuf,
    /// Workspace directory [default: <GAME_DIR>/_doctor_toolkit/workspace]
    #[arg(long = "dir", visible_alias = "workspace-dir", value_name = "DIR")]
    pub dir: Option<PathBuf>,
}

/// How an editing command applies its change.
#[derive(Args)]
pub struct EditMode {
    /// Record the change in the workspace only (the default); `workspace apply` writes it
    #[arg(long, conflicts_with = "direct")]
    pub workspace: bool,
    /// Record the change in the workspace and write it into the game at once
    #[arg(long)]
    pub direct: bool,
    /// Workspace directory [default: <GAME_DIR>/_doctor_toolkit/workspace]
    #[arg(long, value_name = "DIR")]
    pub workspace_dir: Option<PathBuf>,
}

/// Which state of the game a command that only reads shows: with the
/// workspace, its new streams included, before anything is applied.
#[derive(Args, Clone, Default)]
pub struct ReadMode {
    /// Read the game files only, without the edits of the workspace
    #[arg(long, conflicts_with = "workspace_dir")]
    pub original: bool,
    /// Workspace directory [default: <GAME_DIR>/_doctor_toolkit/workspace]
    #[arg(long, value_name = "DIR")]
    pub workspace_dir: Option<PathBuf>,
}

impl ReadMode {
    /// The game with the new streams of the workspace, and the workspace
    /// when there is one.
    pub fn open(&self, game_dir: &Path) -> Result<(GameInstance, Option<Workspace>)> {
        let game = GameInstance::open(game_dir)?;
        if self.original {
            return Ok((game, None));
        }
        let dir = match &self.workspace_dir {
            Some(dir) if !Workspace::exists(dir) => {
                bail!("there is no workspace in {}", dir.display())
            }
            Some(dir) => dir.clone(),
            None => Workspace::default_dir(game.root()),
        };
        let ws = Workspace::exists(&dir)
            .then(|| Workspace::open(&dir))
            .transpose()?;
        Ok((staged(game, Some(&dir)), ws))
    }

    /// [`Self::open`] with the index of the resources; a warning when a
    /// stream cannot be read.
    pub fn open_index(
        &self,
        game_dir: &Path,
    ) -> Result<(GameInstance, ResourceIndex, Option<Workspace>)> {
        let (game, ws) = self.open(game_dir)?;
        let (index, errors) = game.build_index(|_| {});
        if let Some((stream, error)) = errors.first() {
            eprintln!(
                "warning: {} unreadable stream(s), first {}: {error}",
                errors.len(),
                game.streams()[*stream].rel_path
            );
        }
        Ok((game, index, ws))
    }
}

/// What `workspace rebase` and `project rebase` are asked to do.
#[derive(Args)]
pub struct RebaseArgs {
    /// Only list the changes made on other data than the game gives now; fail when there are any
    #[arg(long, conflicts_with_all = ["only", "keep", "take_base"])]
    pub check: bool,
    /// Rebase only this change: a resource key, or text that matches part of keys (repeatable)
    #[arg(long, value_name = "KEY")]
    pub only: Vec<String>,
    /// Keep this change as it is: it counts as made on what the game gives now (repeatable)
    #[arg(long, value_name = "KEY")]
    pub keep: Vec<String>,
    /// Give this change up: the resource is what the game gives (repeatable)
    #[arg(long = "take-base", value_name = "KEY")]
    pub take_base: Vec<String>,
}

#[derive(Subcommand)]
pub enum WorkspaceCommand {
    /// Create the workspace of a game
    Init(Target),
    /// List the changes and whether the game has them
    Status(Target),
    /// Compare the changes with the original data
    Diff {
        #[command(flatten)]
        target: Target,
        /// Only changes whose key contains this text
        filter: Option<String>,
        /// List the changed byte ranges
        #[arg(long)]
        bytes: bool,
    },
    /// Write the changes into the game, one rewrite per stream
    Apply {
        #[command(flatten)]
        target: Target,
        /// Overwrite streams that were changed outside the workspace
        #[arg(long)]
        force: bool,
        /// Only this stream, e.g. `gf2/frontend` (repeatable)
        #[arg(long = "stream", value_name = "STREAM")]
        streams: Vec<String>,
    },
    /// Remove changes from the workspace (undoable); `apply` then updates the game
    ///
    /// With `--game`, put the original files back into the game instead and
    /// keep the changes in the workspace.
    Revert {
        #[command(flatten)]
        target: Target,
        /// Resource keys, or text that matches part of the keys
        #[arg(required_unless_present_any = ["all", "game"])]
        keys: Vec<String>,
        /// Remove every change
        #[arg(long, conflicts_with = "keys")]
        all: bool,
        /// Restore the original game files; the workspace keeps its changes
        #[arg(long, conflicts_with_all = ["keys", "all"])]
        game: bool,
        /// With `--game`: also restore files changed outside the workspace
        #[arg(long, requires = "game")]
        force: bool,
    },
    /// Take resources of the game out of it (undoable); `apply` then rewrites their streams
    ///
    /// A mod built of the workspace removes them for its players too. The
    /// command lists what still names a removed resource; what the game does
    /// without it depends on the resource, so try it before giving it out.
    Remove {
        #[command(flatten)]
        target: Target,
        /// Resource keys, `stream:type:id.id.id.id`, as `nav find` lists them
        #[arg(required = true, value_name = "KEY")]
        keys: Vec<ResourceKey>,
        /// Do not look for what names the resources (no game index is built)
        #[arg(long)]
        no_references: bool,
    },
    /// Move changes made on other data than the game gives now onto that data
    ///
    /// An edit starts from the game as it is, with the mods written into
    /// it. When those mods are updated or arranged otherwise, the change
    /// still holds what they gave then, and a mod built of it would take
    /// back what they changed since. The command finds such changes and
    /// rebases them as one undoable operation: SimGroups, string tables,
    /// the parts database and the world grid by their operations (what no
    /// longer applies is listed by object or string); any other resource
    /// needs `--keep KEY` (yours stays) or `--take-base KEY` (the game's).
    Rebase {
        #[command(flatten)]
        target: Target,
        #[command(flatten)]
        rebase: RebaseArgs,
    },
    /// Undo the last operation
    Undo(Target),
    /// Redo the last undone operation
    Redo(Target),
    /// List the operations; `*` marks those in effect
    Log(Target),
    /// Forget old operations and delete the data only they need
    ///
    /// The changes stay; what is forgotten can no longer be undone. Every
    /// operation keeps the whole resource it wrote, so a long history of a
    /// large scene takes hundreds of megabytes.
    ForgetHistory {
        #[command(flatten)]
        target: Target,
        /// How many of the last operations can still be undone
        #[arg(long, default_value_t = 50, value_name = "N")]
        keep: usize,
    },
}

pub fn run(command: WorkspaceCommand) -> Result<()> {
    match command {
        WorkspaceCommand::Init(target) => {
            let game = GameInstance::open(&target.game_dir)?;
            let dir = target
                .dir
                .unwrap_or_else(|| Workspace::default_dir(game.root()));
            let ws = Workspace::create(&dir, &game)?;
            out!("created workspace {}", ws.dir().display());
            Ok(())
        }
        WorkspaceCommand::Status(target) => {
            let (game, ws) = open(&target)?;
            status(&game, &ws)
        }
        WorkspaceCommand::Diff {
            target,
            filter,
            bytes,
        } => {
            let (_, ws) = open(&target)?;
            diff(&ws, filter.as_deref(), bytes)
        }
        WorkspaceCommand::Apply {
            target,
            force,
            streams,
        } => {
            let (game, mut ws) = open_for_write(&target)?;
            let options = ApplyOptions {
                force,
                streams: (!streams.is_empty()).then_some(streams),
            };
            let report = ws.apply(&game, options)?;
            print_report(&report);
            Ok(())
        }
        WorkspaceCommand::Revert {
            target,
            keys,
            all,
            game: from_game,
            force,
        } => {
            let (game, mut ws) = open_for_write(&target)?;
            if from_game {
                let report = ws.unapply(&game, force)?;
                print_report(&report);
                out!("{} change(s) stay in the workspace", ws.len());
                return Ok(());
            }
            if all {
                if !ws.revert_all()? {
                    out!("nothing to revert");
                }
                return Ok(());
            }
            let done = ws.revert_matching(&keys)?;
            for key in &done.resources {
                out!("revert {key}");
            }
            for key in &done.files {
                out!("revert {key}");
            }
            if done.operation.is_none() {
                out!("nothing to revert");
            }
            Ok(())
        }
        WorkspaceCommand::Remove {
            target,
            keys,
            no_references,
        } => {
            // An editing command like the others: a removal may be the first
            // edit of a workspace.
            let game = GameInstance::open(&target.game_dir)?;
            let dir = target
                .dir
                .clone()
                .unwrap_or_else(|| Workspace::default_dir(game.root()));
            lock(&dir)?;
            let mut ws = Workspace::for_game(&game, Some(&dir))?;
            let label = match keys.as_slice() {
                [key] => format!("Remove {key}"),
                _ => format!("Remove {} resources", keys.len()),
            };
            if ws.remove_resources(&game, &label, &keys)?.is_none() {
                out!("nothing to remove: the workspace removes them already");
                return Ok(());
            }
            // With the other halves of meshes and textures.
            if let Some(done) = ws.operations()[..ws.head()].last() {
                for edit in &done.edits {
                    out!("remove {}", edit.key);
                }
            }
            if !no_references {
                let cache = default_cache_file(game.root());
                let (index, _) = GameIndex::open(&game, cache.as_deref(), &|_, _| {});
                for user in remove::users(&index, &ws.removed()) {
                    out!("warning: {}", user.describe());
                }
            }
            Ok(())
        }
        WorkspaceCommand::Rebase {
            target,
            rebase: args,
        } => {
            let (game, mut ws) = open_for_write(&target)?;
            // The workspace of a project is compared with the game without
            // the project's own mod.
            let project = doctor_toolkit::project::project_of_workspace(ws.dir())
                .and_then(|root| Project::open(root).ok());
            rebase(&game, &mut ws, project.as_ref(), &args)
        }
        WorkspaceCommand::Undo(target) => {
            let (_, mut ws) = open_for_write(&target)?;
            match ws.undo()? {
                Some(label) => out!("undone: {label}"),
                None => out!("nothing to undo"),
            }
            Ok(())
        }
        WorkspaceCommand::Redo(target) => {
            let (_, mut ws) = open_for_write(&target)?;
            match ws.redo()? {
                Some(label) => out!("redone: {label}"),
                None => out!("nothing to redo"),
            }
            Ok(())
        }
        WorkspaceCommand::ForgetHistory { target, keep } => {
            let (_, mut ws) = open_for_write(&target)?;
            let forgotten = ws.forget_history(keep)?;
            out!(
                "{} operation(s) forgotten, {} can be undone; {} file(s) of data deleted, {} MB \
                 freed",
                forgotten.operations,
                ws.head(),
                forgotten.payloads,
                forgotten.bytes / 1_000_000
            );
            Ok(())
        }
        WorkspaceCommand::Log(target) => {
            let (_, ws) = open(&target)?;
            if ws.operations().is_empty() {
                out!("no operations");
            }
            for (i, op) in ws.operations().iter().enumerate() {
                out!(
                    "{} {:>4}  {}  {}  ({} resource(s){})",
                    if i < ws.head() { '*' } else { ' ' },
                    op.seq,
                    format_time(op.time),
                    op.label,
                    op.edits.len(),
                    if op.file_edits.is_empty() {
                        String::new()
                    } else {
                        format!(", {} file(s)", op.file_edits.len())
                    }
                );
            }
            Ok(())
        }
    }
}

/// `workspace rebase` and `project rebase`: lists the changes of `ws` made
/// on other data than `game` gives now and rebases them as `args` say —
/// those of `project` when the workspace is seen through one.
pub fn rebase(
    game: &GameInstance,
    ws: &mut Workspace,
    project: Option<&Project>,
    args: &RebaseArgs,
) -> Result<()> {
    let stale = match project {
        Some(project) => project.stale(game, ws)?,
        None => ws.stale(game)?,
    };
    if stale.is_empty() {
        out!("every change is made on what the game gives now: nothing to rebase");
        return Ok(());
    }
    out!(
        "{} change(s) were made on other data than the game gives now:",
        stale.len()
    );
    for change in &stale {
        out!(
            "  {}  {}",
            change.key,
            match change.kind {
                Some(kind) => format!("{kind}: rebased by its operations"),
                None => "not merged: keep yours (--keep) or take the game's (--take-base)".into(),
            }
        );
    }
    if args.check {
        bail!(
            "{} change(s) are stale: a mod of them would take back what the mods below \
             changed since; `rebase` without --check moves them",
            stale.len()
        );
    }
    let only = match args.only.is_empty() {
        true => None,
        false => Some(ws.matching_keys(&args.only)?),
    };
    let keep = ws.matching_keys(&args.keep)?;
    let take_base = ws.matching_keys(&args.take_base)?;
    let request = RebaseRequest {
        keys: only.as_deref(),
        keep: &keep,
        take_base: &take_base,
    };
    let report = match project {
        Some(project) => project.rebase(game, ws, &request)?,
        None => ws.rebase_with(game, &request)?,
    };
    for line in report.describe() {
        out!("{line}");
    }
    match report.seq {
        Some(_) => out!(
            "recorded as one operation of workspace {} (`workspace undo` takes it back)",
            ws.dir().display()
        ),
        None => out!("nothing was recorded"),
    }
    let undecided = report.undecided().count();
    if undecided > 0 {
        bail!(
            "{undecided} change(s) need your decision: --keep KEY keeps yours as it is, \
             --take-base KEY gives it up for the game's data"
        );
    }
    Ok(())
}

/// Locks of the workspaces this command writes, held until it ends.
static HELD: std::sync::Mutex<Vec<WorkspaceLock>> = std::sync::Mutex::new(Vec::new());

/// Takes the lock of the workspace in `dir` for the rest of the command:
/// the editor or the MCP server writing it now makes the command fail with
/// their name instead of a stale workspace later.
pub fn lock(dir: &Path) -> Result<()> {
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if held.iter().any(|l| l.dir() == dir) {
        return Ok(());
    }
    held.push(WorkspaceLock::acquire(dir, "the command line")?);
    Ok(())
}

/// Lets the locks go at the end of the command: statics are not dropped,
/// and a lock that made the folder of a workspace never written takes it
/// away again.
pub fn release_locks() {
    let held = std::mem::take(&mut *HELD.lock().unwrap_or_else(|e| e.into_inner()));
    drop(held);
}

/// [`open`] for a command that writes the workspace (or the game from it).
fn open_for_write(target: &Target) -> Result<(GameInstance, Workspace)> {
    let game = GameInstance::open(&target.game_dir)?;
    let dir = target
        .dir
        .clone()
        .unwrap_or_else(|| Workspace::default_dir(game.root()));
    if Workspace::exists(&dir) {
        lock(&dir)?;
    }
    open(target)
}

fn open(target: &Target) -> Result<(GameInstance, Workspace)> {
    let game = GameInstance::open(&target.game_dir)?;
    let dir = target
        .dir
        .clone()
        .unwrap_or_else(|| Workspace::default_dir(game.root()));
    if !Workspace::exists(&dir) {
        bail!(
            "no workspace in {}; create it with `workspace init` or by editing",
            dir.display()
        );
    }
    let ws = Workspace::open(&dir)?;
    Ok((game, ws))
}

/// `game` with the streams its workspace creates staged
/// ([`Workspace::stage`]): commands that read a level or address a resource
/// by stream and index see a new zone before `workspace apply`. The game as
/// it is when there is no workspace; a warning when staging fails.
pub fn staged(game: GameInstance, workspace_dir: Option<&Path>) -> GameInstance {
    let dir = workspace_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(|| Workspace::default_dir(game.root()));
    if !Workspace::exists(&dir) {
        return game;
    }
    match Workspace::open_read_only(&dir).and_then(|ws| ws.stage(&game)) {
        Ok(staged) => staged,
        Err(error) => {
            eprintln!("warning: the new streams of the workspace are not shown: {error}");
            game
        }
    }
}

/// Opens or creates the workspace for an editing command.
pub fn open_for_edit(game: &GameInstance, mode: &EditMode) -> Result<Workspace> {
    let dir = mode
        .workspace_dir
        .clone()
        .unwrap_or_else(|| Workspace::default_dir(game.root()));
    lock(&dir)?;
    Ok(Workspace::for_game(game, Some(&dir))?)
}

/// After an editing command: apply the touched streams in direct mode, or
/// tell how to apply them.
pub fn finish_edit(
    game: &GameInstance,
    ws: &mut Workspace,
    mode: &EditMode,
    streams: Vec<String>,
) -> Result<()> {
    for warning in doctor_toolkit::validate::variables::of_last_edit(game, ws)? {
        out!("warning: {warning}");
    }
    if mode.direct {
        let report = ws.apply(
            game,
            ApplyOptions {
                force: false,
                streams: Some(streams),
            },
        )?;
        print_report(&report);
    } else {
        out!(
            "recorded in workspace {}; run `doctor-toolkit workspace apply {}` to write it into the game",
            ws.dir().display(),
            quote(game.root())
        );
    }
    Ok(())
}

fn quote(path: &Path) -> String {
    let text = path.display().to_string();
    if text.contains(' ') {
        format!("\"{text}\"")
    } else {
        text
    }
}

fn status(game: &GameInstance, ws: &Workspace) -> Result<()> {
    let status = ws.status(game)?;
    out!("workspace {}", ws.dir().display());
    if !status.fingerprint_matches {
        out!(
            "warning: the workspace was made for another game build ({}, executable {} bytes)",
            ws.manifest().game.profile,
            ws.manifest().game.executable_size
        );
    }
    out!(
        "{} change(s): {} pending, {} applied, {} in conflict",
        status.changes.len(),
        status.count(ChangeState::Pending),
        status.count(ChangeState::Applied),
        status.count(ChangeState::Conflict)
    );
    for (key, state) in &status.changes {
        let change = ws.change(key).expect("status lists workspace changes");
        out!(
            "  {:<9} {key}  {} -> {} byte(s)  {}",
            match state {
                ChangeState::Pending => "pending",
                ChangeState::Applied => "applied",
                ChangeState::Conflict => "conflict",
            },
            change.original.size,
            change.new_size(),
            if change.is_added() {
                format!("(added) {}", change.label)
            } else if change.removed {
                format!("(removed) {}", change.label)
            } else {
                change.label.clone()
            }
        );
    }
    for stream in ws.new_streams() {
        out!(
            "  new stream {}  hash {:08x}, parent {}{}, in {}",
            stream.name,
            stream.hash,
            stream.parent,
            if stream.with_parent && stream.auto_load {
                " (loaded with every load of it)"
            } else if stream.with_parent {
                " (loaded with it)"
            } else {
                ""
            },
            stream.tocs.join(", ")
        );
    }
    for key in &status.pending_reverts {
        out!(
            "  {:<9} {key}  (the game still has the old change)",
            "revert"
        );
    }
    if !status.files.is_empty() {
        out!("{} file change(s) outside the streams:", status.files.len());
    }
    for (key, state) in &status.files {
        let change = ws.file_change(key).expect("status lists workspace files");
        out!(
            "  {:<9} {key}  {} -> {} byte(s)  {}",
            match state {
                ChangeState::Pending => "pending",
                ChangeState::Applied => "applied",
                ChangeState::Conflict => "conflict",
            },
            change.original.size,
            change.payload.size,
            change.label
        );
    }
    for path in &status.pending_file_reverts {
        out!(
            "  {:<9} {path}  (written earlier, no longer wanted)",
            "revert"
        );
    }
    if !status.streams.is_empty() {
        out!("streams:");
    }
    for stream in &status.streams {
        let state = match stream.state {
            StreamState::Original => "original (or not created yet)",
            StreamState::Applied => "written by the workspace",
            StreamState::ChangedExternally => "changed outside the workspace",
            StreamState::Missing => "missing from the game",
        };
        let todo = if stream.up_to_date {
            "up to date"
        } else {
            "needs apply"
        };
        out!("  {:<40} {state}, {todo}", stream.stream);
    }
    let conflicts = status.conflicts();
    if !conflicts.is_empty() {
        out!(
            "{} stream(s) were changed by another program; `apply --force` overwrites them",
            conflicts.len()
        );
    } else if !status.is_up_to_date() {
        out!(
            "run `doctor-toolkit workspace apply {}` to write the changes",
            quote(game.root())
        );
    } else {
        out!("the game is up to date");
    }
    Ok(())
}

fn diff(ws: &Workspace, filter: Option<&str>, bytes: bool) -> Result<()> {
    let entries: Vec<_> = ws
        .diff()
        .into_iter()
        .filter(|e| filter.is_none_or(|f| e.key.to_string().contains(f)))
        .collect();
    let files: Vec<_> = ws
        .file_changes()
        .filter(|c| filter.is_none_or(|f| c.key.to_string().contains(f)))
        .collect();
    if entries.is_empty() && files.is_empty() {
        out!("no changes");
    }
    for change in files {
        out!(
            "{}  {} -> {} byte(s)  {}",
            change.key,
            change.original.size,
            change.payload.size,
            change.label
        );
    }
    for entry in entries {
        out!(
            "{}  {} -> {} byte(s)  {}",
            entry.key,
            entry.original_size,
            entry.new_size,
            match entry.removed {
                true => format!("(removed) {}", entry.label),
                false => entry.label.clone(),
            }
        );
        if entry.removed {
            continue;
        }
        let Some(detail) = ws.detail(&entry.key)? else {
            continue;
        };
        out!(
            "  {} byte(s) differ in {}{} range(s)",
            detail.bytes.changed_bytes,
            detail.bytes.ranges.len(),
            if detail.bytes.truncated { "+" } else { "" }
        );
        if bytes {
            for range in &detail.bytes.ranges {
                out!("    {:#010x}..{:#010x}", range.start, range.end);
            }
        }
        match detail.semantic {
            Some(SemanticDiff::Strings(strings)) => {
                for change in &strings.changed {
                    out!(
                        "  [{}] {:08x}: {:?} -> {:?}",
                        change.language_name,
                        change.hash,
                        change.old,
                        change.new
                    );
                }
                for hash in &strings.added {
                    out!("  added {hash:08x}");
                }
                for hash in &strings.removed {
                    out!("  removed {hash:08x}");
                }
            }
            Some(SemanticDiff::Texture(texture)) => {
                out!(
                    "  texture {}: {} -> {}",
                    texture.name,
                    texture.old,
                    texture.new
                );
            }
            Some(SemanticDiff::Logic(logic)) => {
                for change in &logic.values {
                    out!("  {}: {} -> {}", change.place, change.old, change.new);
                }
                if logic.truncated {
                    out!("  (more values changed)");
                }
                for line in &logic.other {
                    out!("  {line}");
                }
            }
            Some(SemanticDiff::Apx(apx)) => {
                let size =
                    |s: Option<usize>| s.map_or_else(|| "none".to_owned(), |s| s.to_string());
                for block in &apx.blocks {
                    out!(
                        "  block {} #{}: {} -> {} byte(s)",
                        block.tag,
                        block.ordinal,
                        size(block.old_size),
                        size(block.new_size)
                    );
                }
                for texture in &apx.textures {
                    out!(
                        "  embedded texture {}: {} -> {}",
                        texture.name,
                        texture.old,
                        texture.new
                    );
                }
            }
            None => {}
        }
    }
    Ok(())
}

fn print_report(report: &ApplyReport) {
    if report.streams.is_empty() {
        out!("nothing to do: the game is up to date");
    }
    for (stream, action) in &report.streams {
        match action {
            StreamAction::Rebuilt(n) => out!("rebuilt  {stream} ({n} resource(s) replaced)"),
            StreamAction::Restored => out!("restored {stream}"),
        }
    }
    for path in &report.backed_up {
        out!("backed up {path}");
    }
    for path in &report.written {
        out!("wrote     {path}");
    }
    for warning in &report.warnings {
        out!("warning: {warning}");
    }
}

/// Resolves key arguments: an exact key, or text contained in keys of the workspace.
/// `YYYY-MM-DD HH:MM:SS` in UTC.
fn format_time(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn formats_utc_times() {
        assert_eq!(super::format_time(0), "1970-01-01 00:00:00");
        assert_eq!(super::format_time(1_794_441_600), "2026-11-12 00:00:00");
        assert_eq!(
            super::format_time(951_782_400 + 3661),
            "2000-02-29 01:01:01"
        );
    }
}
