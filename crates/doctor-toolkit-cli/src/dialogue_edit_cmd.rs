//! `dialogue-new`, `dialogue-edit`, `dialogue-start`, `dialogue-check` and
//! `dialogue-run`: making conversations and trying them without the game.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Args;

use doctor_toolkit::dialogue::check::{self, Level};
use doctor_toolkit::dialogue::create::{self, Script, Start};
use doctor_toolkit::dialogue::edit::{self, LineVoice, Recorded, TreeEdit, Voices};
use doctor_toolkit::dialogue::run::{self, Run, State, Step};
use doctor_toolkit::dialogue::{self, Catalog, DialogueRef, read, variables};
use doctor_toolkit::game::GameInstance;
use doctor_toolkit::resource::lh2::StringTable;
use doctor_toolkit::workspace::Workspace;

use crate::dialogue_cmd::{catalog, strings, workspace};
use crate::workspace_cmd::{self, EditMode};

fn text_of(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).with_context(|| path.display().to_string())
}

fn find(catalog: &Catalog, name: &str) -> Result<DialogueRef> {
    Ok(catalog
        .find(name)
        .with_context(|| format!("no dialogue `{name}` (`dialogues` lists them)"))?
        .clone())
}

/// Streams (and `@files`) the workspace changes, with the data they get.
fn state(ws: &Workspace) -> BTreeSet<(String, String)> {
    let files = ws.file_changes().map(|f| {
        (
            doctor_toolkit::workspace::FILES.to_owned(),
            format!("{:?} {}", f.key, f.payload.sha256),
        )
    });
    ws.changes()
        .map(|c| {
            (
                c.key.stream.clone(),
                format!("{} {}", c.key, c.payload.sha256),
            )
        })
        .chain(files)
        .collect()
}

fn finish(
    game: &GameInstance,
    ws: &mut Workspace,
    mode: &EditMode,
    before: &BTreeSet<(String, String)>,
) -> Result<()> {
    let mut streams: Vec<String> = state(ws)
        .difference(before)
        .map(|(s, _)| s.clone())
        .collect();
    streams.dedup();
    workspace_cmd::finish_edit(game, ws, mode, streams)
}

fn print_recorded(done: &Recorded) {
    for (name, node) in &done.nodes {
        out!("`{name}` is node #{node}");
    }
    for name in &done.strings {
        out!("new string {name}");
    }
    for (event, line) in &done.lines {
        let silent = done.silent.contains(event);
        out!(
            "new voice line {event}: {}, {:.1} s{}",
            line.entry,
            line.seconds,
            if silent {
                " of silence: no recording was given (`sound-import` replaces it)"
            } else {
                ""
            }
        );
    }
    print_voices(&done.voices);
    print_issues("", &done.issues);
}

/// Who says the new lines, when it is more than one voice.
fn print_voices(voices: &[LineVoice]) {
    if voices.len() < 2 {
        return;
    }
    for v in voices {
        let recording = v.audio.as_ref().map_or_else(
            || "silence".to_owned(),
            |path| format!("{}", path.display()),
        );
        out!("  {} says {}: {recording}", v.title(), v.event);
    }
}

/// Prints the issues; returns the number of errors.
fn print_issues(name: &str, issues: &[check::Issue]) -> usize {
    for i in issues {
        let level = match i.level {
            Level::Error => "error",
            Level::Warning => "warning",
            Level::Note => "note",
        };
        out!("{level}: {name}{}", i.text);
    }
    issues.iter().filter(|i| i.level == Level::Error).count()
}

#[derive(Args)]
pub struct NewArgs {
    game_dir: PathBuf,
    /// The conversation as JSON: name, steps, who starts it (guide:
    /// docs/guide/13-dialogues.md)
    script: PathBuf,
    #[command(flatten)]
    mode: EditMode,
}

pub fn new(args: NewArgs) -> Result<()> {
    let script: Script = serde_json::from_str(&text_of(&args.script)?)
        .with_context(|| args.script.display().to_string())?;
    let (game, index) =
        crate::level_cmd::open_index_with(&args.game_dir, args.mode.workspace_dir.as_deref())?;
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    let catalog = catalog(&game, Some(&ws))?;
    let taken = crate::level_cmd::all_guids(&game, &index);
    let before = state(&ws);
    let made = create::create(&game, &index, &mut ws, &catalog, &script, &|g| {
        taken.contains(g)
    })?;
    out!("new dialogue {}", made.stream);
    out!("logic objects name it {}", made.path);
    match &made.started_by {
        Some((group, object)) => out!("object {object} of {group} starts it"),
        None => out!("nothing starts it yet: `dialogue-start`"),
    }
    print_recorded(&made.recorded);
    finish(&game, &mut ws, &args.mode, &before)
}

#[derive(Args)]
pub struct EditArgs {
    game_dir: PathBuf,
    /// Dialogue: its stream or hash (`0823c6d1`)
    dialogue: String,
    /// JSON file with the list of changes
    #[arg(required_unless_present = "changes")]
    file: Option<PathBuf>,
    /// One change as JSON (repeatable), e.g.
    /// `--do '{"do":"option","choice":7,"text":"Another time","to":"end"}'`
    #[arg(long = "do", value_name = "JSON", conflicts_with = "file")]
    changes: Vec<String>,
    /// Chatter set that gets the new words of a speaker, `npc=KEY` or
    /// `player=KEY` (repeatable: several voices say them) [default: the
    /// voices of all who start the dialogue; `dialogue --voices` lists them]
    #[arg(long, value_name = "WHO=KEY")]
    voice: Vec<String>,
    /// Say what would be wrong with the result and record nothing
    #[arg(long)]
    check: bool,
    #[command(flatten)]
    mode: EditMode,
}

fn voices(list: &[String]) -> Result<Voices> {
    let mut out = Voices::new();
    for text in list {
        let (who, key) = text
            .split_once('=')
            .with_context(|| format!("`{text}`: npc=KEY or player=KEY expected"))?;
        let speaker = match who {
            "player" => 1,
            "npc" => 2,
            _ => bail!("`{who}`: player or npc"),
        };
        out.entry(speaker).or_default().push(key.parse()?);
    }
    Ok(out)
}

pub fn edit(args: EditArgs) -> Result<()> {
    let changes: Vec<TreeEdit> = match &args.file {
        Some(file) => {
            serde_json::from_str(&text_of(file)?).with_context(|| file.display().to_string())?
        }
        None => args
            .changes
            .iter()
            .map(|c| serde_json::from_str(c).with_context(|| format!("`{c}`")))
            .collect::<Result<_>>()?,
    };
    let game = workspace_cmd::staged(
        GameInstance::open(&args.game_dir)?,
        args.mode.workspace_dir.as_deref(),
    );
    if args.check {
        let ws = workspace(&game, args.mode.workspace_dir.as_deref());
        let catalog = catalog(&game, ws.as_ref())?;
        let d = find(&catalog, &args.dialogue)?;
        let tree = dialogue::load(&game, ws.as_ref(), &d)?;
        let mut n = 0;
        let mut fresh = |kind: &str| {
            n += 1;
            format!("new_{kind}_{n}")
        };
        let mut editor = edit::Editor::new(tree, &mut fresh);
        for (i, change) in changes.iter().enumerate() {
            editor
                .edit(change)
                .with_context(|| format!("change {}", i + 1))?;
        }
        print_voices(&edit::plan(
            &game,
            &catalog,
            &d,
            &voices(&args.voice)?,
            &editor,
        )?);
        // The new texts are not there: only the tree is checked.
        let issues = check::check(&editor.tree, check::Facts::default());
        let errors = print_issues("", &issues);
        out!(
            "{} node(s) after the edit; nothing recorded",
            editor.tree.nodes.len()
        );
        if errors > 0 {
            bail!("{errors} error(s)");
        }
        return Ok(());
    }
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    let catalog = catalog(&game, Some(&ws))?;
    let d = find(&catalog, &args.dialogue)?;
    let before = state(&ws);
    let done = edit::apply(
        &game,
        &mut ws,
        &catalog,
        &d,
        &changes,
        &voices(&args.voice)?,
    )?;
    out!("{}: {} change(s) recorded", d.name, changes.len());
    print_recorded(&done);
    finish(&game, &mut ws, &args.mode, &before)
}

#[derive(Args)]
pub struct StartArgs {
    game_dir: PathBuf,
    /// Dialogue: its stream or hash
    dialogue: String,
    /// The SimGroup: `STREAM#INDEX`, or the key of one the workspace added
    group: String,
    /// An object there that gets the dialogue: a CommonNPC, a
    /// ChangeNPCSettings or a ChangeDialog [default: a new ChangeNPCSettings]
    #[arg(long, value_name = "INDEX")]
    object: Option<usize>,
    /// The message on which the character gets the dialogue
    #[arg(long)]
    message: Option<String>,
    /// GUID of the character (`CommonNPC`)
    #[arg(long, value_name = "GUID")]
    npc: Option<String>,
    /// Message the character sends for the result 1, 2, 3 of the
    /// conversation, in this order (repeatable)
    #[arg(long, value_name = "MESSAGE")]
    result: Vec<String>,
    /// Message when the conversation starts
    #[arg(long, value_name = "MESSAGE")]
    started: Option<String>,
    /// Message when it is over
    #[arg(long, value_name = "MESSAGE")]
    finished: Option<String>,
    #[command(flatten)]
    mode: EditMode,
}

pub fn start(args: StartArgs) -> Result<()> {
    let (game, index) =
        crate::level_cmd::open_index_with(&args.game_dir, args.mode.workspace_dir.as_deref())?;
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    let catalog = catalog(&game, Some(&ws))?;
    let d = find(&catalog, &args.dialogue)?;
    let taken = crate::level_cmd::all_guids(&game, &index);
    let before = state(&ws);
    let start = Start {
        group: args.group,
        object: args.object,
        message: args.message,
        npc: args.npc,
        results: args.result,
        started: args.started,
        finished: args.finished,
    };
    let ((group, object), users) = create::attach(
        &game,
        &index,
        &mut ws,
        &create::path_of(&d.name),
        &start,
        &|g| taken.contains(g),
    )?;
    for u in &users {
        out!("{} {object} of {group} starts {}", u.class, d.name);
    }
    finish(&game, &mut ws, &args.mode, &before)
}

#[derive(Args)]
pub struct CheckArgs {
    game_dir: PathBuf,
    /// Dialogue: its stream or hash [default: those the workspace changes]
    dialogue: Option<String>,
    /// Every dialogue of the game
    #[arg(long, conflicts_with = "dialogue")]
    all: bool,
    #[arg(long)]
    json: bool,
    #[arg(long, value_name = "DIR")]
    workspace_dir: Option<PathBuf>,
}

pub fn check(args: CheckArgs) -> Result<()> {
    let game = workspace_cmd::staged(
        GameInstance::open(&args.game_dir)?,
        args.workspace_dir.as_deref(),
    );
    let ws = workspace(&game, args.workspace_dir.as_deref());
    let catalog = catalog(&game, ws.as_ref())?;
    let languages = dialogue::language_strings(&game, ws.as_ref(), &catalog.languages);
    let list: Vec<DialogueRef> = match &args.dialogue {
        Some(name) => vec![find(&catalog, name)?],
        None => catalog
            .dialogues
            .iter()
            .filter(|d| {
                args.all
                    || ws.as_ref().is_some_and(|ws| {
                        ws.changes()
                            .any(|c| c.key.stream.eq_ignore_ascii_case(&d.name))
                    })
            })
            .cloned()
            .collect(),
    };
    let mut errors = 0;
    let mut all = BTreeMap::new();
    for d in &list {
        let tree = dialogue::load(&game, ws.as_ref(), d)?;
        let issues = catalog.check(d, &tree, &languages);
        errors += if args.json {
            issues.iter().filter(|i| i.level == Level::Error).count()
        } else {
            print_issues(&format!("{}: ", d.name), &issues)
        };
        all.insert(d.name.clone(), issues);
    }
    if args.json {
        out!("{}", serde_json::to_string_pretty(&all)?);
    } else {
        let warnings = all
            .values()
            .flatten()
            .filter(|i| i.level == Level::Warning)
            .count();
        out!(
            "{} dialogue(s) checked: {errors} error(s), {warnings} warning(s)",
            list.len()
        );
    }
    if errors > 0 {
        bail!("{errors} error(s)");
    }
    Ok(())
}

#[derive(Args)]
pub struct RunArgs {
    game_dir: PathBuf,
    /// Dialogue: its stream or hash
    dialogue: String,
    /// The answers in order: `left`, `right`, `bottom`, `top` or `timeout`,
    /// separated by commas; the run stops at the first choice without one
    #[arg(long, value_delimiter = ',')]
    answers: Vec<String>,
    /// Value of a variable at the start, e.g. `--set 0x0E=true` (repeatable)
    #[arg(long, value_name = "VARIABLE=VALUE")]
    set: Vec<String>,
    /// Language of the texts
    #[arg(long, default_value = "en")]
    lang: String,
    #[arg(long, value_name = "DIR")]
    workspace_dir: Option<PathBuf>,
}

fn number(text: &str) -> Option<u32> {
    match text.trim().strip_prefix("0x") {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => text.trim().parse().ok(),
    }
}

pub fn run(args: RunArgs) -> Result<()> {
    let mut start = BTreeMap::new();
    for text in &args.set {
        let (name, value) = text
            .split_once('=')
            .with_context(|| format!("`{text}`: VARIABLE=VALUE expected"))?;
        let value = match value.trim() {
            "true" => 1,
            "false" => 0,
            v => number(v).with_context(|| format!("`{v}` is not a value"))?,
        };
        start.insert(
            number(name).with_context(|| format!("`{name}` is not a variable number"))?,
            value,
        );
    }
    let game = workspace_cmd::staged(
        GameInstance::open(&args.game_dir)?,
        args.workspace_dir.as_deref(),
    );
    let ws = workspace(&game, args.workspace_dir.as_deref());
    let catalog = catalog(&game, ws.as_ref())?;
    let d = find(&catalog, &args.dialogue)?;
    let tree = dialogue::load(&game, ws.as_ref(), &d)?;
    let strings: Option<StringTable> = strings(&game, ws.as_ref(), &catalog, &args.lang);
    let texts = read::Texts {
        catalog: &catalog,
        game: &game,
        ws: ws.as_ref(),
        strings: strings.as_ref(),
        language: &args.lang,
    };
    let parts = read::read(&texts, &d, &tree);
    let part = |node: usize| {
        let one: Vec<read::Part> = parts.iter().filter(|p| p.node == node).cloned().collect();
        read::text(&one).trim_end().to_owned()
    };
    let mut answers = args.answers.iter();
    let mut run = Run::start(&tree, start);
    loop {
        match run.state {
            State::Line { .. } => run.next(&tree),
            State::Choice { node } => match answers.next() {
                Some(a) => run
                    .choose(&tree, run::answer(a)?)
                    .with_context(|| format!("answer `{a}` at node #{node}"))?,
                None => break,
            },
            State::Ended | State::Endless { .. } => break,
        }
        // A conversation can go round; the log of one is long enough here.
        if run.log.len() > 2000 {
            break;
        }
    }
    for step in &run.log {
        match step {
            Step::Line { node, .. } | Step::Offer { node } => out!("{}", part(*node)),
            Step::Answer { option, .. } => {
                let name = run::answer_name(*option);
                out!("      > {name}");
            }
            Step::Test { node, met } => out!("{}  is {met}", part(*node)),
            Step::Set {
                node,
                variable,
                value,
            } => out!(
                "{:>5} set {variable:#04x} = {value}{}",
                format!("#{node}"),
                variables::about(*variable)
                    .map(|a| format!("  ({a})"))
                    .unwrap_or_default()
            ),
            Step::Other { node } => out!("{}", part(*node)),
            Step::End { .. } => out!("      the conversation is over"),
        }
    }
    match run.state {
        State::Choice { node } => {
            let open: Vec<&str> = run::options(&tree, node)
                .into_iter()
                .map(run::answer_name)
                .collect();
            out!("waiting for an answer: --answers …,{}", open.join("|"));
        }
        State::Endless { node } => bail!("the conversation goes in a circle from node #{node}"),
        State::Line { .. } => bail!("the conversation did not end after 2000 steps"),
        State::Ended => {}
    }
    Ok(())
}
