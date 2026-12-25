//! What is wrong with a movie: pictures, frames, clips and movies it names
//! that are not there, letters no font draws, texts longer than their
//! fields, variables of the program that do not exist.

use std::collections::{BTreeMap, BTreeSet};

use super::render::{Library, font_file, without_marks};
use super::*;
use crate::resource::flash::Text;

/// One thing that is wrong.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct Problem {
    /// The game stops or shows nothing; else it only looks wrong.
    pub error: bool,
    pub what: String,
}

/// Prefixes of the variables of the program the movies of the game write
/// (`extern.hudd_ac`), besides those of the screens.
const PROGRAM_TAGS: [&str; 5] = ["base", "curs", "finf", "va3d", "vinf"];

/// Usual methods of ActionScript whose names the program does not have: a call
/// does nothing and says nothing. Seen in the game for `push`.
const ABSENT_METHODS: [&str; 20] = [
    "push",
    "shift",
    "unshift",
    "splice",
    "slice",
    "toString",
    "substring",
    "substr",
    "indexOf",
    "lastIndexOf",
    "charAt",
    "charCodeAt",
    "fromCharCode",
    "split",
    "toUpperCase",
    "toLowerCase",
    "round",
    "localToGlobal",
    "hasOwnProperty",
    "getTimer",
];

/// Everything wrong with `flash`, a movie of `stream`.
pub fn problems(lib: &Library, stream: &str, flash: &Flash) -> Result<Vec<Problem>> {
    let mut out = Vec::new();
    let mut say = |error: bool, what: String| {
        let problem = Problem { error, what };
        if !out.contains(&problem) {
            out.push(problem);
        }
    };
    if let Err(e) = flash.verify() {
        say(true, format!("the game would not load the movie: {e}"));
    }
    let characters = flash.characters()?;
    let textures = flash.file.textures()?.len() as u32;
    let imports = flash.imports()?;
    for import in &imports {
        match lib.movie(stream, &import.movie) {
            None => say(
                true,
                format!(
                    "there is no movie `{}` to take `{}` from",
                    import.movie, import.name
                ),
            ),
            Some(from) if !from.exports()?.iter().any(|e| e.name == import.name) => say(
                true,
                format!("the movie `{}` has no `{}`", import.movie, import.name),
            ),
            _ => {}
        }
    }
    let mut labels: BTreeSet<String> = BTreeSet::new();
    let mut names: BTreeSet<String> = imports.iter().map(|i| i.name.clone()).collect();
    names.extend(flash.exports()?.into_iter().map(|e| e.name));
    let from: BTreeSet<&str> = imports.iter().map(|i| i.movie.as_str()).collect();
    let mut sources = vec![characters.clone()];
    for title in from {
        if let Some(other) = lib.movie(stream, title) {
            sources.push(other.characters()?);
        }
    }
    for frames in sources
        .iter()
        .flatten()
        .flatten()
        .filter_map(Character::frames)
    {
        labels.extend(frames.iter().filter_map(|f| f.label()).map(str::to_owned));
    }
    // What stands in the clips, by its name in small letters.
    let mut placed: BTreeMap<(u32, String), &str> = BTreeMap::new();
    for character in characters.iter().flatten() {
        match &character.kind {
            Kind::Shape { geometry, .. } => {
                for mesh in flash.geometry(*geometry)? {
                    if let Some(number) = mesh.texture.filter(|n| *n > textures) {
                        say(
                            true,
                            format!(
                                "shape {} shows picture {number}, the movie has {textures}",
                                character.id
                            ),
                        );
                    }
                }
            }
            Kind::Text(text) => text_problems(lib, stream, flash, character.id, text, &mut say),
            _ => {}
        }
        for (number, frame) in character.frames().unwrap_or_default().iter().enumerate() {
            for item in &frame.items {
                if let ItemKind::Place(p) = &item.kind
                    && !p.name.is_empty()
                {
                    placed.insert((character.id, p.name.to_lowercase()), &p.name);
                }
                if let ItemKind::Place(p) = &item.kind
                    && let Some(id) = p.character
                    && !matches!(characters.get(id as usize), Some(Some(_)))
                {
                    say(
                        true,
                        format!(
                            "frame {} of clip {} shows character {id}, which is not there",
                            number + 1,
                            character.id
                        ),
                    );
                }
            }
        }
    }
    let screens = lib
        .movie(stream, "basescreen")
        .map(|base| recipes::screen_tags(&base).unwrap_or_default())
        .unwrap_or_default();
    for script in flash.scripts()? {
        let text = flash.script_text(script.code)?.text;
        let place = format!("clip {}, frame {}", script.clip, script.frame + 1);
        for call in ["gotoAndPlay(\"", "gotoAndStop(\""] {
            for (own, label) in literals(&text, call) {
                let known = labels.contains(label) || (!own && lib.has_label(label));
                if !known && label.parse::<u32>().is_err() {
                    say(
                        false,
                        format!(
                            "a script ({place}) goes to the frame `{label}`: no clip here has it"
                        ),
                    );
                }
            }
        }
        for (own, name) in literals(&text, "attachMovie(\"") {
            if !names.contains(name) && (own || !lib.has_export(name)) {
                say(
                    true,
                    format!(
                        "a script ({place}) attaches `{name}`, which the movie neither \
                         exports nor imports"
                    ),
                );
            }
        }
        for (at, _) in text.match_indices("function ") {
            let name: String = (text[at + 9..].chars())
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if script.event.is_none()
                && let Some(taken) = placed.get(&(script.clip, name.to_lowercase()))
            {
                say(
                    true,
                    format!(
                        "the function `{name}` ({place}) and `{taken}` on the clip have one \
                         name, as capital letters do not count: calls do nothing"
                    ),
                );
            }
        }
        for name in ABSENT_METHODS {
            if text.contains(&format!(".{name}(")) && !text.contains(&format!("function {name}(")) {
                say(
                    false,
                    format!(
                        "a script ({place}) calls `{name}`, which the scripts of the game do \
                         not have: nothing would happen"
                    ),
                );
            }
        }
        for (at, _) in text.match_indices("extern.") {
            let rest = &text[at + 7..];
            let name: String = (rest.chars())
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            let after = rest[name.len()..].trim_start();
            if !after.starts_with('=') || after.starts_with("==") || screens.is_empty() {
                continue;
            }
            let tag = name.split('_').next().unwrap_or_default();
            if !screens.iter().any(|t| t == tag) && !PROGRAM_TAGS.contains(&tag) {
                say(
                    true,
                    format!(
                        "a script ({place}) writes `extern.{name}`: no screen has the tag \
                         `{tag}`, and the game stops on it"
                    ),
                );
            }
        }
    }
    Ok(out)
}

/// The whole texts given to `call`, and whether it is called for a clip of
/// this movie for certain: on nothing or on `this`. A text that is only the
/// beginning of a name (`"level_" + n`) is left out.
fn literals<'t>(text: &'t str, call: &'t str) -> impl Iterator<Item = (bool, &'t str)> {
    (text.match_indices(call)).filter_map(move |(at, _)| {
        let (name, after) = text[at + call.len()..].split_once('"')?;
        let before = text[..at].trim_end();
        let own = !before.ends_with('.') || before.ends_with("this.");
        after
            .trim_start()
            .starts_with([',', ')'])
            .then_some((own, name))
    })
}

fn text_problems(
    lib: &Library,
    stream: &str,
    flash: &Flash,
    id: u32,
    text: &Text,
    say: &mut dyn FnMut(bool, String),
) {
    let Some(name) = lib.font_name(stream, flash, text.font) else {
        return say(true, format!("text {id} has no font"));
    };
    let string = text.text.strip_prefix('$');
    if let Some(string) = string
        && !lib.words.is_empty()
        && !string.contains(['{', ' '])
        && !lib.words.has(string)
    {
        say(
            false,
            format!("text {id} shows `${string}`, no string table has it"),
        );
        return;
    }
    // A game without this font file, or one that cannot be read.
    let Some(face) = lib.faces.get(&font_file(&name)) else {
        return;
    };
    let shown = without_marks(&lib.words.show(&text.text));
    let mut missing: Vec<char> = (shown.chars())
        .filter(|c| !c.is_whitespace() && !c.is_control() && !face.font.covers(*c))
        .collect();
    missing.sort_unstable();
    missing.dedup();
    if !missing.is_empty() {
        say(
            false,
            format!(
                "the font {name} does not draw {} of text {id}",
                missing
                    .iter()
                    .map(|c| format!("`{c}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    let [left, top, right, bottom] = text.bounds;
    let lines = face.lines(&shown, text.height, right - left, text.wrap);
    let widest = (lines.iter())
        .map(|l| face.width(l, text.height))
        .fold(0.0, f32::max);
    // The letters may touch the edge: the fields of the game do.
    if widest > (right - left) * 1.05 {
        say(
            false,
            format!(
                "text {id} is {widest:.0} wide, its field {:.0}: {shown:?} is cut",
                right - left
            ),
        );
    }
    let high = lines.len() as f32 * face.line_height(text.height);
    if lines.len() > 1 && high > (bottom - top) * 1.1 {
        say(
            false,
            format!(
                "text {id} is {} lines, {high:.0} high, its field {:.0}",
                lines.len(),
                bottom - top
            ),
        );
    }
}

/// What an edit brought: the problems of `data` that `original`, the data the
/// game has, does not have.
pub fn of_data(lib: &Library, stream: &str, data: &[u8], original: Option<&[u8]>) -> Vec<Problem> {
    let all = |data: &[u8]| Flash::parse(data).and_then(|f| problems(lib, stream, &f));
    let mut found = match all(data) {
        Ok(found) => found,
        Err(e) => {
            return vec![Problem {
                error: true,
                what: format!("the interface file cannot be read: {e}"),
            }];
        }
    };
    if let Some(had) = original.and_then(|o| all(o).ok()) {
        found.retain(|p| !had.contains(p));
    }
    found
}
