//! Deltas of interface files (`apx`): pictures replaced, references to texts
//! pointed elsewhere, and what a new crew member adds to the clips of
//! portraits — a label of a frame, or a frame with a picture of his own.
//!
//! ```json
//! {"format":1,"kind":"apx","ops":[
//!   {"op":"texture","name":"5","old":"<SHA-256>","header":"<hex>","data":"<hex>"},
//!   {"op":"text","block":"cons","at":[1204],"old":"fe_press_start","text":"my_start"},
//!   {"op":"label","beside":"p1618106671","name":"p1754362008"},
//!   {"op":"portrait","beside":"p1618106671","names":["p1754362009"],
//!    "width":256,"height":512,"format":"DXT5","data":"<hex>"},
//!   {"op":"bytes","block":"apti","at":4096,"old":"07","new":"00"}
//! ]}
//! ```
//!
//! # Why these can be put together
//!
//! The toolkit never rebuilds the movie of an interface file: what is new
//! goes to the end of its block, and the records that point at it change in
//! place ([`crate::resource::apt`]). So everything of the game stays where
//! it was whatever was added before, and the operations name what they add
//! to by the name of a label or of a texture, not by a place. Numbers an
//! addition gets (of a character, a texture, a frame) are given when it is
//! applied.
//!
//! What was done with the edits of the movie (a clip, a text, a script) is one
//! operation for each thing that was added or changed: [`edits`].
//!
//! A movie that came whole from another program (`.apt`) is laid out anew
//! and is not a list of operations: such a file stays whole.

pub mod edits;

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use super::{Applied, Delta, FORMAT_1, Hex, Kind, Report, check_head, checked};
use crate::resource::apt::{Label, Picture, TAG_GEOMETRY};
use crate::resource::apx::{AptFile, TAG_ALIGN, TAG_APT, TAG_CONSTANTS};
use crate::resource::flash::Flash;
use crate::resource::flash::ops::Edit;
use crate::resource::texture::Texture;
use crate::resource::tg4::{Format, Tg4Header};
use crate::workspace::Blob;
use crate::{Error, Result};

/// Most bytes changed in place that go as [`Op::Bytes`]: more is a movie
/// made anew.
const MAX_PATCH: usize = 64 << 10;
/// Equal bytes that do not end a run of changed ones.
const RUN_GAP: usize = 8;

/// A delta of an interface file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApxDelta {
    pub format: u32,
    pub kind: Kind,
    pub ops: Vec<Op>,
    /// Where the padding between the blocks is in the file of the author.
    /// It says nothing about the contents, but his bytes have it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<Layout>,
}

/// The padding blocks of the file a delta was made for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    /// SHA-256 of the base. On any other base the layout is not used.
    pub base: String,
    /// Places of the `alig` blocks among the blocks.
    pub alig: Vec<usize>,
}

/// A block of the file whose bytes an operation names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Section {
    Apti,
    Cons,
    Rubi,
}

impl Section {
    const ALL: [Self; 3] = [Self::Apti, Self::Cons, Self::Rubi];

    fn tag(self) -> [u8; 4] {
        match self {
            Self::Apti => TAG_APT,
            Self::Cons => TAG_CONSTANTS,
            Self::Rubi => TAG_GEOMETRY,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Apti => "apti",
            Self::Cons => "cons",
            Self::Rubi => "rubi",
        }
    }
}

/// One operation on an interface file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    /// Replaces an embedded texture, named by its name.
    Texture {
        name: String,
        /// SHA-256 of the pixels the author replaced.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        old: Option<String>,
        /// Its header: a set of one ([`crate::resource::tg4`]).
        header: Hex,
        data: Hex,
    },
    /// Points references to a text at another one.
    Text {
        block: Section,
        /// Where the references are in the block: the `$`.
        at: Vec<u32>,
        old: String,
        text: String,
    },
    /// Changes bytes in place, only where they are those the author saw.
    Bytes {
        block: Section,
        at: u32,
        old: Hex,
        new: Hex,
    },
    /// Gives every frame with the label `beside` another label.
    Label { beside: String, name: String },
    /// Adds a frame with a picture to every clip that has the label
    /// `beside` ([`AptFile::add_picture`]).
    Portrait {
        beside: String,
        names: Vec<String>,
        width: u16,
        height: u16,
        format: String,
        data: Hex,
    },
    /// Edits of the movie that need each other: all are made or none
    /// ([`edits`]).
    Edits {
        /// What they give names to or change, the first for people.
        names: Vec<String>,
        edits: Vec<edits::Step>,
        /// Digests of the edits the base of the author had of the same
        /// things: he saw them.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        beside: Vec<String>,
    },
}

fn portrait(name: &str) -> String {
    format!("frame `{name}`")
}

fn reference(name: &str) -> String {
    format!("text reference `${name}`")
}

impl ApxDelta {
    /// Refuses a document whose edits cannot be written back.
    pub(super) fn validate(&self) -> Result<()> {
        edits::validate(self)
    }
}

impl Op {
    /// What the operation addresses, as the notes of [`apply`] name it.
    pub fn target(&self) -> String {
        match self {
            Self::Texture { name, .. } => format!("texture `{name}`"),
            Self::Text { old, .. } => reference(old),
            Self::Bytes { block, at, .. } => format!("bytes of {} at {at:#x}", block.name()),
            Self::Label { name, .. } => portrait(name),
            Self::Portrait { names, .. } => portrait(names.first().map_or("", String::as_str)),
            Self::Edits { names, .. } => {
                (names.first()).map_or_else(|| "edits of the movie".to_owned(), String::clone)
            }
        }
    }

    /// Everything it addresses: the target and what goes with it.
    pub fn names(&self) -> Vec<String> {
        match self {
            Self::Edits { names, .. } if !names.is_empty() => names.clone(),
            _ => vec![self.target()],
        }
    }
}

fn sha(data: &[u8]) -> String {
    Blob::of(data).sha256
}

/// Whether `data` holds a reference to a text at `at`, and to which: a `$`
/// after a NUL and a name that ends with one.
fn reference_at(data: &[u8], at: usize) -> Option<&str> {
    let rest = data.get(at..)?;
    if rest.first() != Some(&b'$') || at == 0 || data[at - 1] != 0 {
        return None;
    }
    let len = rest.iter().position(|&b| b == 0)?;
    let name = &rest[1..len];
    is_name(name)
        .then(|| std::str::from_utf8(name).ok())
        .flatten()
}

fn is_name(name: &[u8]) -> bool {
    name.first().is_some_and(u8::is_ascii_alphabetic)
        && name.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

/// Whether the reference at `at` has `room` bytes for its name: the name
/// that is there, which another mod may have made shorter, and nothing but
/// zeros after it. The bytes of anything else are not written over.
fn has_room(data: &[u8], at: usize, room: usize) -> bool {
    reference_at(data, at).is_some_and(|name| {
        data.get(at + 1..at + 1 + room)
            .and_then(|field| field.get(name.len()..))
            .is_some_and(|rest| rest.iter().all(|&b| b == 0))
    })
}

/// Writes the name `text` where `room` bytes are for one ([`has_room`]).
fn put_name(data: &mut [u8], at: usize, room: usize, text: &str) {
    let field = &mut data[at + 1..at + 1 + room];
    field.fill(0);
    field[..text.len()].copy_from_slice(text.as_bytes());
}

fn block_mut(file: &mut AptFile, section: Section) -> Option<&mut Vec<u8>> {
    let block = file.blocks.iter_mut().find(|b| b.tag == section.tag())?;
    Some(&mut block.data)
}

/// The delta that turns `base` into `mine`, or `None` when a block was laid
/// out anew, or the delta does not give `mine` back byte for byte.
pub fn diff(base: &[u8], mine: &[u8]) -> Result<Option<ApxDelta>> {
    let old = AptFile::parse(base)?;
    let new = AptFile::parse(mine)?;
    let Some(ops) = ops_between(&old, &new)? else {
        return Ok(None);
    };
    let mut delta = ApxDelta {
        format: FORMAT_1,
        kind: Kind::Apx,
        ops,
        layout: None,
    };
    if apply(&delta, base).ok().is_none_or(|a| a.data != mine) {
        delta.layout = Some(Layout {
            base: sha(base),
            alig: (new.blocks.iter().enumerate())
                .filter(|(_, b)| b.tag == TAG_ALIGN)
                .map(|(i, _)| i)
                .collect(),
        });
    }
    Ok(match checked(Delta::Apx(delta), base, mine) {
        Some(Delta::Apx(delta)) => Some(delta),
        _ => None,
    })
}

fn ops_between(old: &AptFile, new: &AptFile) -> Result<Option<Vec<Op>>> {
    // What the movie remembers of its edits.
    let journal = edits::since(old, new);
    let mut ops = Vec::new();
    // Every step is applied as it is found: what is left is the next one's.
    let mut now = old.clone();
    let mut report = Report::default();
    let mut take = |now: &mut AptFile, op: Op| -> Result<()> {
        apply_one(now, ops.len(), &op, &mut report)?;
        ops.push(op);
        Ok(())
    };

    let (was, is) = (old.textures()?, new.textures()?);
    if is.len() < was.len() {
        return Ok(None);
    }
    for (a, b) in was.iter().zip(&is) {
        if a.header == b.header && a.data == b.data {
            continue;
        }
        if a.header.name != b.header.name {
            return Ok(None);
        }
        let op = Op::Texture {
            name: b.header.name.clone(),
            old: Some(sha(&a.data)),
            header: Hex(b.header.to_bytes()?),
            data: Hex(b.data.clone()),
        };
        take(&mut now, op)?;
    }

    for (section, at, from, to) in changed_references(old, new) {
        let op = Op::Text {
            block: section,
            at,
            old: from,
            text: to,
        };
        take(&mut now, op)?;
    }

    // Names of frames that are not in the base, in the order they were
    // written, which is that of their places at the end of the movie.
    let new_labels = labels(new);
    let old_labels = labels(old);
    let mut added: BTreeMap<usize, Vec<&Label>> = BTreeMap::new();
    let named_by_edits: Vec<&str> = (journal.iter().flat_map(|(_, edits)| edits))
        .filter_map(|e| match e {
            Edit::Label { name, .. } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    for label in &new_labels {
        if !old_labels.iter().any(|o| o.name == label.name)
            && !named_by_edits.contains(&label.name.as_str())
        {
            added.entry(label.name_at).or_default().push(label);
        }
    }
    let mut found: Vec<(usize, Op)> = Vec::new();
    if !added.is_empty() {
        // Per frame, the labels as they stand; the ones added last go first.
        let mut frames: HashMap<(usize, usize), Vec<&str>> = HashMap::new();
        for label in &new_labels {
            frames
                .entry((label.clip, label.frame))
                .or_default()
                .push(&label.name);
        }
        let old_frames = |clip: usize| {
            old_labels
                .iter()
                .filter(move |l| l.clip == clip)
                .map(|l| l.frame)
                .max()
        };
        let mut pending: Vec<&[&Label]> = added.values().map(Vec::as_slice).collect();
        while let Some(places) = pending.pop() {
            let first = places[0];
            let on = &frames[&(first.clip, first.frame)];
            let at = on.iter().position(|n| *n == first.name);
            if old_frames(first.clip).is_some_and(|last| first.frame > last) {
                // A frame of its own. Its labels were written one after
                // another; the first of them names the operation.
                let names: Vec<String> = on.iter().map(|n| (*n).to_owned()).collect();
                pending.retain(|p| !names.contains(&p[0].name));
                let clips: Vec<usize> = places.iter().map(|l| l.clip).collect();
                let beside = first_label_of(&old_labels, &clips);
                let texture = (new.picture_texture(&first.name)?).and_then(|t| is.get(t));
                let (Some(beside), Some(texture)) = (beside, texture) else {
                    return Ok(None);
                };
                let op = Op::Portrait {
                    beside,
                    names,
                    width: texture.header.width,
                    height: texture.header.height,
                    format: texture.header.format().name().to_owned(),
                    data: Hex(texture.data.clone()),
                };
                found.push((first.name_at, op));
                continue;
            }
            let Some(beside) = at.and_then(|at| at.checked_sub(1)).map(|k| on[k]) else {
                return Ok(None);
            };
            let op = Op::Label {
                beside: beside.to_owned(),
                name: first.name.clone(),
            };
            found.push((first.name_at, op));
            for list in frames.values_mut() {
                list.retain(|n| *n != first.name);
            }
        }
        found.reverse();
    }
    match &journal {
        None => {
            for (_, op) in found {
                take(&mut now, op)?;
            }
        }
        Some((movie, edits)) => {
            let Some(more) = edits_between(&mut now, movie, edits, found, old)? else {
                return Ok(None);
            };
            ops.extend(more);
        }
    }

    // What is left differs in place, or not at all.
    let mut total = 0;
    let mut patches = Vec::new();
    for section in Section::ALL {
        let (a, b) = match (now.block(section.tag()), new.block(section.tag())) {
            (Some(a), Some(b)) if a.data.len() == b.data.len() => (&a.data, &b.data),
            (None, None) => continue,
            _ => return Ok(None),
        };
        // What an edit made and still differs is not known.
        let end = old.block(section.tag()).map_or(0, |b| b.data.len());
        for (from, to) in runs(a, b) {
            if journal.is_some() && to > end {
                return Ok(None);
            }
            total += to - from;
            patches.push(Op::Bytes {
                block: section,
                at: from as u32,
                old: Hex(a[from..to].to_vec()),
                new: Hex(b[from..to].to_vec()),
            });
        }
    }
    if total > MAX_PATCH {
        return Ok(None);
    }
    ops.extend(patches);
    Ok(Some(ops))
}

/// The edits of the movie and the names and portraits `found` as operations,
/// in the order they were made. All of them add to the end of the movie, so
/// where the name of a frame stands tells what was before it.
fn edits_between(
    now: &mut AptFile,
    movie: &Flash,
    edits: &[Edit],
    found: Vec<(usize, Op)>,
    base: &AptFile,
) -> Result<Option<Vec<Op>>> {
    let mut finder = edits::Finder::new(base, movie)?;
    let mut left = found.into_iter().peekable();
    // The edits that stand together, and what stands after them.
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut between: Vec<Vec<Op>> = vec![Vec::new()];
    let mut opened: Option<Flash> = None;
    let mut next = edits.iter().peekable();
    while left.peek().is_some() || next.peek().is_some() {
        if let Some((at, op)) = left.peek() {
            if let Some(flash) = opened.take() {
                *now = flash.file()?;
            }
            let mut then = now.clone();
            let mut report = Report::default();
            let done = apply_one(&mut then, 0, op, &mut report).is_ok() && report.any_applied();
            let here = done && {
                let name = match op {
                    Op::Label { name, .. } => Some(name),
                    Op::Portrait { names, .. } => names.first(),
                    _ => None,
                };
                (labels(&then).iter()).any(|l| Some(&l.name) == name && l.name_at == *at)
            };
            if here || next.peek().is_none() {
                if !done {
                    return Ok(None);
                }
                *now = then;
                between.last_mut().expect("one at least").push(op.clone());
                left.next();
                continue;
            }
        }
        let Some(edit) = next.next() else { break };
        let flash = match &mut opened {
            Some(flash) => flash,
            None => opened.insert(Flash::new(now.clone())?),
        };
        let at = finder.len();
        finder.take(flash, edit)?;
        match runs.last_mut() {
            Some((_, to)) if between.last().is_some_and(Vec::is_empty) => *to = at + 1,
            _ => {
                runs.push((at, at + 1));
                between.push(Vec::new());
            }
        }
    }
    if let Some(flash) = opened {
        *now = flash.file()?;
    }
    let mut out = between.remove(0);
    for (edits, after) in finder.operations(&runs).into_iter().zip(between) {
        out.extend(edits);
        out.extend(after);
    }
    Ok(Some(out))
}

/// The labels of `file`; none when its movie does not read.
fn labels(file: &AptFile) -> Vec<Label> {
    file.frame_labels().unwrap_or_default()
}

/// The first label that exactly the clips `clips` have.
fn first_label_of(labels: &[Label], clips: &[usize]) -> Option<String> {
    let mut clips = clips.to_vec();
    clips.sort_unstable();
    clips.dedup();
    labels
        .iter()
        .filter(|l| l.clip == clips[0])
        .find(|l| {
            let mut with: Vec<usize> = labels
                .iter()
                .filter(|o| o.name == l.name)
                .map(|o| o.clip)
                .collect();
            with.sort_unstable();
            with.dedup();
            with == clips
        })
        .map(|l| l.name.clone())
}

/// References of `old` that name another text in `new`: the block, the
/// places, the old and the new name.
fn changed_references(old: &AptFile, new: &AptFile) -> Vec<(Section, Vec<u32>, String, String)> {
    let mut out: BTreeMap<(Section, String, String), Vec<u32>> = BTreeMap::new();
    for section in [Section::Apti, Section::Cons] {
        let (Some(a), Some(b)) = (old.block(section.tag()), new.block(section.tag())) else {
            continue;
        };
        for at in (0..a.data.len().min(b.data.len())).filter(|&i| a.data[i] == b'$') {
            let (Some(was), Some(is)) = (reference_at(&a.data, at), reference_at(&b.data, at))
            else {
                continue;
            };
            let room = at + 1..at + 1 + was.len();
            let rest_is_zero = (b.data.get(room))
                .is_some_and(|f| f.len() >= is.len() && f[is.len()..].iter().all(|&c| c == 0));
            if was != is && rest_is_zero {
                out.entry((section, was.to_owned(), is.to_owned()))
                    .or_default()
                    .push(at as u32);
            }
        }
    }
    out.into_iter()
        .map(|((section, from, to), at)| (section, at, from, to))
        .collect()
}

/// The runs of bytes two blocks of one length differ in.
fn runs(a: &[u8], b: &[u8]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for at in (0..a.len()).filter(|&i| a[i] != b[i]) {
        match out.last_mut() {
            Some((_, end)) if at - *end <= RUN_GAP => *end = at + 1,
            _ => out.push((at, at + 1)),
        }
    }
    out
}

/// Applies `delta` to the interface file `base`.
///
/// Pictures, references and labels are found by name; one that is not there
/// is skipped and listed. Bytes changed in place are written only over those
/// the author saw. A frame two mods name alike is a conflict: the picture of
/// the later one is shown.
pub fn apply(delta: &ApxDelta, base: &[u8]) -> Result<Applied> {
    check_head(delta.format, delta.kind, Kind::Apx)?;
    let mut file = AptFile::parse(base)?;
    let mut report = Report::default();
    let mut movie = edits::Movie::default();
    let mut at = 0;
    while let Some(op) = delta.ops.get(at) {
        // Edits that follow each other are made in one opened movie.
        let run: Vec<(usize, &Op)> = (delta.ops.iter().enumerate().skip(at))
            .take_while(|(_, op)| matches!(op, Op::Edits { .. }))
            .collect();
        match run.len() {
            0 => {
                apply_one(&mut file, at, op, &mut report)?;
                at += 1;
            }
            count => {
                edits::apply(&mut file, &mut movie, base, &run, &mut report);
                at += count;
            }
        }
    }
    if !report.any_applied() {
        return Ok(report.finish(base.to_vec()));
    }
    if let Some(layout) = &delta.layout
        && layout.base == sha(base)
    {
        lay_out(&mut file, &layout.alig)?;
    }
    Ok(report.finish(file.to_bytes()?))
}

/// Puts the padding blocks where `alig` has them. The writer sizes them, and
/// every block after one is aligned by it, so this moves nothing else; a
/// block it would leave unaligned means the list is not of this file.
fn lay_out(file: &mut AptFile, alig: &[usize]) -> Result<()> {
    let padding = file.blocks.iter().position(|b| b.tag == TAG_ALIGN);
    let padding = padding.map(|at| file.blocks[at].clone());
    file.blocks.retain(|b| b.tag != TAG_ALIGN);
    for &at in alig {
        let block = padding.clone().unwrap_or(crate::resource::apx::Block {
            tag: TAG_ALIGN,
            data: Vec::new(),
        });
        if at > file.blocks.len() {
            return Err(misfit());
        }
        file.blocks.insert(at, block);
    }
    let count = file.blocks.len();
    file.align_blocks();
    match file.blocks.len() == count {
        true => Ok(()),
        false => Err(misfit()),
    }
}

fn misfit() -> Error {
    Error::InvalidArgument("the layout of the delta does not fit".into())
}

fn apply_one(file: &mut AptFile, i: usize, op: &Op, report: &mut Report) -> Result<()> {
    let refused = |why: String| Error::InvalidArgument(format!("operation {}: {why}", i + 1));
    match op {
        Op::Texture {
            name,
            old,
            header,
            data,
        } => {
            let header = Tg4Header::parse(&header.0)?;
            if header.name != *name {
                return Err(refused(format!(
                    "the header names the texture `{}`, not `{name}`",
                    header.name
                )));
            }
            let textures = file.textures()?;
            let Some(at) = textures.iter().position(|t| t.header.name == *name) else {
                report.skip(i, op.target(), "the file has no such texture");
                return Ok(());
            };
            let there = &textures[at];
            // The game crashes when an embedded texture gains mip levels.
            if there.header.mip_count() != header.mip_count() {
                report.skip(
                    i,
                    op.target(),
                    format!(
                        "it has {} mip level(s), the new one {}",
                        there.header.mip_count(),
                        header.mip_count()
                    ),
                );
                return Ok(());
            }
            let new = Texture {
                header,
                data: data.0.clone(),
            };
            if let Some(old) = old
                && *old != sha(&there.data)
                && there.data != new.data
            {
                report.conflict(i, op.target(), "it was another picture already");
            }
            file.set_texture(at, &new)?;
            report.applied();
        }
        Op::Text {
            block,
            at,
            old,
            text,
        } => {
            if !is_name(text.as_bytes()) || !is_name(old.as_bytes()) || text.len() > old.len() {
                return Err(refused(format!(
                    "a reference to `${old}` cannot name `{}`",
                    text.escape_debug()
                )));
            }
            let Some(data) = block_mut(file, *block) else {
                report.skip(i, op.target(), "the file has no such block");
                return Ok(());
            };
            let mut places: Vec<usize> = at.iter().map(|&at| at as usize).collect();
            // In a movie laid out anew the references are elsewhere.
            if !places.iter().all(|&at| has_room(data, at, old.len())) {
                places = (0..data.len())
                    .filter(|&k| data[k] == b'$' && reference_at(data, k) == Some(old))
                    .collect();
            }
            if places.is_empty() {
                report.skip(i, op.target(), "the file has no such reference");
                return Ok(());
            }
            let other = places
                .iter()
                .filter_map(|&at| reference_at(data, at))
                .find(|name| name != old && name != text)
                .map(str::to_owned);
            if let Some(other) = other {
                report.conflict(i, op.target(), format!("it was `${other}` already"));
            }
            for at in places {
                put_name(data, at, old.len(), text);
            }
            report.applied();
        }
        Op::Bytes {
            block,
            at,
            old,
            new,
        } => {
            let field = (block_mut(file, *block))
                .and_then(|data| data.get_mut(*at as usize..)?.get_mut(..old.0.len()))
                .filter(|_| old.0.len() == new.0.len());
            match field {
                Some(field) if field == old.0 || field == new.0 => {
                    field.copy_from_slice(&new.0);
                    report.applied();
                }
                _ => report.skip(
                    i,
                    op.target(),
                    "the bytes there are not those the author changed",
                ),
            }
        }
        Op::Label { beside, name } => {
            let frames = |labels: &[Label], name: &str| -> Vec<(usize, usize)> {
                let mut out: Vec<_> = (labels.iter().filter(|l| l.name == name))
                    .map(|l| (l.clip, l.frame))
                    .collect();
                out.dedup();
                out
            };
            let all = labels(file);
            let (wanted, there) = (frames(&all, beside), frames(&all, name));
            if wanted.is_empty() {
                report.skip(
                    i,
                    op.target(),
                    format!("the file has no frame named `{beside}`"),
                );
                return Ok(());
            }
            if there != wanted {
                if !there.is_empty() {
                    report.conflict(i, op.target(), "another frame had this name already");
                    file.remove_labels(std::slice::from_ref(name))?;
                }
                file.add_label(beside, name)?;
            }
            report.applied();
        }
        Op::Portrait {
            beside,
            names,
            width,
            height,
            format,
            data,
        } => {
            let picture = Picture {
                width: *width,
                height: *height,
                format: Format::from_name(format),
                data: data.0.clone(),
            };
            let clips = file.picture_clips(beside).unwrap_or_default();
            if clips.is_empty() {
                report.skip(
                    i,
                    op.target(),
                    format!("the file has no clip of pictures with a frame named `{beside}`"),
                );
                return Ok(());
            }
            if labels(file).iter().any(|l| names.contains(&l.name)) {
                let shown = match names.first() {
                    Some(name) => file.picture_texture(name)?,
                    None => None,
                };
                let same = shown
                    .and_then(|at| file.textures().ok()?.into_iter().nth(at))
                    .is_some_and(|t| t.data == picture.data);
                if same {
                    report.applied();
                    return Ok(());
                }
                report.conflict(i, op.target(), "another frame had this name already");
                file.remove_labels(names)?;
            }
            file.add_picture(beside, names, &picture)?;
            report.applied();
        }
        Op::Edits { .. } => {
            edits::apply(file, &mut edits::Movie::default(), &[], &[(i, op)], report);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{FORMAT, apply_resource, exact};
    use super::*;
    use crate::resource::apx::Block;
    use crate::testing::{PORTRAIT, portraits};

    const APX: u32 = crate::hash::sdbm(b"apx");

    fn hud() -> AptFile {
        portraits("hud", &[[20.0, 0.0, 40.0, 40.0], [0.0, 0.0, 20.0, 40.0]]).unwrap()
    }

    fn picture(value: u8) -> Picture {
        Picture::from_rgba(16, 16, &[value; 16 * 16 * 4]).unwrap()
    }

    fn delta(base: &AptFile, mine: &AptFile) -> Option<ApxDelta> {
        let (base, mine) = (base.to_bytes().unwrap(), mine.to_bytes().unwrap());
        let bytes = exact(APX, &base, &mine).unwrap()?;
        let Delta::Apx(delta) = Delta::parse(&bytes).unwrap() else {
            panic!("an apx delta");
        };
        assert_eq!(apply(&delta, &base).unwrap().data, mine);
        Some(delta)
    }

    fn targets(delta: &ApxDelta) -> Vec<String> {
        delta.ops.iter().map(Op::target).collect()
    }

    #[test]
    fn a_reference_is_written_only_where_its_name_has_room() {
        // `three` made shorter by another mod, then data right after a name,
        // and a name at the end of the block.
        let data = b"\0$one\0\0\0$two\0NEXT\0$end\0";
        assert!(has_room(data, 1, 3) && has_room(data, 1, 5));
        assert!(!has_room(data, 1, 2), "a longer name");
        assert!(!has_room(data, 1, 7), "the next reference");
        assert!(has_room(data, 8, 4) && !has_room(data, 8, 5));
        let end = data.len() - 5;
        assert!(has_room(data, end, 4) && !has_room(data, end, 5));
        assert!(!has_room(data, 0, 1) && !has_room(data, data.len(), 1));

        // A document that claims more room than there is (found by the
        // fuzzer): the reference is skipped, the rest is applied.
        let document = include_bytes!("../../../../../fuzz/seeds/delta/apx_room.json");
        let base = portraits("hud", &[[0.0, 0.0, 40.0, 40.0]]).unwrap();
        let base = base.to_bytes().unwrap();
        let applied = apply_resource(APX, document, &base).unwrap();
        assert_eq!(applied.skipped[0].reason, "the file has no such reference");
        AptFile::parse(&applied.data).unwrap();
    }

    #[test]
    fn labels_and_portraits_come_back_in_their_order() {
        let base = hud();
        let mut mine = base.clone();
        mine.add_label(PORTRAIT, "p10").unwrap();
        mine.add_picture(PORTRAIT, &["p20".into(), "p-5".into()], &picture(3))
            .unwrap();
        mine.add_label(PORTRAIT, "p11").unwrap();
        mine.add_label("p11", "p12").unwrap();
        mine.add_picture("p20", &["p21".into()], &picture(4))
            .unwrap();
        let made = delta(&base, &mine).unwrap();
        assert_eq!(
            targets(&made),
            [
                "frame `p10`",
                "frame `p20`",
                "frame `p11`",
                "frame `p12`",
                "frame `p21`"
            ]
        );
        assert!(matches!(&made.ops[3], Op::Label { beside, .. } if beside == "p11"));
        // Again: everything is there, and nothing is added twice.
        let bytes = mine.to_bytes().unwrap();
        let again = apply(&made, &bytes).unwrap();
        assert_eq!((again.applied, again.data == bytes), (5, true));
        assert!(again.skipped.is_empty() && again.conflicts.is_empty());
    }

    #[test]
    fn pictures_texts_and_bytes_in_place() {
        let base = hud();
        let mut mine = base.clone();
        let mut texture = mine.textures().unwrap().remove(0);
        texture.data.fill(0x33);
        mine.set_texture(0, &texture).unwrap();
        mine.retarget_text("menu_start", "mine").unwrap();
        // The width of the first shape's picture.
        let geometry = block_mut(&mut mine, Section::Rubi).unwrap();
        geometry[0x4B] ^= 1;
        let made = delta(&base, &mine).unwrap();
        assert_eq!(
            targets(&made),
            [
                "texture `1`",
                "text reference `$menu_start`",
                "bytes of rubi at 0x4b"
            ]
        );
        // On a file with additions of another mod everything still applies.
        let mut other = base.clone();
        other
            .add_picture(PORTRAIT, &["p7".into()], &picture(1))
            .unwrap();
        other.add_label(PORTRAIT, "p8").unwrap();
        let both = apply(&made, &other.to_bytes().unwrap()).unwrap();
        assert!(
            both.skipped.is_empty() && both.conflicts.is_empty(),
            "{both:?}"
        );
        let file = AptFile::parse(&both.data).unwrap();
        assert_eq!(file.picture_texture("p7").unwrap(), Some(2));
        assert_eq!(file.textures().unwrap()[0].data, texture.data);
        // The same reference pointed at two texts is a conflict, the bytes
        // changed twice are left alone.
        let mut other = base.clone();
        other.retarget_text("menu_start", "other").unwrap();
        block_mut(&mut other, Section::Rubi).unwrap()[0x4B] ^= 2;
        let both = apply(&made, &other.to_bytes().unwrap()).unwrap();
        assert_eq!(both.conflicts.len(), 1);
        assert_eq!(both.conflicts[0].target, "text reference `$menu_start`");
        assert_eq!(both.skipped.len(), 1);
        let file = AptFile::parse(&both.data).unwrap();
        assert_eq!(file.text_references()[0].2, "mine");
    }

    #[test]
    fn two_men_of_one_name_conflict_and_the_later_picture_is_shown() {
        let base = hud();
        let man = |picture: &Picture| {
            let mut mine = base.clone();
            mine.add_picture(PORTRAIT, &["p20".into()], picture)
                .unwrap();
            mine
        };
        let (first, second) = (man(&picture(3)), man(&picture(200)));
        let made = delta(&base, &second).unwrap();
        let both = apply(&made, &first.to_bytes().unwrap()).unwrap();
        assert_eq!(both.conflicts.len(), 1);
        let file = AptFile::parse(&both.data).unwrap();
        let shown = file.picture_texture("p20").unwrap().unwrap();
        assert_eq!(file.textures().unwrap()[shown].data, picture(200).data);
        // A label on another frame, likewise.
        let mut labelled = base.clone();
        labelled.add_label(PORTRAIT, "p20").unwrap();
        let made = delta(&base, &labelled).unwrap();
        let both = apply(&made, &first.to_bytes().unwrap()).unwrap();
        assert_eq!(both.conflicts.len(), 1);
        let file = AptFile::parse(&both.data).unwrap();
        assert_eq!(file.picture_texture("p20").unwrap(), Some(0));
    }

    #[test]
    fn what_is_not_an_operation_keeps_the_file_whole() {
        let base = hud();
        // Another movie: longer, or changed all over.
        let mut longer = base.clone();
        let mut movie = longer.block(TAG_APT).unwrap().data.clone();
        movie.extend_from_slice(&[0; 32]);
        longer.set_apt(movie).unwrap();
        assert!(delta(&base, &longer).is_none());
        let mut title = base.clone();
        title.blocks[0].data = b"hut\0".to_vec();
        assert!(delta(&base, &title).is_none());
        // A label nobody is beside of.
        let alone = AptFile::parse(&base.to_bytes().unwrap()).unwrap();
        let mut gone = alone.clone();
        gone.remove_labels(&[PORTRAIT.into()]).unwrap();
        let removed = delta(&base, &gone);
        assert!(removed.is_none_or(|d| matches!(d.ops[..], [Op::Bytes { .. }, ..])));
        // The portrait of a file without the man it is made after is left out.
        let mut mine = base.clone();
        mine.add_picture(PORTRAIT, &["p20".into()], &picture(3))
            .unwrap();
        let made = delta(&base, &mine).unwrap();
        let other = portraits("empty", &[]).unwrap().to_bytes().unwrap();
        let applied = apply(&made, &other).unwrap();
        assert_eq!((applied.applied, applied.skipped.len()), (0, 1));
        assert_eq!(applied.data, other);
    }

    #[test]
    fn the_padding_of_the_author_is_kept() {
        let base = hud();
        let mut mine = base.clone();
        mine.retarget_text("menu_start", "mine").unwrap();
        let at = mine.blocks.iter().position(|b| b.tag == *b"tx4t").unwrap();
        if mine.blocks[at - 1].tag != TAG_ALIGN {
            let padding = Block {
                tag: TAG_ALIGN,
                data: Vec::new(),
            };
            mine.blocks.insert(at, padding);
        } else {
            mine.blocks.remove(at - 1);
        }
        // A block of padding more or less moves the next by 8 bytes, so
        // another one goes with it.
        mine.align_blocks();
        let Some(made) = delta(&base, &mine) else {
            panic!("the change is one text");
        };
        assert_eq!(made.ops.len(), 1);
        // On another base the padding is that of the base.
        let mut other = base.clone();
        other.add_label(PORTRAIT, "p9").unwrap();
        let both = apply(&made, &other.to_bytes().unwrap()).unwrap();
        assert!(both.skipped.is_empty());
    }

    #[test]
    fn damaged_documents_are_refused_or_skipped() {
        let base = hud().to_bytes().unwrap();
        let apply = |ops: &str| {
            let document = format!(r#"{{"format":1,"kind":"apx","ops":[{ops}]}}"#);
            apply_resource(APX, document.as_bytes(), &base)
        };
        for skipped in [
            r#"{"op":"bytes","block":"apti","at":4294967295,"old":"00","new":"01"}"#,
            r#"{"op":"bytes","block":"apti","at":4,"old":"44","new":"0102"}"#,
            r#"{"op":"text","block":"cons","at":[7],"old":"nothing","text":"no"}"#,
            r#"{"op":"label","beside":"p2","name":"p3"}"#,
        ] {
            let applied = apply(skipped).unwrap();
            assert_eq!(
                (applied.skipped.len(), &applied.data),
                (1, &base),
                "{skipped}"
            );
        }
        for refused in [
            r#"{"op":"text","block":"cons","at":[7],"old":"a","text":"longer"}"#,
            r#"{"op":"label","beside":"p1","name":"a\u0000"}"#,
            r#"{"op":"portrait","beside":"p1","names":["p9"],"width":8,"height":8,"format":"DXT5","data":"00"}"#,
            r#"{"op":"portrait","beside":"p1","names":[],"width":4,"height":4,"format":"DXT5","data":"00000000000000000000000000000000"}"#,
            r#"{"op":"texture","name":"1","header":"00","data":"00"}"#,
        ] {
            assert!(apply(refused).is_err(), "{refused}");
        }
        assert_eq!(FORMAT, 2);
    }
}
