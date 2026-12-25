//! A patch that settles what two mods disagree about.
//!
//! Two mods that change the same resource either merge, or one of them wins
//! ([`ModManager::conflicts`]). [`ModManager::reconcile`] makes a third mod,
//! which depends on both and is loaded after them, and in which every
//! disputed place has the side its author chose:
//!
//! - in a resource of a kind that has deltas the choice is by element
//!   ([`ModManager::compare`]), and what only one of the mods changes is in
//!   the result too, also when the other replaces the resource whole. The
//!   patch holds only the operations that lead there from what the two mods
//!   give together, so it carries little and other mods still merge;
//! - of any other resource one side is taken as it is: the toolkit does not
//!   mix the bytes of two versions. What the other mod does to it is lost,
//!   and [`ModManager::compare`] says what that is.
//!
//! Two deltas that add an element with one address (an object with one GUID,
//! a string with one hash) cannot be written into the game together at all,
//! and no mod above them changes that: it is an error that says so.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use super::compare::{FieldState, Given, Side, compare_sides};
use super::fold::Originals;
use super::manager::{InstallReport, ModManager};
use super::{
    ModDelta, ModFile, ModGame, ModInfo, ModManifest, ModResource, list_some, package, version,
};
use crate::game::GameInstance;
use crate::resource::delta::elements::Operation;
use crate::resource::delta::{self, Delta};
use crate::workspace::{Blob, FileKey, GameFingerprint, ResourceKey, StorageChoice};
use crate::{Error, Result};

/// Which side a disputed place gets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choices {
    /// The mod whose side is taken where [`Self::places`] says nothing;
    /// `None`: every place has to be named.
    pub prefer: Option<String>,
    /// A place ([`Dispute::place`]) → the id of the mod.
    pub places: BTreeMap<String, String>,
}

impl Choices {
    /// `PLACE=MOD`, as the command line takes it. The id of a mod has no
    /// `=`, a place may.
    pub fn parse(text: &str) -> Result<(String, String)> {
        text.rsplit_once('=')
            .filter(|(place, id)| !place.is_empty() && !id.is_empty())
            .map(|(place, id)| (place.to_owned(), id.to_owned()))
            .ok_or_else(|| {
                Error::InvalidArgument(format!("`{text}`: a choice is written PLACE=MOD"))
            })
    }
}

/// A place two mods give different values, for the author of a patch.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Dispute {
    /// How [`Choices::places`] names it: the key of a resource, `KEY#FIELD`
    /// for an element of it, or a file of the archives (`viv:…`).
    pub place: String,
    /// The values: of the first mod, of the second.
    pub first: String,
    pub second: String,
    /// Fields only one of the mods changes that are lost with the side not
    /// taken; 0 where the choice is by element.
    pub lost_with_it: usize,
}

/// What two mods disagree about ([`ModManager::disputes`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Disputes {
    pub places: Vec<Dispute>,
    /// Resources in which nothing is disputed, but one mod replaces what the
    /// other changes: a patch brings both changes together.
    #[serde(serialize_with = "as_texts")]
    pub merged: Vec<ResourceKey>,
}

fn as_texts<S: serde::Serializer>(
    keys: &[ResourceKey],
    s: S,
) -> std::result::Result<S::Ok, S::Error> {
    s.collect_seq(keys.iter().map(ToString::to_string))
}

impl Disputes {
    pub fn is_empty(&self) -> bool {
        self.places.is_empty() && self.merged.is_empty()
    }
}

/// Result of [`ModManager::reconcile`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reconciled {
    pub manifest: ModManifest,
    pub file_size: u64,
    /// Every disputed place with the mod whose side it got.
    pub settled: Vec<(String, String)>,
    /// What the author should know.
    pub notes: Vec<String>,
}

/// How one resource is brought together.
enum Way {
    /// By elements: the operations of each on the common data.
    Elements {
        base: Vec<u8>,
        ops: [Vec<Operation>; 2],
    },
    /// One side as it is.
    Whole,
}

/// The two mods in one resource.
struct Shared {
    key: ResourceKey,
    way: Way,
    sides: [Side; 2],
    disputes: Vec<Dispute>,
    /// What the mods give in the present order.
    now: Given,
}

impl Shared {
    fn place(&self, target: &str) -> String {
        format!("{}#{target}", self.key)
    }
}

/// The place of an operation of one side that meets operations of the
/// other: the shortest address of all, which is the whole element.
fn disputed_target<'a>(op: &'a Operation, others: &'a [Operation]) -> Option<&'a str> {
    let met: Vec<&Operation> = others.iter().filter(|o| o.meets(op)).collect();
    let same = matches!(met.as_slice(), [other] if other.same_result(op));
    if met.is_empty() || same {
        return None;
    }
    met.iter()
        .map(|o| o.target.as_str())
        .chain([op.target.as_str()])
        .min_by_key(|t| (t.len(), *t))
}

impl ModManager {
    /// `first` and `second` in load order, checked: both installed, sound,
    /// and none made on top of the other.
    fn pair<'a>(&self, first: &'a str, second: &'a str) -> Result<[&'a str; 2]> {
        let (a, b) = (self.position(first)?, self.position(second)?);
        if a == b {
            return Err(Error::mod_error("a patch is made for two different mods"));
        }
        for index in [a, b] {
            let m = &self.mods()[index];
            if let Some(problem) = &m.problem {
                return Err(Error::mod_error(format!(
                    "mod `{}` is damaged ({problem}); install it again",
                    m.id
                )));
            }
        }
        for (one, other) in [(first, second), (second, first)] {
            if self.depends_on(one, other) {
                return Err(Error::mod_error(format!(
                    "mod `{one}` is made on top of `{other}`: its changes are meant to win, \
                     there is nothing to settle"
                )));
            }
        }
        Ok(match a < b {
            true => [first, second],
            false => [second, first],
        })
    }

    /// The mods both of `pair` are made on, in load order.
    fn common_bases(&self, pair: [&str; 2]) -> Vec<&str> {
        let [mut deps, more] = pair.map(|id| self.bases_of(id));
        deps.extend(more);
        self.mods()
            .iter()
            .map(|m| m.id.as_str())
            .filter(|id| deps.contains(id))
            .collect()
    }

    fn shared(
        &self,
        originals: &mut Originals<'_>,
        key: &ResourceKey,
        pair: [&str; 2],
    ) -> Result<Shared> {
        let mut ids = self.common_bases(pair);
        let base = self.given(originals, key, &ids)?;
        ids.extend(pair);
        let now = self.given(originals, key, &ids)?;
        let sides = [
            self.side(originals, key, pair[0])?,
            self.side(originals, key, pair[1])?,
        ];
        let ops = (sides[0].operations(key)?, sides[1].operations(key)?);
        let mut shared = Shared {
            key: key.clone(),
            way: Way::Whole,
            sides,
            disputes: Vec::new(),
            now,
        };
        if let ((Some(a), Some(b)), Given::Data(base)) = (ops, base) {
            let mut places: BTreeMap<&str, [Vec<String>; 2]> = BTreeMap::new();
            for (side, mine, theirs) in [(0, &a, &b), (1, &b, &a)] {
                for op in mine {
                    if let Some(target) = disputed_target(op, theirs) {
                        let value = match op.target.strip_prefix(target) {
                            Some("") | None => op.value_text(),
                            Some(part) => {
                                format!("{} = {}", part.trim_start_matches(", "), op.value_text())
                            }
                        };
                        places.entry(target).or_default()[side].push(value);
                    }
                }
            }
            shared.disputes = places
                .into_iter()
                .map(|(target, [first, second])| Dispute {
                    place: shared.place(target),
                    first: first.join("; "),
                    second: second.join("; "),
                    lost_with_it: 0,
                })
                .collect();
            shared.way = Way::Elements { base, ops: [a, b] };
        } else if shared.sides[0].given != shared.sides[1].given {
            let (_, fields) = compare_sides(key, &shared.sides[0], &shared.sides[1])?;
            let describe = |state: FieldState, side: &Side| {
                let own = fields.iter().filter(|f| f.state == state).count();
                let both = fields
                    .iter()
                    .filter(|f| f.state == FieldState::Differ)
                    .count();
                match &side.given {
                    Given::Removed => "removes the resource".to_owned(),
                    _ => format!("{both} disputed and {own} own change(s)"),
                }
            };
            let lost = fields
                .iter()
                .filter(|f| matches!(f.state, FieldState::First | FieldState::Second))
                .count();
            shared.disputes.push(Dispute {
                place: key.to_string(),
                first: describe(FieldState::First, &shared.sides[0]),
                second: describe(FieldState::Second, &shared.sides[1]),
                lost_with_it: lost,
            });
        }
        Ok(shared)
    }

    /// The files of the archives both mods carry with different contents.
    fn disputed_files(&self, pair: [&str; 2]) -> Result<Vec<(FileKey, [ModFile; 2])>> {
        let files = |id: &str| -> Result<HashMap<FileKey, ModFile>> {
            let m = &self.mods()[self.position(id)?];
            let files = m.manifest.files.iter();
            Ok(files.map(|f| (f.key.clone(), f.clone())).collect())
        };
        let (first, mut second) = (files(pair[0])?, files(pair[1])?);
        let mut out: Vec<(FileKey, [ModFile; 2])> = first
            .into_iter()
            .filter_map(|(key, a)| {
                let b = second.remove(&key)?;
                (a.payload != b.payload).then_some((key, [a, b]))
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    /// What the installed mods `first` and `second` disagree about: the
    /// places [`Self::reconcile`] needs a choice for. The values are those
    /// of `first` and `second`, whatever their load order.
    pub fn disputes(&self, game: &GameInstance, first: &str, second: &str) -> Result<Disputes> {
        let pair = self.pair(first, second)?;
        let mut originals = self.originals(game);
        let mut out = Disputes::default();
        for key in self.shared_keys(first, second)? {
            let shared = self.shared(&mut originals, &key, pair)?;
            if shared.disputes.is_empty() {
                let merged = self.wanted(&shared, pair, &Choices::default(), false)?;
                if !same_contents(&key, &shared.now, &merged)? {
                    out.merged.push(key);
                }
            } else {
                out.places.extend(shared.disputes);
            }
        }
        for (key, files) in self.disputed_files(pair)? {
            let [first, second] = files.map(|f| format!("a file of {} bytes", f.payload.size));
            out.places.push(Dispute {
                place: key.to_string(),
                first,
                second,
                lost_with_it: 0,
            });
        }
        if pair[0] != first {
            for place in &mut out.places {
                std::mem::swap(&mut place.first, &mut place.second);
            }
        }
        Ok(out)
    }

    /// The side `choices` give `place`: 0 or 1 of `pair`.
    fn side_of(&self, choices: &Choices, place: &str, pair: [&str; 2]) -> Result<usize> {
        let id = choices
            .places
            .get(place)
            .or(choices.prefer.as_ref())
            .ok_or_else(|| Error::mod_error(format!("no side is chosen for {place}")))?;
        pair.iter().position(|p| p == id).ok_or_else(|| {
            Error::mod_error(format!(
                "{place}: `{id}` is neither of the mods `{}` and `{}`",
                pair[0], pair[1]
            ))
        })
    }

    /// What the resource is to be with `choices`, when the two mods are
    /// loaded in their present order or, with `turned`, in the other one:
    /// the same, but for the order of the objects the mods add.
    fn wanted(
        &self,
        shared: &Shared,
        pair: [&str; 2],
        choices: &Choices,
        turned: bool,
    ) -> Result<Given> {
        let Way::Elements { base, ops } = &shared.way else {
            let Some(dispute) = shared.disputes.first() else {
                return Ok(shared.now.clone());
            };
            let side = self.side_of(choices, &dispute.place, pair)?;
            return Ok(shared.sides[side].given.clone());
        };
        let kind = delta::kind_of(shared.key.type_id).expect("it has operations");
        let mut kept: Vec<Operation> = Vec::new();
        let mut order = [(0, &ops[0], &ops[1]), (1, &ops[1], &ops[0])];
        if turned {
            order.reverse();
        }
        let first = order[0].0;
        for (side, mine, theirs) in order {
            for op in mine {
                let keep = match disputed_target(op, theirs) {
                    Some(target) => self.side_of(choices, &shared.place(target), pair)? == side,
                    // What both give the same is taken once.
                    None => side == first || !theirs.iter().any(|o| o.meets(op)),
                };
                if keep {
                    kept.push(op.clone());
                }
            }
        }
        Ok(Given::Data(
            Delta::of_operations(kind, &kept)?.apply(base)?.data,
        ))
    }

    /// Makes the patch for the installed mods `first` and `second` with the
    /// sides of `choices` and writes it to `out` (see the module). `info` is
    /// its metadata; the dependencies on both mods are added to it.
    ///
    /// Nothing is written when a disputed place has no choice, a choice
    /// names no disputed place, or the patch would be empty: the present
    /// order gives what was chosen.
    pub fn reconcile(
        &self,
        game: &GameInstance,
        first: &str,
        second: &str,
        choices: &Choices,
        info: &ModInfo,
        out: &Path,
    ) -> Result<Reconciled> {
        let pair = self.pair(first, second)?;
        if pair.contains(&info.id.as_str()) {
            return Err(Error::mod_error(format!(
                "the patch needs an id of its own; `{}` is one of the two mods",
                info.id
            )));
        }
        let mut originals = self.originals(game);
        let shared = self
            .shared_keys(first, second)?
            .iter()
            .map(|key| self.shared(&mut originals, key, pair))
            .collect::<Result<Vec<_>>>()?;
        let files = self.disputed_files(pair)?;
        let places: BTreeSet<String> = shared
            .iter()
            .flat_map(|s| s.disputes.iter().map(|d| d.place.clone()))
            .chain(files.iter().map(|(key, _)| key.to_string()))
            .collect();
        check_choices(&places, choices)?;

        let mut manifest =
            ModManifest::new(info, ModGame::from_fingerprint(&GameFingerprint::of(game)?));
        let mut relations = info.relations.clone();
        for id in pair {
            let condition = self.get(id).and_then(|m| m.manifest.semver()).map_or_else(
                || "*".to_owned(),
                |v| version::Condition::at_least(&v).to_string(),
            );
            relations.depends.entry(id.to_owned()).or_insert(condition);
        }
        manifest.set_relations(&relations);
        let mut payloads: HashMap<String, Vec<u8>> = HashMap::new();
        let mut notes = Vec::new();
        for shared in &shared {
            let entry = self.entry(&mut originals, shared, pair, choices, &mut notes)?;
            if let Some((resource, payload)) = entry {
                payloads.extend(payload.map(|data| (resource.payload.sha256.clone(), data)));
                manifest.resources.push(resource);
            }
        }
        for (key, sides) in files {
            let side = self.side_of(choices, &key.to_string(), pair)?;
            // The later mod has it already.
            if side == 1 {
                continue;
            }
            let [file, _] = sides;
            let store = self.mods()[self.position(pair[0])?].store();
            payloads.insert(file.payload.sha256.clone(), store.get(&file.payload)?);
            manifest.files.push(file);
        }
        if manifest.resources.is_empty() && manifest.files.is_empty() {
            return Err(Error::mod_error(match places.is_empty() {
                true => format!(
                    "mods `{first}` and `{second}` disagree about nothing: no patch is needed"
                ),
                false => format!(
                    "no patch is needed: with `{}` loaded after `{}`, as now, the game already \
                     has every chosen side",
                    pair[1], pair[0]
                ),
            }));
        }
        manifest.format_version = manifest.required_version();
        let file_size = package::write_package(out, &manifest, None, |blob| {
            let data = payloads.get(&blob.sha256);
            data.cloned()
                .ok_or_else(|| Error::mod_error(format!("payload {} is missing", blob.sha256)))
        })?;
        let settled = places
            .into_iter()
            .map(|place| {
                let side = self.side_of(choices, &place, pair)?;
                Ok((place, pair[side].to_owned()))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Reconciled {
            manifest,
            file_size,
            settled,
            notes,
        })
    }

    /// The metadata a patch for `first` and `second` gets when its author
    /// gives none.
    pub fn patch_info(&self, first: &str, second: &str) -> ModInfo {
        let name = |id: &str| {
            let found = self.get(id);
            found.map_or_else(|| id.to_owned(), |m| m.manifest.name.clone())
        };
        ModInfo {
            id: super::id_from_name(&format!("patch-{first}-{second}")),
            name: format!("{} + {}", name(first), name(second)),
            version: "1.0.0".to_owned(),
            description: format!(
                "Brings `{first}` and `{second}` together: settles what both of them change."
            ),
            ..ModInfo::default()
        }
    }

    /// [`Self::reconcile`], and the patch is installed, enabled, after both
    /// mods. The game is not changed until [`Self::apply`].
    pub fn install_patch(
        &mut self,
        game: &GameInstance,
        first: &str,
        second: &str,
        choices: &Choices,
        info: &ModInfo,
    ) -> Result<(Reconciled, InstallReport)> {
        let file = self
            .dir()
            .join(format!(".patch-{}.zip", std::process::id()));
        let result = self
            .reconcile(game, first, second, choices, info, &file)
            .and_then(|done| Ok((done, self.install_file(game, &file, true)?)));
        let _ = std::fs::remove_file(&file);
        result
    }

    /// The entry of the patch that makes the resource what `choices` want,
    /// with the data of its payload; `None` when the two mods give that
    /// already.
    fn entry(
        &self,
        originals: &mut Originals<'_>,
        shared: &Shared,
        pair: [&str; 2],
        choices: &Choices,
        notes: &mut Vec<String>,
    ) -> Result<Option<(ModResource, Option<Vec<u8>>)>> {
        let key = &shared.key;
        let wanted = &self.wanted(shared, pair, choices, false)?;
        let mut resource = ModResource {
            key: key.clone(),
            payload: Blob::of(&[]),
            original: Blob::of(&[]),
            storage: StorageChoice::Keep,
            label: format!("{} + {}", pair[0], pair[1]),
            added: None,
            delta: None,
            removed: false,
        };
        // As deltas, the two may be loaded in either order: the patch has
        // what each of the orders needs.
        if let Way::Elements { .. } = &shared.way {
            let both_deltas = pair.iter().all(|id| {
                let m = self.get(id).expect("checked");
                let mut entries = m.manifest.resources.iter();
                entries.any(|r| r.key == *key && r.is_delta())
            });
            let mut orders = vec![(shared.now.clone(), wanted.clone())];
            if both_deltas {
                let mut ids = self.common_bases(pair);
                ids.extend([pair[1], pair[0]]);
                orders.push((
                    self.given(originals, key, &ids)?,
                    self.wanted(shared, pair, choices, true)?,
                ));
            }
            if let Some(document) = steps_to(key, &orders)? {
                if document.is_empty() {
                    return Ok(None);
                }
                if !both_deltas {
                    notes.push(order_note(key, pair));
                }
                let data = document.to_bytes();
                resource.payload = Blob::of(&data);
                resource.delta = Some(ModDelta {
                    kind: document.kind(),
                    format: document.format(),
                });
                return Ok(Some((resource, Some(data))));
            }
        }
        if shared.now == *wanted {
            return Ok(None);
        }
        // What the mod manager will check the entry against: the data of
        // the two mods, or the game's own where they remove the resource.
        let found = match &shared.now {
            Given::Data(data) => Some(data.clone()),
            _ => originals.data(key)?,
        };
        let Some(found) = found else {
            return Err(Error::mod_error(format!(
                "{key}: one of the mods adds the resource and the other removes it; a patch \
                 cannot settle that, switch one of them off"
            )));
        };
        resource.original = Blob::of(&found);
        notes.push(order_note(key, pair));
        match wanted {
            Given::Data(data) => {
                if matches!(shared.way, Way::Elements { .. }) {
                    notes.push(whole_note(key));
                }
                resource.payload = Blob::of(data);
                Ok(Some((resource, Some(data.clone()))))
            }
            _ => {
                resource.removed = true;
                Ok(Some((resource, None)))
            }
        }
    }
}

fn order_note(key: &ResourceKey, pair: [&str; 2]) -> String {
    format!(
        "{key}: the patch is made for `{}` loaded after `{}`; make it again when their order \
         changes",
        pair[1], pair[0]
    )
}

/// Said of a resource that mods merge in, when the patch has it whole.
fn whole_note(key: &ResourceKey) -> String {
    format!(
        "{key}: the patch has the whole resource, so it hides what other mods above it change \
         there; put those mods below the patch"
    )
}

/// Every place needs a side, and every choice a place.
fn check_choices(places: &BTreeSet<String>, choices: &Choices) -> Result<()> {
    let unknown: Vec<String> = choices
        .places
        .keys()
        .filter(|p| !places.contains(*p))
        .cloned()
        .collect();
    if !unknown.is_empty() {
        return Err(Error::mod_error(format!(
            "the mods do not disagree about {}",
            list_some(&unknown)
        )));
    }
    let open: Vec<String> = places
        .iter()
        .filter(|p| choices.prefer.is_none() && !choices.places.contains_key(*p))
        .cloned()
        .collect();
    if !open.is_empty() {
        return Err(Error::mod_error(format!(
            "{} place(s) have no side yet: {}. Choose one for each, or a mod for all of them",
            open.len(),
            list_some(&open)
        )));
    }
    Ok(())
}

/// Whether two versions of a resource hold the same, whatever the layout of
/// their bytes.
fn same_contents(key: &ResourceKey, a: &Given, b: &Given) -> Result<bool> {
    if a == b {
        return Ok(true);
    }
    let (Some(a), Some(b)) = (a.data(), b.data()) else {
        return Ok(false);
    };
    let steps = delta::operations(key.type_id, a, b)?;
    Ok(steps.is_some_and(|s| s.is_empty()))
}

/// The delta that makes, in each of `orders`, the second of the first: of
/// what the mods give what is wanted. `None` when it cannot be said by
/// operations.
fn steps_to(key: &ResourceKey, orders: &[(Given, Given)]) -> Result<Option<Delta>> {
    let mut ops: Vec<Operation> = Vec::new();
    for (from, to) in orders {
        let (Some(from), Some(to)) = (from.data(), to.data()) else {
            return Ok(None);
        };
        let Some(steps) = delta::operations(key.type_id, from, to)? else {
            return Ok(None);
        };
        for op in steps.take_apart() {
            if !ops.iter().any(|o| o.target == op.target) {
                ops.push(op);
            }
        }
    }
    let kind = delta::kind_of(key.type_id).expect("it has operations");
    let document = Delta::of_operations(kind, &ops)?;
    // Applied as the mod manager will, it has to give what was chosen.
    for (from, to) in orders {
        let given = match document.apply(from.data().expect("read above")) {
            Ok(applied) if applied.skipped.is_empty() => Given::Data(applied.data),
            _ => return Ok(None),
        };
        if !same_contents(key, &given, to)? {
            return Ok(None);
        }
    }
    Ok(Some(document))
}
