//! `cutscene create`, `change`, `check`, `example`: cut-scenes made from a
//! description, and changes of what one is made of. What they do is in
//! [`doctor_toolkit::cutscene::build`], shared with the editor and the MCP
//! server.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use clap::Args;

use doctor_toolkit::cutscene::build::{self, Change};
use doctor_toolkit::cutscene::check::{self, Severity};
use doctor_toolkit::cutscene::spec::CutsceneSpec;
use doctor_toolkit::cutscene::{Cutscene, Source, ops};

use crate::workspace_cmd::{self, EditMode, ReadMode};

#[derive(Args)]
pub struct Create {
    game_dir: PathBuf,
    /// File with the description; `-` reads the standard input
    from: PathBuf,
    /// Print JSON
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    mode: EditMode,
}

#[derive(Args)]
pub struct ChangeArgs {
    game_dir: PathBuf,
    /// Stream of the cut-scene (the folder of its shots)
    stream: String,
    /// GUID of the sequence object, for a stream with several cut-scenes
    #[arg(long)]
    sequence: Option<String>,
    /// File with a change or a list of changes in JSON; `-` reads the
    /// standard input
    from: PathBuf,
    /// Print JSON
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    mode: EditMode,
}

#[derive(Args)]
pub struct Check {
    game_dir: PathBuf,
    /// Stream of the cut-scene [default: every cut-scene the workspace made
    /// or changed]
    stream: Option<String>,
    /// Print JSON
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    read: ReadMode,
}

/// Fails when something of a cut-scene cannot play.
pub fn check(args: &Check) -> Result<()> {
    let (game, index, ws) = args.read.open_index(&args.game_dir)?;
    let streams = match (&args.stream, &ws) {
        (Some(stream), _) => vec![stream.clone()],
        (None, Some(ws)) => check::changed(&game, ws)?,
        (None, None) => Vec::new(),
    };
    let languages = check::languages(&game, &index);
    let source = Source::new(&game, ws.as_ref());
    let mut rows = Vec::new();
    let mut bad = false;
    for stream in &streams {
        let (at, _) = ops::locate(&game, stream, None)?;
        let scene = Cutscene::load(&source, at, None)?;
        let findings = check::check(&source, &languages, &scene)?;
        bad |= findings.iter().any(|f| f.severity == Severity::Error);
        if !args.json {
            out!(
                "{} ({:.2} s): {} finding(s)",
                scene.stream_name,
                scene.duration(),
                findings.len()
            );
            for f in &findings {
                let severity = match f.severity {
                    Severity::Error => "error",
                    Severity::Warning => "warning",
                    Severity::Note => "note",
                };
                let shot = f
                    .shot
                    .as_ref()
                    .map(|s| format!("{s}: "))
                    .unwrap_or_default();
                out!("  {severity}: {shot}{}", f.text);
            }
        }
        rows.push(serde_json::json!({
            "stream": scene.stream_name,
            "seconds": scene.duration(),
            "findings": findings,
        }));
    }
    if args.json {
        out!("{}", serde_json::to_string_pretty(&rows)?);
    } else if streams.is_empty() {
        out!("the workspace makes and changes no cut-scene; give the stream of one");
    }
    if bad {
        anyhow::bail!("a cut-scene cannot play as it is");
    }
    Ok(())
}

/// The text of `from`; the folder relative file names in it start at.
fn read(from: &Path) -> Result<(String, PathBuf)> {
    if from.as_os_str() == "-" {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text)?;
        return Ok((text, PathBuf::new()));
    }
    let text = std::fs::read_to_string(from).with_context(|| from.display().to_string())?;
    let dir = from.parent().map(Path::to_path_buf).unwrap_or_default();
    Ok((text, dir))
}

pub fn example(full: bool) -> Result<()> {
    out!(
        "{}",
        serde_json::to_string_pretty(&CutsceneSpec::example(full))?
    );
    Ok(())
}

pub fn create(args: &Create) -> Result<()> {
    let (text, dir) = read(&args.from)?;
    let mut spec = CutsceneSpec::from_json(&text)?;
    spec.resolve_files(&dir);
    spec.validate()?;
    let (game, index) =
        crate::level_cmd::open_index_with(&args.game_dir, args.mode.workspace_dir.as_deref())?;
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    let taken = crate::level_cmd::all_guids(&game, &index);
    let made = build::create(&game, &index, &mut ws, &spec, &|g| taken.contains(g))?;
    if args.json {
        out!("{}", serde_json::to_string_pretty(&made)?);
        if !args.mode.direct {
            return Ok(());
        }
    } else {
        out!("cut-scene {} ({:.2} s)", made.stream, made.seconds);
        for s in &made.shots {
            out!(
                "  shot {:<24} {:6.2} s, {} actor(s)",
                s.name,
                s.seconds,
                s.actors
            );
        }
        if let Some(sound) = &made.sound {
            out!("  sound {sound}");
        }
        out!("played by the message {}", made.play);
        if made.ended == made.skipped {
            out!("sends {} when it is over or skipped", made.ended);
        } else {
            out!(
                "sends {} when it is over, {} when it is skipped",
                made.ended,
                made.skipped
            );
        }
    }
    for w in &made.warnings {
        eprintln!("warning: {w}");
    }
    let mut streams = vec![made.stream.clone()];
    streams.extend(made.shots.iter().map(|s| s.stream.clone()));
    if made.sound.is_some() {
        streams.push(doctor_toolkit::workspace::FILES.to_owned());
    }
    workspace_cmd::finish_edit(&game, &mut ws, &args.mode, streams)
}

pub fn change(args: &ChangeArgs) -> Result<()> {
    let (text, dir) = read(&args.from)?;
    let mut changes = build::changes_from_json(&text)?;
    changes
        .iter_mut()
        .for_each(|c: &mut Change| c.resolve_files(&dir));
    let (game, index) =
        crate::level_cmd::open_index_with(&args.game_dir, args.mode.workspace_dir.as_deref())?;
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    let taken = crate::level_cmd::all_guids(&game, &index);
    let done = build::change(
        &game,
        &index,
        &mut ws,
        &args.stream,
        args.sequence.as_deref(),
        &changes,
        &|g| taken.contains(g),
    )?;
    if args.json {
        out!("{}", serde_json::to_string_pretty(&done)?);
        if !args.mode.direct {
            return Ok(());
        }
    } else {
        for line in &done.done {
            out!("{line}");
        }
    }
    for w in &done.warnings {
        eprintln!("warning: {w}");
    }
    workspace_cmd::finish_edit(&game, &mut ws, &args.mode, done.streams)
}
