//! "Can this mod be released?": one report over a project, a workspace or a
//! finished mod file.
//!
//! The checks of the parts are where they were — [`crate::validate`] for
//! resources, references, dialogues, texts and messages,
//! [`crate::mods`] for the file, its dependencies and the game it fits,
//! [`crate::project`] for sources. This module runs them on **what players
//! get**: a project or a workspace is built into a mod file first, the file
//! is installed into a temporary copy of the game ([`trial`]: links to the
//! game's files, the game folder is not written), read back, removed, and
//! the copy is compared with what it was. It adds what no other check says
//! ([`content`]) and turns everything into one list of [`Issue`]s: where it
//! is, what it does to the player, what to do about it.
//!
//! **What is an error.** The rule is the original game: a thing the game's
//! own files have is never an error of a mod. `tests/corpus/release.rs`
//! counts them — lines without a speech event (44 of 931), option names in
//! no string table, empty strings, references to objects that are not there
//! (53 of 149 324, in eight kinds of attributes) are in the game, so they
//! are warnings; variables no dictionary declares, dialogues without a way
//! to an end and references to missing resources are not in the game, so
//! they are errors.

pub mod content;
mod trial;

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::Result;
use crate::game::GameInstance;
use crate::mods::{ModArchive, ModInfo, ModManager, ModManifest, Preview};
use crate::project::{EntryState, Project};
use crate::workspace::{ResourceKey, Workspace};

/// How much an [`Issue`] matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// The mod must not be released like this.
    Error,
    /// Something the player may notice, or that could not be checked.
    Warning,
    /// Makes the mod better; nothing breaks without it.
    Advice,
}

/// Where an [`Issue`] is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Place {
    /// The mod as a whole.
    Mod,
    /// A field of the description of the mod.
    Field {
        field: String,
    },
    /// A resource; `element` is the object, node or string in it.
    Resource {
        key: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        element: Option<String>,
    },
    Stream {
        stream: String,
    },
    /// An entry of the archives, or a loose file.
    File {
        file: String,
    },
    /// An entry of the project's sources.
    Source {
        entry: String,
    },
    /// Another mod.
    Dependency {
        id: String,
    },
    /// A message of the logic.
    Message {
        message: String,
    },
}

impl std::fmt::Display for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Mod => f.write_str("the mod"),
            Self::Field { field } => write!(f, "description: {field}"),
            Self::Resource {
                key,
                element: Some(e),
            } => write!(f, "{key}, {e}"),
            Self::Resource { key, .. } => f.write_str(key),
            Self::Stream { stream } => write!(f, "stream {stream}"),
            Self::File { file } => write!(f, "file {file}"),
            Self::Source { entry } => write!(f, "source {entry}"),
            Self::Dependency { id } => write!(f, "mod {id}"),
            Self::Message { message } => write!(f, "message {message}"),
        }
    }
}

macro_rules! codes {
    ($($(#[$doc:meta])* $name:ident = $text:literal: $harm:literal, $fix:literal;)*) => {
        /// What kind of problem an [`Issue`] is. The names are stable: they
        /// are in the JSON of the report and in the texts of the editor
        /// (`release.harm.<name>`, `release.fix.<name>`).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum Code { $($(#[$doc])* $name,)* }

        impl Code {
            pub const ALL: &'static [Self] = &[$(Self::$name,)*];

            pub fn name(self) -> &'static str {
                match self { $(Self::$name => $text,)* }
            }

            /// What it does to the player.
            pub fn harm(self) -> &'static str {
                match self { $(Self::$name => $harm,)* }
            }

            /// What to do about it.
            pub fn fix(self) -> &'static str {
                match self { $(Self::$name => $fix,)* }
            }
        }
    };
}

codes! {
    // The sources and the file.
    UnbuiltSource = "unbuilt_source":
        "The mod file would hold the state before the last edits.",
        "Build the project, then check again.";
    MissingSource = "missing_source":
        "The resource cannot be built, and the mod goes out without it.",
        "Put the file back, or take the entry out of the project.";
    SourceConflict = "source_conflict":
        "Neither a build nor a pull takes the entry: the mod has one of two different versions.",
        "Choose the file or the workspace for this entry, then build.";
    WorkspaceConflict = "workspace_conflict":
        "The change was made on data the game does not have any more.",
        "Rebase the workspace, or make the change again.";
    ProjectNote = "project_note":
        "The project was made for something this game or these mods do not have.",
        "Read the note and bring the project up to date.";
    NotBuilt = "not_built":
        "There is no mod file to give to players.",
        "Remove the reason above, then check again.";
    BadFile = "bad_file":
        "Mod managers refuse the file, or install something else than you made.",
        "Build the mod file again; do not repack it with another program.";
    BuildNote = "build_note":
        "A resource that is kept whole replaces what other mods do to the same resource.",
        "Nothing has to be done; smaller edits let the mod work together with others.";
    // The description.
    NoName = "no_name":
        "Players cannot tell the mod from others in their list.",
        "Give the mod a name of its own.";
    NoAuthor = "no_author":
        "Players do not know whom to ask, and other authors whom to thank.",
        "Fill in the author.";
    NoDescription = "no_description":
        "Players do not know what the mod changes before they install it.",
        "Say in a sentence or two what the mod does.";
    NoPreview = "no_preview":
        "The mod has no picture in the mod manager.",
        "Add a preview.png or preview.jpg.";
    BadVersion = "bad_version":
        "Other mods cannot ask for a version of this one, and an update is not told from an older file.",
        "Use a version like 1.0.0 and raise it with every release.";
    ManifestNote = "manifest_note":
        "The mod manager will show a remark about the description.",
        "Correct the field.";
    IdTaken = "id_taken":
        "Mod managers tell mods apart by the id: installing this one removes the other.",
        "Choose another id, unless this is a new version of that mod.";
    NativeCode = "native_code":
        "The mod carries executable code: every player is asked before it runs, and the check does not run it.",
        "Say in the description what the code does, and try it in the game.";
    // The content.
    NothingInside = "nothing_inside":
        "The mod changes nothing.",
        "Make a change, or build the project into the workspace.";
    BadData = "bad_data":
        "The game reads the resource differently than it was meant, or crashes when it loads.",
        "Correct the resource, or put the original back.";
    BrokenReference = "broken_reference":
        "What the reference names is not loaded: the object is not shown, or the game crashes.",
        "Add the resource to the stream, or name one that is loaded with it.";
    MissingTexture = "missing_texture":
        "The game has no such texture: the surface is drawn without it.",
        "Import the texture, or name one of the game.";
    MissingObject = "missing_object":
        "The object does nothing with it: what it should start, follow or place does not happen.",
        "Name an object that exists, or add the one that is missing.";
    WrongOrder = "wrong_order":
        "The mesh is loaded without its material.",
        "Place the material before the mesh.";
    CopiesDiffer = "copies_differ":
        "The game takes the copy it loads first, so the change is seen in some places and not in others.",
        "Change the other copies the same way.";
    DialogueNoExit = "dialogue_no_exit":
        "The conversation never ends, and the player cannot leave it.",
        "Lead a branch to an end node.";
    DialogueSilent = "dialogue_silent":
        "The line is shown for no time and nothing is said.",
        "Give the line a speech event that a chatter set has.";
    DialogueNoText = "dialogue_no_text":
        "The player sees an answer without words.",
        "Write the text of the answer, or remove the answer.";
    EmptyText = "empty_text":
        "The game shows nothing where the text should be.",
        "Write the text in every language column.";
    MissingLetters = "missing_letters":
        "The letters are not shown in the game.",
        "Use letters the game has, or add a font that has them.";
    UndeclaredVariable = "undeclared_variable":
        "The game does not find the variable and switches the object off.",
        "Declare the variable in a dictionary that is loaded with the stream, or correct the name.";
    Message = "message":
        "What waits for the message never starts, or something else starts instead.",
        "Send the message where it is heard, or correct its name.";
    VenueEvents = "venue_events":
        "These fields belong to registered businesses. Their signals can have no other end in the object graph.",
        "Check the owner, guards and takeover in the game. Use the message graph to check any scripted responses.";
    ContentNote = "content_note":
        "The mod may not look or work as you see it in the editor.",
        "Look at the place and decide.";
    // Other mods.
    MissingDependency = "missing_dependency":
        "The mod works only for players who happen to have the other mod.",
        "Name the other mod in the dependencies, or put its resources into yours.";
    DependencyNotHere = "dependency_not_here":
        "The mod was not checked together with a mod it needs.",
        "Install the needed mod in the mod manager and check again.";
    DependencyVersion = "dependency_version":
        "The mod is accepted with old versions of the other mod it was not made with.",
        "Ask for the version you made the mod with, for example >=1.2.0.";
    DoesNotFit = "does_not_fit":
        "The mod manager refuses the mod in this game.",
        "Make the change on the original game (or on the mods the mod names) again.";
    FitNote = "fit_note":
        "The mod manager will show this remark to the player.",
        "Read it; nothing has to be done when it is meant.";
    // Sizes.
    LongPath = "long_path":
        "The game keeps the path of a file in 256 bytes and crashes when it is longer: players with a long game folder cannot use the mod.",
        "Give the new stream a shorter name.";
    LargeTexture = "large_texture":
        "The largest texture of the game is 1024 pixels wide. Larger ones take video memory; whether the game always draws them is not known.",
        "Make the texture smaller, or try it in the game.";
    LargeResource = "large_resource":
        "The game has nothing of this kind that is as large. Whether it has room for it is not known.",
        "Make it smaller, or try it in the game.";
    LargeStream = "large_stream":
        "The uncompressed resources exceed the largest original stream by the byte count shown after +. The game may run out of memory.",
        "Test loading the stream in the game or move some resources into another stream.";
    // The trial.
    NotTried = "not_tried":
        "Whether the mod installs and leaves the game as it was is not checked.",
        "Remove the reason, then check again.";
    NotInstalled = "not_installed":
        "Players cannot install the mod.",
        "Read the reason: it is what the mod manager would tell the player.";
    NotReadBack = "not_read_back":
        "The game would get other data than you made.",
        "Build the mod again; if it stays, report it as a bug of the toolkit.";
    NotRestored = "not_restored":
        "The player's game stays changed after the mod is removed.",
        "Report it as a bug of the toolkit with the mod file.";
}

impl Serialize for Code {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self.name())
    }
}

/// One line of the report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    pub level: Level,
    pub code: Code,
    pub place: Place,
    /// What was found.
    pub what: String,
    /// What it does to the player ([`Code::harm`]).
    pub harm: &'static str,
    /// What to do about it ([`Code::fix`]).
    pub fix: &'static str,
}

impl Issue {
    pub fn new(level: Level, code: Code, place: Place, what: impl Into<String>) -> Self {
        Self {
            level,
            code,
            place,
            what: what.into(),
            harm: code.harm(),
            fix: code.fix(),
        }
    }

    fn error(code: Code, place: Place, what: impl Into<String>) -> Self {
        Self::new(Level::Error, code, place, what)
    }

    fn warning(code: Code, place: Place, what: impl Into<String>) -> Self {
        Self::new(Level::Warning, code, place, what)
    }

    fn advice(code: Code, place: Place, what: impl Into<String>) -> Self {
        Self::new(Level::Advice, code, place, what)
    }

    /// The resource the issue is about, to go to it.
    pub fn key(&self) -> Option<&str> {
        match &self.place {
            Place::Resource { key, .. } => Some(key),
            _ => None,
        }
    }
}

/// What is checked.
#[derive(Clone, Copy)]
pub enum Source<'a> {
    /// A finished mod file.
    Package(&'a Path),
    /// The changes of a workspace (all, or those in `keys`) as the mod
    /// `info` describes.
    Workspace {
        ws: &'a Workspace,
        info: &'a ModInfo,
        keys: Option<&'a [ResourceKey]>,
    },
    /// A project, built into the workspace `ws`.
    Project {
        project: &'a Project,
        ws: &'a Workspace,
    },
}

/// How to check.
#[derive(Debug, Clone)]
pub struct Params {
    /// The preview picture a mod file made of a workspace or a project gets.
    pub preview: Option<Preview>,
    /// Install the mod into a temporary copy of the game ([`trial`]).
    pub trial: bool,
    /// Where the temporary copy is made; the cache folder of the toolkit
    /// when absent. On Windows without Developer Mode it is on the disk of
    /// the game ([`crate::play::links`]).
    pub dir: Option<PathBuf>,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            preview: None,
            trial: true,
            dir: None,
        }
    }
}

/// The mod that was checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Checked {
    pub id: String,
    pub name: String,
    pub version: String,
    /// Replaced and added resources, created streams, files of the archives.
    pub resources: usize,
    pub streams: usize,
    pub files: usize,
    /// Size of the mod file.
    pub file_size: u64,
}

impl Checked {
    fn of(manifest: &ModManifest, file_size: u64) -> Self {
        Self {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            version: manifest.version.clone(),
            resources: manifest.resources.len(),
            streams: manifest.streams.len(),
            files: manifest.files.len(),
            file_size,
        }
    }
}

/// What the trial installation did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Trial {
    /// Mods of the game's mod manager installed first: what the mod needs.
    pub with: Vec<String>,
    /// Files of the copy the mod wrote.
    pub files_written: usize,
    /// Resources read back from the copy that have the data of the mod.
    pub resources_read: usize,
    /// Files compared with what they were after the mod was removed.
    pub files_compared: usize,
    /// Every file of the copy was what it had been, byte for byte.
    pub restored: bool,
    /// The variants the mod was tried with after the default ones, as
    /// `Colour: Blue`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<String>,
}

/// The report.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    /// No errors: the mod can be released.
    pub ok: bool,
    #[serde(rename = "mod", skip_serializing_if = "Option::is_none")]
    pub checked: Option<Checked>,
    pub errors: usize,
    pub warnings: usize,
    pub advice: usize,
    /// Errors first, then by place.
    pub issues: Vec<Issue>,
    /// `None` when the mod was not tried.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trial: Option<Trial>,
}

impl Report {
    fn new(mut issues: Vec<Issue>, checked: Option<Checked>, trial: Option<Trial>) -> Self {
        issues.sort_by(|a, b| {
            (a.level, &a.place, a.code, &a.what).cmp(&(b.level, &b.place, b.code, &b.what))
        });
        issues.dedup();
        let count = |level| issues.iter().filter(|i| i.level == level).count();
        Self {
            ok: count(Level::Error) == 0,
            checked,
            errors: count(Level::Error),
            warnings: count(Level::Warning),
            advice: count(Level::Advice),
            issues,
            trial,
        }
    }
}

/// Checks `source` against `game` (see the module). The game folder, the
/// workspace and the project are only read. `progress` is told what is being
/// done, in a few words.
///
/// Everything is made in a folder of its own that is removed, so the check
/// can be cancelled anywhere ([`crate::work`]).
pub fn check(
    game: &GameInstance,
    source: Source<'_>,
    params: &Params,
    progress: &mut dyn FnMut(&str),
) -> Result<Report> {
    use crate::work;
    work::stage(work::Stage::Checking, 0);
    let report = work::on_copy(|| {
        check_source(game, source, params, &mut |what| {
            work::item(what);
            progress(what);
        })
    });
    // A step that was cancelled is an issue of the mod to the ones after it.
    work::check()?;
    report
}

fn check_source(
    game: &GameInstance,
    source: Source<'_>,
    params: &Params,
    progress: &mut dyn FnMut(&str),
) -> Result<Report> {
    let mut issues = Vec::new();
    let work = trial::Work::new(game.root(), params.dir.as_deref())?;
    // The file players get.
    progress("building the mod file");
    let built;
    let package = match source {
        Source::Package(path) => Some(path),
        Source::Workspace { ws, info, keys } => {
            workspace_state(game, ws, &info.id, &mut issues)?;
            undeclared_dependencies(game, ws, info, keys, &mut issues);
            built = work.dir().join("mod.zip");
            let made =
                crate::mods::build_from_workspace(ws, info, keys, params.preview.as_ref(), &built);
            package_made(made, &mut issues).then_some(built.as_path())
        }
        Source::Project { project, ws } => {
            workspace_state(game, ws, &project.config.project.id, &mut issues)?;
            project_state(game, project, ws, &mut issues)?;
            built = work.dir().join("mod.zip");
            let made = project.build_mod_on(game, ws, &built, params.preview.as_ref());
            package_made(made, &mut issues).then_some(built.as_path())
        }
    };
    let Some(package) = package else {
        return Ok(Report::new(issues, None, None));
    };
    let mut archive = match ModArchive::open(package).and_then(|mut a| a.verify().map(|()| a)) {
        Ok(archive) => archive,
        Err(error) => {
            issues.push(Issue::error(Code::BadFile, Place::Mod, error.to_string()));
            return Ok(Report::new(issues, None, None));
        }
    };
    if let Err(error) = archive.read_preview() {
        issues.push(Issue::error(
            Code::BadFile,
            Place::Field {
                field: "preview".into(),
            },
            error.to_string(),
        ));
    }
    let manifest = match archive.manifest().for_data(game.root()) {
        Ok(m) => m,
        Err(e) => {
            issues.push(Issue::error(Code::DoesNotFit, Place::Mod, e.to_string()));
            return Ok(Report::new(issues, None, None));
        }
    };
    let size = std::fs::metadata(package).map_or(0, |m| m.len());
    description(&manifest, &archive, &mut issues);
    installed_with_id(game, &manifest, source, &mut issues);

    // Installed into a copy of the game, read back and removed; the content
    // is checked on that copy, with the mods the mod needs.
    let own = match source {
        Source::Package(_) => None,
        Source::Workspace { ws, .. } | Source::Project { ws, .. } => Some(ws),
    };
    let tried = if params.trial {
        trial::run(
            game,
            &work,
            package,
            &manifest,
            progress,
            &mut issues,
            &mut |copy, ws, chosen, issues| content::check(copy, ws, Some(game), chosen, issues),
        )?
    } else {
        issues.push(Issue::warning(
            Code::NotTried,
            Place::Mod,
            "the trial installation was switched off",
        ));
        None
    };
    if tried.is_none()
        && let Some(ws) = own
    {
        progress("checking the content");
        content::check(game, ws, None, &manifest, &mut issues)?;
    }
    let trial = tried.flatten();
    Ok(Report::new(
        issues,
        Some(Checked::of(&manifest, size)),
        trial,
    ))
}

/// The build of the mod file: its notes, or why there is none.
fn package_made(made: Result<crate::mods::BuildReport>, issues: &mut Vec<Issue>) -> bool {
    match made {
        Ok(report) => {
            for key in &report.stale {
                issues.push(Issue::warning(
                    Code::WorkspaceConflict,
                    resource(key),
                    STALE,
                ));
            }
            let notes = report.notes.into_iter();
            // The first note is about the stale changes, said above.
            for note in notes.skip(usize::from(!report.stale.is_empty())) {
                issues.push(Issue::advice(Code::BuildNote, Place::Mod, note));
            }
            true
        }
        Err(error) => {
            issues.push(Issue::error(Code::NotBuilt, Place::Mod, error.to_string()));
            false
        }
    }
}

fn resource(key: &ResourceKey) -> Place {
    Place::Resource {
        key: key.to_string(),
        element: None,
    }
}

const STALE: &str = "the change was made on other data than the game gives now";

/// Changes of the workspace made on what the game does not have any more: a
/// mod below them was updated, or the mods of the game changed. `id`: the
/// mod this workspace is, whose installed state does not count.
fn workspace_state(
    game: &GameInstance,
    ws: &Workspace,
    id: &str,
    issues: &mut Vec<Issue>,
) -> Result<()> {
    if !ws.status(game)?.fingerprint_matches {
        issues.push(Issue::warning(
            Code::ProjectNote,
            Place::Mod,
            "the workspace was made for another build of the game",
        ));
    }
    let given = crate::mods::game_without_mod(game, ws, &[id])?;
    for stale in ws.stale_given(game, &given)? {
        issues.push(Issue::warning(
            Code::WorkspaceConflict,
            resource(&stale.key),
            STALE,
        ));
    }
    Ok(())
}

/// Sources that are not in the workspace the mod is made of.
fn project_state(
    game: &GameInstance,
    project: &Project,
    ws: &Workspace,
    issues: &mut Vec<Issue>,
) -> Result<()> {
    let status = project.status_read_only(ws)?;
    for e in &status.entries {
        let place = Place::Source {
            entry: e.id.clone(),
        };
        match &e.state {
            EntryState::Conflict => issues.push(Issue::error(
                Code::SourceConflict,
                place,
                "changed both in the file and in the workspace",
            )),
            EntryState::Missing(file) => issues.push(Issue::error(
                Code::MissingSource,
                place,
                format!("the file {file} is missing"),
            )),
            _ if e.needs_build() => issues.push(Issue::error(
                Code::UnbuiltSource,
                place,
                "changed since the last build",
            )),
            _ if e.workspace_edited => issues.push(Issue::warning(
                Code::ProjectNote,
                place,
                "edited in the workspace: the mod has the edit, the source file does not; a \
                 pull writes it there",
            )),
            _ => {}
        }
    }
    let streams = status.new_streams.iter().filter(|s| !s.built);
    let removed = status.removed_streams.iter();
    for (stream, what) in streams
        .map(|s| {
            (
                &s.stream,
                "the stream is not built as stream.toml describes it",
            )
        })
        .chain(removed.map(|(_, s)| (s, "the stream is gone from the sources, not from the mod")))
    {
        let place = Place::Stream {
            stream: stream.clone(),
        };
        issues.push(Issue::error(Code::UnbuiltSource, place, what));
    }
    for file in &status.unknown_files {
        let place = Place::Source {
            entry: file.clone(),
        };
        issues.push(Issue::warning(
            Code::UnbuiltSource,
            place,
            "no entry of the project has this file: it is not in the mod",
        ));
    }
    for note in status.warnings.iter().chain(&project.game_warnings(game)) {
        issues.push(Issue::warning(Code::ProjectNote, Place::Mod, note.clone()));
    }
    Ok(())
}

/// Mods in the game the changes stand on and `info` does not name.
fn undeclared_dependencies(
    game: &GameInstance,
    ws: &Workspace,
    info: &ModInfo,
    keys: Option<&[ResourceKey]>,
    issues: &mut Vec<Issue>,
) {
    let Ok(suggested) = crate::mods::suggested_dependencies(game, ws, keys, &info.id) else {
        return;
    };
    for id in suggested.depends.keys() {
        if !info.relations.depends.contains_key(id) {
            issues.push(Issue::error(
                Code::MissingDependency,
                Place::Dependency { id: id.clone() },
                format!(
                    "the changes were made on data of the mod {id}, which is in the game; the \
                     dependencies do not name it"
                ),
            ));
        }
    }
}

/// What the description of the mod lacks.
fn description(manifest: &ModManifest, archive: &ModArchive, issues: &mut Vec<Issue>) {
    let field = |name: &str| Place::Field { field: name.into() };
    let name = manifest.name.trim();
    if name.is_empty() || is_default_name(name) {
        issues.push(Issue::warning(
            Code::NoName,
            field("name"),
            format!("the mod is called `{name}`"),
        ));
    }
    if manifest.author.trim().is_empty() {
        issues.push(Issue::warning(
            Code::NoAuthor,
            field("author"),
            "the author is empty",
        ));
    }
    if manifest.description.trim().is_empty() {
        issues.push(Issue::warning(
            Code::NoDescription,
            field("description"),
            "the description is empty",
        ));
    }
    if manifest.preview.is_none() {
        issues.push(Issue::advice(
            Code::NoPreview,
            field("preview"),
            "there is no preview picture",
        ));
    }
    if manifest.semver().is_none() {
        issues.push(Issue::warning(
            Code::BadVersion,
            field("version"),
            format!("`{}` is not a version number", manifest.version),
        ));
    }
    let mut notes: Vec<String> = manifest.warnings();
    notes.extend(archive.warnings().iter().cloned());
    notes.sort();
    notes.dedup();
    for note in notes {
        issues.push(Issue::warning(Code::ManifestNote, field("mod.json"), note));
    }
    for (id, condition) in &manifest.depends {
        if matches!(condition.trim(), "" | "*") {
            issues.push(Issue::advice(
                Code::DependencyVersion,
                Place::Dependency { id: id.clone() },
                "any version of the mod will do",
            ));
        }
    }
    if let Some(native) = &manifest.native {
        issues.push(Issue::advice(
            Code::NativeCode,
            Place::Mod,
            format!("{} module(s) of executable code", native.modules.len()),
        ));
    }
    if manifest.resources.is_empty()
        && manifest.streams.is_empty()
        && manifest.files.is_empty()
        && manifest.native.is_none()
        && manifest
            .variants
            .iter()
            .flat_map(|g| &g.variants)
            .all(|v| v.is_empty())
    {
        issues.push(Issue::error(
            Code::NothingInside,
            Place::Mod,
            "no resources, streams, files or code",
        ));
    }
}

/// Names nobody chose: those the programs of the toolkit fill in.
fn is_default_name(name: &str) -> bool {
    let name = name.to_lowercase();
    [
        "my mod",
        "new mod",
        "mod",
        "untitled",
        "мой мод",
        "новый мод",
    ]
    .contains(&name.as_str())
}

/// Another mod of the same id in the game's mod manager. The state of this
/// project or workspace that its author installed is not another mod.
fn installed_with_id(
    game: &GameInstance,
    manifest: &ModManifest,
    source: Source<'_>,
    issues: &mut Vec<Issue>,
) {
    if !crate::mods::mods_dir(game.root()).is_dir() {
        return;
    }
    let Ok(manager) = ModManager::open(game) else {
        return;
    };
    let Some(other) = manager.get(&manifest.id) else {
        return;
    };
    let own = match source {
        Source::Package(_) => false,
        Source::Workspace { ws, .. } | Source::Project { ws, .. } => {
            other.workspace.as_deref() == Some(crate::mods::workspace_folder(ws).as_path())
        }
    };
    if !own
        && (other.manifest.name.trim() != manifest.name.trim()
            || other.manifest.author.trim() != manifest.author.trim())
    {
        issues.push(Issue::warning(
            Code::IdTaken,
            Place::Field { field: "id".into() },
            format!(
                "the id `{}` belongs to the installed mod \u{201c}{}\u{201d}",
                manifest.id, other.manifest.name
            ),
        ));
    }
}

#[cfg(test)]
mod tests;
