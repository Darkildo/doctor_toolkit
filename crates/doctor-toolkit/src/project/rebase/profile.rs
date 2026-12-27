//! Rebase edits on a snapshot plus a profile's ordered mods. The installation
//! supplies its mod registry and payloads only. Preview is read-only and the
//! workspace rechecks both sides before committing one undoable operation.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::*;
use crate::game::StreamFile;
use crate::mods::layers::Layers;
use crate::project::snapshot::pairs;
use crate::resource::delta::{self, Note};
use crate::workspace::{Blob, Change, Selection, remove::removal_half};
use crate::{Error, work};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Mine,
    Base,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    /// Keep all independent edits. Each overlapping operation needs an answer.
    Merge(BTreeMap<usize, Side>),
    Whole(Side),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Field {
    pub op: usize,
    pub target: String,
    pub reason: String,
    pub previous: Option<String>,
    pub next: Option<String>,
    pub mine: String,
}

fn describe(
    type_id: u32,
    old: &[u8],
    next: &[u8],
    mine: &delta::Delta,
    conflicts: Vec<Note>,
) -> Result<Vec<Field>> {
    if conflicts.is_empty() {
        return Ok(Vec::new());
    }
    // Some replacement resources cannot themselves be expressed as a delta.
    // In that case the apply diagnostic still explains the conflict.
    let mut current = BTreeMap::new();
    if let Ok(Some(changes)) = delta::operations(type_id, old, next) {
        for op in changes.take_apart() {
            let value = op.value_text();
            current
                .entry(op.target)
                .and_modify(|v| *v = None)
                .or_insert(Some(value));
        }
    }
    let edits = mine.take_apart();
    // An APX edit can touch several named elements at once. Its operation
    // remains atomic, so present all of those diagnostics under one choice.
    let mut fields = BTreeMap::<usize, Field>::new();
    for note in conflicts {
        let op = edits
            .get(note.op)
            .ok_or_else(|| invalid("unknown conflicting operation"))?;
        if let Some(field) = fields.get_mut(&note.op) {
            field.target.push_str(&format!(", {}", note.target));
            field.reason.push_str(&format!("\n{}", note.reason));
            continue;
        }
        fields.insert(
            note.op,
            Field {
                op: note.op,
                previous: op.old_text(),
                next: current.get(&op.target).cloned().flatten(),
                mine: op.value_text(),
                target: note.target,
                reason: note.reason,
            },
        );
    }
    Ok(fields.into_values().collect())
}

/// The other half of a texture (header and pixels) or a mesh (header and
/// volatile data). The game reads both as one, so they are decided together
/// even if only one of them has another base.
#[derive(Debug, PartialEq, Eq)]
pub struct Half {
    pub key: ResourceKey,
    pub previous: Blob,
    pub next: Blob,
    /// The original data when the project does not change this half.
    pub mine: Blob,
    edited: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Item {
    pub key: ResourceKey,
    pub previous: Blob,
    pub next: Blob,
    pub mine: Blob,
    pub contributors: Vec<String>,
    pub fields: Vec<Field>,
    /// Missing targets, incompatible layouts and opaque data require an
    /// explicit choice for the entire resource.
    pub whole_reason: Option<String>,
    /// Decided by the same choice as [`Self::key`].
    pub half: Option<Half>,
}

impl Item {
    /// Every resource the choice decides.
    pub fn keys(&self) -> impl Iterator<Item = &ResourceKey> {
        std::iter::once(&self.key).chain(self.half.as_ref().map(|half| &half.key))
    }

    pub fn initial(&self) -> Option<Resolution> {
        self.whole_reason
            .is_none()
            .then(|| Resolution::Merge(BTreeMap::new()))
    }

    pub fn accepts(&self, choice: Option<&Resolution>) -> bool {
        match choice {
            None => false,
            Some(Resolution::Whole(_)) => true,
            Some(Resolution::Merge(fields)) => {
                self.whole_reason.is_none()
                    && fields
                        .keys()
                        .copied()
                        .eq(self.fields.iter().map(|note| note.op))
            }
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct ProfileRebase {
    root: PathBuf,
    workspace: PathBuf,
    snapshot: PathBuf,
    id: String,
    fingerprint: String,
    installation: Option<PathBuf>,
    mods: Vec<String>,
    head: usize,
    items: Vec<Item>,
}

/// Finds the halves of the project's textures and meshes in its snapshot.
struct Halves<'a> {
    game: &'a GameInstance,
    /// The stream looked at last: changes come sorted by key.
    open: Option<(String, StreamFile)>,
}

enum Pairing {
    /// Not a half of anything.
    Single,
    /// The snapshot does not tell which resource is the other half.
    Unclear,
    With(ResourceKey, Blob),
}

impl Halves<'_> {
    fn of(&mut self, key: &ResourceKey) -> Result<Pairing> {
        if !pairs::paired(key) {
            return Ok(Pairing::Single);
        }
        if self
            .open
            .as_ref()
            .is_none_or(|(name, _)| *name != key.stream)
        {
            let index = self
                .game
                .find_stream(&key.stream)
                .ok_or_else(|| invalid(format!("missing source {key}")))?;
            self.open = Some((key.stream.clone(), self.game.open_stream(index)?));
        }
        let (_, file) = self.open.as_ref().expect("opened above");
        let layout = file.layout();
        let index = key
            .find_in(layout)
            .ok_or_else(|| invalid(format!("missing source {key}")))?;
        if let Some((other, at)) = pairs::other(layout, key, index) {
            return Ok(Pairing::With(other, Blob::of(&file.resource_data(at)?)));
        }
        Ok(match removal_half(layout, key) {
            Ok(None) => Pairing::Single,
            _ => Pairing::Unclear,
        })
    }
}

/// The data the profile gives `key` below the project.
fn below(layers: &Layers, key: &ResourceKey) -> Result<Vec<u8>> {
    layers
        .read(key)?
        .data
        .ok_or_else(|| invalid(format!("profile removed {key}")))
}

fn invalid(why: impl Into<String>) -> Error {
    Error::InvalidArgument(why.into())
}
fn real(path: &Path) -> Result<PathBuf> {
    std::fs::canonicalize(path).map_err(|e| Error::io(path, e))
}

impl ProfileRebase {
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// Empty mod order reverts the base to the snapshot and works offline.
    pub fn preview(
        project: &Project,
        ws: &Workspace,
        installation: &Path,
        mods: &[String],
    ) -> Result<Self> {
        Ok(Self::read(project, ws, installation, mods)?.0)
    }

    fn read(
        project: &Project,
        ws: &Workspace,
        installation: &Path,
        mods: &[String],
    ) -> Result<(Self, GameInstance, Given)> {
        work::check()?;
        let root = real(project.root())?;
        let actual = Project::open(&root)?;
        if actual.config != project.config
            || actual.folders != project.folders
            || !project.has_own_workspace()
            || project.config.game.database_sha256.is_empty()
            || mods.contains(&project.config.project.id)
        {
            return Err(invalid(
                "choose an unchanged snapshot project and exclude its own mod from the profile",
            ));
        }
        let directory = project
            .config
            .workspace_dir(&root)
            .ok_or_else(|| invalid("missing project workspace"))?;
        let workspace = real(ws.dir())?;
        if workspace != real(&directory)? {
            return Err(invalid("the workspace belongs to a different project"));
        }
        ws.check_not_changed_on_disk()?;
        project.no_open_variant(ws)?;
        if let Some(reason) = project.unbuilt_read_only(ws)?.first() {
            return Err(invalid(format!("build before rebasing: {reason}")));
        }
        let game = actual.game(None)?;
        ws.check_snapshot(&game)?;
        let installation = (!mods.is_empty()).then(|| real(installation)).transpose()?;
        let layers = if let Some(path) = &installation {
            Layers::with_snapshot_mods(&game, None, None, &GameInstance::open(path)?, mods)?
        } else {
            Layers::open(&game, None, None)?
        };
        let mut given = Given::new();
        let mut items = Vec::new();
        let mut halves = Halves {
            game: &game,
            open: None,
        };
        let mut decided = BTreeSet::new();
        for change in ws.changes() {
            work::check()?;
            let key = &change.key;
            if decided.contains(key) {
                continue;
            }
            let resolved = layers.read(key)?;
            if change.is_added() {
                if resolved.data.is_some() {
                    return Err(invalid(format!("addition collides with profile: {key}")));
                }
                continue;
            }
            let bytes = resolved
                .data
                .ok_or_else(|| invalid(format!("profile removed {key}")))?;
            let next = Blob::of(&bytes);
            let pairing = match change.removed {
                true => Pairing::Single,
                false => halves.of(key)?,
            };
            let mut whole_reason = None;
            let mut half = None;
            match pairing {
                Pairing::Single => {}
                Pairing::Unclear => {
                    whole_reason = Some(format!(
                        "{}: its other half is not unique in the snapshot, compare it yourself",
                        key.type_name()
                    ));
                }
                Pairing::With(other, original) => {
                    let edit = ws.change(&other);
                    // A half that is removed on its own has no data to keep
                    // or give up. It is checked as a change of its own.
                    if edit.is_none_or(|c| !c.removed) {
                        let data = below(&layers, &other)?;
                        decided.insert(other.clone());
                        whole_reason = Some(format!("one choice for both halves: {key} + {other}"));
                        half = Some(Half {
                            previous: edit.map_or(&original, Change::made_on).clone(),
                            next: Blob::of(&data),
                            mine: edit.map_or(&original, |c| &c.payload).clone(),
                            edited: edit.is_some(),
                            key: other.clone(),
                        });
                        given.insert(other, data);
                    }
                }
            }
            if &next == change.made_on() && half.as_ref().is_none_or(|h| h.previous == h.next) {
                continue;
            }
            if change.removed {
                return Err(invalid(format!(
                    "cannot remove a resource changed by the profile: {key}"
                )));
            }
            let old = ws.store().get(change.made_on())?;
            let mine = ws.store().get(&change.payload)?;
            let mut item = Item {
                key: key.clone(),
                previous: change.made_on().clone(),
                next,
                mine: change.payload.clone(),
                contributors: resolved.contributors,
                fields: Vec::new(),
                whole_reason,
                half,
            };
            if item.whole_reason.is_some() {
                given.insert(key.clone(), bytes);
                items.push(item);
                continue;
            }
            let merge = delta::operations(key.type_id, &old, &mine).and_then(|ops| {
                ops.map(|ops| ops.apply(&bytes).map(|result| (ops, result)))
                    .transpose()
            });
            match merge {
                Ok(Some((ops, result))) if result.skipped.is_empty() => {
                    item.fields = describe(key.type_id, &old, &bytes, &ops, result.conflicts)?;
                }
                Ok(Some((_, result))) => item.whole_reason = Some(result.skipped[0].to_string()),
                Ok(None) => item.whole_reason = Some(key.type_name()),
                Err(error) => item.whole_reason = Some(error.to_string()),
            }
            given.insert(key.clone(), bytes);
            items.push(item);
        }
        let plan = Self {
            root,
            workspace,
            snapshot: real(game.root())?,
            id: actual.config.project.id,
            fingerprint: actual.config.game.database_sha256,
            installation,
            mods: mods.to_vec(),
            head: ws.head(),
            items,
        };
        Ok((plan, game, given))
    }

    pub fn ready(&self, choices: &[Option<Resolution>]) -> bool {
        !self.items.is_empty()
            && choices.len() == self.items.len()
            && self
                .items
                .iter()
                .zip(choices)
                .all(|(item, decision)| item.accepts(decision.as_ref()))
    }

    pub fn apply(
        &self,
        project: &Project,
        ws: &mut Workspace,
        installation: &Path,
        mods: &[String],
        choices: &[Option<Resolution>],
    ) -> Result<RebaseReport> {
        if !self.ready(choices) {
            return Err(invalid("resolve every conflict before rebasing"));
        }
        let (fresh, game, given) = Self::read(project, ws, installation, mods)?;
        if fresh != *self {
            return Err(invalid("project or profile changed, preview again"));
        }
        let (mut merge, mut keep, mut take) = (Vec::new(), Vec::new(), Vec::new());
        let mut selection = Selection::default();
        for (item, choice) in self.items.iter().zip(choices) {
            match (choice.as_ref().unwrap(), &item.half) {
                (Resolution::Merge(fields), _) => {
                    merge.push(item.key.clone());
                    let ops = fields
                        .iter()
                        .filter_map(|(op, side)| (*side == Side::Base).then_some(*op))
                        .collect();
                    selection.omitted.insert(item.key.clone(), ops);
                }
                (Resolution::Whole(Side::Mine), half) => {
                    keep.push(item.key.clone());
                    match half {
                        Some(half) if half.edited => keep.push(half.key.clone()),
                        Some(half) if half.next != half.mine => {
                            selection.adopt.push(half.key.clone());
                        }
                        _ => {}
                    }
                }
                (Resolution::Whole(Side::Base), None) => take.push(item.key.clone()),
                // Either half may stand on the base it has: it goes all the same.
                (Resolution::Whole(Side::Base), Some(half)) => {
                    selection.revert.insert(item.key.clone());
                    if half.edited {
                        selection.revert.insert(half.key.clone());
                    }
                }
            }
        }
        work::check()?;
        let request = RebaseRequest {
            keys: Some(&merge),
            keep: &keep,
            take_base: &take,
        };
        ws.rebase_selected(&game, &given, &request, &selection)
    }
}
