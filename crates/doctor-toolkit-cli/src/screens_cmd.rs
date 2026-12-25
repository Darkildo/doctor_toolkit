//! `screens`: menus, screens and the HUD of the game. What it does is in
//! [`doctor_toolkit::screens`].

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use serde_json::json;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::resource::flash::ops::Edit;
use doctor_toolkit::screens::recipes::{
    Action, Button, CounterChange, HudElement, MenuItem, NewScreen, Shown,
};
use doctor_toolkit::screens::request::{self, Request, Shoot};
use doctor_toolkit::screens::{self};
use doctor_toolkit::workspace::Workspace;

use crate::workspace_cmd::{self, EditMode};

#[derive(Subcommand)]
pub enum ScreensCommand {
    /// List the interface files (movies)
    List(List),
    /// Show a movie: clips, frames, texts, pictures, scripts (JSON)
    Show(Show),
    /// Draw a frame of a movie into a PNG file
    ///
    /// Scripts do not run: what they attach, hide or write is not drawn.
    Render(Render),
    /// Check movies: missing pictures, frames and clips, letters no font
    /// draws, texts longer than their fields
    ///
    /// Without a name: the movies the workspace changes or adds, and only
    /// what the changes brought.
    Check(Check),
    /// Edit a movie: clips, texts, pictures, boxes, scripts, frames
    ///
    /// The file is a JSON list of edits (docs/screens.md); names of pictures
    /// start at its folder.
    Edit(EditMovie),
    /// Set the texts of a text field in several languages
    Words(Words),
    /// Add an item to the pause menu
    MenuItem(AddMenuItem),
    /// Add an element to the HUD that follows a value
    Hud(AddHud),
    /// Add a screen
    New(AddScreen),
    /// Do what a JSON file says: any of the operations above in the form the
    /// tool `edit_screens` of the MCP server takes
    Do(Do),
}

#[derive(Args)]
pub struct List {
    game_dir: PathBuf,
    /// Only those whose title has this text
    filter: Option<String>,
    /// Print as JSON
    #[arg(long)]
    json: bool,
    /// Workspace directory [default: <GAME_DIR>/_doctor_toolkit/workspace]
    #[arg(long, value_name = "DIR")]
    workspace_dir: Option<PathBuf>,
}

/// The game, a movie of it and the workspace.
#[derive(Args)]
pub struct Of {
    game_dir: PathBuf,
    /// Title of the movie (`screens list`)
    movie: String,
    /// Its stream [default: gf2/globals_global when several have it]
    #[arg(long)]
    stream: Option<String>,
}

#[derive(Args)]
pub struct Show {
    #[command(flatten)]
    of: Of,
    /// Print the scripts as text
    #[arg(long)]
    scripts: bool,
    /// Workspace directory [default: <GAME_DIR>/_doctor_toolkit/workspace]
    #[arg(long, value_name = "DIR")]
    workspace_dir: Option<PathBuf>,
}

#[derive(Args)]
pub struct Render {
    #[command(flatten)]
    of: Of,
    /// Clip to draw: a number, an exported name, names of instances with dots
    #[arg(long, default_value = "root")]
    clip: String,
    /// Frame, from 1
    #[arg(long, default_value_t = 1)]
    frame: usize,
    /// Pixels for a unit of the movie (the screen is 640×480)
    #[arg(long, default_value_t = 2.0)]
    scale: f32,
    /// Language of the strings
    #[arg(long)]
    language: Option<String>,
    #[arg(short, long)]
    output: PathBuf,
    /// Workspace directory [default: <GAME_DIR>/_doctor_toolkit/workspace]
    #[arg(long, value_name = "DIR")]
    workspace_dir: Option<PathBuf>,
}

#[derive(Args)]
pub struct Check {
    game_dir: PathBuf,
    /// Title of the movie [default: all the workspace changes]
    movie: Option<String>,
    #[arg(long, requires = "movie")]
    stream: Option<String>,
    /// Print as JSON
    #[arg(long)]
    json: bool,
    /// Workspace directory [default: <GAME_DIR>/_doctor_toolkit/workspace]
    #[arg(long, value_name = "DIR")]
    workspace_dir: Option<PathBuf>,
}

#[derive(Args)]
pub struct EditMovie {
    #[command(flatten)]
    of: Of,
    /// JSON file with the edits
    edits: PathBuf,
    #[command(flatten)]
    mode: EditMode,
}

#[derive(Args)]
pub struct Words {
    #[command(flatten)]
    of: Of,
    /// The text field: a number or names of instances with dots
    what: String,
    /// Name of the string it shows; made when no table has it
    name: String,
    /// Text in one language (repeatable)
    #[arg(long = "text", value_name = "CODE=TEXT", required = true)]
    texts: Vec<String>,
    #[command(flatten)]
    mode: EditMode,
}

/// What a button or an item does.
#[derive(Args)]
#[group(required = true, multiple = false)]
pub struct ActionArgs {
    /// Opens the screen with this tag
    #[arg(long, value_name = "TAG")]
    opens: Option<String>,
    /// Runs this script (docs/screens.md)
    #[arg(long, value_name = "CODE")]
    script: Option<String>,
}

#[derive(Args)]
pub struct AddMenuItem {
    game_dir: PathBuf,
    /// Its text, or `$name` of a string
    text: String,
    #[command(flatten)]
    action: ActionArgs,
    #[command(flatten)]
    mode: EditMode,
}

#[derive(Args)]
#[group(id = "shows", required = true, multiple = true)]
pub struct ShownArgs {
    /// Shows the health of the player
    #[arg(long, conflicts_with_all = ["money", "expression", "count"])]
    health: bool,
    /// Shows the money of the player
    #[arg(long, conflicts_with_all = ["expression", "count"])]
    money: bool,
    /// Shows this expression of the script language
    #[arg(long, value_name = "CODE", conflicts_with = "count")]
    expression: Option<String>,
    /// Counts a message: `MESSAGE=5` adds 5, `MESSAGE:=0` sets 0 (repeatable)
    #[arg(long, value_name = "MESSAGE=N")]
    count: Vec<String>,
}

#[derive(Args)]
pub struct AddHud {
    game_dir: PathBuf,
    /// Name of its clip: Latin letters, digits, `_`
    name: String,
    #[command(flatten)]
    shows: ShownArgs,
    /// Number a counter starts with
    #[arg(long, default_value_t = 0, allow_hyphen_values = true)]
    start: i32,
    /// Written before the value
    #[arg(long, default_value = "")]
    label: String,
    /// Place on the screen of 640×480
    #[arg(long, value_name = "X,Y")]
    at: String,
    /// Width and height
    #[arg(long, value_name = "W,H", default_value = "150,20")]
    size: String,
    /// Height of the letters
    #[arg(long, default_value_t = 14.0)]
    height: f32,
    #[arg(long, default_value = "#FFFFFF")]
    colour: String,
    /// Colour of a box behind it, `#AARRGGBB`
    #[arg(long)]
    background: Option<String>,
    #[command(flatten)]
    mode: EditMode,
}

#[derive(Args)]
pub struct AddScreen {
    game_dir: PathBuf,
    /// Four lower-case letters or digits scripts and items open it by
    tag: String,
    /// Title of its movie [default: screen_<tag>]
    #[arg(long, default_value = "")]
    movie: String,
    #[arg(long, default_value = "")]
    heading: String,
    /// The text under the heading
    #[arg(long, default_value = "")]
    text: String,
    /// Button that closes the screen (repeatable)
    #[arg(long, value_name = "TEXT")]
    close_button: Vec<String>,
    /// Button that opens another screen (repeatable)
    #[arg(long, value_name = "TEXT=TAG")]
    open_button: Vec<String>,
    /// Colour that covers the game
    #[arg(long, default_value = "#D9100808")]
    background: String,
    /// Message that opens it in the game
    #[arg(long)]
    message: Option<String>,
    #[command(flatten)]
    mode: EditMode,
}

#[derive(Args)]
pub struct Do {
    game_dir: PathBuf,
    /// JSON file; names of pictures start at its folder
    request: PathBuf,
    #[command(flatten)]
    mode: EditMode,
}

pub fn screens(command: ScreensCommand) -> Result<()> {
    match command {
        ScreensCommand::List(args) => list(&args),
        ScreensCommand::Show(args) => show(&args),
        ScreensCommand::Render(args) => render(&args),
        ScreensCommand::Check(args) => check(&args),
        ScreensCommand::Edit(args) => {
            let edits: Vec<Edit> = serde_json::from_str(&read(&args.edits)?)
                .with_context(|| args.edits.display().to_string())?;
            let request = Request::Edit {
                movie: args.of.movie,
                stream: args.of.stream,
                edits,
            };
            make(&args.of.game_dir, &request, args.edits.parent(), &args.mode)
        }
        ScreensCommand::Words(args) => {
            let words = (args.texts.iter())
                .map(|t| pair(t).map(|(a, b)| (a.to_owned(), b.to_owned())))
                .collect::<Result<_>>()?;
            let request = Request::Words {
                movie: args.of.movie,
                stream: args.of.stream,
                what: args.what,
                name: args.name,
                words,
            };
            make(&args.of.game_dir, &request, None, &args.mode)
        }
        ScreensCommand::MenuItem(args) => {
            let action = match (args.action.opens, args.action.script) {
                (Some(tag), _) => Action::Open(tag),
                (_, Some(code)) => Action::Script(code),
                _ => bail!("give --opens or --script"),
            };
            let request = Request::MenuItem(MenuItem {
                text: args.text,
                action,
            });
            make(&args.game_dir, &request, None, &args.mode)
        }
        ScreensCommand::Hud(args) => {
            let [x, y] = two(&args.at)?;
            let request = Request::HudElement(HudElement {
                name: args.name,
                label: args.label,
                shows: shown(args.shows, args.start)?,
                x,
                y,
                size: two(&args.size)?,
                height: args.height,
                colour: args.colour,
                align: Default::default(),
                background: args.background,
            });
            make(&args.game_dir, &request, None, &args.mode)
        }
        ScreensCommand::New(args) => {
            let mut buttons = Vec::new();
            for text in &args.open_button {
                let (text, tag) = pair(text)?;
                buttons.push(Button {
                    text: text.into(),
                    action: Action::Open(tag.into()),
                });
            }
            buttons.extend(args.close_button.into_iter().map(|text| Button {
                text,
                action: Action::Close,
            }));
            let request = Request::Screen(NewScreen {
                tag: args.tag,
                movie: args.movie,
                heading: args.heading,
                text: args.text,
                buttons,
                background: args.background,
                message: args.message,
            });
            make(&args.game_dir, &request, None, &args.mode)
        }
        ScreensCommand::Do(args) => {
            let request: Request = serde_json::from_str(&read(&args.request)?)
                .with_context(|| args.request.display().to_string())?;
            make(&args.game_dir, &request, args.request.parent(), &args.mode)
        }
    }
}

fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))
}

fn pair(text: &str) -> Result<(&str, &str)> {
    let (a, b) = text
        .split_once('=')
        .with_context(|| format!("`{text}`: NAME=VALUE expected"))?;
    Ok((a.trim(), b.trim()))
}

fn two(text: &str) -> Result<[f32; 2]> {
    let numbers: Vec<f32> = (text.split(','))
        .map(|n| n.trim().parse())
        .collect::<Result<_, _>>()
        .with_context(|| format!("`{text}`: two numbers with a comma expected"))?;
    match numbers[..] {
        [a, b] => Ok([a, b]),
        _ => bail!("`{text}`: two numbers with a comma expected"),
    }
}

fn shown(args: ShownArgs, start: i32) -> Result<Shown> {
    if args.health {
        return Ok(Shown::Health);
    }
    if args.money {
        return Ok(Shown::Money);
    }
    if let Some(code) = args.expression {
        return Ok(Shown::Expression(code));
    }
    let changes = (args.count.iter())
        .map(|text| {
            let (message, by) = pair(text)?;
            Ok(CounterChange {
                by: by
                    .parse()
                    .with_context(|| format!("`{by}` is not a whole number"))?,
                set: message.ends_with(':'),
                message: message.trim_end_matches(':').trim().to_owned(),
            })
        })
        .collect::<Result<_>>()?;
    Ok(Shown::Counter { start, changes })
}

/// Does `request` in the workspace and says what it did.
fn make(game_dir: &Path, request: &Request, dir: Option<&Path>, mode: &EditMode) -> Result<()> {
    let game = GameInstance::open(game_dir)?;
    let mut ws = workspace_cmd::open_for_edit(&game, mode)?;
    let (index, _) = game.build_index(|_| {});
    let dir = match dir {
        Some(dir) if dir.as_os_str().is_empty() => Some(std::env::current_dir()?),
        Some(dir) => Some(std::path::absolute(dir)?),
        None => None,
    };
    let done = request::run(&game, &mut ws, &index, request, dir.as_deref())?;
    match &done.operation {
        Some(label) => out!("{label}: {}", done.movies.join(", ")),
        None => {
            out!("nothing to change");
            return Ok(());
        }
    }
    for note in &done.notes {
        out!("note: {note}");
    }
    let mut streams: Vec<String> = ws.changes().map(|c| c.key.stream.clone()).collect();
    streams.sort_unstable();
    streams.dedup();
    workspace_cmd::finish_edit(&game, &mut ws, mode, streams)
}

fn list(args: &List) -> Result<()> {
    let game = GameInstance::open(&args.game_dir)?;
    let ws = Workspace::for_game(&game, args.workspace_dir.as_deref())?;
    let (index, _) = game.build_index(|_| {});
    let filter = args.filter.as_deref().unwrap_or("").to_lowercase();
    let mut movies = screens::movies(&game, &ws, &index);
    movies.retain(|m| m.title.to_lowercase().contains(&filter));
    if args.json {
        let list: Vec<_> = movies.iter().map(|m| m.to_json()).collect();
        out!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(());
    }
    for m in &movies {
        let mut marks = Vec::new();
        if m.at == screens::MovieAt::Added {
            marks.push("added");
        } else if m.changed {
            marks.push("changed");
        }
        if m.in_program() {
            marks.push("the game seems to use its own copy");
        }
        out!("{:<20} {:<22} {}", m.title, m.key.stream, marks.join(", "));
    }
    Ok(())
}

fn show(args: &Show) -> Result<()> {
    let game = GameInstance::open(&args.of.game_dir)?;
    let ws = Workspace::for_game(&game, args.workspace_dir.as_deref())?;
    let (index, _) = game.build_index(|_| {});
    let movie = screens::find(
        &game,
        &ws,
        &index,
        args.of.stream.as_deref(),
        &args.of.movie,
    )?;
    let value = screens::describe(&movie.open(&game, &ws)?, args.scripts)?;
    out!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

fn render(args: &Render) -> Result<()> {
    let game = GameInstance::open(&args.of.game_dir)?;
    let ws = Workspace::for_game(&game, args.workspace_dir.as_deref())?;
    let (index, _) = game.build_index(|_| {});
    let shot = request::shoot(
        &game,
        &ws,
        &index,
        &Shoot {
            movie: &args.of.movie,
            stream: args.of.stream.as_deref(),
            clip: &args.clip,
            frame: args.frame,
            scale: args.scale,
            language: args.language.as_deref(),
        },
    )?;
    std::fs::write(&args.output, &shot.png)
        .with_context(|| format!("cannot write {}", args.output.display()))?;
    for i in shot.info["instances"].as_array().into_iter().flatten() {
        out!(
            "depth {:<5} {:<24} character {:<5} {}",
            i["depth"],
            i["name"].as_str().unwrap_or(""),
            i["character"],
            match &i["bounds"] {
                serde_json::Value::Null => "nothing to show".to_owned(),
                b => b.to_string(),
            }
        );
    }
    out!("wrote {}", args.output.display());
    Ok(())
}

fn check(args: &Check) -> Result<()> {
    let game = GameInstance::open(&args.game_dir)?;
    let ws = Workspace::for_game(&game, args.workspace_dir.as_deref())?;
    let (index, _) = game.build_index(|_| {});
    let one = args
        .movie
        .as_deref()
        .map(|name| screens::find(&game, &ws, &index, args.stream.as_deref(), name))
        .transpose()?;
    let found = request::check_movies(&game, &ws, &index, one.as_ref())?;
    let errors = found
        .iter()
        .flat_map(|(_, p)| p)
        .filter(|p| p.error)
        .count();
    if args.json {
        let list: Vec<_> = (found.iter())
            .map(|(m, p)| json!({"movie": m.title, "stream": m.key.stream, "problems": p}))
            .collect();
        out!("{}", serde_json::to_string_pretty(&list)?);
    } else {
        for (movie, problems) in &found {
            out!(
                "{} ({}): {} problem(s)",
                movie.title,
                movie.key.stream,
                problems.len()
            );
            for p in problems {
                out!(
                    "  {}: {}",
                    if p.error { "error" } else { "warning" },
                    p.what
                );
            }
        }
        if found.is_empty() {
            out!("the workspace changes no movies");
        }
    }
    if errors > 0 {
        bail!("{errors} error(s)");
    }
    Ok(())
}
