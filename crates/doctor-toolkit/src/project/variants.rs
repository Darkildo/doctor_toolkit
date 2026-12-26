//! Groups of variants of a project's mod: parts of it the player chooses
//! from (`mods::variants`, format version 9 of mods).
//!
//! ```toml
//! [[variants]]
//! id = "colour"
//! name = "Colour of the car"
//! pick = "one"                 # or "any"
//! default = ["red"]
//!
//! [[variants.variant]]
//! id = "red"
//! name = "Red"
//! ```
//!
//! What a variant changes is a mod file in the project,
//! `variants/<group>/<variant>.zip`: the changes on top of the mod itself. A
//! variant without the file changes nothing.
//!
//! A variant is made in the project's own workspace.
//! [`Project::open_variant`] lays it on what the workspace holds and
//! remembers that state (`.doctor/variant.json`); it is then edited with the
//! same tools as everything else, played too;
//! [`Project::save_variant`] writes what differs from the remembered state
//! into the file and brings the workspace back. While a variant is open the
//! mod is not built: its own part and the variant's are in one workspace.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{Project, ProjectConfig, paths};
use crate::game::GameInstance;
use crate::mods::variants::{GroupSource, MAX_GROUPS, MAX_VARIANTS, Pick, VariantSource};
use crate::mods::{
    self, ModArchive, ModDelta, ModFile, ModGame, ModInfo, ModManifest, ModResource, ModText,
};
use crate::resource::delta;
use crate::workspace::sources::{NewSource, SourcedChange};
use crate::workspace::state::WorkspaceState;
use crate::workspace::{
    AddedResourceEdit, Blob, Change, FileKey, NewResourceEdit, ResourceEdit, ResourceKey,
    StorageChoice, Workspace, files,
};
use crate::{Error, Result};

/// Folder of the files of the variants.
pub const VARIANTS_DIR: &str = "variants";
/// The open variant, with the state of the workspace without it. Of this
/// computer, like the workspace.
pub const OPEN_FILE: &str = ".doctor/variant.json";

/// A group of variants, `[[variants]]` of `project.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupConfig {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub pick: Pick,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variant: Vec<VariantConfig>,
}

/// One variant of a group, `[[variants.variant]]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VariantConfig {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

/// One change of the groups ([`Project::change_variants`]). `None` leaves
/// what there is; something new is named by its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VariantsChange {
    /// Adds the group or changes it.
    Group {
        id: String,
        name: Option<String>,
        description: Option<String>,
        pick: Option<Pick>,
        default: Option<Vec<String>>,
    },
    /// Adds a variant to a group or changes it.
    Variant {
        group: String,
        id: String,
        name: Option<String>,
        description: Option<String>,
    },
    /// Takes a variant away, or with `None` the group.
    Remove {
        group: String,
        variant: Option<String>,
    },
}

/// A group of variants of a project ([`Project::variants_view`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GroupView {
    pub id: String,
    pub name: String,
    pub description: String,
    pub pick: Pick,
    pub variants: Vec<VariantView>,
}

/// A variant of a project and what its file has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VariantView {
    pub id: String,
    pub name: String,
    pub description: String,
    /// The file, from the root of the project; `None`: the variant changes
    /// nothing.
    pub file: Option<String>,
    pub resources: usize,
    pub streams: usize,
    pub files: usize,
    /// What the player gets without choosing.
    pub by_default: bool,
    /// It is open for editing.
    pub open: bool,
}

/// Checks the groups of a `project.toml`: ids become names of files.
pub(super) fn validate(groups: &[GroupConfig]) -> Result<()> {
    let bad = |why: String| Err(Error::InvalidArgument(format!("`variants`: {why}")));
    if groups.len() > MAX_GROUPS {
        return bad(format!("more than {MAX_GROUPS} groups"));
    }
    let mut seen = HashSet::new();
    for group in groups {
        mods::validate_id_form(&group.id)?;
        mods::check_text("variants.name", &group.name, mods::MAX_NAME, false)?;
        if !seen.insert(&group.id) {
            return bad(format!("the group `{}` is there twice", group.id));
        }
        if group.variant.len() > MAX_VARIANTS {
            return bad(format!(
                "the group `{}` has more than {MAX_VARIANTS} variants",
                group.id
            ));
        }
        let mut ids = HashSet::new();
        for variant in &group.variant {
            mods::validate_id_form(&variant.id)?;
            mods::check_text("variants.name", &variant.name, mods::MAX_NAME, false)?;
            if !ids.insert(&variant.id) {
                return bad(format!(
                    "the variant `{}` of `{}` is there twice",
                    variant.id, group.id
                ));
            }
        }
        if let Some(id) = group.default.iter().find(|id| !ids.contains(id)) {
            return bad(format!(
                "the default of `{}` names `{id}`, which is not one of its variants",
                group.id
            ));
        }
        if group.pick == Pick::One && group.default.len() > 1 {
            return bad(format!(
                "the group `{}` takes one variant; its default names {}",
                group.id,
                group.default.len()
            ));
        }
    }
    Ok(())
}

/// The variant being edited, `.doctor/variant.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenVariant {
    pub group: String,
    pub variant: String,
    /// What the workspace held before the variant was laid on it.
    pub base: WorkspaceState,
}

impl OpenVariant {
    pub fn describe(&self) -> String {
        format!("the variant `{}` of `{}`", self.variant, self.group)
    }

    fn read(root: &Path) -> Result<Option<Self>> {
        let path = root.join(OPEN_FILE);
        let data = match std::fs::read(&path) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(Error::io(&path, e)),
        };
        serde_json::from_slice(&data)
            .map(Some)
            .map_err(|e| Error::InvalidArgument(format!("{}: {e}", path.display())))
    }
}

/// Whether a variant of the project whose workspace is in `dir` is open: the
/// history of the workspace then holds the state to go back to.
pub(crate) fn is_open_in(dir: &Path) -> bool {
    super::project_of_workspace(dir).is_some_and(|root| root.join(OPEN_FILE).is_file())
}

/// Result of [`Project::save_variant`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SavedVariant {
    /// The file written; `None` when the variant changes nothing (a file it
    /// had is left alone then).
    pub file: Option<PathBuf>,
    /// Resources, new streams and files of the archives in it.
    pub resources: usize,
    pub streams: usize,
    pub files: usize,
    pub notes: Vec<String>,
}

/// For a mod `info` made of the workspace `ws` and not through its project:
/// refuses while a variant is open in it, and says when the project has
/// variants the mod would not have.
pub(crate) fn note_for(ws: &Workspace, info: &ModInfo) -> Result<Option<String>> {
    let Some(project) =
        super::project_of_workspace(ws.dir()).and_then(|root| Project::open(&root).ok())
    else {
        return Ok(None);
    };
    project.no_open_variant(ws)?;
    let left_out = info.variants.is_empty() && !project.config.variants.is_empty();
    Ok(left_out.then(|| {
        "the project of this workspace has variants to choose from, and this mod has none of \
         them: build the mod of the project to have them"
            .into()
    }))
}

impl Project {
    /// The file of a variant, from the root of the project.
    pub fn variant_path(group: &str, variant: &str) -> String {
        format!("{VARIANTS_DIR}/{group}/{variant}.zip")
    }

    /// The file of a variant when there is one.
    pub fn variant_file(&self, group: &str, variant: &str) -> Option<PathBuf> {
        let path = self.root.join(Self::variant_path(group, variant));
        path.is_file().then_some(path)
    }

    /// The groups of variants for the mod of the project.
    pub(super) fn variant_sources(&self) -> Vec<GroupSource> {
        self.config
            .variants
            .iter()
            .map(|group| GroupSource {
                id: group.id.clone(),
                name: group.name.clone(),
                description: group.description.clone(),
                pick: group.pick,
                default: group.default.clone(),
                variants: group
                    .variant
                    .iter()
                    .map(|v| VariantSource {
                        id: v.id.clone(),
                        name: v.name.clone(),
                        description: v.description.clone(),
                        file: self.variant_file(&group.id, &v.id),
                    })
                    .collect(),
            })
            .collect()
    }

    fn config_of(&self, group: &str, variant: &str) -> Result<(&GroupConfig, &VariantConfig)> {
        let missing = |what: &str, id: &str, have: Vec<&str>| {
            Error::InvalidArgument(format!(
                "the project has no {what} `{id}`; {}",
                match have.is_empty() {
                    true => "it has none".to_owned(),
                    false => format!("it has {}", have.join(", ")),
                }
            ))
        };
        let groups = &self.config.variants;
        let at = groups.iter().find(|g| g.id == group).ok_or_else(|| {
            let have = groups.iter().map(|g| g.id.as_str()).collect();
            missing("group of variants", group, have)
        })?;
        let found = at.variant.iter().find(|v| v.id == variant);
        let found = found.ok_or_else(|| {
            let have = at.variant.iter().map(|v| v.id.as_str()).collect();
            missing(&format!("variant in `{group}`"), variant, have)
        })?;
        Ok((at, found))
    }

    /// Writes the groups of variants into `project.toml`. The files of
    /// variants that are gone stay in the project, unused.
    pub fn set_variants(&mut self, groups: Vec<GroupConfig>) -> Result<()> {
        if let Some(open) = self.open_variant()? {
            let kept = groups
                .iter()
                .any(|g| g.id == open.group && g.variant.iter().any(|v| v.id == open.variant));
            if !kept {
                return Err(Error::InvalidArgument(format!(
                    "{} is open for editing; save or close it first",
                    open.describe()
                )));
            }
        }
        ProjectConfig::write_variants(&self.root, &groups)?;
        self.config = ProjectConfig::read(&self.root)?;
        Ok(())
    }

    /// Makes one change of the groups of variants in `project.toml`.
    pub fn change_variants(&mut self, change: VariantsChange) -> Result<()> {
        let mut groups = self.config.variants.clone();
        let no_group = |id: &str| {
            Error::InvalidArgument(format!("the project has no group of variants `{id}`"))
        };
        let at = |groups: &[GroupConfig], id: &str| {
            groups
                .iter()
                .position(|g| g.id == id)
                .ok_or_else(|| no_group(id))
        };
        match change {
            VariantsChange::Group {
                id,
                name,
                description,
                pick,
                default,
            } => {
                let index = at(&groups, &id).unwrap_or_else(|_| {
                    groups.push(GroupConfig {
                        name: id.clone(),
                        id,
                        ..GroupConfig::default()
                    });
                    groups.len() - 1
                });
                let group = &mut groups[index];
                group.name = name.unwrap_or_else(|| group.name.clone());
                group.description = description.unwrap_or_else(|| group.description.clone());
                group.pick = pick.unwrap_or(group.pick);
                group.default = default.unwrap_or_else(|| group.default.clone());
            }
            VariantsChange::Variant {
                group,
                id,
                name,
                description,
            } => {
                let index = at(&groups, &group)?;
                let variants = &mut groups[index].variant;
                let index = match variants.iter().position(|v| v.id == id) {
                    Some(index) => index,
                    None => {
                        variants.push(VariantConfig {
                            name: id.clone(),
                            id,
                            ..VariantConfig::default()
                        });
                        variants.len() - 1
                    }
                };
                let variant = &mut variants[index];
                variant.name = name.unwrap_or_else(|| variant.name.clone());
                variant.description = description.unwrap_or_else(|| variant.description.clone());
            }
            VariantsChange::Remove { group, variant } => {
                let index = at(&groups, &group)?;
                match variant {
                    None => {
                        groups.remove(index);
                    }
                    Some(id) => {
                        self.config_of(&group, &id)?;
                        groups[index].variant.retain(|v| v.id != id);
                        groups[index].default.retain(|v| *v != id);
                    }
                }
            }
        }
        self.set_variants(groups)
    }

    /// The groups of variants with what each variant has, for people and
    /// programs.
    pub fn variants_view(&self) -> Result<Vec<GroupView>> {
        let open = self.open_variant()?;
        let group = |g: &GroupConfig| -> Result<GroupView> {
            let variants = g.variant.iter().map(|v| {
                let file = self.variant_file(&g.id, &v.id);
                let manifest = (file.as_deref())
                    .map(|file| ModArchive::open(file).map(|a| a.manifest().clone()))
                    .transpose()?;
                let count = |f: fn(&ModManifest) -> usize| manifest.as_ref().map_or(0, f);
                Ok(VariantView {
                    id: v.id.clone(),
                    name: v.name.clone(),
                    description: v.description.clone(),
                    file: file.map(|_| Self::variant_path(&g.id, &v.id)),
                    resources: count(|m| m.resources.len()),
                    streams: count(|m| m.streams.len()),
                    files: count(|m| m.files.len()),
                    by_default: match (g.pick, g.default.is_empty()) {
                        (Pick::One, true) => g.variant.first().is_some_and(|f| f.id == v.id),
                        _ => g.default.contains(&v.id),
                    },
                    open: open
                        .as_ref()
                        .is_some_and(|o| o.group == g.id && o.variant == v.id),
                })
            });
            Ok(GroupView {
                id: g.id.clone(),
                name: g.name.clone(),
                description: g.description.clone(),
                pick: g.pick,
                variants: variants.collect::<Result<_>>()?,
            })
        };
        self.config.variants.iter().map(group).collect()
    }

    /// Takes a mod file as what a variant changes, instead of what the
    /// variant had.
    pub fn take_variant_file(&self, group: &str, variant: &str, file: &Path) -> Result<PathBuf> {
        self.config_of(group, variant)?;
        let mut archive = ModArchive::open(file)?;
        archive.verify()?;
        let manifest = archive.manifest();
        if manifest.native.is_some() || !manifest.variants.is_empty() {
            return Err(Error::InvalidArgument(format!(
                "{} carries executable code or variants of its own; a variant has resources, \
                 streams and files only",
                file.display()
            )));
        }
        let to = paths::inside(&self.root, &Self::variant_path(group, variant))?;
        let data = std::fs::read(file).map_err(|e| Error::io(file, e))?;
        write_file(&to, &data)?;
        Ok(to)
    }

    // --------------------------------------------------------------- editing

    /// The variant being edited, if any.
    pub fn open_variant(&self) -> Result<Option<OpenVariant>> {
        OpenVariant::read(&self.root)
    }

    /// [`Self::open_variant`], when `ws` is the workspace it is edited in.
    pub(super) fn open_variant_of(&self, ws: &Workspace) -> Option<OpenVariant> {
        let mine = self.workspace_dir()?;
        let same = mine == ws.dir()
            || matches!(
                (std::fs::canonicalize(&mine), std::fs::canonicalize(ws.dir())),
                (Ok(a), Ok(b)) if a == b
            );
        self.open_variant().ok().flatten().filter(|_| same)
    }

    /// Refuses while a variant is being edited in `ws`.
    pub fn no_open_variant(&self, ws: &Workspace) -> Result<()> {
        match self.open_variant_of(ws) {
            None => Ok(()),
            Some(open) => Err(Error::InvalidArgument(format!(
                "{} is open for editing: the workspace holds the mod with it; save or close the \
                 variant first",
                open.describe()
            ))),
        }
    }

    /// Lays a variant on what the workspace holds, as one undoable
    /// operation, and remembers the state without it. Everything recorded
    /// from then on belongs to the variant, until [`Self::save_variant`] or
    /// [`Self::close_variant`].
    pub fn edit_variant(
        &self,
        game: &GameInstance,
        ws: &mut Workspace,
        group: &str,
        variant: &str,
    ) -> Result<Vec<String>> {
        if !self.has_own_workspace() {
            return Err(Error::InvalidArgument(
                "the project builds into the workspace of the game, which may hold other work; \
                 a variant is edited in a project with its own workspace (or is taken from a mod \
                 file)"
                    .into(),
            ));
        }
        let (at, of) = self.config_of(group, variant)?;
        self.no_open_variant(ws)?;
        let label = format!("Variant \u{201c}{}: {}\u{201d}", at.name, of.name);
        let open = OpenVariant {
            group: group.to_owned(),
            variant: variant.to_owned(),
            base: ws.state(),
        };
        let archive = self
            .variant_file(group, variant)
            .map(|file| ModArchive::open(&file))
            .transpose()?;
        // Laid whole and marked as open, or neither.
        crate::work::no_return()?;
        // The file first: when the program is stopped between the two, the
        // workspace is still the mod alone and closing changes nothing.
        let path = paths::inside(&self.root, OPEN_FILE)?;
        let text = serde_json::to_vec(&open).map_err(|e| Error::InvalidArgument(e.to_string()))?;
        write_file(&path, &text)?;
        ignore_open_file(&self.root)?;
        let mut notes = Vec::new();
        if let Some(mut archive) = archive {
            let since = ws.head();
            let laid = lay(game, ws, &mut archive, &label, &mut notes)
                .and_then(|()| ws.squash(since, &label).map(|_| ()));
            if let Err(error) = laid {
                let back = ws.set_state(&open.base, &format!("{label}: not opened"));
                if back.is_ok() {
                    let _ = std::fs::remove_file(&path);
                }
                return Err(super::at(&open.describe(), error));
            }
        }
        Ok(notes)
    }

    /// Writes what the workspace holds more than the mod into the file of
    /// the open variant and brings the workspace back to the mod, as one
    /// undoable operation. A variant that changes nothing leaves the file it
    /// had as it was and says so.
    pub fn save_variant(&self, ws: &mut Workspace) -> Result<SavedVariant> {
        let Some(open) = self.open_variant()? else {
            return Err(Error::InvalidArgument(
                "no variant is open for editing".into(),
            ));
        };
        let (group, variant) = self.config_of(&open.group, &open.variant)?;
        let mut saved = SavedVariant::default();
        let (manifest, mut payloads) = self.difference(ws, &open, variant, &mut saved)?;
        // The file of the variant and the workspace go together.
        crate::work::no_return()?;
        if manifest.resources.is_empty() && manifest.streams.is_empty() && manifest.files.is_empty()
        {
            saved.notes.push(
                match self.variant_file(&open.group, &open.variant) {
                    None => "the variant changes nothing: the player gets the mod itself with it",
                    Some(_) => {
                        "nothing in the workspace differs from the mod: the file of the variant \
                         was left as it was"
                    }
                }
                .to_owned(),
            );
        } else {
            let path = Self::variant_path(&open.group, &open.variant);
            let path = paths::inside(&self.root, &path)?;
            let dir = path.parent().expect("in a folder");
            std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
            let store = ws.store();
            mods::package::write_package(&path, &manifest, None, |blob| {
                match payloads.remove(&blob.sha256) {
                    Some(data) => Ok(data),
                    None => store.get(blob),
                }
            })?;
            saved.file = Some(path);
        }
        saved.resources = manifest.resources.len();
        saved.streams = manifest.streams.len();
        saved.files = manifest.files.len();
        let label = format!(
            "Variant \u{201c}{}: {}\u{201d} saved",
            group.name, variant.name
        );
        self.leave(ws, &open, &label)?;
        Ok(saved)
    }

    /// Gives up what was edited in the open variant: the workspace is the
    /// mod again (one undoable operation), the file of the variant stays as
    /// it was.
    pub fn close_variant(&self, ws: &mut Workspace) -> Result<()> {
        let Some(open) = self.open_variant()? else {
            return Err(Error::InvalidArgument(
                "no variant is open for editing".into(),
            ));
        };
        self.leave(ws, &open, "Variant closed without saving")
    }

    fn leave(&self, ws: &mut Workspace, open: &OpenVariant, label: &str) -> Result<()> {
        ws.set_state(&open.base, label)?;
        let path = self.root.join(OPEN_FILE);
        std::fs::remove_file(&path).map_err(|e| Error::io(&path, e))
    }

    /// The mod of what `ws` holds more than `open.base`, with the delta
    /// documents by their hash.
    fn difference(
        &self,
        ws: &Workspace,
        open: &OpenVariant,
        variant: &VariantConfig,
        saved: &mut SavedVariant,
    ) -> Result<(ModManifest, std::collections::HashMap<String, Vec<u8>>)> {
        let mut deltas = std::collections::HashMap::new();
        let project = &self.config.project;
        let info = ModInfo {
            id: project.id.clone(),
            name: variant.name.clone(),
            version: project.version.clone(),
            relations: mods::Relations::none(),
            ..ModInfo::default()
        };
        let mut manifest = ModManifest::new(&info, ModGame::from_fingerprint(&ws.manifest().game));
        let label = |text: &str| text.chars().take(mods::MAX_NAME).collect::<String>();
        let deltas_wanted = self.config.build.deltas;
        for change in ws.changes() {
            let below = open.base.change(&change.key);
            let same = below.is_some_and(|b| {
                b.payload == change.payload
                    && b.removed == change.removed
                    && b.added == change.added
                    && b.storage == change.storage
            });
            if same {
                continue;
            }
            // What the mod without the variant gives the resource.
            let base = match below {
                Some(b) if !b.removed => &b.payload,
                _ => change.made_on(),
            };
            let mut resource = ModResource {
                key: change.key.clone(),
                payload: match change.removed {
                    true => Blob::of(&[]),
                    false => change.payload.clone(),
                },
                original: match change.is_added() {
                    true => change.original.clone(),
                    false => base.clone(),
                },
                storage: change.storage,
                label: label(&change.label),
                added: change.added.clone(),
                delta: None,
                removed: change.removed,
            };
            if let Some(kind) = delta::kind_of(change.key.type_id)
                && deltas_wanted
                && !change.is_added()
                && !change.removed
                && !below.is_some_and(|b| b.removed)
            {
                let store = ws.store();
                let made = mods::delta_for(
                    change.key.type_id,
                    &store.get(base)?,
                    &store.get(&change.payload)?,
                );
                match made {
                    Ok(document) => {
                        resource.payload = Blob::of(&document);
                        resource.delta = Some(ModDelta {
                            kind,
                            format: delta::Delta::parse(&document)?.format(),
                        });
                        deltas.insert(resource.payload.sha256.clone(), document);
                    }
                    Err(why) => saved.notes.push(format!(
                        "{} is in the variant whole: {}",
                        change.key,
                        why.describe()
                    )),
                }
            }
            manifest.resources.push(resource);
        }
        // What the mod does and the variant does not: the data the game has
        // without the mod, or nothing in the place of an added resource.
        for below in &open.base.resources {
            if ws.change(&below.key).is_some() {
                continue;
            }
            let added = below.is_added();
            manifest.resources.push(ModResource {
                key: below.key.clone(),
                payload: match added {
                    true => Blob::of(&[]),
                    false => below.made_on().clone(),
                },
                original: match below.removed {
                    true => below.original.clone(),
                    false => below.payload.clone(),
                },
                storage: StorageChoice::Keep,
                label: label(&below.label),
                added: None,
                delta: None,
                removed: added,
            });
        }
        manifest.resources.sort_by(|a, b| a.key.cmp(&b.key));
        for stream in ws.new_streams() {
            let mut stream = stream.clone();
            stream.label = label(&stream.label);
            let below = open.base.streams.iter().find(|s| s.name == stream.name);
            match below {
                None => manifest.streams.push(stream),
                Some(b) if super::same_stream(b, &stream) => {}
                Some(_) => {
                    return Err(Error::InvalidArgument(format!(
                        "the variant changes the description of the new stream {}, which the mod \
                         itself creates; that belongs to the mod: undo it here, close the \
                         variant and change it there",
                        stream.name
                    )));
                }
            }
        }
        if let Some(gone) = open
            .base
            .streams
            .iter()
            .find(|s| ws.new_stream(&s.name).is_none())
        {
            return Err(Error::InvalidArgument(format!(
                "the variant drops the new stream {} of the mod, which a variant cannot do; put \
                 the stream into the variants that need it instead",
                gone.name
            )));
        }
        for change in ws.file_changes() {
            let below = open.base.files.iter().find(|f| f.key == change.key);
            if below.is_some_and(|b| b.payload == change.payload) {
                continue;
            }
            if !matches!(change.key, FileKey::Archive(_)) {
                saved.notes.push(format!(
                    "{} is a loose file, which mods do not carry: it is not in the variant",
                    change.key
                ));
                continue;
            }
            manifest.files.push(ModFile {
                key: change.key.clone(),
                payload: change.payload.clone(),
                label: label(&change.label),
            });
        }
        for below in &open.base.files {
            if ws.file_change(&below.key).is_some() || !matches!(below.key, FileKey::Archive(_)) {
                continue;
            }
            if below.original.size == 0 {
                saved.notes.push(format!(
                    "{}: the mod adds this file, and a variant cannot take it out: it stays",
                    below.key
                ));
                continue;
            }
            manifest.files.push(ModFile {
                key: below.key.clone(),
                payload: below.original.clone(),
                label: label(&below.label),
            });
        }
        let ours: HashSet<ResourceKey> = manifest.resources.iter().map(|r| r.key.clone()).collect();
        manifest.messages =
            crate::logic_graph::check::check_workspace_keys(ws, |key| ours.contains(key)).custom;
        // The texts of the scripts, for the next time the variant is opened.
        for source in ws.sources().filter(|s| ours.contains(&s.key)) {
            let Some(change) = ws.change(&source.key).filter(|c| !c.removed) else {
                continue;
            };
            if change.payload.sha256 == source.compiled {
                manifest.script_texts.push(ModText {
                    key: source.key.clone(),
                    file: mods::text_file(&source.key, &ws.store().get(&change.payload)?),
                    text: source.text.clone(),
                });
            }
        }
        manifest.set_version(&mods::Relations::none());
        Ok((manifest, deltas))
    }
}

/// Records what the mod file `archive` does on top of what `ws` holds, in
/// several operations.
fn lay(
    game: &GameInstance,
    ws: &mut Workspace,
    archive: &mut ModArchive,
    label: &str,
    notes: &mut Vec<String>,
) -> Result<()> {
    let manifest = archive.manifest().clone();
    for stream in &manifest.streams {
        ws.put_stream(game, stream.clone())?;
    }
    let mut change = SourcedChange::default();
    let mut removed = Vec::new();
    for resource in &manifest.resources {
        let key = &resource.key;
        let now: Option<Change> = ws.change(key).cloned();
        if resource.removed {
            removed.push(key.clone());
            continue;
        }
        let mut data = archive.read_payload(&resource.payload)?;
        let place = |ws: &Workspace| -> Result<(usize, usize)> {
            crate::tunables::locate(game, key).map_err(|e| {
                Error::InvalidArgument(format!("{key}: {} ({})", super::plain(&e), ws.len()))
            })
        };
        if resource.is_delta() {
            let base = match now.as_ref().filter(|c| !c.removed) {
                Some(c) => ws.store().get(&c.payload)?,
                None => {
                    let (stream, index) = place(ws)?;
                    ws.current_data(game, stream, index)?
                }
            };
            let applied = delta::apply_resource(key.type_id, &data, &base)?;
            if !applied.skipped.is_empty() {
                notes.push(format!(
                    "{key}: {} operations of the variant no longer fit the mod and were left \
                     out: {}",
                    applied.skipped.len(),
                    mods::list_some(
                        &applied
                            .skipped
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                    )
                ));
            }
            data = applied.data;
        }
        if let Some(text) = manifest.script_texts.iter().find(|t| t.key == *key) {
            // Without it the script is still there, compiled.
            if let Some(text) = archive.read_text(text)? {
                change
                    .sources
                    .push(NewSource::new(key.clone(), &text, &data));
            }
        }
        match (&resource.added, now.filter(Change::is_added)) {
            (Some(added), _) => change.put.push(AddedResourceEdit {
                resource: NewResourceEdit {
                    stream: key.stream.clone(),
                    header: added.header(key, data.len() as u64),
                    data,
                    storage: resource.storage,
                    before: added.before.clone(),
                },
                order: added.order,
            }),
            (None, Some(_)) => change.added.push((key.clone(), Some(data))),
            (None, None) => {
                let (stream, index) = place(ws)?;
                let edit = ResourceEdit {
                    index,
                    data,
                    storage: resource.storage,
                };
                match change.edits.iter_mut().find(|(s, _)| *s == stream) {
                    Some((_, edits)) => edits.push(edit),
                    None => change.edits.push((stream, vec![edit])),
                }
            }
        }
    }
    ws.change_with_sources(game, label, &change)?;
    if !removed.is_empty() {
        ws.remove_resources(game, label, &removed)?;
    }
    let mut replaced = Vec::new();
    let mut new = Vec::new();
    for file in &manifest.files {
        let data = archive.read_payload(&file.payload)?;
        let known = ws
            .file_change(&file.key)
            .is_some_and(|c| c.original.size > 0)
            || files::original_data(game.root(), &file.key).is_ok();
        match known {
            true => replaced.push(Ok((file.key.clone(), data))),
            false => new.push((file.key.clone(), data)),
        }
    }
    if !replaced.is_empty() {
        ws.set_files(game, replaced, label)?;
    }
    if !new.is_empty() {
        ws.change_resources_and_new_files(game, label, &[], new)?;
    }
    Ok(())
}

fn write_file(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
    }
    crate::atomic::write(path, data)
}

/// Keeps `.doctor/variant.json` out of version control where the project's
/// `.gitignore` keeps the other files of this computer out.
fn ignore_open_file(root: &Path) -> Result<()> {
    let ignore = root.join(".gitignore");
    let Ok(text) = std::fs::read_to_string(&ignore) else {
        return Ok(());
    };
    let line = format!("/{OPEN_FILE}");
    let has = |wanted: &str| text.lines().any(|l| l.trim() == wanted);
    if has(&line) || !has("/.doctor/local.toml") {
        return Ok(());
    }
    let text = text.replacen(
        "/.doctor/local.toml\n",
        &format!("/.doctor/local.toml\n{line}\n"),
        1,
    );
    crate::atomic::write(&ignore, text.as_bytes())
}

#[cfg(test)]
mod tests;
