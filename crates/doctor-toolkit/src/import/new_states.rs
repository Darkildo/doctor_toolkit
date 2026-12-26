//! States and levels of detail the model of the game does not have.
//!
//! An object of a model file is for a state by its name
//! ([`crate::import::objects`]). When the target has no such state the
//! import can add it, once it was told to ([`NewStates`]): the metamodel gets
//! a state with a mesh of its own (and collision, when there is any), and the
//! states that were shown in its place make room.
//!
//! | Name of the object | New state | Shown, unless said otherwise |
//! |---|---|---|
//! | `pump@lod1`, `pump@lod2`… | a further level of the intact object | from a distance worked out from the size of the model |
//! | `pump@destroyed` or any name with `destroy` | the object with nothing left of it | health 0 |
//! | `pump@damaged` or any name with `damage` | the object after some hits | health 1 to 50 |
//! | `pump@State_open` | a state with that name | has to be said |
//!
//! `health` is in percent and only an object of the class `Destructible` (or
//! one made of it) sets it; `distance` is in metres from the camera to the
//! edge of the model ([`crate::resource::metamodel_states`]).

use serde::Serialize;

use super::collision;
use super::objects::{self, FileObject, Slot};
use super::states::StateMeshes;
use crate::container::ustream::Storage;
use crate::create::{IdForm, NewResource, UsedIds};
use crate::resource::hkx::collision::{CollisionKind, CollisionMesh, CollisionSummary};
use crate::resource::hkx::physics::EaMaterial;
use crate::resource::hkx::{TYPE_HKX, TYPE_HKX_REFERENCE};
use crate::resource::mesh::TYPE_MESH;
use crate::resource::metamodel::{MetaModel, PropValue, ResourceRef};
use crate::resource::metamodel_states::{DISTANCE, FAR, HEALTH, NewState, When};
use crate::resource::simgroup::{Guid, Hash32};
use crate::scene::simplify::MadeLevel;
use crate::{Error, Result};

/// Whether an import may add states, and when they are shown.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NewStates {
    /// Every object for a state the target lacks makes one.
    pub allow: bool,
    /// What is known about some of them; a state named here may be added.
    pub choices: Vec<NewStateChoice>,
    /// Far models made of the near one of the file, for levels of detail the
    /// target has or gets.
    pub made: Vec<MadeLevel>,
}

/// When a new state is shown and what it takes after.
#[derive(Debug, Clone, PartialEq)]
pub struct NewStateChoice {
    /// What stands after the `@` in the name of the object.
    pub tag: String,
    /// The state it takes its other parts and conditions from.
    pub like: Option<String>,
    pub when: Vec<When>,
}

impl std::str::FromStr for NewStateChoice {
    type Err = Error;

    /// `damaged: health=1-50`, `lod1: distance=40-`,
    /// `State_open: bldgState=2, like=State`. Without conditions: the usual
    /// ones.
    fn from_str(text: &str) -> Result<Self> {
        let (tag, rest) = text.split_once(':').unwrap_or((text, ""));
        let tag = tag.trim().trim_start_matches(objects::MARK).trim();
        if tag.is_empty() {
            return Err(Error::InvalidArgument(format!(
                "`{text}`: write the state and when it is shown, `damaged: health=1-50`"
            )));
        }
        let mut choice = Self {
            tag: tag.to_owned(),
            like: None,
            when: Vec::new(),
        };
        for item in rest.split(',').map(str::trim).filter(|i| !i.is_empty()) {
            match item.split_once('=') {
                Some((k, v)) if k.trim().eq_ignore_ascii_case("like") => {
                    choice.like = Some(v.trim().to_owned());
                }
                _ => choice.when.push(When::parse(item)?),
            }
        }
        Ok(choice)
    }
}

impl NewStates {
    /// The parameters of the surfaces: a switch for all, a text for each and
    /// the levels to make (`lod1=25`).
    pub fn parse(allow: bool, texts: &[String], made: &[String]) -> Result<Self> {
        Ok(Self {
            allow,
            choices: texts.iter().map(|t| t.parse()).collect::<Result<_>>()?,
            made: made.iter().map(|t| t.parse()).collect::<Result<_>>()?,
        })
    }

    fn choice(&self, tag: &str) -> Option<&NewStateChoice> {
        self.choices
            .iter()
            .rev()
            .find(|c| c.tag.eq_ignore_ascii_case(tag))
    }
}

/// The states `tags` name that a model with these places does not have.
pub fn missing<'a>(tags: impl Iterator<Item = &'a str>, slots: &[Slot]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    // A mesh has no states to add to.
    if slots.is_empty() {
        return out;
    }
    for tag in tags {
        let tag = state_tag(tag);
        let is = |t: &str| t.eq_ignore_ascii_case(tag);
        let known = is(objects::SKIP)
            || is(objects::COLLISION)
            || is("intact")
            || tag.contains('#')
            || (slots.iter()).any(|s| {
                is(s.tag.split('#').next().unwrap_or(&s.tag)) || s.words.iter().any(|w| is(w))
            });
        if !known && !out.iter().any(|o| is(o)) {
            out.push(tag.to_owned());
        }
    }
    out
}

/// The usual new states a model with these places could get.
pub fn offers(slots: &[Slot]) -> Vec<String> {
    let level = (1..)
        .map(|n| format!("lod{n}"))
        .find(|l| !slots.iter().any(|s| s.words.contains(l)));
    let all = ["damaged".to_owned(), "destroyed".to_owned()];
    missing(all.iter().chain(&level).map(String::as_str), slots)
}

/// The level a far model is for: the first after the near one, also when the
/// model with these places has none yet. `None` for a mesh, which has no
/// states.
pub fn far_level(slots: &[Slot]) -> Option<String> {
    (!slots.is_empty()).then(|| "lod1".to_owned())
}

/// When a new state is shown without a word about it: `health=1-50`. `None`
/// when it has to be said; empty for a level of detail, whose distance comes
/// from the size of the model.
pub fn usual(tag: &str) -> Option<String> {
    if level_number(tag).is_some() {
        return Some(String::new());
    }
    usual_health(tag).map(|w| crate::state_ops::written(&w))
}

fn usual_health(tag: &str) -> Option<When> {
    let lower = tag.to_ascii_lowercase();
    if lower.contains("destroy") {
        Some(When::new(HEALTH, 0.0, 0.0))
    } else {
        (lower.contains("damage")).then(|| When::new(HEALTH, 1.0, 50.0))
    }
}

/// A state the import added or gave a new model, for the summary.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NewStateReport {
    pub name: String,
    /// The objects of the file it is made of.
    pub objects: Vec<String>,
    /// When the game shows it.
    pub shown: String,
    /// Structured conditions for localized editor summaries. Keep the report format stable.
    #[serde(skip)]
    pub conditions: Vec<When>,
    /// The state its other parts come from.
    pub like: String,
    /// Its mesh (a workspace key).
    pub mesh: String,
    pub collision: String,
    /// What changed about the other states.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<String>,
    /// An earlier import made the state: only its model is new.
    pub updated: bool,
}

/// A state to make.
#[derive(Debug, Clone)]
pub(crate) struct Job {
    pub tag: String,
    pub name: String,
    pub objects: Vec<String>,
    /// The state it is like, and which of the meshes of that one the new
    /// mesh takes the place of.
    pub like: Guid,
    like_name: String,
    nth: usize,
    /// That mesh in the stream: the template of the new one.
    pub template: usize,
    /// Collision of the state it is like.
    pub like_collision: Vec<[u32; 4]>,
    when: Vec<When>,
    pub level: bool,
    /// Ids of its mesh when an earlier import made the state.
    pub existing: Option<[u32; 4]>,
}

/// What the names of the objects are looked up in.
pub(crate) struct Known<'a> {
    pub meta: &'a MetaModel,
    /// The metamodel as the workspace has it, when an import changed it.
    pub current: Option<&'a MetaModel>,
    pub states: &'a [StateMeshes],
    /// The main mesh of a state in the stream, and its place among the
    /// meshes of the state.
    pub main: &'a dyn Fn(&StateMeshes) -> Option<(usize, usize)>,
    /// Radius of a mesh of the stream.
    pub radius: &'a dyn Fn(usize) -> f32,
}

/// The tag without `+collision`.
fn state_tag(tag: &str) -> &str {
    match tag.rsplit_once('+') {
        Some((name, word)) if word.trim().eq_ignore_ascii_case(objects::COLLISION) => name.trim(),
        _ => tag.trim(),
    }
}

fn level_number(tag: &str) -> Option<usize> {
    let tag = tag.to_ascii_lowercase();
    tag.strip_prefix("lod")?.parse().ok()
}

fn state_name(tag: &str) -> String {
    let lower = tag.to_ascii_lowercase();
    if level_number(tag).is_some() || matches!(lower.as_str(), "destroyed" | "damaged") {
        format!("State_{lower}")
    } else {
        tag.to_owned()
    }
}

/// Where a further level begins without a word about it: ten radii of the
/// model, rounded.
fn first_distance(radius: f32) -> f64 {
    let far = f64::from(radius) * 10.0;
    (far / 5.0).round().mul_add(5.0, 0.0).clamp(15.0, 150.0)
}

/// The states to make for the objects of a file. An object the target has a
/// state for is not looked at; one it has none for and that may not be added
/// is left to [`objects::resolve`], which names what there is.
pub(crate) fn collect(
    file: &[FileObject],
    known: &Known<'_>,
    options: &NewStates,
) -> Result<Vec<Job>> {
    let mut tags: Vec<&str> = Vec::new();
    for tag in file.iter().filter_map(|o| o.tag.as_deref()) {
        let tag = state_tag(tag);
        if !objects::is_known(tag, known.states)
            && !tag.contains('#')
            && !tags.iter().any(|t| t.eq_ignore_ascii_case(tag))
        {
            tags.push(tag);
        }
    }
    for c in &options.choices {
        if !tags.iter().any(|t| t.eq_ignore_ascii_case(&c.tag)) {
            return Err(Error::InvalidArgument(
                if objects::is_known(&c.tag, known.states) {
                    format!(
                        "the model already has the state `{}`: conditions are for new states",
                        c.tag
                    )
                } else {
                    format!(
                        "no object of the file is for the new state `{0}` (`…@{0}`)",
                        c.tag
                    )
                },
            ));
        }
    }
    // Levels from near to far, after the rest: they are for what the other
    // states leave of the intact model.
    tags.sort_by_key(|t| level_number(t).unwrap_or(0));
    let levels = objects::levels(known.states);
    let index_of = |s: &StateMeshes| known.meta.states.iter().position(|m| m.name == s.name);
    // The range of the farthest level so far.
    let mut last: Option<(f64, f64)> = None;
    let mut out = Vec::new();
    for tag in tags {
        let name = state_name(tag);
        let existing = known.current.and_then(|m| mesh_of_state(m, &name));
        let choice = options.choice(tag);
        // Asking for the level to be made is a word about it.
        let made = (options.made.iter()).any(|m| m.tag.eq_ignore_ascii_case(tag));
        if existing.is_none() && choice.is_none() && !options.allow && !made {
            continue;
        }
        let drawn: Vec<String> = file
            .iter()
            .filter(|o| {
                o.tag
                    .as_deref()
                    .is_some_and(|t| t.eq_ignore_ascii_case(tag))
            })
            .map(|o| o.name.clone())
            .collect();
        if drawn.is_empty() {
            return Err(Error::InvalidArgument(format!(
                "the file has collision for the new state `{tag}` and no object to draw \
                 (`…@{tag}`)"
            )));
        }
        let level = level_number(tag).is_some();
        let like = match choice.and_then(|c| c.like.as_deref()) {
            Some(wanted) => known
                .states
                .iter()
                .find(|s| s.name.eq_ignore_ascii_case(wanted))
                .ok_or_else(|| {
                    Error::InvalidArgument(format!(
                        "the new state `{tag}` cannot be like `{wanted}`: the model has no such \
                         state with a mesh"
                    ))
                })?,
            None => *(if level { levels.last() } else { levels.first() }).ok_or_else(|| {
                Error::InvalidArgument(format!(
                    "the model has no state with a mesh the new state `{tag}` could be like"
                ))
            })?,
        };
        let (template, nth) = (known.main)(like).ok_or_else(|| {
            Error::InvalidArgument(format!(
                "the mesh of the state `{}`, which the new state `{tag}` is like, is not in the \
                 stream of the model",
                like.name
            ))
        })?;
        let mut when = choice.map(|c| c.when.clone()).unwrap_or_default();
        if level {
            let (a, b) = last
                .or_else(|| index_of(like).and_then(|s| known.meta.range(s, DISTANCE)))
                .unwrap_or((0.0, FAR));
            let b = if b.is_finite() { b } else { FAR };
            if !when
                .iter()
                .any(|w| w.variable.eq_ignore_ascii_case(DISTANCE))
            {
                let mut from = if a > 0.0 {
                    (a * 2.5).round()
                } else {
                    first_distance((known.radius)(template))
                };
                if from >= b {
                    from = (a + b) / 2.0;
                }
                when.push(When::new(DISTANCE, from, b));
            }
            last = when
                .iter()
                .find(|w| w.variable.eq_ignore_ascii_case(DISTANCE))
                .map(|w| (w.from, w.to));
        } else if when.is_empty() && existing.is_none() {
            when.push(usual_health(tag).ok_or_else(|| {
                Error::InvalidArgument(format!(
                    "the model has no state `{tag}`, and nothing says when the new one is shown: \
                     give its conditions, `{tag}: health=1-50` or `{tag}: distance=40-`"
                ))
            })?);
        }
        out.push(Job {
            tag: tag.to_owned(),
            name,
            objects: drawn,
            like: known.meta.states[index_of(like).expect("a state of the metamodel")].guid,
            like_name: like.name.clone(),
            nth,
            template,
            like_collision: like.collisions.clone(),
            // An earlier import settled when it is shown.
            when: match (&existing, choice) {
                (Some(_), None) => Vec::new(),
                (Some(_), Some(c)) => c.when.clone(),
                _ => when,
            },
            level,
            existing,
        });
    }
    Ok(out)
}

/// The job an object is for, and whether it is its collision.
pub(crate) fn job_of(jobs: &[Job], tag: Option<&str>) -> Option<(usize, bool)> {
    let tag = tag?.trim();
    let job = jobs
        .iter()
        .position(|j| j.tag.eq_ignore_ascii_case(state_tag(tag)))?;
    Some((job, state_tag(tag) != tag))
}

/// Ids of the first mesh of the state with this name.
fn mesh_of_state(meta: &MetaModel, name: &str) -> Option<[u32; 4]> {
    let state = meta.state_index(name).ok()?;
    meshes(meta, state)
        .first()
        .map(|&r| meta.resources[r].guid())
}

/// The resources of `types` a state refers to, in the order of its parts,
/// without those on the minimap only.
fn resources(meta: &MetaModel, state: usize, types: &[u32]) -> Vec<usize> {
    let mut out = Vec::new();
    for &p in &meta.states[state].parts {
        if meta.parts[p].type_name != "MinimapPart" {
            for r in part_resources(meta, p, types) {
                if !out.contains(&r) {
                    out.push(r);
                }
            }
        }
    }
    out
}

fn part_resources(meta: &MetaModel, part: usize, types: &[u32]) -> Vec<usize> {
    meta.parts[part]
        .properties
        .iter()
        .filter_map(|&p| match meta.properties[p].value {
            PropValue::Resource(r) if types.contains(&meta.resources[r].type_id.0) => Some(r),
            _ => None,
        })
        .collect()
}

fn meshes(meta: &MetaModel, state: usize) -> Vec<usize> {
    resources(meta, state, &[TYPE_MESH])
}

fn shapes(meta: &MetaModel, state: usize) -> Vec<usize> {
    resources(meta, state, &[TYPE_HKX, TYPE_HKX_REFERENCE])
}

/// Collision for a new state.
pub(crate) struct NewShape {
    pub mesh: CollisionMesh,
    pub kind: CollisionKind,
    pub material: EaMaterial,
}

/// What [`apply`] did.
pub(crate) struct Applied {
    pub metamodel: Vec<u8>,
    pub shapes: Vec<NewResource>,
    pub collisions: Vec<CollisionSummary>,
    pub reports: Vec<NewStateReport>,
    pub warnings: Vec<String>,
}

/// Puts the states of `jobs` into a metamodel: `mesh_ids` are the meshes
/// they show, `collision` their own collision.
pub(crate) fn apply(
    metamodel: &[u8],
    jobs: &[Job],
    mesh_ids: &[[u32; 4]],
    mut collision: Vec<Option<NewShape>>,
    used: &mut UsedIds,
    seed: &str,
) -> Result<Applied> {
    let mut meta = MetaModel::parse(metamodel)?;
    let before = meta.state_problems();
    let old = meta.clone();
    let mut out = Applied {
        metamodel: Vec::new(),
        shapes: Vec::new(),
        collisions: Vec::new(),
        reports: Vec::new(),
        warnings: Vec::new(),
    };
    let had_health = meta
        .variables
        .iter()
        .any(|v| v.name.eq_ignore_ascii_case(HEALTH));
    let mut asks_health = false;
    for (n, job) in jobs.iter().enumerate() {
        let seed = format!("{seed}:state:{}", job.name);
        let mut changed = Vec::new();
        let health = job
            .when
            .iter()
            .find(|w| w.variable.eq_ignore_ascii_case(HEALTH));
        asks_health |= health.is_some();
        let state = if job.existing.is_some() {
            meta.state_index(&job.name)?
        } else {
            let like = (meta.states.iter())
                .position(|s| s.guid == job.like)
                .filter(|&s| !meta.is_transition(s))
                .ok_or_else(|| {
                    Error::InvalidArgument(format!(
                        "the metamodel in the workspace has no state `{}` any more, which the \
                         new state `{}` is like",
                        job.like_name, job.tag
                    ))
                })?;
            let state = meta.add_state(&NewState {
                name: job.name.clone(),
                like,
                when: Vec::new(),
                seed: seed.clone(),
            })?;
            // A state that is not a level has no other levels: it is shown at
            // every distance.
            let conditions = meta.states[like].conditions.iter().copied();
            meta.states[state].conditions = conditions
                .filter(|&c| {
                    let v = meta.conditions[c].variable;
                    job.level || !meta.variables[v].name.eq_ignore_ascii_case(DISTANCE)
                })
                .collect();
            let all = meshes(&meta, state);
            let old = *all.get(job.nth).ok_or_else(|| {
                Error::InvalidArgument(format!(
                    "the state `{}` in the workspace does not have the mesh of the game's any \
                     more: revert the metamodel, or leave out `{}`",
                    job.like_name, job.tag
                ))
            })?;
            // The object of the file is the whole model of the state. With no
            // health left lamps, effects and cover are gone as well.
            let gone = health.is_some_and(|w| w.from <= 0.0);
            let mut left = 0;
            let parts = std::mem::take(&mut meta.states[state].parts);
            let parts = parts
                .into_iter()
                .filter(|&p| {
                    let drawn = part_resources(&meta, p, &[TYPE_MESH]);
                    let solid =
                        !part_resources(&meta, p, &[TYPE_HKX, TYPE_HKX_REFERENCE]).is_empty();
                    let minimap = meta.parts[p].type_name == "MinimapPart";
                    let keep =
                        minimap || drawn.contains(&old) || drawn.is_empty() && (solid || !gone);
                    left += usize::from(!keep);
                    keep
                })
                .collect();
            meta.states[state].parts = parts;
            if left > 0 {
                changed.push(format!(
                    "{left} part(s) of `{}` (other meshes{}) are not in it",
                    job.like_name,
                    if gone { ", effects, lights" } else { "" }
                ));
            }
            let mesh = add_resource(&mut meta, old, mesh_ids[n]);
            meta.swap_resource(state, old, mesh, &seed);
            if job.level {
                meta.follow(like, state);
            }
            state
        };
        let nothing_there = health.is_some_and(|w| !meta.shown_at(HEALTH, w.from));
        for w in &job.when {
            meta.set_range(state, w)?;
        }
        if job.when.is_empty() && job.existing.is_none() {
            return Err(Error::InvalidArgument(format!(
                "nothing says when the new state `{}` is shown",
                job.tag
            )));
        }
        // The states drawn in its place make room.
        let others = |meta: &MetaModel, except: &str| -> Vec<usize> {
            (0..meta.states.len())
                .filter(|&s| s != state && !meta.is_transition(s) && !meshes(meta, s).is_empty())
                .filter(|&s| meta.meet(state, s, except))
                .collect()
        };
        if let Some(w) = [DISTANCE, HEALTH]
            .iter()
            .find_map(|v| job.when.iter().find(|w| w.variable.eq_ignore_ascii_case(v)))
        {
            let list = others(&meta, &w.variable);
            changed.extend(meta.make_room(state, &list, &w.variable)?);
        }
        if nothing_there {
            changed.extend(meta.end_transitions_in(state));
        }
        let together: Vec<String> = others(&meta, "")
            .into_iter()
            .map(|s| format!("`{}`", meta.states[s].name))
            .collect();
        if !together.is_empty() && job.existing.is_none() {
            out.warnings.push(format!(
                "the new state `{}` is drawn together with {}: their conditions hold at the same \
                 time",
                job.name,
                together.join(", ")
            ));
        }
        // Collision.
        let old_shapes = shapes(&meta, state);
        let own = collision.get_mut(n).and_then(Option::take);
        let text = match (own, old_shapes.first()) {
            (Some(shape), Some(&old)) => {
                let (bytes, summary) = crate::resource::hkx::collision::build(
                    &shape.mesh,
                    shape.kind,
                    shape.material,
                    &job.name,
                )?;
                let ids = used.new_ids(
                    IdForm::for_type(TYPE_HKX),
                    TYPE_HKX,
                    &[0; 4],
                    &format!("{seed}:collision"),
                );
                out.shapes
                    .push(NewResource::new(TYPE_HKX, ids, bytes, Storage::RefPack)?);
                let new = add_resource(&mut meta, old, ids);
                for old in old_shapes {
                    meta.swap_resource(state, old, new, &format!("{seed}:{old}"));
                }
                let text = format!("its own ({} triangle(s))", summary.triangles);
                out.collisions.push(summary);
                text
            }
            (Some(_), None) => {
                out.warnings.push(format!(
                    "`{}` has no collision part: the collision objects of `{}` are not used",
                    job.like_name, job.name
                ));
                "none".into()
            }
            (None, Some(_)) => format!("that of `{}`", job.like_name),
            (None, None) => "none".into(),
        };
        out.reports.push(NewStateReport {
            name: job.name.clone(),
            objects: job.objects.clone(),
            shown: shown(&meta, state),
            conditions: meta.when(state),
            like: job.like_name.clone(),
            mesh: String::new(),
            collision: text,
            changed,
            updated: job.existing.is_some(),
        });
    }
    if asks_health && !had_health {
        out.warnings.push(
            "the model did not look at health before: the game sets `health` only for an object \
             of the class Destructible (or one made of it), placed with another class the new \
             state is never shown"
                .into(),
        );
    }
    meta.compact();
    out.warnings.extend(meta.gap(&old));
    out.warnings.extend(
        meta.state_problems()
            .into_iter()
            .filter(|p| !before.contains(p)),
    );
    out.metamodel = meta.encode()?;
    Ok(out)
}

/// The entry of a resource of the same type as `like`.
fn add_resource(meta: &mut MetaModel, like: usize, ids: [u32; 4]) -> usize {
    let new = ResourceRef {
        id: Hash32(ids[0]),
        ids: ids.map(Hash32),
        ..meta.resources[like].clone()
    };
    meta.resources.push(new);
    meta.resources.len() - 1
}

/// When the game shows a state, in words.
fn shown(meta: &MetaModel, state: usize) -> String {
    let list: Vec<String> = meta
        .when(state)
        .iter()
        .map(|w| {
            let end = |most: f64| if w.to.is_finite() { w.to } else { most };
            if w.variable.eq_ignore_ascii_case(DISTANCE) {
                format!("from {} to {} m from the camera", w.from, end(FAR))
            } else if w.variable.eq_ignore_ascii_case(HEALTH) {
                if w.from == w.to {
                    format!("at {} % of health", w.from)
                } else {
                    format!("at {} to {} % of health", w.from, end(100.0))
                }
            } else {
                w.to_string()
            }
        })
        .collect();
    if list.is_empty() {
        "always".into()
    } else {
        list.join(", ")
    }
}

/// Collision of the objects `parts` of the file for a new state.
pub(crate) fn shape_of(
    model: &crate::import::gltf::GltfModel,
    parts: &[usize],
    own: bool,
    kind: CollisionKind,
    material: EaMaterial,
) -> NewShape {
    let mut mesh = collision::mesh_from_parts(model, parts);
    if !own {
        mesh.pieces.clear();
    }
    NewShape {
        mesh,
        kind,
        material,
    }
}
