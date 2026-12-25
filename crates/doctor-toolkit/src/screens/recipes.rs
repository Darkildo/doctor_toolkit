//! Whole additions to the interface, each one undoable operation: an item of
//! the pause menu, an element of the HUD, a screen, a message that opens a
//! screen or counts. What they write is what a modder can write by hand with
//! [`super::edit`]; every one was seen working in the game
//! (`docs/analysis/game-bench.md` §85).
//!
//! # How they work
//!
//! - The base movie `basescreen` opens every screen by its tag: a table
//!   `mFileMap` names the file. A new screen is a new `apx` resource and a
//!   line in that table. The program makes a plain screen object for a tag
//!   it does not know, so `ShowScreen("tag")` works and the keys go to
//!   `HandleInput(key)` of the movie.
//! - The list of the pause menu is native and holds seven items. New ones are
//!   shown by one more screen, `doctormenu`, that opens with the menu and
//!   takes the keys first: the items of every mod stand in one list
//!   `dm_items` of the base movie.
//! - The logic of the game speaks to the interface by few ways. The one a
//!   mod can use without code is the hint (`UIHudTutorial`): an object shows
//!   a string on a message, and the HUD is told the hash of the string. The
//!   HUD is changed to take the hashes of the mod for itself.

use serde::{Deserialize, Serialize};

use super::*;
use crate::container::ustream::ResourceHeader;
use crate::create::{IdForm, type_defaults};
use crate::identity;
use crate::level::Location;
use crate::level::edit::{GroupAt, current_group, new_guid, set_group};
use crate::resource::flash::ops::{At, DEFAULT_FONT};
use crate::resource::simgroup::{Hash32, SimGroup, Value as SimValue};
use crate::workspace::{NewResourceEdit, StorageChoice};

/// Class of the hints.
const CLASS_TUTORIAL: u32 = 0x3CA8_2421;
/// Class with the switch every object has.
const CLASS_BASE: u32 = 0xFFD2_E5B1;
/// The message of every frame: resets the object of a counter at once.
const EVERY_FRAME: &str = "iMsgRunningTick";
/// The message sent when any screen closes.
const SCREEN_CLOSED: &str = "iMsgAptScreenHidden";

/// The movie with the new items of the pause menu; its tag is `dmnu`.
pub const MENU_MOVIE: &str = "doctormenu";
/// New items that fit above the hints at the bottom of the pause menu.
pub const MENU_ROOM: usize = 4;

/// What a button or an item of a menu does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Closes the screen the button is on; nothing in the pause menu.
    Close,
    /// Opens the screen with this tag.
    Open(String),
    /// Runs this script in the base movie (docs/screens.md for the language).
    Script(String),
}

/// A new item of the pause menu.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MenuItem {
    /// A text, or `$name` of a string.
    pub text: String,
    pub action: Action,
}

/// What an element of the HUD shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Shown {
    /// Health of the player, 0 to 100.
    Health,
    /// Money of the player as the HUD writes it.
    Money,
    /// A number of the mod that messages of the game or of the mod change.
    /// It starts over with every loaded level and is not saved.
    Counter {
        #[serde(default)]
        start: i32,
        changes: Vec<CounterChange>,
    },
    /// Any expression of the script language: `extern.hudd_hp / 2`.
    Expression(String),
}

/// A message that changes a counter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CounterChange {
    /// Name of the message, as SimGroups name it.
    pub message: String,
    /// What is added; the counter is set to it with `set`.
    pub by: i32,
    #[serde(default)]
    pub set: bool,
}

/// A new element of the HUD: a text that follows a value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HudElement {
    /// Name of the clip, for scripts and later edits; Latin letters.
    pub name: String,
    /// Written before the value.
    #[serde(default)]
    pub label: String,
    pub shows: Shown,
    /// Place on the screen of 640×480.
    pub x: f32,
    pub y: f32,
    #[serde(default = "hud_size")]
    pub size: [f32; 2],
    /// Height of the letters.
    #[serde(default = "hud_height")]
    pub height: f32,
    #[serde(default = "hud_colour")]
    pub colour: String,
    #[serde(default)]
    pub align: Align,
    /// Colour of a box behind it; none when left out.
    #[serde(default)]
    pub background: Option<String>,
}

fn hud_size() -> [f32; 2] {
    [150.0, 20.0]
}

fn hud_height() -> f32 {
    14.0
}

fn hud_colour() -> String {
    "#FFFFFF".into()
}

/// A button of a new screen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Button {
    pub text: String,
    pub action: Action,
}

/// A new screen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct NewScreen {
    /// Four Latin letters or digits scripts open it by.
    pub tag: String,
    /// Name of its movie; `screen_` and the tag when left out.
    #[serde(default)]
    pub movie: String,
    /// The heading.
    #[serde(default)]
    pub heading: String,
    /// The text under it, broken into lines.
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub buttons: Vec<Button>,
    /// Colour that covers the game; `#AARRGGBB`.
    #[serde(default = "screen_colour")]
    pub background: String,
    /// A message that opens it in the game.
    #[serde(default)]
    pub message: Option<String>,
}

fn screen_colour() -> String {
    "#D9100808".into()
}

/// A text as a literal of the script language.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidArgument(message.into())
}

fn check_tag(tag: &str) -> Result<()> {
    let ok = tag.len() == 4
        && tag.starts_with(|c: char| c.is_ascii_lowercase())
        && (tag.bytes()).all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    match ok {
        true => Ok(()),
        false => Err(invalid(format!(
            "`{tag}` cannot be a tag of a screen: four lower-case Latin letters or digits, \
             a letter first"
        ))),
    }
}

/// The tags a base movie opens screens by.
pub fn screen_tags(base: &Flash) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for script in base.scripts()? {
        let text = base.script_text(script.code)?.text;
        for part in text.split("mFileMap.").skip(1) {
            let tag: String = part
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .collect();
            let rest = part[tag.len()..].trim_start();
            if rest.starts_with('=') && !rest.starts_with("==") && !out.contains(&tag) {
                out.push(tag);
            }
        }
    }
    Ok(out)
}

fn script(code: String) -> Edit {
    Edit::Script {
        clip: "root".into(),
        frame: 1,
        first: false,
        code,
    }
}

fn action_code(action: &Action, tag: &str) -> Result<String> {
    Ok(match action {
        Action::Close if tag.is_empty() => String::new(),
        Action::Close => format!("_root.HideScreen(\"{tag}\");"),
        Action::Open(tag) => {
            check_tag(tag)?;
            format!("_root.ShowScreen(\"{tag}\");")
        }
        Action::Script(code) => code.clone(),
    })
}

/// A clip of two frames that runs `call` over and over: movies of the game
/// get no `onEnterFrame`.
fn every_frame(name: &str, clip: &str, call: &str) -> [Edit; 2] {
    [
        Edit::Clip {
            export: name.into(),
            frames: 2,
            at: Some(At {
                clip: clip.into(),
                ..At::default()
            }),
        },
        Edit::Script {
            clip: name.into(),
            frame: 1,
            first: false,
            code: call.into(),
        },
    ]
}

/// The movie of the running game, or why it cannot be changed.
fn game_movie(
    game: &GameInstance,
    ws: &Workspace,
    index: &ResourceIndex,
    title: &str,
) -> Result<Movie> {
    find(game, ws, index, Some(GAME_STREAM), title)
}

/// Adds `flash` as a new interface file of the running game.
fn add_movie(
    game: &GameInstance,
    ws: &mut Workspace,
    index: &ResourceIndex,
    flash: &Flash,
    seed: &str,
) -> Result<()> {
    let ids = ws
        .used_ids(index)
        .new_ids(IdForm::Repeated, TYPE_APX, &[0; 4], seed);
    let defaults = type_defaults(TYPE_APX);
    let data = finish(flash)?;
    let new = NewResourceEdit {
        stream: GAME_STREAM.into(),
        header: ResourceHeader {
            mem_policy: defaults.mem_policy,
            alignment: defaults.alignment,
            type_id: TYPE_APX,
            ids,
            data_size: data.len() as u32,
        },
        data,
        storage: StorageChoice::Keep,
        before: None,
    };
    let label = format!("Add the movie {}", flash.title());
    ws.change_resources_and_added(game, &label, &[], &[new], &[])?;
    Ok(())
}

fn apply_all(flash: &mut Flash, edits: &[Edit]) -> Result<()> {
    let mut none = |name: &str| Err(invalid(format!("no picture `{name}`")));
    (edits.iter()).try_for_each(|e| flash.apply(e, &mut none).map(|_| ()))
}

// ---- the pause menu ----

/// What the base movie gets once: the list of items, and opening and closing
/// `doctormenu` with the pause menu.
///
/// `dm_over` counts the screens above the pause menu, -1 while there is none:
/// the game hides the menu under a screen itself, but not one that
/// `doctormenu` already covers.
const MENU_BASE: &str = r#"
if (dm_items == undefined) {
    dm_items = [];
    dm_over = -1;
    dm_above = {};
    mFileMap.dmnu = { mFile: "doctormenu", mDepth: 100, mPause: false };
    dm_open = OpenScreen;
    dm_close = CloseScreen;
    OpenScreen = function (tag) {
        dm_open(tag);
        if (tag == "slct") {
            dm_over = 0;
            dm_above = {};
            ShowScreen("dmnu");
        } else if (dm_over >= 0 && tag != "dmnu" && tag != "curs") {
            if (dm_over == 0) { _root.slct.MenuHide(); }
            dm_over = dm_over + 1;
            dm_above[tag] = 1;
        }
    };
    CloseScreen = function (tag) {
        if (tag == "slct") {
            dm_over = -1;
            HideScreen("dmnu");
        }
        dm_close(tag);
        if (dm_over > 0 && dm_above[tag] == 1) {
            dm_above[tag] = 0;
            dm_over = dm_over - 1;
            if (dm_over == 0) { _root.slct.MenuShow(); }
        }
    };
}
"#;

/// What an item is put at the end of the list with: the arrays of the game
/// have no `push`.
const MENU_ITEM: &str = "dm_items[dm_items.length] = ";

/// The screen `doctormenu`. It draws its items into the menu of the game and
/// takes the keys while one of them is chosen. `edge` is the end of the
/// native list the choice came from.
///
/// The game hides the items of the pause menu when another screen gets above
/// it (`0x00984FE0` calls `MenuHide` of the movie), so it shows them again. A
/// new clip takes a text only once it was drawn: the names are set again.
const MENU_SCRIPT: &str = r#"
var active = -1;
var edge = 0;
var ready = 0;
function Open() { extern.dmnu_ac = 1; }
function Close() { extern.dmnu_ac = 1; }
function Items() { return _root.dm_items; }
function Stub() { return _root.slct.pause_mc.menu_items_anim.menu_stub; }
function Item(n) { return Stub()["doctor_" + n].shared_menu_item; }
function Native(state) { Stub()["menu_" + extern.slct_msel].shared_menu_item.gotoAndPlay(state); }
function Free(n) { extern.slct_midx = n; return extern.slct_msta == 0; }
function Last() {
    var chosen = extern.slct_mcnt - 1;
    while (chosen > 0 && !Free(chosen)) { chosen = chosen - 1; }
    return chosen;
}
function First() {
    var chosen = 0;
    while (chosen < extern.slct_mcnt - 1 && !Free(chosen)) { chosen = chosen + 1; }
    return chosen;
}
function Choose(n) {
    if (active >= 0) { Item(active).gotoAndPlay("out"); }
    active = n;
    if (active >= 0) { Item(active).gotoAndPlay("over"); }
}
function Add() {
    var stub = Stub();
    var y = 0;
    var n = 0;
    while (n < extern.slct_mcnt) {
        if (stub["menu_" + n] != undefined) { y = stub["menu_" + n].shared_menu_item._y; }
        n = n + 1;
    }
    n = 0;
    while (n < Items().length) {
        stub.attachMovie("menu_item", "doctor_" + n, 300 + n);
        y = y + 20;
        Item(n)._y = y;
        n = n + 1;
    }
}
function Name() {
    var n = 0;
    while (n < Items().length) { Item(n).text = Items()[n].text; n = n + 1; }
}
function HandleInput(key) {
    var count = Items().length;
    if (count == 0 || ready < 3) { return 0; }
    if (active < 0) {
        if (key == "DOWN" && extern.slct_msel == Last()) { edge = 1; Native("out"); Choose(0); return 1; }
        if (key == "UP" && extern.slct_msel == First()) { edge = 0; Native("out"); Choose(count - 1); return 1; }
        return 0;
    }
    if (key == "DOWN") {
        if (active + 1 < count) { Choose(active + 1); return 1; }
        Choose(-1);
        if (edge == 1) { return 0; }
        Native("over");
        return 1;
    }
    if (key == "UP") {
        if (active > 0) { Choose(active - 1); return 1; }
        Choose(-1);
        if (edge == 0) { return 0; }
        Native("over");
        return 1;
    }
    if (key == "ACCEPT") { Items()[active].run(); return 1; }
    return 0;
}
function Tick() {
    if (ready < 6) {
        ready = ready + 1;
        if (ready == 3) { Add(); _root.slct.MenuShow(); }
        if (ready >= 3) { Name(); }
    }
}
"#;

/// Says in a movie's second frame that it is there: the base movie answers
/// with `Open`.
const LOADED: &str = "stop();\n_parent.OnLoadMovieScreen(this);";

fn menu_movie() -> Result<Flash> {
    let mut flash = Flash::empty(MENU_MOVIE, 2)?;
    let mut edits = vec![script(MENU_SCRIPT.into())];
    edits.extend(every_frame("tick", "root", "_parent.Tick();"));
    edits.push(Edit::Script {
        clip: "root".into(),
        frame: 2,
        first: false,
        code: LOADED.into(),
    });
    apply_all(&mut flash, &edits)?;
    Ok(flash)
}

/// The items mods of this toolkit gave the pause menu, as `base` has them.
pub fn menu_items(base: &Flash) -> usize {
    (base.journal().iter())
        .filter(|e| matches!(e, Edit::Script { code, .. } if code.contains(MENU_ITEM)))
        .count()
}

/// Adds an item to the end of the pause menu.
pub fn add_menu_item(
    game: &GameInstance,
    ws: &mut Workspace,
    index: &ResourceIndex,
    item: &MenuItem,
) -> Result<Done> {
    if item.text.trim().is_empty() {
        return Err(invalid("the item needs a text"));
    }
    let label = format!("Add the item {:?} to the pause menu", item.text);
    let run = action_code(&item.action, "")?;
    let code = format!(
        "{MENU_BASE}{MENU_ITEM}{{ text: {}, run: function () {{ {run} }} }};\n",
        quoted(&item.text)
    );
    as_one(
        ws,
        |ws| {
            let base = game_movie(game, ws, index, "basescreen")?;
            let mut notes = edit(game, ws, &base, &[script(code)], None)?.notes;
            let mut movies = vec![base.title.clone()];
            if find(game, ws, index, Some(GAME_STREAM), MENU_MOVIE).is_err() {
                // The seed is the same for every mod: they share the movie.
                add_movie(game, ws, index, &menu_movie()?, MENU_MOVIE)?;
                movies.push(MENU_MOVIE.into());
            }
            let base = base.open(game, ws)?;
            if menu_items(&base) > MENU_ROOM {
                notes.push(format!(
                    "there is room for {MENU_ROOM} new items: the next ones cover the hints \
                     at the bottom of the menu"
                ));
            }
            if let Action::Open(tag) = &item.action
                && !screen_tags(&base)?.contains(tag)
            {
                notes.push(format!("no screen has the tag `{tag}` yet: add it"));
            }
            Ok(Done {
                operation: Some(label.clone()),
                movies,
                notes,
            })
        },
        |_| label.clone(),
    )
}

// ---- signals ----

/// Adds an object that tells the HUD the number `hash` on `message`. A `pause`
/// one stops the game and gives the keys of the menus until a screen closes.
fn add_signal(
    game: &GameInstance,
    ws: &mut Workspace,
    index: &ResourceIndex,
    message: &str,
    hash: u32,
    pause: bool,
) -> Result<()> {
    if message.trim().is_empty() || message.contains('\0') {
        return Err(invalid("a message needs a name"));
    }
    let stream = (game.find_stream(GAME_STREAM))
        .ok_or_else(|| invalid(format!("the game has no stream {GAME_STREAM}")))?;
    let has_hints = |g: &SimGroup| g.objects.iter().position(|o| o.class == CLASS_TUTORIAL);
    let mut found = None;
    for e in (index.entries.iter())
        .filter(|e| e.stream as usize == stream && e.header.type_id == crate::level::TYPE_SIMGROUP)
    {
        let at = Location {
            stream,
            resource: e.resource as usize,
        };
        let Ok(group) = current_group(game, ws, at) else {
            continue;
        };
        if let Some(template) = has_hints(&group) {
            found = Some((at, group, template));
            break;
        }
    }
    let (at, mut group, template) = found.ok_or_else(|| {
        invalid(format!(
            "{GAME_STREAM} has no hint (UIHudTutorial) to make the signal from"
        ))
    })?;
    let seed = format!("{GAME_STREAM}#{}/signal {hash:08x}", at.resource);
    let guid = new_guid(ws, &group, &seed, &|_| false);
    let object = group.duplicate_object(template, guid)?;
    let until = if pause { SCREEN_CLOSED } else { EVERY_FRAME };
    let mut set = |class, index, value| group.set_class_attr(object, class, index, value);
    set(CLASS_BASE, 0, Some(SimValue::Int(1)))?;
    set(
        CLASS_TUTORIAL,
        0,
        Some(SimValue::String(message.trim().into())),
    )?;
    set(CLASS_TUTORIAL, 1, Some(SimValue::String(until.into())))?;
    set(CLASS_TUTORIAL, 2, Some(SimValue::Hash(Hash32(hash))))?;
    set(CLASS_TUTORIAL, 3, pause.then_some(SimValue::Int(1)))?;
    set(CLASS_TUTORIAL, 4, None)?;
    let label = format!("Add a signal of the message {message}");
    set_group(game, ws, &GroupAt::Game(at), &group, &label)?;
    Ok(())
}

/// A number for a signal: the hash of a string no table has, below 2³¹,
/// because numbers of scripts have a sign.
fn signal_hash(ws: &Workspace, words: &Words, what: &str) -> u32 {
    let seed = identity::seed(ws, what);
    (0..)
        .map(|n| string_id(&format!("signal_{seed}_{n}")))
        .find(|h| (1..1 << 31).contains(h) && !words.0.contains_key(h))
        .unwrap_or(1)
}

/// Takes `hash` out of the hints of the HUD and does `code` instead. `name`
/// keeps the function that was there: several mods stand one after another.
fn take_signal(name: &str, hash: u32, code: &str) -> String {
    format!(
        "var {name} = ShowTutorial;\n\
         ShowTutorial = function () {{\n\
         \x20   if (extern.hudd_tutr == {hash}) {{ {code} }} else {{ {name}(); }}\n\
         }};\n"
    )
}

// ---- the HUD ----

/// Adds an element to the HUD.
pub fn add_hud_element(
    game: &GameInstance,
    ws: &mut Workspace,
    index: &ResourceIndex,
    element: &HudElement,
) -> Result<Done> {
    let name = element.name.trim();
    let label = format!("Add {name} to the HUD");
    let words = Words::read(game, ws, index, None);
    let mut code = String::new();
    let mut signals = Vec::new();
    let value = match &element.shows {
        Shown::Health => "extern.hudd_hp".to_owned(),
        Shown::Money => {
            code += &format!(
                "var {name}_money = \"$0\";\n\
                 var {name}_was = UpdateMoneyValue;\n\
                 UpdateMoneyValue = function (value) {{ {name}_was(value); {name}_money = value; }};\n"
            );
            format!("{name}_money")
        }
        Shown::Expression(e) => format!("({})", e.trim().trim_end_matches(';')),
        Shown::Counter { start, changes } => {
            if changes.is_empty() {
                return Err(invalid("a counter needs a message that changes it"));
            }
            code += &format!("var {name}_count = {start};\n");
            for (number, change) in changes.iter().enumerate() {
                let hash = signal_hash(ws, &words, &format!("{name}/{number}"));
                let set = match change.set {
                    true => format!("{name}_count = {};", change.by),
                    false => format!("{name}_count = {name}_count + {};", change.by),
                };
                code += &take_signal(&format!("{name}_show{number}"), hash, &set);
                signals.push((change.message.clone(), hash));
            }
            format!("{name}_count")
        }
    };
    code += &format!(
        "function {name}_tick() {{ {name}.shown = {} + {value}; }}\n",
        quoted(&element.label)
    );
    let clip = format!("{name}_clip");
    let inside = |at: At| At {
        clip: clip.clone(),
        ..at
    };
    let mut edits = vec![Edit::Clip {
        export: clip.clone(),
        frames: 1,
        at: Some(At {
            name: name.into(),
            x: element.x,
            y: element.y,
            ..At::default()
        }),
    }];
    if let Some(colour) = &element.background {
        edits.push(Edit::Box {
            at: inside(At::default()),
            size: element.size,
            colour: colour.clone(),
        });
    }
    edits.push(Edit::Text {
        at: inside(At {
            x: 2.0,
            y: 2.0,
            ..At::default()
        }),
        text: String::new(),
        variable: "shown".into(),
        size: element.size,
        font: DEFAULT_FONT.into(),
        height: element.height,
        colour: element.colour.clone(),
        align: element.align,
        wrap: false,
    });
    edits.extend(every_frame(
        &format!("{name}_every"),
        &clip,
        &format!("_parent._parent.{name}_tick();"),
    ));
    edits.push(script(code));
    as_one(
        ws,
        |ws| {
            let hud = game_movie(game, ws, index, "hud")?;
            if hud.open(game, ws)?.resolve_any(&name.into()).is_ok() {
                return Err(invalid(format!("the HUD already has `{name}`")));
            }
            let mut done = edit(game, ws, &hud, &edits, None)?;
            for (message, hash) in &signals {
                add_signal(game, ws, index, message, *hash, false)?;
            }
            if !signals.is_empty() {
                done.notes.push(
                    "the counter starts over with every loaded level and is not saved".into(),
                );
            }
            done.operation = Some(label.clone());
            Ok(done)
        },
        |_| label.clone(),
    )
}

// ---- screens ----

/// The script of a new screen; `TAG`, `COUNT` and `PRESS` are filled in.
const SCREEN_SCRIPT: &str = r#"
var chosen = 0;
var count = COUNT;
function Open() { extern.TAG_ac = 1; }
function Close() { extern.TAG_ac = 1; }
function Leave() { _root.HideScreen("TAG"); }
function Choose(n) {
    this["button_" + chosen].gotoAndStop("off");
    chosen = n;
    this["button_" + chosen].gotoAndStop("on");
}
function Press() {
PRESS
}
function HandleInput(key) {
    if (key == "BACK" || key == "SELECT") { Leave(); return 1; }
    if (key == "UP" && count > 0) { Choose((chosen + count - 1) % count); return 1; }
    if (key == "DOWN" && count > 0) { Choose((chosen + 1) % count); return 1; }
    if (key == "ACCEPT" && count > 0) { Press(); return 1; }
    return 1;
}
"#;

fn screen_movie(screen: &NewScreen, title: &str) -> Result<Flash> {
    let mut flash = Flash::empty(title, 2)?;
    let mut press = String::new();
    for (n, button) in screen.buttons.iter().enumerate() {
        press += &format!(
            "    if (chosen == {n}) {{ {} return; }}\n",
            action_code(&button.action, &screen.tag)?
        );
    }
    let code = (SCREEN_SCRIPT.replace("TAG", &screen.tag))
        .replace("COUNT", &screen.buttons.len().to_string())
        .replace("PRESS", press.trim_end());
    let at = |name: &str, x, y| At {
        frame: 2,
        name: name.into(),
        x,
        y,
        ..At::default()
    };
    let text = |at, text: &str, size, height, colour: &str, wrap| Edit::Text {
        at,
        text: text.into(),
        variable: String::new(),
        size,
        font: "Aachen Std Bold".into(),
        height,
        colour: colour.into(),
        align: Align::Left,
        wrap,
    };
    let mut edits = vec![
        script(code),
        Edit::Box {
            at: at("background", 0.0, 0.0),
            size: [640.0, 480.0],
            colour: screen.background.clone(),
        },
    ];
    if !screen.heading.is_empty() {
        edits.push(text(
            at("heading", 60.0, 50.0),
            &screen.heading,
            [520.0, 40.0],
            26.0,
            "#FFFFFF",
            false,
        ));
    }
    if !screen.text.is_empty() {
        edits.push(text(
            at("words", 60.0, 100.0),
            &screen.text,
            [520.0, 160.0],
            14.0,
            "#D0D0D0",
            true,
        ));
    }
    for n in 0..screen.buttons.len() {
        edits.push(Edit::Place {
            at: at(&format!("button_{n}"), 60.0, 270.0 + 28.0 * n as f32),
            what: "mc_button".into(),
            movie: Some("shared".into()),
        });
    }
    // The scripts of the game do not tell capital letters from small ones: a
    // field called `leave` would hide the function `Leave`.
    for (name, x, shown) in [
        ("hint_key", 60.0, "[b=MenuCancel]"),
        ("hint_text", 110.0, "$pause_button_back"),
    ] {
        let size = [120.0, 24.0];
        edits.push(text(
            at(name, x, 430.0),
            shown,
            size,
            14.0,
            "#D0D0D0",
            false,
        ));
    }
    let mut start = String::new();
    for (n, button) in screen.buttons.iter().enumerate() {
        start += &format!("button_{n}.text = {};\n", quoted(&button.text));
    }
    if !screen.buttons.is_empty() {
        start += "Choose(0);\n";
    }
    edits.push(Edit::Script {
        clip: "root".into(),
        frame: 2,
        first: false,
        code: start + LOADED,
    });
    apply_all(&mut flash, &edits)?;
    Ok(flash)
}

/// Adds a screen: its movie, its line in the base movie and, with a message,
/// what opens it.
pub fn add_screen(
    game: &GameInstance,
    ws: &mut Workspace,
    index: &ResourceIndex,
    screen: &NewScreen,
) -> Result<Done> {
    let tag = screen.tag.as_str();
    check_tag(tag)?;
    if screen.buttons.len() > 5 {
        return Err(invalid("five buttons fit on a new screen"));
    }
    let title = match screen.movie.trim() {
        "" => format!("screen_{tag}"),
        name => name.to_lowercase(),
    };
    if !title.starts_with(|c: char| c.is_ascii_lowercase())
        || !(title.bytes()).all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(invalid(format!(
            "`{title}` cannot be the name of a movie: Latin letters, digits and _"
        )));
    }
    let label = format!("Add the screen {title} ({tag})");
    as_one(
        ws,
        |ws| {
            let base = game_movie(game, ws, index, "basescreen")?;
            if screen_tags(&base.open(game, ws)?)?.iter().any(|t| t == tag) {
                return Err(invalid(format!("there is a screen with the tag `{tag}`")));
            }
            if movies(game, ws, index).iter().any(|m| m.title == title) {
                return Err(invalid(format!("there is a movie `{title}`")));
            }
            let line = format!(
                "if (ds_depth == undefined) {{ ds_depth = 100; }}\n\
                 ds_depth = ds_depth + 1;\n\
                 mFileMap.{tag} = {{ mFile: \"{title}\", mDepth: ds_depth, mPause: false }};\n"
            );
            let mut done = edit(game, ws, &base, &[script(line)], None)?;
            let seed = identity::seed(ws, &format!("screen {title}"));
            add_movie(game, ws, index, &screen_movie(screen, &title)?, &seed)?;
            done.movies.push(title.clone());
            if let Some(message) = &screen.message {
                let words = Words::read(game, ws, index, None);
                let hash = signal_hash(ws, &words, &format!("screen {tag}"));
                let hud = game_movie(game, ws, index, "hud")?;
                let code = take_signal(
                    &format!("{tag}_show"),
                    hash,
                    &format!("_root.ShowScreen(\"{tag}\");"),
                );
                edit(game, ws, &hud, &[script(code)], None)?;
                add_signal(game, ws, index, message, hash, true)?;
                done.movies.push(hud.title);
            }
            done.operation = Some(label.clone());
            Ok(done)
        },
        |_| label.clone(),
    )
}
