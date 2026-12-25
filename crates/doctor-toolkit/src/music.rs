//! Music and radio of the game.
//!
//! What plays is chosen by Lua scripts of `gf2/globals_global`: the logic is
//! in one script (`mus_radio_car`), the lists of recordings are tables of
//! another for each city (`mus_radio_car_content_mia`). A track of a list is
//! `{ "corazon", 180950 }`: the name of a streamed sound (`corazon.exa` in
//! the banks `smb`) and its length in milliseconds. The script starts the
//! next song when that time is over, so a replaced or a new recording
//! changes the script too. This module reads the lists and changes them: the
//! script is decompiled, the tables are edited in its text, and it is
//! compiled again; the rest of the script stays byte for byte.

use serde::{Deserialize, Serialize};

use crate::game::GameInstance;
use crate::level::edit::as_one;
use crate::resource::lua::{self, Chunk, TYPE_LUA};
use crate::sound_import::{
    Note, Prepared, SoundOptions, SoundReport, Source, check_sound, import_sound,
};
use crate::stream_bank::{self, Defaults, StreamBanks, Wanted, stem};
use crate::voice::{GLOBAL_STREAM, locate_kept};
use crate::workspace::{ResourceEdit, StorageChoice, Workspace};
use crate::{Error, Result};

fn invalid<T>(text: impl Into<String>) -> Result<T> {
    Err(Error::InvalidArgument(text.into()))
}

// ---------------------------------------------------------------- tables

/// A value of a table constructor, with its place in the text.
#[derive(Debug, Clone, PartialEq)]
struct Node {
    /// Bytes of the text.
    span: (usize, usize),
    value: Item,
}

#[derive(Debug, Clone, PartialEq)]
enum Item {
    Text(String),
    Number(f64),
    Table(Vec<(Option<String>, Node)>),
    /// `nil`, `true`, a name.
    Other(String),
}

impl Node {
    fn fields(&self) -> &[(Option<String>, Node)] {
        match &self.value {
            Item::Table(items) => items,
            _ => &[],
        }
    }

    /// The items without a key, in their order.
    fn list(&self) -> impl Iterator<Item = &Node> {
        self.fields()
            .iter()
            .filter(|(k, _)| k.is_none())
            .map(|(_, n)| n)
    }

    fn field(&self, name: &str) -> Option<&Node> {
        self.fields()
            .iter()
            .find(|(k, _)| k.as_deref() == Some(name))
            .map(|(_, n)| n)
    }

    fn text(&self) -> Option<&str> {
        match &self.value {
            Item::Text(t) => Some(t),
            _ => None,
        }
    }

    fn number(&self) -> Option<f64> {
        match self.value {
            Item::Number(n) => Some(n),
            _ => None,
        }
    }
}

/// Reads table constructors of constants out of the text of a script.
struct Reader<'a> {
    text: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn space(&mut self) {
        loop {
            while self.text.get(self.at).is_some_and(u8::is_ascii_whitespace) {
                self.at += 1;
            }
            if self.text[self.at.min(self.text.len())..].starts_with(b"--") {
                while self.text.get(self.at).is_some_and(|&c| c != b'\n') {
                    self.at += 1;
                }
            } else {
                return;
            }
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.space();
        self.text.get(self.at).copied()
    }

    fn word(&mut self) -> Option<&str> {
        let from = self.at;
        while (self.text.get(self.at)).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_') {
            self.at += 1;
        }
        let word = std::str::from_utf8(&self.text[from..self.at]).ok()?;
        (!word.is_empty()).then_some(word)
    }

    /// One value; `None` when it is not a constant or a table of them.
    fn value(&mut self) -> Option<Node> {
        let first = self.peek()?;
        let from = self.at;
        let value = match first {
            b'{' => {
                self.at += 1;
                let mut items = Vec::new();
                loop {
                    match self.peek()? {
                        b'}' => {
                            self.at += 1;
                            break;
                        }
                        b',' | b';' => self.at += 1,
                        c if c.is_ascii_alphabetic() || c == b'_' => {
                            let start = self.at;
                            let word = self.word()?.to_owned();
                            if self.peek()? == b'=' {
                                self.at += 1;
                                items.push((Some(word), self.value()?));
                            } else {
                                self.at = start;
                                items.push((None, self.value()?));
                            }
                        }
                        b'[' => {
                            self.at += 1;
                            let key = self.value()?;
                            if self.peek()? != b']' {
                                return None;
                            }
                            self.at += 1;
                            if self.peek()? != b'=' {
                                return None;
                            }
                            self.at += 1;
                            let key = key.text()?.to_owned();
                            items.push((Some(key), self.value()?));
                        }
                        _ => items.push((None, self.value()?)),
                    }
                }
                Item::Table(items)
            }
            b'"' => {
                self.at += 1;
                let mut out = Vec::new();
                loop {
                    let c = *self.text.get(self.at)?;
                    self.at += 1;
                    match c {
                        b'"' => break,
                        // Names of sounds and cues have no escapes.
                        b'\\' => return None,
                        c => out.push(c),
                    }
                }
                Item::Text(String::from_utf8(out).ok()?)
            }
            b'-' | b'.' | b'0'..=b'9' => {
                self.at += 1;
                while (self.text.get(self.at)).is_some_and(|c| {
                    c.is_ascii_digit()
                        || *c == b'.'
                        || *c == b'e'
                        || (matches!(c, b'+' | b'-') && self.text[self.at - 1] == b'e')
                }) {
                    self.at += 1;
                }
                let word = std::str::from_utf8(&self.text[from..self.at]).ok()?;
                Item::Number(word.parse().ok()?)
            }
            _ => {
                let word = self.word()?.to_owned();
                if word == "function" || matches!(self.peek(), Some(b'(' | b'.' | b'[')) {
                    return None;
                }
                Item::Other(word)
            }
        };
        let to = self.at;
        // `a .. b`, `a * b`: not a constant.
        let node = Node {
            span: (from, to),
            value,
        };
        match self.peek() {
            Some(b'+' | b'-' | b'*' | b'/' | b'.' | b'^') => None,
            _ => {
                self.at = to;
                Some(node)
            }
        }
    }
}

/// `name = { … }` at the start of a line, outside functions.
fn globals(text: &str) -> Vec<(String, Node)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let start = at;
        at += line.len();
        let Some(name) = line.split([' ', '=']).next().filter(|n| {
            n.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        }) else {
            continue;
        };
        let mut reader = Reader {
            text: bytes,
            at: start + name.len(),
        };
        if reader.peek() != Some(b'=') {
            continue;
        }
        reader.at += 1;
        if reader.peek() == Some(b'{')
            && let Some(node) = reader.value()
        {
            out.push((name.to_owned(), node));
        }
    }
    out
}

/// A step into a table: a key or a position (from 1, without the keys).
#[derive(Debug, Clone, PartialEq)]
enum Step {
    Key(String),
    Index(usize),
}

fn path_text(name: &str, path: &[Step]) -> String {
    let mut out = name.to_owned();
    for step in path {
        match step {
            Step::Key(k) => {
                out.push('.');
                out.push_str(k);
            }
            Step::Index(n) => out.push_str(&format!("[{n}]")),
        }
    }
    out
}

// ---------------------------------------------------------------- scripts

/// A script with tables of music, as the workspace has it.
struct Script {
    stream: usize,
    resource: usize,
    /// `mus_radio_car_content_mia`.
    name: String,
    chunk_name: Vec<u8>,
    text: String,
}

impl Script {
    fn load_all(game: &GameInstance, ws: &Workspace) -> Result<Vec<Self>> {
        let global = game.find_stream(GLOBAL_STREAM);
        let mut out = Vec::new();
        for (_, stream, resource) in locate_kept(game, ws, &[TYPE_LUA]) {
            if Some(stream) != global {
                continue;
            }
            out.extend(Self::read(
                &ws.current_data(game, stream, resource)?,
                stream,
                resource,
            ));
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    /// The script with `text` instead of its own.
    fn edit(&self) -> Result<ResourceEdit> {
        let data = lua::compile_for_game(self.text.as_bytes(), &self.chunk_name)?;
        Ok(ResourceEdit {
            index: self.resource,
            data,
            storage: StorageChoice::Keep,
        })
    }

    /// Script data of `stream`#`resource` that has tables of music.
    fn read(data: &[u8], stream: usize, resource: usize) -> Option<Self> {
        let chunk = Chunk::parse(data).ok()?;
        let source = chunk.source();
        let name = lua::file_name(&source).trim_end_matches(".lua").to_owned();
        if !name.starts_with("mus_") {
            return None;
        }
        let decompiled = lua::decompile(&chunk);
        decompiled.errors.is_empty().then(|| Self {
            stream,
            resource,
            name,
            chunk_name: chunk.main.source.clone().unwrap_or_default(),
            text: decompiled.source,
        })
    }

    fn replace(&mut self, span: (usize, usize), with: &str) {
        self.text.replace_range(span.0..span.1, with);
    }

    /// Every list of tracks: its path and the table.
    fn lists(&self) -> Vec<(String, Vec<Step>, Node)> {
        let mut out = Vec::new();
        for (name, node) in globals(&self.text) {
            walk(&node, &mut Vec::new(), &mut |path, table| {
                out.push((name.clone(), path.to_vec(), table.clone()));
            });
        }
        out
    }

    /// `cueMarkerList[title]`.
    fn markers(&self, title: &str) -> Option<Node> {
        globals(&self.text)
            .into_iter()
            .find(|(n, _)| n == "cueMarkerList")?
            .1
            .field(title)
            .cloned()
    }
}

/// `{ "name", milliseconds, … }`.
fn track_of(node: &Node) -> Option<(&str, f64, Option<f64>)> {
    let mut items = node.list();
    let name = items.next()?.text()?;
    let ms = items.next()?.number()?;
    Some((name, ms, items.next().and_then(Node::number)))
}

fn walk(node: &Node, path: &mut Vec<Step>, found: &mut impl FnMut(&[Step], &Node)) {
    let tracks = node.list().count();
    if tracks > 0 && node.list().all(|n| track_of(n).is_some()) {
        found(path, node);
        return;
    }
    let mut n = 0;
    for (key, item) in node.fields() {
        let step = match key {
            Some(k) => Step::Key(k.clone()),
            None => {
                n += 1;
                Step::Index(n)
            }
        };
        path.push(step);
        walk(item, path, found);
        path.pop();
    }
}

// ---------------------------------------------------------------- the library

/// What a list of tracks is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ListKind {
    /// Songs of a station of the car radio.
    Radio,
    /// Advertisements of the radio.
    Ads,
    /// News of the radio.
    News,
    /// What the DJ of a station says.
    Dj,
    /// Music of buildings and clubs.
    Venue,
    /// Parts of the music of fights.
    Underscore,
    Other,
}

/// A recording of a list.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Track {
    /// Name of the streamed sound, without `.exa`.
    pub name: String,
    /// Its length as the script knows it.
    pub ms: u32,
    /// Volume, 1 when the list has none.
    pub volume: Option<f64>,
}

/// A list of recordings the game picks from.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TrackList {
    /// `mus_radio_car_content_mia:radioPlaylists[1].day[2]`.
    pub id: String,
    pub kind: ListKind,
    /// `cuba`, `mia`, `queens`; empty for the scripts of the whole game.
    pub city: String,
    /// Number of the radio station, from 1.
    pub station: Option<usize>,
    /// Call letters of the station, when it has a DJ.
    pub call: Option<String>,
    /// `day`, `night`, or the situation of the DJ's lines.
    pub part: Option<String>,
    pub tracks: Vec<Track>,
}

/// A piece of the music of fights: it names a sound and how it plays; the
/// places where the music may change are in `cueMarkerList`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Cue {
    /// `mus_underscore_content_mia:underscorePlaylist01[1].mood`.
    pub id: String,
    pub name: String,
    /// Number of places where the music may change, and its length.
    pub markers: Option<(usize, u32)>,
}

/// The music of the game as its scripts list it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Library {
    pub lists: Vec<TrackList>,
    pub cues: Vec<Cue>,
}

impl Library {
    pub fn list(&self, id: &str) -> Option<&TrackList> {
        self.lists.iter().find(|l| l.id.eq_ignore_ascii_case(id))
    }

    /// The lists with the recording `name`.
    pub fn lists_of(&self, name: &str) -> Vec<&TrackList> {
        self.lists
            .iter()
            .filter(|l| l.tracks.iter().any(|t| t.name.eq_ignore_ascii_case(name)))
            .collect()
    }
}

fn describe(script: &str, variable: &str, path: &[Step], call: Option<String>) -> TrackList {
    let kind = match variable {
        "radioPlaylists" => ListKind::Radio,
        "radioAds" => ListKind::Ads,
        "radioNews" => ListKind::News,
        "djLineSets" => ListKind::Dj,
        _ if script.contains("venue") => ListKind::Venue,
        _ if script.contains("underscore") => ListKind::Underscore,
        _ => ListKind::Other,
    };
    let city = ["cuba", "hav", "mia", "queens"]
        .into_iter()
        .find(|c| script.ends_with(&format!("_{c}")))
        .map_or("", |c| if c == "hav" { "cuba" } else { c });
    let (mut station, mut part) = (None, None);
    match (kind, path) {
        (ListKind::Radio, [Step::Index(n), Step::Key(p), ..]) => {
            (station, part) = (Some(*n), Some(p.clone()));
        }
        (ListKind::Dj, [Step::Key(_), Step::Key(p), ..]) => part = Some(p.clone()),
        _ => {}
    }
    TrackList {
        id: format!("{script}:{}", path_text(variable, path)),
        kind,
        city: city.to_owned(),
        station,
        call,
        part,
        tracks: Vec::new(),
    }
}

/// Reads the lists of music of the game with the changes of the workspace.
pub fn library(game: &GameInstance, ws: &Workspace) -> Result<Library> {
    Ok(read_library(&Script::load_all(game, ws)?))
}

/// Recordings an edited script lists that the original did not, for
/// [`crate::validate`]: the game is silent when no bank of streamed sounds
/// has one. Nothing for scripts that are not lists of music.
pub(crate) fn new_names(data: &[u8], original: Option<&[u8]>) -> Vec<String> {
    let names = |data: &[u8]| -> Vec<String> {
        let Some(script) = Script::read(data, 0, 0) else {
            return Vec::new();
        };
        let library = read_library(&[script]);
        let tracks = library.lists.into_iter().flat_map(|l| l.tracks);
        tracks
            .map(|t| t.name)
            .chain(library.cues.into_iter().map(|c| c.name))
            .collect()
    };
    let had = original.map(names).unwrap_or_default();
    let mut new = names(data);
    new.retain(|n| !had.contains(n));
    new.sort();
    new.dedup();
    new
}

fn read_library(scripts: &[Script]) -> Library {
    let mut out = Library {
        lists: Vec::new(),
        cues: Vec::new(),
    };
    for script in scripts {
        let tables = globals(&script.text);
        for (variable, path, table) in script.lists() {
            let call = match (variable.as_str(), path.first()) {
                ("radioPlaylists", Some(Step::Index(n))) => (tables.iter())
                    .find(|(name, _)| *name == variable)
                    .and_then(|(_, t)| t.list().nth(n - 1))
                    .and_then(|s| s.list().next())
                    .and_then(Node::text)
                    .filter(|c| *c != "undefined")
                    .map(str::to_owned),
                ("djLineSets", Some(Step::Key(k))) => Some(k.clone()),
                _ => None,
            };
            let mut list = describe(&script.name, &variable, &path, call);
            list.tracks = table
                .list()
                .filter_map(track_of)
                .map(|(name, ms, volume)| Track {
                    name: stem(name).to_owned(),
                    ms: ms.max(0.0) as u32,
                    volume,
                })
                .collect();
            out.lists.push(list);
        }
        // `mood = { "doubt", true, 1, 0, nil, 0.6 }`.
        for (variable, node) in &tables {
            cues(node, &mut Vec::new(), &mut |path, name| {
                out.cues.push(Cue {
                    id: format!("{}:{}", script.name, path_text(variable, path)),
                    name: name.to_owned(),
                    markers: script.markers(name).and_then(|m| {
                        let marks: Vec<f64> =
                            m.list().next()?.list().filter_map(Node::number).collect();
                        Some((marks.len(), *marks.last()? as u32))
                    }),
                });
            });
        }
    }
    out
}

fn cues(node: &Node, path: &mut Vec<Step>, found: &mut impl FnMut(&[Step], &str)) {
    let mut items = node.list();
    if let (Some(name), Some(Item::Other(flag))) = (
        items.next().and_then(Node::text),
        items.next().map(|n| &n.value),
    ) && (flag == "true" || flag == "false")
    {
        found(path, name);
        return;
    }
    let mut n = 0;
    for (key, item) in node.fields() {
        path.push(match key {
            Some(k) => Step::Key(k.clone()),
            None => {
                n += 1;
                Step::Index(n)
            }
        });
        cues(item, path, found);
        path.pop();
    }
}

// ---------------------------------------------------------------- changes

/// A recording for a sound of the music that is there.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct MusicReplace {
    /// Name of the recording (`corazon`; the lists of music name them).
    pub track: String,
    /// Where the music of a fight may change, milliseconds from its start.
    /// Without them the old places are moved in proportion to the new length.
    pub markers: Vec<u32>,
    #[serde(flatten)]
    pub sound: SoundOptions,
}

/// A new recording of a list.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct MusicAdd {
    /// The list (`mus_radio_car_content_mia:radioPlaylists[1].day[2]`).
    pub list: String,
    /// Name of the new sound: lower-case letters, digits and `_`, at most
    /// 35; or, without a file, of a recording the game has.
    pub name: String,
    /// Place in the list, from 1 [default: the end].
    pub place: Option<usize>,
    /// Volume, 1 is as recorded.
    pub volume: Option<f64>,
    #[serde(flatten)]
    pub sound: SoundOptions,
}

/// What a change of the music did.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MusicChange {
    /// Label of the operation.
    pub label: String,
    pub name: String,
    /// The file of the archives.
    pub entry: Option<String>,
    /// The lists and cues whose lengths were changed.
    pub lists: Vec<String>,
    pub sound: Option<SoundReport>,
    pub notes: Vec<Note>,
    /// What to know about the music.
    pub warnings: Vec<String>,
    /// What `apply` writes.
    pub streams: Vec<String>,
}

fn warn_short(kind: ListKind, seconds: f64) -> Option<String> {
    (kind == ListKind::Radio && seconds < 80.0).then(|| {
        format!(
            "{seconds:.0} s is short for the radio: the script starts a song in the middle, up to \
             70 s from its start, and a shorter one may begin past its end"
        )
    })
}

fn quoted(name: &str) -> String {
    format!("\"{name}\"")
}

/// Changes scripts, optionally with a new sound, as one operation.
fn record(
    game: &GameInstance,
    ws: &mut Workspace,
    scripts: &[&Script],
    sound: Option<&stream_bank::NewStreamSound>,
    label: &str,
) -> Result<Vec<String>> {
    let mut edits: Vec<(usize, Vec<ResourceEdit>)> = Vec::new();
    let mut push =
        |stream: usize, edit: ResourceEdit| match edits.iter_mut().find(|(s, _)| *s == stream) {
            Some((_, list)) => list.push(edit),
            None => edits.push((stream, vec![edit])),
        };
    for script in scripts {
        push(script.stream, script.edit()?);
    }
    let mut files = Vec::new();
    if let Some(sound) = sound {
        push(sound.edit.0, sound.edit.1.clone());
        files.push(sound.new_file.clone());
    }
    let mut streams: Vec<String> = edits
        .iter()
        .map(|(s, _)| game.streams()[*s].stream_name())
        .collect();
    if !files.is_empty() {
        streams.push(crate::workspace::FILES.to_owned());
    }
    ws.change_resources_and_new_files(game, label, &edits, files)?;
    Ok(streams)
}

/// Replaces a recording of the music; every script that knows its length
/// gets the new one. One undoable operation.
pub fn replace(
    game: &GameInstance,
    ws: &mut Workspace,
    source: &Source,
    change: &MusicReplace,
) -> Result<MusicChange> {
    let name = stem(&change.track).to_owned();
    let banks = StreamBanks::load(game, ws)?;
    let Some(at) = banks.by_name(&name) else {
        return invalid(format!("the game streams no sound {name}"));
    };
    let entry = at.entry.stream_path(None);
    let mut scripts = Script::load_all(game, ws)?;
    let kinds: Vec<ListKind> = read_library(&scripts)
        .lists_of(&name)
        .iter()
        .map(|l| l.kind)
        .collect();
    let label = format!("Replace music {name}");
    as_one(
        ws,
        |ws| {
            let done = import_sound(game, ws, &entry, source, &change.sound)?;
            let ms = (done.sound.seconds * 1000.0).round();
            let mut lists = Vec::new();
            let mut warnings = Vec::new();
            for script in &mut scripts {
                let before = lists.len();
                set_length(script, &name, ms, &mut lists);
                set_markers(
                    script,
                    &name,
                    ms,
                    &change.markers,
                    &mut lists,
                    &mut warnings,
                )?;
                if lists.len() > before {
                    record(game, ws, &[&*script], None, &label)?;
                }
            }
            if lists.is_empty() {
                warnings.push(format!(
                    "no list of the scripts has {name}: only the recording was replaced"
                ));
            }
            warnings.extend(
                kinds
                    .iter()
                    .find_map(|&k| warn_short(k, done.sound.seconds)),
            );
            let mut streams = vec![crate::workspace::FILES.to_owned()];
            if !lists.is_empty() {
                streams.push(GLOBAL_STREAM.to_owned());
            }
            Ok(MusicChange {
                label: label.clone(),
                name: name.clone(),
                entry: Some(done.target),
                lists,
                sound: Some(done.sound),
                notes: done.notes,
                warnings,
                streams,
            })
        },
        |_| label.clone(),
    )
}

/// What a recording becomes in the place of the music `track`, or beside it;
/// nothing is recorded.
pub fn check(
    game: &GameInstance,
    ws: &Workspace,
    track: &str,
    source: &Source,
    options: &SoundOptions,
) -> Result<Prepared> {
    let name = stem(track);
    let Some(at) = StreamBanks::load(game, ws)?.by_name(name) else {
        return invalid(format!("the game streams no sound {name}"));
    };
    check_sound(game, ws, &at.entry.stream_path(None), source, options)
}

/// Writes the length of `name` into the lists of a script.
fn set_length(script: &mut Script, name: &str, ms: f64, changed: &mut Vec<String>) {
    let mut spans = Vec::new();
    for (variable, path, table) in script.lists() {
        for node in table.list() {
            if track_of(node).is_some_and(|(n, _, _)| stem(n).eq_ignore_ascii_case(name)) {
                let number = node.list().nth(1).expect("a track has a length");
                spans.push(number.span);
                changed.push(format!("{}:{}", script.name, path_text(&variable, &path)));
            }
        }
    }
    spans.sort_unstable();
    for span in spans.into_iter().rev() {
        script.replace(span, &format!("{ms}"));
    }
}

/// Moves the places where the music of `name` may change.
fn set_markers(
    script: &mut Script,
    name: &str,
    ms: f64,
    wanted: &[u32],
    changed: &mut Vec<String>,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let Some(marks) = script.markers(name) else {
        return Ok(());
    };
    let Some(first) = marks.list().next().cloned() else {
        return Ok(());
    };
    let old: Vec<f64> = first.list().filter_map(Node::number).collect();
    let Some(&end) = old.last().filter(|&&e| e > 0.0) else {
        return Ok(());
    };
    let new: Vec<f64> = if wanted.is_empty() {
        warnings.push(format!(
            "the {} places where the music may change were moved in proportion to the new length: \
             give `markers` that fit its bars",
            old.len()
        ));
        old.iter().map(|m| (m * ms / end).round()).collect()
    } else {
        let mut new: Vec<f64> = vec![0.0];
        new.extend(wanted.iter().map(|&m| f64::from(m)).filter(|&m| m > 0.0));
        if new.windows(2).any(|w| w[0] >= w[1]) {
            return invalid("markers: give times that grow");
        }
        if new.last().is_some_and(|&m| m > ms) {
            return invalid(format!("markers: the sound ends at {ms} ms"));
        }
        if new.last() != Some(&ms) {
            new.push(ms);
        }
        new
    };
    let text: Vec<String> = new.iter().map(|m| format!("{m}")).collect();
    // The second table (moments of a special change) moves along.
    if let Some(second) = marks.list().nth(1) {
        let mut spans: Vec<((usize, usize), f64)> = second
            .list()
            .filter_map(|n| Some((n.span, n.number()?)))
            .collect();
        spans.sort_by_key(|s| s.0);
        for (span, m) in spans.into_iter().rev() {
            script.replace(span, &format!("{}", (m * ms / end).round()));
        }
    }
    script.replace(first.span, &format!("{{ {} }}", text.join(", ")));
    changed.push(format!("{}:cueMarkerList.{name}", script.name));
    Ok(())
}

/// Finds the list `id`: the script, the table.
fn find_list(scripts: &[Script], id: &str) -> Result<(usize, TrackList, Node)> {
    for (i, script) in scripts.iter().enumerate() {
        for (variable, path, table) in script.lists() {
            let list = describe(&script.name, &variable, &path, None);
            if list.id.eq_ignore_ascii_case(id.trim()) {
                return Ok((i, list, table));
            }
        }
    }
    invalid(format!(
        "no list of music {id}: `music` without a list shows them all"
    ))
}

/// Adds a recording to a list: with a file a new sound of the game, without
/// one a recording it has. One undoable operation.
pub fn add(
    game: &GameInstance,
    ws: &mut Workspace,
    source: Option<&Source>,
    change: &MusicAdd,
) -> Result<MusicChange> {
    let mut scripts = Script::load_all(game, ws)?;
    let (i, list, table) = find_list(&scripts, &change.list)?;
    let name = stem(&change.name).to_owned();
    if let Some(v) = change.volume
        && !(0.0..=4.0).contains(&v)
    {
        return invalid("volume: give 0 to 4");
    }
    let tracks: Vec<&Node> = table.list().collect();
    let place = change.place.unwrap_or(tracks.len() + 1);
    if place == 0 || place > tracks.len() + 1 {
        return invalid(format!(
            "the list has {} recording(s): give a place from 1 to {}",
            tracks.len(),
            tracks.len() + 1
        ));
    }
    let banks = StreamBanks::load(game, ws)?;
    let mut sound = None;
    let ms = match source {
        Some(source) => {
            // The settings and the pairs of channels of a neighbour.
            let model = tracks
                .iter()
                .filter_map(|n| track_of(n))
                .find_map(|(n, _, _)| banks.by_name(stem(n)));
            let radio = list.kind == ListKind::Radio;
            let new = stream_bank::plan(
                game,
                ws,
                &banks,
                &Wanted {
                    name: &name,
                    source,
                    options: &change.sound,
                    model: model.as_ref(),
                    defaults: Defaults {
                        category: if radio { "MUSIC_RADIO" } else { "MUSIC" },
                        channels: if radio { 4 } else { 2 },
                    },
                },
            )?;
            let ms = (new.prepared.report.seconds * 1000.0).round();
            sound = Some(new);
            ms
        }
        None => {
            // A recording of the game: its length from another list, or
            // from its file.
            if banks.by_name(&name).is_none() {
                return invalid(format!(
                    "the game streams no sound {name}: give a file to add it"
                ));
            }
            let known = read_library(&scripts)
                .lists_of(&name)
                .first()
                .and_then(|l| l.tracks.iter().find(|t| t.name.eq_ignore_ascii_case(&name)))
                .map(|t| f64::from(t.ms));
            match known {
                Some(ms) => ms,
                None => {
                    let at = banks.by_name(&name).expect("checked above");
                    let path = at.entry.stream_path(None);
                    let data = crate::sound::archive_sound_data(game, Some(ws), &path)?;
                    let header = crate::resource::audio::Sample::parse_snu(&data)?.header;
                    (f64::from(header.sample_count) * 1000.0 / f64::from(header.sample_rate))
                        .round()
                }
            }
        }
    };
    let volume = change.volume.map_or(String::new(), |v| format!(", {v}"));
    let item = format!("{{ {}, {ms}{volume} }}", quoted(&name));
    let script = &mut scripts[i];
    if place <= tracks.len() {
        let at = tracks[place - 1].span.0;
        script.replace((at, at), &format!("{item}, "));
    } else {
        let at = tracks[tracks.len() - 1].span.1;
        script.replace((at, at), &format!(", {item}"));
    }
    let label = format!("Add music {name} to {}", list.id);
    let streams = record(game, ws, &[&scripts[i]], sound.as_ref(), &label)?;
    Ok(MusicChange {
        label,
        entry: sound.as_ref().map(|s| s.path.clone()),
        lists: vec![list.id],
        warnings: warn_short(list.kind, ms / 1000.0).into_iter().collect(),
        notes: (sound.as_ref()).map_or(Vec::new(), |s| s.prepared.notes.clone()),
        sound: sound.map(|s| s.prepared.report),
        name,
        streams,
    })
}

/// Takes a recording out of a list; its sound stays in the game. One
/// undoable operation.
pub fn remove(
    game: &GameInstance,
    ws: &mut Workspace,
    list: &str,
    name: &str,
) -> Result<MusicChange> {
    let mut scripts = Script::load_all(game, ws)?;
    let (i, list, table) = find_list(&scripts, list)?;
    let name = stem(name).to_owned();
    let tracks: Vec<&Node> = table.list().collect();
    let Some(n) = tracks
        .iter()
        .position(|t| track_of(t).is_some_and(|(t, _, _)| stem(t).eq_ignore_ascii_case(&name)))
    else {
        return invalid(format!("{} has no recording {name}", list.id));
    };
    if tracks.len() == 1 {
        return invalid(format!(
            "{name} is the only recording of {}: the script picks one at random and stops with an \
             error when there is none; add another one first",
            list.id
        ));
    }
    let span = if n + 1 < tracks.len() {
        (tracks[n].span.0, tracks[n + 1].span.0)
    } else {
        (tracks[n - 1].span.1, tracks[n].span.1)
    };
    scripts[i].replace(span, "");
    let label = format!("Remove music {name} from {}", list.id);
    let streams = record(game, ws, &[&scripts[i]], None, &label)?;
    Ok(MusicChange {
        label,
        name,
        entry: None,
        lists: vec![list.id],
        sound: None,
        notes: Vec::new(),
        warnings: Vec::new(),
        streams,
    })
}

/// Adds a station to the radio of a city (`mia`): it plays `songs`,
/// recordings of the game (new ones are added to its lists afterwards), has
/// no DJ, and comes last when the player changes stations. Returns the
/// lists of the new station in `lists`. One undoable operation.
pub fn add_station(
    game: &GameInstance,
    ws: &mut Workspace,
    city: &str,
    songs: &[String],
) -> Result<MusicChange> {
    let mut scripts = Script::load_all(game, ws)?;
    let library = read_library(&scripts);
    if songs.is_empty() {
        return invalid("give at least one recording for the new station");
    }
    let mut items = Vec::new();
    for song in songs {
        let song = stem(song);
        let known = library
            .lists
            .iter()
            .flat_map(|l| &l.tracks)
            .find(|t| t.name.eq_ignore_ascii_case(song));
        let Some(track) = known else {
            return invalid(format!("no list of music has {song}"));
        };
        items.push(format!("{{ {}, {} }}", quoted(&track.name), track.ms));
    }
    let wanted = format!("mus_radio_car_content_{}", city.trim().to_ascii_lowercase());
    let Some(script) = scripts.iter_mut().find(|s| s.name == wanted) else {
        return invalid(format!(
            "no radio of {city}: give cuba, mia or queens (New York)"
        ));
    };
    let table = globals(&script.text)
        .into_iter()
        .find(|(n, _)| n == "radioPlaylists")
        .map(|(_, t)| t)
        .ok_or_else(|| Error::InvalidArgument(format!("{wanted} has no radioPlaylists")))?;
    let stations: Vec<&Node> = table.list().collect();
    let Some(last) = stations.last() else {
        return invalid(format!("{wanted} has no stations"));
    };
    let number = stations.len() + 1;
    let songs_text = items.join(", ");
    script.replace(
        (last.span.1, last.span.1),
        &format!(
            ", {{ \"undefined\", day = {{ {{ {songs_text} }} }}, night = {{ {{ {songs_text} }} }} }}"
        ),
    );
    let label = format!("Add radio station {number} of {city}");
    let lists = ["day", "night"]
        .iter()
        .map(|p| format!("{wanted}:radioPlaylists[{number}].{p}[1]"))
        .collect();
    let script = scripts.iter().find(|s| s.name == wanted).expect("found");
    let streams = record(game, ws, &[script], None, &label)?;
    Ok(MusicChange {
        label,
        name: format!("{city} {number}"),
        entry: None,
        lists,
        sound: None,
        notes: Vec::new(),
        warnings: Vec::new(),
        streams,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::audio::Sample;
    use crate::testing::{self as mini, RADIO_LIST};
    use crate::workspace::FileKey;

    fn music_game() -> (tempfile::TempDir, GameInstance, Workspace) {
        let dir = tempfile::tempdir().unwrap();
        mini::write_game(dir.path()).unwrap();
        mini::write_languages(dir.path()).unwrap();
        mini::write_extra_streams(dir.path()).unwrap();
        mini::write_music(dir.path()).unwrap();
        let game = GameInstance::open(dir.path()).unwrap();
        let ws = Workspace::for_game(&game, None).unwrap();
        (dir, game, ws)
    }

    fn list<'a>(library: &'a Library, id: &str) -> Vec<(&'a str, u32)> {
        let list = library.list(id).unwrap_or_else(|| panic!("no list {id}"));
        list.tracks
            .iter()
            .map(|t| (t.name.as_str(), t.ms))
            .collect()
    }

    #[test]
    fn a_replaced_song_changes_every_length() {
        let (_dir, game, mut ws) = music_game();
        let old = library(&game, &ws).unwrap();
        assert_eq!(
            list(&old, RADIO_LIST),
            [("song_one", 1000), ("song_two", 2000)]
        );
        assert_eq!(old.list(RADIO_LIST).unwrap().station, Some(1));
        let source = Source::of_pcm(mini::tone(3.0, 48_000));
        let change = MusicReplace {
            track: "song_one".into(),
            ..MusicReplace::default()
        };
        let done = replace(&game, &mut ws, &source, &change).unwrap();
        let new = library(&game, &ws).unwrap();
        assert_eq!(list(&new, RADIO_LIST)[0], ("song_one", 3000));
        assert!(
            done.warnings
                .iter()
                .any(|w| w.contains("moved in proportion"))
        );
        let script = Script::load_all(&game, &ws).unwrap();
        let marks = script[1].markers("song_one").unwrap();
        let first: Vec<f64> = marks
            .list()
            .next()
            .unwrap()
            .list()
            .filter_map(Node::number)
            .collect();
        assert_eq!(first, [0.0, 750.0, 1500.0, 3000.0]);
        let key = FileKey::archive_entry(done.entry.as_deref().unwrap());
        let sample = ws.current_file(&game, &key).unwrap();
        let header = Sample::parse_snu(&sample).unwrap().header;
        assert_eq!(
            (header.channels, header.sample_rate, header.sample_count),
            (4, 32_000, 96_000)
        );
        assert_eq!(ws.head(), 1, "one operation");
        ws.undo().unwrap();
        assert_eq!(library(&game, &ws).unwrap(), old);
    }

    #[test]
    fn songs_and_stations_are_added_and_taken_out() {
        let (_dir, game, mut ws) = music_game();
        let source = Source::of_pcm(mini::tone(1.5, 32_000));
        let add_song = |name: &str, place, list: &str| MusicAdd {
            list: list.into(),
            name: name.into(),
            place,
            ..MusicAdd::default()
        };
        let done = add(
            &game,
            &mut ws,
            Some(&source),
            &add_song("my_song", Some(2), RADIO_LIST),
        )
        .unwrap();
        assert!(done.entry.unwrap().ends_with("my_song.exa.snu"));
        let now = library(&game, &ws).unwrap();
        assert_eq!(
            list(&now, RADIO_LIST),
            [("song_one", 1000), ("my_song", 1500), ("song_two", 2000)]
        );
        // The settings are those of its neighbour.
        let at = StreamBanks::load(&game, &ws)
            .unwrap()
            .by_name("my_song")
            .unwrap();
        assert_eq!(at.entry.category, crate::hash::string_id("MUSIC_RADIO"));

        let night = "mus_radio_car_content_mia:radioPlaylists[1].night[1]";
        add(&game, &mut ws, None, &add_song("my_song", None, night)).unwrap();
        remove(&game, &mut ws, RADIO_LIST, "song_one").unwrap();
        remove(&game, &mut ws, RADIO_LIST, "song_two").unwrap();
        assert!(remove(&game, &mut ws, RADIO_LIST, "my_song").is_err());
        let station = add_station(&game, &mut ws, "mia", &["my_song".into()]).unwrap();
        let now = library(&game, &ws).unwrap();
        assert_eq!(list(&now, RADIO_LIST), [("my_song", 1500)]);
        assert_eq!(list(&now, night), [("song_two", 2000), ("my_song", 1500)]);
        assert_eq!(list(&now, &station.lists[0]), [("my_song", 1500)]);
        assert_eq!(now.list(&station.lists[0]).unwrap().station, Some(2));
        assert_eq!(ws.head(), 5);
        // Names that are taken or unknown.
        let taken = add_song("song_two", None, RADIO_LIST);
        assert!(add(&game, &mut ws, Some(&source), &taken).is_err());
        let unknown = add_song("nothing", None, RADIO_LIST);
        assert!(add(&game, &mut ws, None, &unknown).is_err());
        assert_eq!(ws.head(), 5);
    }

    #[test]
    fn an_edited_script_is_asked_for_new_names() {
        let script = |text: &str| {
            lua::compile_for_game(text.as_bytes(), br"@x:\a\mus_venue_content_mia.lua").unwrap()
        };
        let old = script("songs = { { \"one\", 1000 } }\n");
        let new = script("songs = { { \"one\", 1000 }, { \"two\", 5 } }\n");
        assert_eq!(new_names(&new, Some(&old)), ["two"]);
        assert_eq!(new_names(&old, None), ["one"]);
        assert!(new_names(b"no script", None).is_empty());
    }

    #[test]
    fn tables_of_code_are_left_alone() {
        let tables = globals("a = { 1, x = \"t\" } -- note\nb = { f(1) }\nc = { 1 + 2 }\n");
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].1.field("x").unwrap().text(), Some("t"));
    }

    /// The music of the game itself (EARS_GF2_DIR): every list has its
    /// recordings, and a change leaves the rest of the script alone.
    #[test]
    fn the_lists_of_the_game_name_its_sounds() {
        let Some(dir) = std::env::var_os("EARS_GF2_DIR") else {
            return;
        };
        let game = GameInstance::open(dir).unwrap();
        let work = tempfile::tempdir().unwrap();
        let mut ws = Workspace::for_game(&game, Some(work.path())).unwrap();
        let library = library(&game, &ws).unwrap();
        let banks = StreamBanks::load(&game, &ws).unwrap();
        let (mut tracks, mut unknown) = (0, Vec::new());
        for track in library.lists.iter().flat_map(|l| &l.tracks) {
            tracks += 1;
            if banks.by_name(&track.name).is_none() {
                unknown.push(track.name.clone());
            }
        }
        assert!(tracks > 300, "{tracks} recordings");
        assert!(unknown.len() * 20 < tracks, "not streamed: {unknown:?}");
        let radio = library
            .lists
            .iter()
            .find(|l| l.kind == ListKind::Radio)
            .unwrap();
        let before = Script::load_all(&game, &ws).unwrap();
        let name = radio.tracks[0].name.clone();
        remove(&game, &mut ws, &radio.id, &name).unwrap();
        let after = Script::load_all(&game, &ws).unwrap();
        for (a, b) in before.iter().zip(&after) {
            let changed = a.name == radio.id.split(':').next().unwrap();
            assert_eq!(a.text != b.text, changed, "{}", a.name);
        }
    }
}
