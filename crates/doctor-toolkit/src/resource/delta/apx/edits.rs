//! The operation `edits`: what a mod did to the movie of an interface file
//! with the edits of the toolkit ([`crate::resource::flash::ops`]).
//!
//! ```json
//! {"op":"edits","names":["`lives`","`lives_clip`","`lives_tick`"],"edits":[
//!   {"edit":{"op":"clip","export":"lives_clip","frames":1,"at":{…}}},
//!   {"edit":{"op":"text","at":{"clip":"lives_clip",…},"variable":"shown",…}},
//!   {"edit":{"op":"script","clip":"root","frame":1,"code":"function lives_tick() …"}}
//! ]}
//! ```
//!
//! A movie keeps the edits it got, so the difference of two versions of it is
//! read, not guessed. The edits that need each other — a clip, what is put
//! into it, the script that calls it — are one operation: all of it is done
//! or nothing. So one element of the HUD, one item of the pause menu, one
//! moved field are an operation each.
//!
//! # Other mods
//!
//! The movie an operation is applied to may have edits of other mods, which
//! it remembers as well. What the operation gives names to is compared with
//! them:
//!
//! - the very same edits are there: they are not made again;
//! - the same name for another thing (an exported clip, an instance, a
//!   function or a lasting variable, a label, the tag of a screen): the
//!   operation is skipped and named. Both cannot be there, and what the
//!   other mod built is not taken apart;
//! - the same thing set to another value (a place, a text, a replaced
//!   script, an item of the menu with the same words): it is done over the
//!   other and named.
//!
//! Numbers (of a character, a depth, an added frame, a script of a frame)
//! are those the author had; what other mods added moves them, and they are
//! moved along.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::{ApxDelta, Op, sha};
use crate::resource::apx::AptFile;
use crate::resource::delta::{Hex, Report};
use crate::resource::flash::compile::compile;
use crate::resource::flash::names::{Names, names};
use crate::resource::flash::ops::{At, Edit, Made, Pixels, kept_pixels};
use crate::resource::flash::{Character, Flash, ItemKind};
use crate::{Error, Result};

/// The longest script of one edit; the largest of the game has 40 KB as text.
const MAX_CODE: usize = 256 << 10;
/// Most edits of one delta.
const MAX_EDITS: usize = 4096;

/// One edit and what is needed to make it in another version of the movie.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// A picture is `#` here, its pixels are in `picture`.
    pub edit: Edit,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<Picture>,
    /// The numbers it was given in the file of the author, when some edit
    /// uses a number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<Made>,
    /// SHA-256 of the text of the script that was replaced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old: Option<String>,
    /// SHA-256 of the file of the author, when the edit uses a number that
    /// another mod gave, which is right in that file only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
}

/// The pixels of an added picture: DXT5 without mip levels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Picture {
    pub width: u16,
    pub height: u16,
    pub data: Hex,
}

impl Step {
    fn pixels(&self) -> Result<Pixels> {
        let picture = self
            .picture
            .as_ref()
            .ok_or_else(|| Error::InvalidArgument("the picture has no pixels".into()))?;
        Ok(Pixels {
            width: picture.width,
            height: picture.height,
            data: picture.data.0.clone(),
        })
    }

    fn code(&self) -> Option<&str> {
        code_of(&self.edit)
    }
}

fn code_of(edit: &Edit) -> Option<&str> {
    match edit {
        Edit::Script { code, .. } | Edit::ReplaceScript { code, .. } => Some(code),
        _ => None,
    }
}

/// Refuses what cannot be written back: numbers out of the range of a
/// coordinate; and scripts too long to be one.
pub(super) fn validate(delta: &ApxDelta) -> Result<()> {
    let steps = || {
        delta.ops.iter().filter_map(|op| match op {
            Op::Edits { edits, .. } => Some(edits),
            _ => None,
        })
    };
    if steps().map(Vec::len).sum::<usize>() > MAX_EDITS {
        return Err(Error::InvalidArgument(format!(
            "delta document: more than {MAX_EDITS} edits of a movie"
        )));
    }
    for step in steps().flatten() {
        let again = serde_json::to_vec(&step.edit)
            .ok()
            .and_then(|json| serde_json::from_slice::<Edit>(&json).ok());
        if again.as_ref() != Some(&step.edit) {
            return Err(Error::InvalidArgument(
                "delta document: an edit of a movie has a number that is none".into(),
            ));
        }
        if step.code().is_some_and(|c| c.len() > MAX_CODE) {
            return Err(Error::InvalidArgument(format!(
                "delta document: a script of more than {} KB",
                MAX_CODE >> 10
            )));
        }
    }
    Ok(())
}

// ---- what an edit is about ----

/// How an edit has to do with a name.
#[derive(Debug, Clone, PartialEq)]
enum Way {
    /// Gives it to something new.
    Adds,
    /// Declares a function or a lasting variable: over that of the game, or
    /// a new one.
    Declares,
    /// Uses it for a moment: a variable of a script that is done.
    Passes,
    /// Gives something there is a value.
    Sets(String),
    /// Takes it away.
    Removes,
    /// Adds an item of these words to a list.
    Lists(String),
}

#[derive(Debug, Clone, PartialEq)]
struct Touch {
    name: String,
    way: Way,
}

/// Two edits about one name.
enum Meeting {
    /// Both cannot be.
    Clash,
    /// The later one is seen.
    Over(&'static str),
}

/// What the characters of a movie are called, as they are now.
struct View<'a> {
    flash: &'a Flash,
    characters: Vec<Option<Character>>,
    names: HashMap<u32, String>,
}

impl<'a> View<'a> {
    fn new(flash: &'a Flash) -> Result<Self> {
        let characters = flash.characters()?;
        let mut names: HashMap<u32, String> = HashMap::new();
        for export in flash.exports()? {
            names.entry(export.character).or_insert(export.name);
        }
        // From the movie down: the names that lead to a character.
        let mut todo = vec![(0u32, String::new())];
        let mut seen = HashSet::from([0]);
        let mut at = 0;
        while let Some((id, path)) = todo.get(at).cloned() {
            at += 1;
            let frames = characters.get(id as usize).and_then(Option::as_ref);
            let items = frames.and_then(Character::frames).unwrap_or_default();
            for item in items.iter().flat_map(|f| &f.items) {
                if let ItemKind::Place(p) = &item.kind
                    && let Some(inner) = p.character
                    && !p.name.is_empty()
                    && seen.insert(inner)
                {
                    let path = match path.is_empty() {
                        true => p.name.clone(),
                        false => format!("{path}.{}", p.name),
                    };
                    names.entry(inner).or_insert_with(|| path.clone());
                    todo.push((inner, path));
                }
            }
        }
        Ok(Self {
            flash,
            characters,
            names,
        })
    }

    /// What `name` of clip `clip` is called: with the way to it, but for
    /// what is in the movie itself.
    fn of(&self, clip: u32, name: &str) -> String {
        match (clip, self.names.get(&clip)) {
            (0, _) => name.to_owned(),
            (_, Some(path)) => format!("{path}.{name}"),
            (id, None) => format!("{id}.{name}"),
        }
    }

    fn character(&self, id: u32) -> String {
        match self.names.get(&id) {
            Some(name) => format!("`{name}`"),
            None => format!("character {id}"),
        }
    }

    /// The instance `what` of a clip: by its name, when it has one.
    fn instance(&self, clip: u32, what: &str) -> String {
        let depth = what.strip_prefix('#').and_then(|d| d.parse::<u32>().ok());
        let Some(depth) = depth else {
            return format!("`{}`", self.of(clip, what));
        };
        let there = self.characters.get(clip as usize).and_then(Option::as_ref);
        let frames = there.and_then(Character::frames).unwrap_or_default();
        let name = frames.iter().flat_map(|f| &f.items).find_map(|i| {
            let ItemKind::Place(p) = &i.kind else {
                return None;
            };
            (p.depth == depth && !p.name.is_empty()).then_some(&p.name)
        });
        match name {
            Some(name) => format!("`{}`", self.of(clip, name)),
            None => format!("depth {depth}{}", self.within(clip)),
        }
    }

    fn within(&self, clip: u32) -> String {
        match clip {
            0 => String::new(),
            clip => format!(" of {}", self.character(clip)),
        }
    }

    fn clip(&self, clip: &str) -> Result<u32> {
        self.flash.resolve(&clip.into())
    }
}

/// The names an edit has to do with, those people know it by first. `before`
/// are the edits the movie got before this one.
fn touches(view: &View<'_>, before: &[Edit], edit: &Edit) -> Result<Vec<Touch>> {
    let mut out = Vec::new();
    let mut add = |name: String, way: Way| out.push(Touch { name, way });
    let named = |at: &At| -> Result<Option<String>> {
        Ok(match at.name.is_empty() {
            true => None,
            false => Some(format!("`{}`", view.of(view.clip(&at.clip)?, &at.name))),
        })
    };
    match edit {
        Edit::Clip { export, at, .. } => {
            if let Some(name) = at.as_ref().map(&named).transpose()?.flatten() {
                add(name, Way::Adds);
            }
            if !export.is_empty() {
                add(format!("`{export}`"), Way::Adds);
            }
        }
        Edit::Text { at, .. }
        | Edit::Picture { at, .. }
        | Edit::Box { at, .. }
        | Edit::Place { at, .. } => {
            if let Some(name) = named(at)? {
                add(name, Way::Adds);
            }
        }
        Edit::Move {
            clip,
            what,
            frame,
            x,
            y,
            scale_x,
            scale_y,
        } => {
            let name = view.instance(view.clip(clip)?, what);
            let from = match frame {
                1 => String::new(),
                n => format!(" from frame {n}"),
            };
            for (field, value) in [("x", x), ("y", y), ("width", scale_x), ("height", scale_y)] {
                if let Some(value) = value {
                    add(
                        format!("{name}, {field}{from}"),
                        Way::Sets(value.to_string()),
                    );
                }
            }
        }
        Edit::Remove { clip, what } => {
            add(view.instance(view.clip(clip)?, what), Way::Removes);
        }
        Edit::SetText {
            what,
            text,
            size,
            font,
            height,
            colour,
            align,
            wrap,
        } => {
            let name = view.character(view.flash.resolve_any(&what.as_str().into())?);
            let fields = [
                ("text", text.clone()),
                ("size", size.map(|s| format!("{s:?}"))),
                ("font", font.clone()),
                ("height of letters", height.map(|h| h.to_string())),
                ("colour", colour.as_ref().map(|c| c.to_uppercase())),
                ("align", align.map(|a| format!("{a:?}"))),
                ("wrap", wrap.map(|w| w.to_string())),
            ];
            for (field, value) in fields {
                if let Some(value) = value {
                    add(format!("{name}, {field}"), Way::Sets(value));
                }
            }
        }
        Edit::Frames { .. } => {}
        Edit::Label { clip, name, .. } => {
            let within = view.within(view.clip(clip)?);
            add(format!("frame `{name}`{within}"), Way::Adds);
        }
        Edit::Script { clip, code, .. } => {
            let clip = view.clip(clip)?;
            script_touches(&names(code), |name| view.of(clip, name), &mut add);
        }
        Edit::ReplaceScript {
            clip,
            frame,
            number,
            code,
        } => {
            let id = view.clip(clip)?;
            // Counted without the scripts edits put first.
            let first = scripts_first(view, before, id, *frame);
            add(
                format!(
                    "script {}{} of frame {frame}{}",
                    match *number > first {
                        true => "",
                        false => "added ",
                    },
                    number
                        .checked_sub(first)
                        .filter(|n| *n > 0)
                        .unwrap_or(*number),
                    view.within(id)
                ),
                Way::Sets(code.clone()),
            );
        }
    }
    Ok(out)
}

fn script_touches(
    found: &Names,
    called: impl Fn(&str) -> String,
    add: &mut impl FnMut(String, Way),
) {
    for (list, text, item) in &found.items {
        let name = match list.as_str() {
            "dm_items" => format!("menu item {text:?}"),
            list => format!("item {text:?} of `{}`", called(list)),
        };
        add(name, Way::Lists(item.clone()));
    }
    for (path, value) in &found.set {
        match path.strip_prefix("mFileMap.") {
            Some(tag) => add(format!("screen `{tag}`"), Way::Adds),
            None => add(format!("`{}`", called(path)), Way::Sets(value.clone())),
        }
    }
    for name in &found.functions {
        add(format!("`{}`", called(name)), Way::Declares);
    }
    for (name, kept) in &found.variables {
        let way = if *kept { Way::Declares } else { Way::Passes };
        add(format!("`{}`", called(name)), way);
    }
}

/// How many scripts `edits` put before those a frame had.
fn scripts_first(view: &View<'_>, edits: &[Edit], id: u32, frame: u32) -> u32 {
    let count = (edits.iter())
        .filter(|e| match e {
            Edit::Script {
                clip,
                frame: f,
                first: true,
                ..
            } => *f == frame && view.clip(clip).is_ok_and(|c| c == id),
            _ => false,
        })
        .count();
    count as u32
}

/// Whether two names are one: the scripts of the game do not tell capital
/// letters from small ones.
fn one_name(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// Whether one of the names is that of a part of what the other names.
fn is_part(a: &str, b: &str) -> bool {
    let part = |whole: &str, part: &str| {
        let rest = part.get(whole.len()..);
        rest.is_some_and(|r| r.starts_with(", ")) && one_name(&part[..whole.len()], whole)
    };
    part(a, b) || part(b, a)
}

/// What becomes of `mine` where another mod has done `theirs`. `has` tells
/// whether the movie of the game itself declares a name.
fn meet(mine: &Touch, theirs: &Touch, has: &dyn Fn(&str) -> bool) -> Option<Meeting> {
    use Way::*;
    if !one_name(&mine.name, &theirs.name) {
        return match (&mine.way, &theirs.way) {
            (Removes, Sets(_)) if is_part(&mine.name, &theirs.name) => {
                Some(Meeting::Over("another mod changed it; it is taken out"))
            }
            _ => None,
        };
    }
    match (&mine.way, &theirs.way) {
        (Declares, Declares) => Some(match has(&mine.name) {
            true => Meeting::Over("another mod put its own in its place already"),
            false => Meeting::Clash,
        }),
        (Adds | Declares, Adds | Declares | Passes) | (Passes, Adds | Declares) => {
            Some(Meeting::Clash)
        }
        (Sets(a), Sets(b)) if a != b => {
            Some(Meeting::Over("another mod gave it another value already"))
        }
        (Lists(a), Lists(b)) if a != b => Some(Meeting::Over(
            "another mod has an item of this text that does something else; both are there",
        )),
        _ => None,
    }
}

// ---- numbers ----

/// The clips and characters an edit names.
fn references(edit: &mut Edit) -> Vec<&mut String> {
    match edit {
        Edit::Clip { at, .. } => at.iter_mut().map(|at| &mut at.clip).collect(),
        Edit::Text { at, .. } | Edit::Picture { at, .. } | Edit::Box { at, .. } => {
            vec![&mut at.clip]
        }
        Edit::Place { at, what, movie } => match movie {
            Some(_) => vec![&mut at.clip],
            None => vec![&mut at.clip, what],
        },
        Edit::SetText { what, .. } => vec![what],
        Edit::Move { clip, .. }
        | Edit::Remove { clip, .. }
        | Edit::Frames { clip, .. }
        | Edit::Label { clip, .. }
        | Edit::Script { clip, .. }
        | Edit::ReplaceScript { clip, .. } => vec![clip],
    }
}

/// The instance an edit names by its depth, and its clip.
fn depth_reference(edit: &mut Edit) -> Option<(&str, u32, &mut String)> {
    match edit {
        Edit::Move { clip, what, .. } | Edit::Remove { clip, what } => {
            let depth = what.strip_prefix('#')?.parse().ok()?;
            Some((clip, depth, what))
        }
        _ => None,
    }
}

/// The clip and the frame an edit names.
fn frame_reference(edit: &mut Edit) -> Option<(&str, Frame<'_>)> {
    match edit {
        Edit::Clip { at: Some(at), .. }
        | Edit::Text { at, .. }
        | Edit::Picture { at, .. }
        | Edit::Box { at, .. }
        | Edit::Place { at, .. } => Some((&at.clip, Frame::Long(&mut at.frame))),
        Edit::Move { clip, frame, .. }
        | Edit::Label { clip, frame, .. }
        | Edit::Script { clip, frame, .. }
        | Edit::ReplaceScript { clip, frame, .. } => Some((clip, Frame::Short(frame))),
        _ => None,
    }
}

enum Frame<'a> {
    Long(&'a mut usize),
    Short(&'a mut u32),
}

impl Frame<'_> {
    fn number(&self) -> usize {
        match self {
            Self::Long(n) => **n,
            Self::Short(n) => **n as usize,
        }
    }

    /// Frames an edit can name are no more than 1000.
    fn set(&mut self, frame: usize) {
        match self {
            Self::Long(n) => **n = frame,
            Self::Short(n) => **n = u32::try_from(frame).unwrap_or(u32::MAX),
        }
    }
}

/// The numbers the edits of a delta were given: those of the author and
/// those of the movie at hand.
#[derive(Debug, Clone, Default)]
struct Numbers {
    characters: HashMap<u32, u32>,
    /// By clip.
    depths: HashMap<(u32, u32), u32>,
    /// By clip: the frames it had before the first ones were added.
    frames: HashMap<u32, (u32, u32)>,
}

impl Numbers {
    /// Changes the numbers an edit names from the author's to those here.
    fn adapt(&self, flash: &Flash, edit: &mut Edit) -> Result<()> {
        for name in references(edit) {
            if let Ok(id) = name.trim().parse::<u32>()
                && let Some(now) = self.characters.get(&id)
            {
                *name = now.to_string();
            }
        }
        if !self.depths.is_empty()
            && let Some((clip, depth, what)) = depth_reference(edit)
            && let Some(now) = self.depths.get(&(flash.resolve(&clip.into())?, depth))
        {
            *what = format!("#{now}");
        }
        if !self.frames.is_empty()
            && let Some((clip, mut frame)) = frame_reference(edit)
            && let Some((was, is)) = self.frames.get(&flash.resolve(&clip.into())?)
            && frame.number() > *was as usize
        {
            frame.set(frame.number() - *was as usize + *is as usize);
        }
        Ok(())
    }

    /// Notes what `edit` was given: `author` in his file, `here` in this.
    fn note(&mut self, clip: Option<u32>, author: &Made, here: &Made) {
        if let (Some(was), Some(is)) = (author.character, here.character) {
            self.characters.insert(was, is);
        }
        if let (Some(clip), Some(was), Some(is)) = (clip, author.depth, here.depth) {
            self.depths.insert((clip, was), is);
        }
        if let (Some(clip), Some(was), Some(is)) = (clip, author.frames, here.frames) {
            self.frames.entry(clip).or_insert((was, is));
        }
    }
}

/// The clip whose depths or frames an edit adds to.
fn clip_of(flash: &Flash, edit: &Edit) -> Option<u32> {
    let clip = match edit {
        Edit::Clip { at, .. } => &at.as_ref()?.clip,
        Edit::Text { at, .. }
        | Edit::Picture { at, .. }
        | Edit::Box { at, .. }
        | Edit::Place { at, .. } => &at.clip,
        Edit::Frames { clip, .. } => clip,
        _ => return None,
    };
    flash.resolve(&clip.as_str().into()).ok()
}

// ---- applying ----

/// An edit another mod made before.
struct Other {
    edit: Edit,
    touches: Vec<Touch>,
}

/// What is known while the operations of one delta are applied.
#[derive(Default)]
pub(super) struct Movie {
    /// Read before the first edit.
    others: Option<Vec<Other>>,
    numbers: Numbers,
    base: Option<String>,
}

/// Why an operation is left out, and the name both mods gave.
struct Refusal {
    why: String,
    clash: Option<String>,
}

impl From<Error> for Refusal {
    fn from(error: Error) -> Self {
        let why = match error {
            Error::InvalidArgument(why) => why,
            other => other.to_string(),
        };
        Self { why, clash: None }
    }
}

/// Applies a run of operations `edits` that follow each other. An operation
/// that cannot be done is skipped, and the movie is as if it was not there.
pub(super) fn apply(
    file: &mut AptFile,
    state: &mut Movie,
    base: &[u8],
    run: &[(usize, &Op)],
    report: &mut Report,
) {
    let mut done: Vec<std::result::Result<Vec<(String, &'static str)>, Refusal>> = Vec::new();
    let opened = Flash::new(file.clone()).and_then(|flash| {
        if state.others.is_none() {
            state.others = Some(others(&flash)?);
        }
        Ok(flash)
    });
    let written = opened.and_then(|mut flash| {
        for (_, op) in run {
            let Op::Edits { edits, .. } = op else {
                continue;
            };
            let (before, numbers) = (flash.clone(), state.numbers.clone());
            let result = operation(&mut flash, state, base, op, edits);
            if result.is_err() {
                (flash, state.numbers) = (before, numbers);
            }
            done.push(result);
        }
        flash.file()
    });
    match written {
        Ok(changed) => {
            // Nothing done: the bytes stay as they were.
            if done.iter().any(std::result::Result::is_ok) {
                *file = changed;
            }
        }
        // A movie that does not read, or cannot be written.
        Err(error) => {
            done = (run.iter())
                .map(|_| {
                    Err(Refusal {
                        why: format!("the movie cannot be edited: {error}"),
                        clash: None,
                    })
                })
                .collect();
        }
    }
    for ((i, op), result) in run.iter().zip(done) {
        match result {
            Ok(over) => {
                let mut named = HashSet::new();
                for (name, why) in over {
                    if named.insert(name.clone()) {
                        report.conflict(*i, name, why);
                    }
                }
                report.applied();
            }
            Err(refusal) => {
                if let Some(name) = refusal.clash {
                    let why = "the other mod has it already and keeps it; this one is left out";
                    report.conflict(*i, name, why);
                }
                report.skip(*i, op.target(), refusal.why);
            }
        }
    }
}

/// The edits the movie has, with what they are about.
fn others(flash: &Flash) -> Result<Vec<Other>> {
    let view = View::new(flash)?;
    let journal = flash.journal();
    Ok((journal.iter().enumerate())
        .map(|(k, edit)| Other {
            edit: edit.clone(),
            // What it was about may be gone since.
            touches: touches(&view, &journal[..k], edit).unwrap_or_default(),
        })
        .collect())
}

/// What an edit is known by in the list `beside` of [`Op::Edits`].
fn digest(edit: &Edit) -> String {
    let mut text = sha(&serde_json::to_vec(edit).unwrap_or_default());
    text.truncate(16);
    text
}

/// Whether `edit` of `flash` is what `step` says.
fn same(flash: &Flash, edit: &Edit, step: &Step) -> bool {
    match (edit, &step.edit) {
        (
            Edit::Picture { at, image, size },
            Edit::Picture {
                at: my_at,
                size: my_size,
                ..
            },
        ) => (at, size) == (my_at, my_size) && step.pixels().ok() == kept_pixels(flash, image).ok(),
        (edit, mine) => edit == mine,
    }
}

fn operation(
    flash: &mut Flash,
    state: &mut Movie,
    base: &[u8],
    op: &Op,
    steps: &[Step],
) -> std::result::Result<Vec<(String, &'static str)>, Refusal> {
    let beside = match op {
        Op::Edits { beside, .. } => beside.as_slice(),
        _ => &[],
    };
    let Movie {
        others,
        numbers,
        base: known,
    } = state;
    // The edits of this delta come after them.
    let known_edits = others.as_ref().map_or(0, Vec::len);
    let others: Vec<&Other> = (others.iter().flatten())
        .filter(|o| beside.is_empty() || !beside.contains(&digest(&o.edit)))
        .collect();
    // All of it is there, from another mod or from this one.
    let mut left: Vec<&Other> = others.clone();
    let there = !steps.is_empty()
        && steps.iter().all(|step| {
            let at = left.iter().position(|o| same(flash, &o.edit, step));
            at.map(|at| left.remove(at)).is_some()
        });
    if there {
        return Ok(Vec::new());
    }
    let mut over = Vec::new();
    for step in steps {
        if let Some(needs) = &step.base
            && *needs != *known.get_or_insert_with(|| sha(base))
        {
            return Err(Refusal {
                why: "it names something by a number that another mod gave, which is right \
                      only in the file its author had"
                    .into(),
                clash: None,
            });
        }
        let mut edit = step.edit.clone();
        numbers.adapt(flash, &mut edit)?;
        let mine = {
            let view = View::new(flash)?;
            let mine = touches(
                &view,
                flash.journal().get(known_edits..).unwrap_or_default(),
                &edit,
            )?;
            for (mine, other) in (mine.iter())
                .flat_map(|t| others.iter().flat_map(|o| &o.touches).map(move |o| (t, o)))
            {
                match meet(mine, other, &|name| declared_before(&view, &others, name)) {
                    Some(Meeting::Clash) => {
                        return Err(Refusal {
                            why: format!("another mod has {} already", other.name),
                            clash: Some(other.name.clone()),
                        });
                    }
                    Some(Meeting::Over(why)) => over.push((other.name.clone(), why)),
                    None => {}
                }
            }
            mine
        };
        match one(flash, &others, step, edit, &mut over) {
            Ok(Some((clip, made))) => {
                if let Some(author) = &step.made {
                    numbers.note(clip, author, &made);
                }
            }
            Ok(None) => {}
            Err(error) => {
                // The edit may fail because of what another mod took away.
                let clash = (others.iter().flat_map(|o| &o.touches))
                    .find(|o| {
                        o.way == Way::Removes
                            && (mine.iter())
                                .any(|t| one_name(&t.name, &o.name) || is_part(&t.name, &o.name))
                    })
                    .map(|o| o.name.clone());
                return Err(Refusal {
                    clash,
                    ..error.into()
                });
            }
        }
    }
    Ok(over)
}

/// Makes one edit; `None` when the movie is so already.
fn one(
    flash: &mut Flash,
    others: &[&Other],
    step: &Step,
    mut edit: Edit,
    over: &mut Vec<(String, &'static str)>,
) -> Result<Option<(Option<u32>, Made)>> {
    let there = |edit: &Edit| others.iter().any(|o| o.edit == *edit);
    // Once is enough, twice is an error.
    if matches!(edit, Edit::Remove { .. } | Edit::Label { .. }) && there(&edit) {
        return Ok(None);
    }
    if matches!(edit, Edit::ReplaceScript { .. }) {
        let Some(found) = script_to_replace(flash, others, step, &edit)? else {
            return Ok(None);
        };
        if let Edit::ReplaceScript { number, .. } = &mut edit {
            *number = found;
        }
    }
    let clip = clip_of(flash, &edit);
    if let Some(name) = free_depth(flash, clip, &mut edit)? {
        over.push((name, "another mod is there already; it is drawn over it"));
    }
    let made = flash.apply(&edit, &mut |_| step.pixels())?;
    Ok(Some((clip, made)))
}

/// Which script of its frame an [`Edit::ReplaceScript`] replaces here: the
/// one its author replaced, or what another mod put in its place. `None`
/// when that is the very same script.
fn script_to_replace(
    flash: &Flash,
    others: &[&Other],
    step: &Step,
    edit: &Edit,
) -> Result<Option<u32>> {
    let Edit::ReplaceScript {
        clip,
        frame,
        number,
        ..
    } = edit
    else {
        return Ok(None);
    };
    let id = flash.resolve(&clip.as_str().into())?;
    let scripts: Vec<String> = (flash.scripts()?.into_iter())
        .filter(|s| s.clip == id && s.frame + 1 == *frame as usize)
        .map(|s| Ok(flash.script_text(s.code)?.text))
        .collect::<Result<_>>()?;
    let first = scripts_first(&View::new(flash)?, &edits_of(others), id, *frame);
    let wanted = number.saturating_add(first);
    let nearest = |is: &dyn Fn(&str) -> bool| {
        (1u32..)
            .zip(&scripts)
            .filter(|(_, text)| is(text))
            .map(|(number, _)| number)
            .min_by_key(|number| number.abs_diff(wanted))
    };
    let own = match &step.old {
        Some(old) => nearest(&|text| *old == sha(text.as_bytes())),
        None => (*number > 0 && wanted as usize <= scripts.len()).then_some(wanted),
    };
    if own.is_some() {
        return Ok(own);
    }
    if others.iter().any(|o| o.edit == *edit) {
        return Ok(None);
    }
    let theirs: Vec<String> = (others.iter())
        .filter_map(|o| match &o.edit {
            Edit::ReplaceScript {
                clip,
                frame: f,
                code,
                ..
            } if f == frame && flash.resolve(&clip.as_str().into()).ok() == Some(id) => {
                as_read(code).ok()
            }
            _ => None,
        })
        .collect();
    let found = nearest(&|text| theirs.iter().any(|t| t == text));
    found.map(Some).ok_or_else(|| {
        Error::InvalidArgument("the script it replaces is not the one its author had".into())
    })
}

/// The text a movie gives back for the script `code`.
fn as_read(code: &str) -> Result<String> {
    let mut flash = Flash::empty("a", 1)?;
    flash.add_script(0, 0, false, &compile(code)?)?;
    let at = flash.scripts()?.pop();
    let at = at.ok_or_else(|| Error::InvalidArgument("no script".into()))?;
    Ok(flash.script_text(at.code)?.text)
}

fn edits_of(others: &[&Other]) -> Vec<Edit> {
    others.iter().map(|o| o.edit.clone()).collect()
}

/// Whether a script of the movie that no other mod added declares `name`.
fn declared_before(view: &View<'_>, others: &[&Other], name: &str) -> bool {
    let count = |found: &Names, clip: u32| {
        let mut count = 0;
        script_touches(found, |n| view.of(clip, n), &mut |n, way| {
            count += usize::from(one_name(&n, name) && matches!(way, Way::Declares | Way::Passes));
        });
        count
    };
    let all: usize = (view.flash.scripts().unwrap_or_default().iter())
        .filter_map(|s| Some((s.clip, view.flash.script_text(s.code).ok()?.text)))
        .map(|(clip, text)| count(&names(&text), clip))
        .sum();
    let added: usize = (others.iter().flat_map(|o| &o.touches))
        .filter(|t| one_name(&t.name, name) && matches!(t.way, Way::Declares | Way::Passes))
        .count();
    all > added
}

/// Moves an edit that asks for a depth in use to the next free one; returns
/// the name of the place.
fn free_depth(flash: &Flash, clip: Option<u32>, edit: &mut Edit) -> Result<Option<String>> {
    let (Some(clip), Some(at)) = (clip, place_of(edit)) else {
        return Ok(None);
    };
    let Some(wanted) = at.depth else {
        return Ok(None);
    };
    let characters = flash.characters()?;
    let there = characters.get(clip as usize).and_then(Option::as_ref);
    let used: HashSet<u32> = (there.and_then(Character::frames).unwrap_or_default().iter())
        .flat_map(|f| &f.items)
        .filter_map(|i| match &i.kind {
            ItemKind::Place(p) => Some(p.depth),
            _ => None,
        })
        .collect();
    let Some(free) = (wanted..=u32::MAX).find(|d| !used.contains(d)) else {
        return Ok(None);
    };
    at.depth = Some(free);
    (free != wanted)
        .then(|| View::new(flash).map(|v| format!("depth {wanted}{}", v.within(clip))))
        .transpose()
}

fn place_of(edit: &mut Edit) -> Option<&mut At> {
    match edit {
        Edit::Clip { at, .. } => at.as_mut(),
        Edit::Text { at, .. }
        | Edit::Picture { at, .. }
        | Edit::Box { at, .. }
        | Edit::Place { at, .. } => Some(at),
        _ => None,
    }
}

// ---- finding the operations ----

/// The edits `new` got since `old`, which has their beginning; `None` when
/// there are none, or a movie does not read.
pub(super) fn since(old: &AptFile, new: &AptFile) -> Option<(Flash, Vec<Edit>)> {
    let (old, new) = (Flash::new(old.clone()).ok()?, Flash::new(new.clone()).ok()?);
    let edits = new.journal().strip_prefix(old.journal())?.to_vec();
    (!edits.is_empty()).then_some((new, edits))
}

/// An edit as it is found, before the operations are made of them.
pub(super) struct Found {
    step: Step,
    touches: Vec<Touch>,
    /// What it brings into the movie: names and the numbers of characters
    /// (`#5`), depths (`2/#7`) and frames (`2/frames`).
    brings: HashSet<String>,
    /// What it speaks of, in the same words.
    speaks: HashSet<String>,
    /// Whether it names something by a number another mod may move.
    numbered: bool,
    /// Digests of the edits of the author's base it meets.
    beside: Vec<String>,
}

/// Finds the edits one after another.
pub(super) struct Finder<'a> {
    new: &'a Flash,
    base: String,
    others: Vec<Other>,
    /// Characters the base got from other mods: a number from here on may be
    /// one of them.
    unsure: Option<u32>,
    found: Vec<Found>,
}

impl<'a> Finder<'a> {
    pub fn new(base: &AptFile, new: &'a Flash) -> Result<Self> {
        let flash = Flash::new(base.clone())?;
        // At most: a text may bring its font, an import may be there.
        let added = (flash.journal().iter())
            .map(|e| match e {
                Edit::Text { .. } => 2,
                Edit::Clip { .. } | Edit::Picture { .. } | Edit::Box { .. } => 1,
                Edit::Place { movie, .. } => u32::from(movie.is_some()),
                _ => 0,
            })
            .sum::<u32>();
        Ok(Self {
            new,
            base: sha(&base.to_bytes()?),
            others: others(&flash)?,
            unsure: (!flash.journal().is_empty())
                .then_some((flash.character_count()? as u32).saturating_sub(added)),
            found: Vec::new(),
        })
    }

    pub fn len(&self) -> usize {
        self.found.len()
    }

    /// Makes `edit` in `flash`, as its author did, and remembers it.
    pub fn take(&mut self, flash: &mut Flash, edit: &Edit) -> Result<()> {
        let mut step = Step {
            edit: edit.clone(),
            picture: None,
            made: None,
            old: None,
            base: None,
        };
        if let Edit::Picture { image, .. } = &mut step.edit {
            let pixels = kept_pixels(self.new, image)?;
            step.picture = Some(Picture {
                width: pixels.width,
                height: pixels.height,
                data: Hex(pixels.data),
            });
            *image = "#".into();
        }
        let mut speaks = HashSet::new();
        let mut brings = HashSet::new();
        let mut unsure = false;
        let mut numbered = false;
        let mut view = View::new(flash)?;
        // A clip without a name is called by what made it: its number is one
        // another mod may give as well.
        for made in self.found.iter().map(|f| &f.step) {
            if let Some(id) = made.made.and_then(|m| m.character) {
                let called = || format!("new {}", &digest(&made.edit)[..4]);
                view.names.entry(id).or_insert_with(called);
            }
        }
        let touched = touches(&view, flash.journal(), edit)?;
        match edit {
            Edit::Clip { export, .. } => brings.extend([export.clone()]),
            Edit::Label { name, .. } => brings.extend([name.clone()]),
            _ => {}
        }
        brings.extend(place_of(&mut edit.clone()).map(|at| at.name.clone()));
        let mut named = step.edit.clone();
        for name in references(&mut named) {
            match name.trim().parse::<u32>() {
                Ok(id) => {
                    numbered = true;
                    speaks.insert(format!("#{id}"));
                    unsure |= self.unsure.is_some_and(|from| id >= from)
                        && !self.brought(&format!("#{id}"));
                }
                Err(_) => speaks.extend(name.split('.').map(str::to_owned)),
            }
        }
        let depth = depth_reference(&mut named)
            .map(|(clip, depth, what)| (clip.to_owned(), depth, std::mem::take(what)));
        if let Some((clip, depth, _)) = depth {
            let key = format!("{}/#{depth}", view.clip(&clip)?);
            unsure |= !self.brought(&key) && self.others_in(&view, view.clip(&clip)?);
            speaks.insert(key);
            numbered = true;
        } else if let Edit::Move { what, .. } | Edit::Remove { what, .. } = &named {
            speaks.insert(what.clone());
        }
        if let Some((clip, frame)) = frame_reference(&mut named) {
            let number = frame.number();
            let id = view.clip(clip)?;
            let key = format!("{id}/frames");
            let before = (self.found.iter()).find_map(|f| {
                (f.brings.contains(&key)).then(|| f.step.made.and_then(|m| m.frames))?
            });
            match before {
                Some(before) if number > before as usize => {
                    numbered = true;
                    speaks.insert(key);
                }
                _ => {
                    unsure |= number > 1
                        && self.others.iter().any(|o| {
                            matches!(&o.edit, Edit::Frames { clip, .. }
                                if view.clip(clip).is_ok_and(|c| c == id))
                        });
                }
            }
        }
        if let Some(code) = code_of(edit) {
            let found = names(code);
            brings.extend(found.functions);
            brings.extend(found.variables.into_iter().filter(|v| v.1).map(|v| v.0));
            speaks.extend(found.words);
        }
        if let Edit::Text { variable, .. } = edit {
            speaks.extend(variable.split('.').map(str::to_owned));
        }
        brings.remove("");
        speaks.remove("");
        brings = brings.iter().map(|n| n.to_ascii_lowercase()).collect();
        speaks = speaks.iter().map(|n| n.to_ascii_lowercase()).collect();
        if let Edit::ReplaceScript {
            clip,
            frame,
            number,
            ..
        } = edit
        {
            let id = view.clip(clip)?;
            let script = (flash.scripts()?.into_iter())
                .filter(|s| s.clip == id && s.frame + 1 == *frame as usize)
                .nth((*number as usize).wrapping_sub(1));
            if let Some(script) = script {
                step.old = Some(sha(flash.script_text(script.code)?.text.as_bytes()));
            }
        }
        let beside = (self.others.iter())
            .filter(|o| {
                o.edit == *edit
                    || same(self.new, &o.edit, &step)
                    || (touched.iter())
                        .any(|t| (o.touches.iter()).any(|o| meet(t, o, &|_| false).is_some()))
            })
            .map(|o| digest(&o.edit))
            .collect();
        if unsure {
            step.base = Some(self.base.clone());
        }
        let clip = clip_of(flash, edit);
        let new = self.new;
        let made = flash.apply(edit, &mut |name| kept_pixels(new, name))?;
        let placed = matches!(edit, Edit::Place { .. });
        if let Some(id) = made.character.filter(|_| !placed) {
            brings.insert(format!("#{id}"));
        }
        if let (Some(clip), Some(depth)) = (clip, made.depth) {
            brings.insert(format!("{clip}/#{depth}"));
        }
        if let (Some(clip), Some(_)) = (clip, made.frames) {
            brings.insert(format!("{clip}/frames"));
        }
        step.made = Some(made);
        self.found.push(Found {
            step,
            touches: touched,
            brings,
            speaks,
            numbered,
            beside,
        });
        Ok(())
    }

    fn brought(&self, key: &str) -> bool {
        self.found.iter().any(|f| f.brings.contains(key))
    }

    /// Whether another mod put something into `clip`.
    fn others_in(&self, view: &View<'_>, clip: u32) -> bool {
        self.others.iter().any(|o| {
            place_of(&mut o.edit.clone())
                .is_some_and(|at| view.clip(&at.clip).is_ok_and(|c| c == clip))
        })
    }

    /// The edits as operations: those of one run stand together in `runs`,
    /// each `(from, to)`.
    pub fn operations(mut self, runs: &[(usize, usize)]) -> Vec<Vec<Op>> {
        // Numbers are of use only where one is named.
        let numbered = self.found.iter().any(|f| f.numbered);
        for found in self.found.iter_mut().filter(|_| !numbered) {
            found.step.made = None;
        }
        let runs = runs.iter().map(|&(from, to)| {
            let part = &self.found[from..to];
            groups(part)
                .into_iter()
                .map(|(from, to)| group(&part[from..to]))
                .collect()
        });
        runs.collect()
    }
}

/// The runs of edits that need each other: an operation is one of them.
/// Their order is kept, so what stands between two is with them.
fn groups(found: &[Found]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (k, new) in found.iter().enumerate() {
        let needs = |old: &Found| {
            !old.brings.is_disjoint(&new.speaks) || !new.brings.is_disjoint(&old.speaks)
        };
        let first = found[..k].iter().position(needs).unwrap_or(k);
        while out.last().is_some_and(|(_, to)| *to > first) {
            out.pop();
        }
        let from = out.last().map_or(0, |(_, to)| *to);
        out.push((from, k + 1));
    }
    out
}

fn group(found: &[Found]) -> Op {
    let (mut names, mut beside) = (Vec::new(), Vec::new());
    for touch in found.iter().flat_map(|f| &f.touches) {
        if touch.way != Way::Passes && !names.contains(&touch.name) {
            names.push(touch.name.clone());
        }
    }
    for digest in found.iter().flat_map(|f| &f.beside) {
        if !beside.contains(digest) {
            beside.push(digest.clone());
        }
    }
    if names.is_empty() {
        names.push(describe(&found[0].step.edit));
    }
    Op::Edits {
        names,
        edits: found.iter().map(|f| f.step.clone()).collect(),
        beside,
    }
}

/// An edit without a name, told from others like it.
fn describe(edit: &Edit) -> String {
    let short = &digest(edit)[..4];
    let of = |clip: &str| match clip {
        "root" | "" | "0" => String::new(),
        clip => format!(" of `{clip}`"),
    };
    match edit {
        Edit::Clip { at, .. } => {
            format!(
                "new clip {short}{}",
                of(at.as_ref().map_or("", |a| &a.clip))
            )
        }
        Edit::Text { at, text, .. } => format!("new text {text:?} {short}{}", of(&at.clip)),
        Edit::Picture { at, .. } => format!("new picture {short}{}", of(&at.clip)),
        Edit::Box { at, .. } => format!("new box {short}{}", of(&at.clip)),
        Edit::Place { at, what, .. } => format!("one more `{what}` {short}{}", of(&at.clip)),
        Edit::Frames { clip, add } => format!("{add} more frame(s) {short}{}", of(clip)),
        Edit::Script { clip, frame, .. } => {
            format!("new script {short} in frame {frame}{}", of(clip))
        }
        _ => format!("edit {short}"),
    }
}

#[cfg(test)]
#[path = "edits_tests.rs"]
mod tests;
