//! `people`: do the characters get to their places; `line-times`: do the
//! texts of a line fit its voice.

use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};
use clap::Args;

use doctor_toolkit::cutscene::ops::SubtitleEdit;
use doctor_toolkit::game::GameInstance;
use doctor_toolkit::level::reach::check::{self, LevelPeople, level_of};
use doctor_toolkit::line_times::{self, Languages, Origin, Scale};
use doctor_toolkit::workspace::{FILES, Workspace};
use doctor_toolkit::{dialogue, sound};

use crate::workspace_cmd::{self, EditMode, ReadMode};

#[derive(Args)]
pub struct PeopleArgs {
    game_dir: PathBuf,
    /// A stream or a prefix of streams (`gf2/queens`, `gf2/miami/local/bonita`)
    stream: String,
    /// Ask about one way instead: from this place (needs `--to`)
    #[arg(long, value_name = "X,Y,Z", value_parser = place, allow_hyphen_values = true, requires = "to")]
    from: Option<[f32; 3]>,
    /// Where the way leads
    #[arg(long, value_name = "X,Y,Z", value_parser = place, allow_hyphen_values = true, requires = "from")]
    to: Option<[f32; 3]>,
    /// Only the navigation graphs, without the collision (walls, ground)
    #[arg(long)]
    graphs_only: bool,
    /// List the characters off the graphs too (the game has them: guards on roofs)
    #[arg(long)]
    off_graph: bool,
    /// Print JSON
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    read: ReadMode,
}

fn place(s: &str) -> Result<[f32; 3], String> {
    let v: Vec<f32> = s
        .split(',')
        .map(|p| p.trim().parse::<f32>().map_err(|e| format!("{p}: {e}")))
        .collect::<Result<_, _>>()?;
    <[f32; 3]>::try_from(v).map_err(|_| "three numbers expected: x,y,z".to_owned())
}

/// The workspace to read; an empty one when the game has none.
struct Edits {
    ws: Workspace,
    _empty: Option<tempfile::TempDir>,
}

fn edits(game: &GameInstance, ws: Option<Workspace>) -> Result<Edits> {
    if let Some(ws) = ws {
        return Ok(Edits { ws, _empty: None });
    }
    let dir = tempfile::tempdir()?;
    Ok(Edits {
        ws: Workspace::for_game(game, Some(&dir.path().join("ws")))?,
        _empty: Some(dir),
    })
}

pub fn people(args: &PeopleArgs) -> Result<()> {
    let (game, index, ws) = args.read.open_index(&args.game_dir)?;
    let edits = edits(&game, ws)?;
    let ws = &edits.ws;
    let game = std::sync::Arc::new(game);
    let stream = args.stream.trim().replace('\\', "/").to_ascii_lowercase();
    if let (Some(from), Some(to)) = (args.from, args.to) {
        let people = LevelPeople::load(&game, &index, Some(ws), &level_of(&stream))?;
        let way = people.nets.way(from, to);
        if args.json {
            out!("{}", serde_json::to_string_pretty(&way)?);
        } else {
            out!("{}", way.text());
        }
        if !way.is_ok() {
            bail!("nobody walks there");
        }
        return Ok(());
    }
    let r = check::check(
        &game,
        &index,
        ws,
        &check::Params {
            streams: stream,
            stand: !args.graphs_only,
        },
    )?;
    if args.json {
        out!("{}", serde_json::to_string_pretty(&r)?);
    } else {
        out!(
            "{} navigation graphs ({} nodes), {} places where somebody appears, {} posts and \
             scene points; {} characters are sent to one, {} places looked at in the collision",
            r.graphs,
            r.nodes,
            r.spawns,
            r.posts,
            r.sent,
            r.stood
        );
        for f in &r.findings {
            out!("{}: {}", f.stream, f.text());
        }
        if !r.as_in_game.is_empty() {
            out!(
                "{} more look wrong and are so in the unchanged game (--off-graph lists them)",
                r.as_in_game.len()
            );
        }
        if args.off_graph {
            for f in &r.as_in_game {
                out!("as in the game: {}: {}", f.stream, f.text());
            }
            for o in &r.off_graph {
                let [x, y, z] = o.at;
                out!(
                    "off the graphs: {} {} at ({x:.1}, {y:.1}, {z:.1}): {}",
                    o.stream,
                    o.object,
                    o.reach.text()
                );
            }
        } else if !r.off_graph.is_empty() {
            out!(
                "{} are off the graphs and stay where they appear (--off-graph lists them)",
                r.off_graph.len()
            );
        }
        if r.findings.is_empty() {
            out!("everybody gets to his place");
        }
    }
    if !r.findings.is_empty() {
        bail!("{} finding(s)", r.findings.len());
    }
    Ok(())
}

#[derive(Args)]
pub struct LineTimesArgs {
    game_dir: PathBuf,
    /// A speech file: its entry in the archives, its name or a part of it
    #[arg(long, value_name = "FILE")]
    speech: Option<String>,
    /// The stream of a cut-scene
    #[arg(long, value_name = "STREAM")]
    scene: Option<String>,
    /// A movie (`fmv01`)
    #[arg(long, value_name = "MOVIE")]
    movie: Option<String>,
    /// A dialogue: every line and every choice of it
    #[arg(long, value_name = "DIALOGUE")]
    dialogue: Option<String>,
    /// Only the lines with something that does not fit
    #[arg(long)]
    problems: bool,
    /// Move the borders of this text of a movie (cut-scenes: `cutscene subtitle`)
    #[arg(long, value_name = "LINE", requires = "movie")]
    line: Option<usize>,
    /// With `--line`: its new start in milliseconds
    #[arg(long, requires = "line")]
    start: Option<u32>,
    /// With `--line`: its new length in milliseconds
    #[arg(long, requires = "line")]
    duration: Option<u32>,
    /// Print JSON
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    mode: EditMode,
}

pub fn line_times(args: &LineTimesArgs) -> Result<()> {
    let asked = [&args.speech, &args.scene, &args.movie, &args.dialogue];
    if asked.iter().filter(|a| a.is_some()).count() != 1 {
        bail!("give one of --speech, --scene, --movie, --dialogue");
    }
    let read = ReadMode {
        original: false,
        workspace_dir: args
            .mode
            .workspace_dir
            .clone()
            .filter(|d| args.line.is_none() || Workspace::exists(d)),
    };
    if let (Some(line), Some(movie)) = (args.line, &args.movie) {
        let (game, _) = read.open(&args.game_dir)?;
        let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
        let edit = SubtitleEdit {
            line,
            start_ms: args.start,
            duration_ms: args.duration,
        };
        let since = ws.head();
        let origin = Origin::Movie {
            movie: movie.clone(),
        };
        let (label, note) = line_times::retime(&game, &mut ws, &origin, &edit)?;
        debug_assert!(ws.head() > since);
        out!("{label}");
        if let Some(note) = note {
            out!("  {note}");
        }
        let mut streams: Vec<String> = ws
            .changes()
            .filter(|c| c.key.type_id == doctor_toolkit::resource::tob::TYPE_TOB)
            .map(|c| c.key.stream.clone())
            .collect();
        streams.dedup();
        streams.push(FILES.to_owned());
        return workspace_cmd::finish_edit(&game, &mut ws, &args.mode, streams);
    }
    let (game, index, ws) = read.open_index(&args.game_dir)?;
    let edits = edits(&game, ws)?;
    let ws = &edits.ws;
    let mut wave = Vec::new();
    let mut scales: Vec<Scale> = if let Some(name) = &args.speech {
        let entry = line_times::speech_entry(&game, name)?;
        let data = sound::archive_sound_data(&game, Some(ws), &entry)?;
        wave = line_times::wave(&data, WIDTH)?;
        vec![line_times::of_speech(&game, ws, &entry)?]
    } else if let Some(stream) = &args.scene {
        line_times::of_scene(&game, ws, stream, None)?
    } else if let Some(movie) = &args.movie {
        vec![line_times::of_movie(&game, ws, &index, movie)?]
    } else {
        let name = args.dialogue.as_deref().unwrap_or_default();
        let catalog = crate::dialogue_cmd::catalog(&game, Some(ws))?;
        let d = catalog
            .find(name)
            .with_context(|| format!("no dialogue `{name}`: `dialogues` lists them"))?;
        let tree = dialogue::load(&game, Some(ws), d)?;
        let languages = Languages::load(&game, ws, &index)?;
        line_times::of_dialogue(&catalog, &game, ws, &languages, d, &tree)
            .into_iter()
            .map(|(_, s)| s)
            .collect()
    };
    if args.problems {
        scales.retain(|s| !s.problems.is_empty());
    }
    if args.json {
        out!("{}", serde_json::to_string_pretty(&scales)?);
        return Ok(());
    }
    for s in &scales {
        print(s, &wave);
    }
    Ok(())
}

/// Characters of the scale.
const WIDTH: usize = 60;

fn print(s: &Scale, wave: &[f32]) {
    let whole = s.length().max(0.001);
    let voice = s
        .voice
        .map_or(String::new(), |v| format!(", voice {v:.2} s"));
    let answer = (s.answer).map_or(String::new(), |v| format!(", {v:.1} s to answer"));
    out!("{} ({whole:.2} s{voice}{answer})", s.title);
    if !wave.is_empty() {
        const MARKS: [char; 6] = [' ', '.', ':', '|', 'I', '#'];
        let line: String = wave
            .iter()
            .map(|v| MARKS[((v * 1.6).min(1.0) * 5.0).round() as usize])
            .collect();
        out!("  [{line}]");
    }
    for b in &s.bars {
        let at = |ms: f64| ((ms / 1000.0 / whole * WIDTH as f64) as usize).min(WIDTH);
        let (a, z) = (
            at(f64::from(b.start_ms)),
            at(f64::from(b.start_ms) + f64::from(b.duration_ms)),
        );
        let z = z.max(a + 1).min(WIDTH.max(a + 1));
        out!(
            "  [{}{}{}] {}: {:.2}-{:.2} s",
            " ".repeat(a),
            "=".repeat(z - a),
            " ".repeat(WIDTH.saturating_sub(z)),
            b.line,
            f64::from(b.start_ms) / 1000.0,
            (f64::from(b.start_ms) + f64::from(b.duration_ms)) / 1000.0
        );
        for (language, text) in &b.texts {
            out!("      {language}: {text}");
        }
    }
    for p in &s.problems {
        out!("  ! {}", p.text());
    }
}
