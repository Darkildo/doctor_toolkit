//! What the command line, the MCP server and the window ask for, in one form:
//! `screens do` reads it as JSON, the tool `edit_screens` takes it.

use serde::{Deserialize, Serialize};

use super::recipes::{HudElement, MenuItem, NewScreen, add_hud_element, add_menu_item, add_screen};
use super::*;

/// One undoable operation on the interface.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Request {
    /// Edits of one movie, all or none.
    Edit {
        /// Title of the movie, as the list of movies shows it.
        movie: String,
        /// Its stream; that of the running game (`gf2/globals_global`) when
        /// several streams have the movie.
        #[serde(default)]
        stream: Option<String>,
        edits: Vec<Edit>,
    },
    /// The texts of a text field in several languages.
    Words {
        movie: String,
        #[serde(default)]
        stream: Option<String>,
        /// The field: a number, or names of instances with dots.
        what: String,
        /// Name of the string the field shows; it is made when no table has
        /// it.
        name: String,
        /// Language code (`en`) → text.
        words: BTreeMap<String, String>,
    },
    /// A new item at the end of the pause menu.
    MenuItem(MenuItem),
    /// A new element of the HUD that follows a value.
    HudElement(HudElement),
    /// A new screen.
    Screen(NewScreen),
}

impl Request {
    /// The picture files it reads.
    pub fn pictures(&self) -> Vec<&str> {
        match self {
            Self::Edit { edits, .. } => (edits.iter())
                .filter_map(|e| match e {
                    Edit::Picture { image, .. } => Some(image.as_str()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

/// Does what `request` says as one undoable operation. Relative names of
/// pictures start at `dir`.
pub fn run(
    game: &GameInstance,
    ws: &mut Workspace,
    index: &ResourceIndex,
    request: &Request,
    dir: Option<&Path>,
) -> Result<Done> {
    match request {
        Request::Edit {
            movie,
            stream,
            edits,
        } => {
            let movie = find(game, ws, index, stream.as_deref(), movie)?;
            edit(game, ws, &movie, edits, dir)
        }
        Request::Words {
            movie,
            stream,
            what,
            name,
            words,
        } => {
            let movie = find(game, ws, index, stream.as_deref(), movie)?;
            let name = name.trim().trim_start_matches('$');
            set_words(game, ws, index, &movie, what, name, words)
        }
        Request::MenuItem(item) => add_menu_item(game, ws, index, item),
        Request::HudElement(element) => add_hud_element(game, ws, index, element),
        Request::Screen(screen) => add_screen(game, ws, index, screen),
    }
}

/// A picture of a movie for a surface: PNG and what it shows.
#[derive(Debug)]
pub struct Shot {
    pub png: Vec<u8>,
    pub info: Value,
}

/// What to draw.
#[derive(Debug, Clone)]
pub struct Shoot<'a> {
    pub movie: &'a str,
    pub stream: Option<&'a str>,
    /// The clip: `root`, a number, an exported name, names with dots.
    pub clip: &'a str,
    /// From 1.
    pub frame: usize,
    pub scale: f32,
    pub language: Option<&'a str>,
}

/// Draws a frame of a movie as a PNG file.
pub fn shoot(
    game: &GameInstance,
    ws: &Workspace,
    index: &ResourceIndex,
    what: &Shoot<'_>,
) -> Result<Shot> {
    let movie = find(game, ws, index, what.stream, what.movie)?;
    let flash = movie.open(game, ws)?;
    let clip = flash.resolve(&what.clip.into())?;
    let frame = (what.frame.checked_sub(1))
        .ok_or_else(|| Error::InvalidArgument("frames count from 1".into()))?;
    let mut lib = render::Library::new(game, ws, index, what.language);
    let (drawn, origin) =
        render::render(&mut lib, &movie.key.stream, &flash, clip, frame, what.scale)?;
    let image = &drawn.image;
    Ok(Shot {
        png: crate::resource::pixels::encode_png(image.width, image.height, &image.rgba)?,
        info: json!({
            "movie": movie.title,
            "stream": movie.key.stream,
            "clip": clip,
            "frame": what.frame,
            "corner": origin,
            "scale": what.scale,
            "instances": drawn.instances,
            "missing_letters": drawn.missing.iter().collect::<String>(),
            "note": "scripts do not run here: what they attach, hide or write is not shown",
        }),
    })
}

/// The problems of one movie, or with `None` of every movie the workspace
/// changes or adds, as `(movie, problems)`; those of a movie of the game are
/// told only when the workspace brought them.
pub fn check_movies(
    game: &GameInstance,
    ws: &Workspace,
    index: &ResourceIndex,
    one: Option<&Movie>,
) -> Result<Vec<(Movie, Vec<check::Problem>)>> {
    let lib = render::Library::new(game, ws, index, None);
    let of = match one {
        Some(one) => vec![one.clone()],
        None => (lib.movies.iter().filter(|m| m.changed).cloned()).collect(),
    };
    let mut out = Vec::new();
    for movie in of {
        let before = match (one, &movie.at) {
            (None, MovieAt::Game { .. }) => ws.original_data(&movie.key)?,
            _ => None,
        };
        let data = movie.data(game, ws)?;
        let found = check::of_data(&lib, &movie.key.stream, &data, before.as_deref());
        out.push((movie, found));
    }
    Ok(out)
}
