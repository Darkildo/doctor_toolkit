//! Menus, screens and the HUD (`doctor_toolkit::screens`): the movies of the
//! interface, a picture of a frame, what is wrong, and changes and additions.

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use doctor_toolkit::screens::request::{self, Request, Shoot};
use doctor_toolkit::screens::{self};
use doctor_toolkit::workspace::Workspace;

use super::create::input_file;
use super::edit::finish;
use super::{Output, clamp};
use crate::state::{ToolResult, Toolkit, fail};

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ScreensParams {
    /// `list` (default): the movies; `show`: one as JSON; `picture`: a frame
    /// of it; `check`: what is wrong with it, or without `movie` with those
    /// the workspace changes.
    #[serde(default)]
    pub what: Option<String>,
    /// Title of the movie (`hud`, `selectmenu`, `basescreen`).
    #[serde(default)]
    pub movie: Option<String>,
    /// Its stream; `gf2/globals_global` when several have the movie.
    #[serde(default)]
    pub stream: Option<String>,
    /// `list`: only titles with this text.
    #[serde(default)]
    pub filter: Option<String>,
    /// `show`: only this character by its number.
    #[serde(default)]
    pub character: Option<u32>,
    /// `show`: scripts as text (long).
    #[serde(default)]
    pub scripts: Option<bool>,
    /// `picture`: the clip: `root` (default), a number, an exported name,
    /// names of instances with dots.
    #[serde(default)]
    pub clip: Option<String>,
    /// `picture`: the frame, from 1.
    #[serde(default)]
    pub frame: Option<usize>,
    /// `picture`: pixels for a unit of the 640×480 screen (default 1.5).
    #[serde(default)]
    pub scale: Option<f32>,
    /// `picture`: language of the strings (`en`).
    #[serde(default)]
    pub language: Option<String>,
    /// `list`, `show`: skip this many rows (paging).
    #[serde(default)]
    pub offset: Option<usize>,
    /// `list`, `show`: at most this many rows (default 100, at most 1000).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// The workspace, or an empty one that is never written.
fn read_workspace(kit: &Toolkit) -> ToolResult<Workspace> {
    Ok(match kit.workspace()? {
        Some(ws) => ws,
        None => Workspace::for_game(&kit.game, Some(&kit.workspace_dir))?,
    })
}

pub fn screens(kit: &Toolkit, p: ScreensParams) -> ToolResult<Output> {
    let ws = read_workspace(kit)?;
    let (game, index) = (&kit.game, kit.resources());
    let stream = p.stream.as_deref();
    let named = || match &p.movie {
        Some(title) => Ok(screens::find(game, &ws, index, stream, title)?),
        None => fail("give `movie`; `what: list` shows the movies"),
    };
    let (offset, limit) = (p.offset.unwrap_or(0), clamp(p.limit, 100, 1000));
    match p.what.as_deref().unwrap_or("list") {
        "list" => {
            let filter = p.filter.unwrap_or_default().to_lowercase();
            let mut movies = screens::movies(game, &ws, index);
            movies.retain(|m| m.title.to_lowercase().contains(&filter));
            Ok(Output::Json(json!({
                "total": movies.len(),
                "offset": offset,
                "movies": movies.iter().skip(offset).take(limit).map(|m| m.to_json()).collect::<Vec<_>>(),
                "note": "in_program: the game seems to take the movie from its program, not \
                         from this file",
            })))
        }
        "show" => {
            let movie = named()?;
            let flash = movie.open(game, &ws)?;
            let mut value = screens::describe(&flash, p.scripts.unwrap_or(false))?;
            if let Some(list) = value["characters"].as_array_mut() {
                let total = list.len();
                list.retain(|c| p.character.is_none_or(|id| c["character"] == id));
                let page: Vec<_> = list.drain(..).skip(offset).take(limit).collect();
                value["characters"] = page.into();
                value["character_count"] = total.into();
                value["offset"] = offset.into();
            }
            Ok(Output::Json(value))
        }
        "picture" => {
            let movie = named()?;
            let shot = request::shoot(
                game,
                &ws,
                index,
                &Shoot {
                    movie: &movie.title,
                    stream: Some(&movie.key.stream),
                    clip: p.clip.as_deref().unwrap_or("root"),
                    frame: p.frame.unwrap_or(1),
                    scale: p.scale.unwrap_or(1.5).clamp(0.25, 3.0),
                    language: p.language.as_deref(),
                },
            )?;
            Ok(Output::Image {
                png: shot.png,
                info: shot.info,
            })
        }
        "check" => {
            let one = p.movie.is_some().then(named).transpose()?;
            let found = request::check_movies(game, &ws, index, one.as_ref())?;
            Ok(Output::Json(json!({
                "movies": found.iter().map(|(m, problems)| json!({
                    "movie": m.title,
                    "stream": m.key.stream,
                    "problems": problems,
                })).collect::<Vec<_>>(),
            })))
        }
        other => fail(format!(
            "unknown `what`: `{other}`: list, show, picture or check"
        )),
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct EditScreensParams {
    #[serde(flatten)]
    pub request: Request,
}

pub fn edit_screens(kit: &Toolkit, p: EditScreensParams) -> ToolResult<Output> {
    for picture in p.request.pictures() {
        input_file(picture)?;
    }
    let mut access = kit.write_workspace("edit_screens")?;
    let ws = &mut access.ws;
    let since = ws.head();
    let done = request::run(&kit.game, ws, kit.resources(), &p.request, None)?;
    let label = done.operation.clone().unwrap_or_default();
    finish(ws, since, &label, serde_json::to_value(&done)?)
}
