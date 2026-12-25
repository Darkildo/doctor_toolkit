//! `dialogues`, `dialogue`, `dialogue-export`, `dialogue-import` and
//! `subtitle`: face-to-face dialogues and the subtitles of speech.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Args;

use doctor_toolkit::dialogue::{self, Catalog, DialogueRef, Recording, Report, read};
use doctor_toolkit::game::GameInstance;
use doctor_toolkit::resource::dlg::Dialogue;
use doctor_toolkit::resource::lh2::StringTable;
use doctor_toolkit::resource::speech;
use doctor_toolkit::workspace::Workspace;

use crate::workspace_cmd::{self, EditMode};

pub(crate) fn catalog(game: &GameInstance, ws: Option<&Workspace>) -> Result<Catalog> {
    let catalog = Catalog::build_with(game, ws, &|done, total| {
        eprint!("\rreading streams: {done}/{total}");
    })?;
    eprintln!();
    Ok(catalog)
}

/// The workspace when the game has one; reading commands never create it.
pub(crate) fn workspace(game: &GameInstance, dir: Option<&std::path::Path>) -> Option<Workspace> {
    let dir = dir.map_or_else(|| Workspace::default_dir(game.root()), PathBuf::from);
    if Workspace::exists(&dir) {
        Workspace::open(dir).ok()
    } else {
        None
    }
}

pub(crate) fn strings(
    game: &GameInstance,
    ws: Option<&Workspace>,
    catalog: &Catalog,
    lang: &str,
) -> Option<StringTable> {
    dialogue::language_strings(game, ws, &catalog.languages)
        .into_iter()
        .find(|(code, _)| code.eq_ignore_ascii_case(lang))
        .map(|(_, t)| t)
}

/// The game with the streams the workspace creates: new dialogues are there.
fn open(dir: &std::path::Path, workspace_dir: Option<&std::path::Path>) -> Result<GameInstance> {
    Ok(workspace_cmd::staged(
        GameInstance::open(dir)?,
        workspace_dir,
    ))
}

#[derive(Args)]
pub struct ListArgs {
    game_dir: PathBuf,
    /// Search option texts, speech events, subtitles and clip names instead
    #[arg(long)]
    search: Option<String>,
    /// Language of option texts
    #[arg(long, default_value = "en")]
    lang: String,
    /// Workspace directory [default: <GAME_DIR>/_doctor_toolkit/workspace]
    #[arg(long, value_name = "DIR")]
    workspace_dir: Option<PathBuf>,
}

pub fn list(args: ListArgs) -> Result<()> {
    let game = open(&args.game_dir, args.workspace_dir.as_deref())?;
    let ws = workspace(&game, args.workspace_dir.as_deref());
    let catalog = catalog(&game, ws.as_ref())?;
    let strings = strings(&game, ws.as_ref(), &catalog, &args.lang);
    if let Some(query) = &args.search {
        let hits = dialogue::search(&catalog, &game, ws.as_ref(), strings.as_ref(), query);
        for hit in &hits {
            let d = &catalog.dialogues[hit.dialogue];
            match hit.node {
                Some(n) => out!("{} #{n}: {}", d.name, hit.what),
                None => out!("{}: {}", d.name, hit.what),
            }
        }
        out!("{} hit(s)", hits.len());
        return Ok(());
    }
    for d in &catalog.dialogues {
        let parsed = dialogue::load(&game, ws.as_ref(), d);
        let (nodes, lines, choices) = match &parsed {
            Ok(p) => (
                p.nodes.len(),
                p.count(doctor_toolkit::resource::dlg::KIND_LINE),
                p.count(doctor_toolkit::resource::dlg::KIND_CHOICE),
            ),
            Err(_) => (0, 0, 0),
        };
        let used: Vec<String> = catalog
            .usages_of(d)
            .iter()
            .take(3)
            .map(|u| format!("{} ({})", u.object, u.attribute))
            .collect();
        out!(
            "{}  {nodes} node(s), {lines} line(s), {choices} choice(s); used by {} {}",
            d.name,
            catalog.usages_of(d).len(),
            used.join(", ")
        );
    }
    out!("{} dialogue(s)", catalog.dialogues.len());
    Ok(())
}

#[derive(Args)]
pub struct ShowArgs {
    game_dir: PathBuf,
    /// Dialogue: its stream (`gf2/globalfolder/dlg/0823c6d1`) or hash (`0823c6d1`)
    dialogue: String,
    /// Print the report as JSON (the form `dialogue-import` reads)
    #[arg(long)]
    json: bool,
    /// Print the conversation as a text: who says what, the answers and
    /// where they lead
    #[arg(long, conflicts_with = "json")]
    read: bool,
    /// Print who says each line and which of the voices have no recording
    /// of it
    #[arg(long, conflicts_with = "read")]
    voices: bool,
    /// Language of option texts (and of the lines with `--read`)
    #[arg(long, default_value = "en")]
    lang: String,
    #[arg(long, value_name = "DIR")]
    workspace_dir: Option<PathBuf>,
}

pub fn show(args: ShowArgs) -> Result<()> {
    let game = open(&args.game_dir, args.workspace_dir.as_deref())?;
    let ws = workspace(&game, args.workspace_dir.as_deref());
    let catalog = catalog(&game, ws.as_ref())?;
    let d = catalog
        .find(&args.dialogue)
        .with_context(|| format!("no dialogue `{}`", args.dialogue))?
        .clone();
    let strings = strings(&game, ws.as_ref(), &catalog, &args.lang);
    let parsed = dialogue::load(&game, ws.as_ref(), &d)?;
    if args.read {
        let texts = read::Texts {
            catalog: &catalog,
            game: &game,
            ws: ws.as_ref(),
            strings: strings.as_ref(),
            language: &args.lang,
        };
        out!(
            "{}",
            read::text(&read::read(&texts, &d, &parsed)).trim_end()
        );
        return Ok(());
    }
    if args.voices {
        return voices(&catalog, &d, &parsed, args.json);
    }
    let report = Report::of(&catalog, &d, &parsed, strings.as_ref());
    if args.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    out!("{} ({} node(s))", report.stream, report.nodes.len());
    for u in &report.used_by {
        out!(
            "  used by {} {} ({}) in {}",
            u.class,
            u.object,
            u.attribute,
            game.streams()[u.stream].stream_name()
        );
    }
    for n in &report.nodes {
        let kids: Vec<String> = n
            .children
            .iter()
            .map(|c| c.map_or("-".into(), |c| format!("#{c}")))
            .collect();
        out!(
            "#{:<3} {:<14} {}  → {}",
            n.id,
            n.kind,
            n.summary,
            kids.join(" ")
        );
        if let Some(line) = &n.line {
            for (role, clips) in &line.animations {
                out!("       {role}: {}", clips.join(", "));
            }
            for (entry, text) in &line.speech {
                out!(
                    "       {entry}: {}",
                    text.as_deref().unwrap_or("(no subtitle)")
                );
            }
        }
        for o in &n.options {
            out!(
                "       option {}: {} \"{}\" → {}",
                o.option,
                o.label.as_deref().unwrap_or("-"),
                o.text.as_deref().unwrap_or(""),
                o.target.map_or("-".into(), |t| format!("#{t}"))
            );
        }
    }
    Ok(())
}

fn voices(catalog: &Catalog, d: &DialogueRef, tree: &Dialogue, json: bool) -> Result<()> {
    let lines = catalog.line_voices(catalog.usages_of(d), tree);
    if json {
        out!("{}", serde_json::to_string_pretty(&lines)?);
        return Ok(());
    }
    let mut left = 0;
    for line in &lines {
        out!("#{:<3} {}", line.node, line.event);
        if line.voices.is_empty() {
            out!("       it is not known who says it");
        }
        for v in &line.voices {
            let who = match line.speaker {
                1 => format!("the player ({:08x})", v.voice),
                _ => v.title(),
            };
            out!("       {who}: {}", v.recording.title());
            left += usize::from(v.recording != Recording::Recorded);
        }
    }
    out!("{} line(s), {left} without a recording", lines.len());
    Ok(())
}

#[derive(Args)]
pub struct ExportArgs {
    game_dir: PathBuf,
    #[arg(short, long)]
    output: PathBuf,
    #[arg(long, default_value = "en")]
    lang: String,
    #[arg(long, value_name = "DIR")]
    workspace_dir: Option<PathBuf>,
}

pub fn export(args: ExportArgs) -> Result<()> {
    let game = open(&args.game_dir, args.workspace_dir.as_deref())?;
    let ws = workspace(&game, args.workspace_dir.as_deref());
    let catalog = catalog(&game, ws.as_ref())?;
    let strings = strings(&game, ws.as_ref(), &catalog, &args.lang);
    let n = dialogue::export_all(&catalog, &game, ws.as_ref(), strings.as_ref(), &args.output)?;
    out!("exported {n} dialogue(s) to {}", args.output.display());
    Ok(())
}

#[derive(Args)]
pub struct ImportArgs {
    game_dir: PathBuf,
    /// JSON files written by `dialogue-export` or `dialogue --json`; their
    /// `data` part is written back
    #[arg(required = true)]
    files: Vec<PathBuf>,
    /// Write the `dlg` resource of the one file given here instead of
    /// recording it: the data of a new dialogue, to be put into a stream of
    /// its own with `add-stream` and `add-resource --type dlg`. The `stream`
    /// of the JSON is not looked at
    #[arg(long, value_name = "FILE")]
    raw: Option<PathBuf>,
    #[command(flatten)]
    mode: EditMode,
}

/// The tree of a JSON file written by `dialogue --json`.
fn tree_of(path: &std::path::Path) -> Result<(serde_json::Value, Dialogue)> {
    let text = std::fs::read_to_string(path).with_context(|| path.display().to_string())?;
    let json: serde_json::Value = serde_json::from_str(&text)?;
    let data: Dialogue = serde_json::from_value(json["data"].clone())
        .with_context(|| format!("{}: `data`", path.display()))?;
    Ok((json, data))
}

pub fn import(args: ImportArgs) -> Result<()> {
    if let Some(out) = &args.raw {
        let [file] = args.files.as_slice() else {
            bail!("--raw takes one JSON file");
        };
        let (_, data) = tree_of(file)?;
        let bytes = data.to_bytes()?;
        // What the game will read: the tree must parse back as written.
        Dialogue::parse(&bytes).with_context(|| format!("{}: the tree", file.display()))?;
        std::fs::write(out, &bytes).with_context(|| out.display().to_string())?;
        out!(
            "{}: {} node(s), {} byte(s)",
            out.display(),
            data.nodes.len(),
            bytes.len()
        );
        return Ok(());
    }
    let game = open(&args.game_dir, args.mode.workspace_dir.as_deref())?;
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    let catalog = catalog(&game, Some(&ws))?;
    let mut streams = Vec::new();
    for path in &args.files {
        let (json, data) = tree_of(path)?;
        let stream = json["stream"]
            .as_str()
            .with_context(|| format!("{}: no `stream`", path.display()))?;
        let d = catalog
            .find(stream)
            .with_context(|| format!("{}: no dialogue {stream}", path.display()))?
            .clone();
        let label = format!("Import dialogue {}", d.name);
        if dialogue::save(&game, &mut ws, &d, &data, &label)? {
            out!("{}: recorded", d.name);
            streams.push(d.name.clone());
        } else {
            out!("{}: no change", d.name);
        }
    }
    if streams.is_empty() {
        return Ok(());
    }
    workspace_cmd::finish_edit(&game, &mut ws, &args.mode, streams)
}

#[derive(Args)]
pub struct SubtitleArgs {
    game_dir: PathBuf,
    /// Speech file in the archives (`audiostreams\b3_xxx_0\d_mob3_xxx_0001806.exa.snu`)
    entry: String,
    /// Set the subtitle of a language column, e.g. `--set en=Hello` (repeatable)
    #[arg(long, value_name = "LANG=TEXT")]
    set: Vec<String>,
    #[command(flatten)]
    mode: EditMode,
}

pub fn subtitle(args: SubtitleArgs) -> Result<()> {
    let game = GameInstance::open(&args.game_dir)?;
    let key = doctor_toolkit::workspace::FileKey::archive_entry(&args.entry);
    if args.set.is_empty() {
        let ws = workspace(&game, args.mode.workspace_dir.as_deref());
        let data = match &ws {
            Some(ws) => ws.current_file(&game, &key)?,
            None => doctor_toolkit::workspace::files::original_data(game.root(), &key)?,
        };
        let Some(table) = speech::subtitles(&data)? else {
            bail!("{} has no subtitles", key.name());
        };
        for (lang, column) in table.languages.iter().zip(&table.strings) {
            out!("{lang}: {}", column.first().map_or("", String::as_str));
        }
        return Ok(());
    }
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    let mut data = ws.current_file(&game, &key)?;
    let mut table =
        speech::subtitles(&data)?.with_context(|| format!("{} has no subtitles", key.name()))?;
    for set in &args.set {
        let (lang, text) = set
            .split_once('=')
            .with_context(|| format!("`{set}`: LANG=TEXT expected"))?;
        let col = speech::language_column(&table, lang)
            .with_context(|| format!("no `{lang}` column ({})", table.languages.join(" ")))?;
        table.strings[col][0] = text.to_owned();
    }
    data = speech::with_subtitles(&data, &table)?;
    let label = format!(
        "Subtitle of {}",
        key.name().rsplit('\\').next().unwrap_or("")
    );
    ws.set_file(&game, &key, data, &label)?;
    out!("{label}: recorded");
    workspace_cmd::finish_edit(
        &game,
        &mut ws,
        &args.mode,
        vec![doctor_toolkit::workspace::FILES.to_owned()],
    )
}
