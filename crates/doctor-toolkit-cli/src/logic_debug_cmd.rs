//! Debugging the logic of a mission: `logic-coverage` (how much of it the
//! run without the game plays), `logic-compare` (a trace of the running game
//! against the run), `logic-why` (what the goals of a mission wait for).

use std::path::PathBuf;

use anyhow::{Context as _, Result};
use clap::Args;

use doctor_toolkit::live::record::GameTrace;
use doctor_toolkit::logic_graph::ScopeSpec;
use doctor_toolkit::logic_graph::run::versus::versus;
use doctor_toolkit::logic_graph::run::why::{self, StateOf};
use doctor_toolkit::logic_graph::run::{self, Coverage, Level, RunSpec};
use doctor_toolkit::logic_graph::scope::missions;

use crate::workspace_cmd::ReadMode;

#[derive(Args)]
pub struct CoverageArgs {
    pub game_dir: PathBuf,
    /// The logic (`mission:<name>`, `stream:<stream>`, …) [default: a line
    /// for every mission of the game]
    pub scope: Option<String>,
    /// Print JSON
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub read: ReadMode,
}

pub fn coverage(args: &CoverageArgs) -> Result<()> {
    let (game, index, ws) = args.read.open_index(&args.game_dir)?;
    if let Some(scope) = &args.scope {
        let (run, warnings) = RunSpec::new(scope).prepare(&game, &index, ws.as_ref())?;
        for w in &warnings {
            eprintln!("warning: {w}");
        }
        let c = Coverage::of(&run);
        if args.json {
            out!("{}", serde_json::to_string_pretty(&c)?);
        } else {
            for line in c.lines(&run) {
                out!("{line}");
            }
        }
        return Ok(());
    }
    let mut rows = Vec::new();
    for m in missions(&game) {
        let (run, _) =
            RunSpec::new(&format!("mission:{}", m.name)).prepare(&game, &index, ws.as_ref())?;
        rows.push((m.name, Coverage::of(&run)));
    }
    if args.json {
        let list: Vec<_> = rows
            .iter()
            .map(|(name, c)| serde_json::json!({"mission": name, "coverage": c}))
            .collect();
        out!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(());
    }
    out!(
        "{:<52} {:>4} {:>8} {:>8} {:>6} {:>8} {:>6}",
        "mission",
        "%",
        "objects",
        "modelled",
        "partly",
        "skipped",
        "silent"
    );
    let mut total = [0usize; 5];
    for (name, c) in &rows {
        out!(
            "{name:<52} {:>4} {:>8} {:>8} {:>6} {:>8} {:>6}",
            c.percent,
            c.objects,
            c.modelled,
            c.partly,
            c.skipped_senders,
            c.skipped_silent
        );
        for (t, n) in total.iter_mut().zip([
            c.objects,
            c.modelled,
            c.partly,
            c.skipped_senders,
            c.skipped_silent,
        ]) {
            *t += n;
        }
    }
    out!(
        "{:<52} {:>4} {:>8} {:>8} {:>6} {:>8} {:>6}",
        "all",
        "",
        total[0],
        total[1],
        total[2],
        total[3],
        total[4]
    );
    let mut classes: std::collections::BTreeMap<String, (usize, usize)> = Default::default();
    for (_, c) in &rows {
        for r in c.classes.iter().filter(|r| r.level == Level::Skipped) {
            let e = classes.entry(r.class.clone()).or_default();
            e.0 += r.senders;
            e.1 += r.objects;
        }
    }
    let mut classes: Vec<_> = classes.into_iter().filter(|(_, n)| n.0 > 0).collect();
    classes.sort_by_key(|b| std::cmp::Reverse(b.1));
    out!("skipped classes that may send a message (objects that do, all objects):");
    for (name, (senders, all)) in classes.iter().take(30) {
        out!("  {name:<32} {senders:>5} {all:>5}");
    }
    Ok(())
}

#[derive(Args)]
pub struct CompareArgs {
    pub game_dir: PathBuf,
    /// The trace: a file of `live record`, of the Live layer of the graph or
    /// of `live log --messages --json`
    pub trace: PathBuf,
    /// The logic to compare (`mission:<name>`, …) [default: the one the trace
    /// was recorded for]
    #[arg(long)]
    pub scope: Option<String>,
    /// Print JSON
    #[arg(long)]
    pub json: bool,
    /// Print the journal of the run too
    #[arg(long, conflicts_with = "json")]
    pub journal: bool,
    #[command(flatten)]
    pub read: ReadMode,
}

pub fn compare(args: &CompareArgs) -> Result<()> {
    let (game, index, ws) = args.read.open_index(&args.game_dir)?;
    let trace = GameTrace::open(&args.trace)?;
    let scope = args
        .scope
        .clone()
        .or_else(|| trace.scope.clone())
        .context("the trace does not say what logic it is of: give --scope mission:<name>")?;
    let spec = ScopeSpec::parse(&game, &scope)?;
    let (input, errors) = run::load(&game, &index, ws.as_ref(), &spec)?;
    for (l, e) in &errors {
        eprintln!(
            "warning: {} #{}: {e}",
            game.streams()[l.stream].stream_name(),
            l.resource
        );
    }
    let (result, run) = versus(input, &trace);
    if args.json {
        out!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }
    if args.journal {
        for e in run.journal() {
            out!("{}", e.line());
        }
        out!();
    }
    for line in result.lines() {
        out!("{line}");
    }
    Ok(())
}

#[derive(Args)]
pub struct WhyArgs {
    pub game_dir: PathBuf,
    /// The logic (`mission:<name>`, …) [default: that of the trace]
    pub scope: Option<String>,
    /// The state after these inputs of a run without the game (`load`,
    /// `send:MSG`, `enter:OBJ`, … — see `logic-run`)
    #[arg(long = "events", short = 'e', num_args = 1.., value_name = "EVENT", conflicts_with_all = ["trace", "live"])]
    pub events: Vec<String>,
    /// Seconds the run goes on after the last input
    #[arg(long, default_value_t = 60.0)]
    pub wait: f64,
    /// The state at the end of this trace of the game (`live record`)
    #[arg(long, value_name = "FILE", conflicts_with = "live")]
    pub trace: Option<PathBuf>,
    /// The state of the running game (GAME_DIR has the module of the live
    /// link)
    #[arg(long)]
    pub live: bool,
    /// What this message waits for, instead of the goals
    #[arg(long, value_name = "MESSAGE")]
    pub message: Option<String>,
    /// Print JSON
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub read: ReadMode,
}

pub fn why(args: &WhyArgs) -> Result<()> {
    let (game, index, ws) = args.read.open_index(&args.game_dir)?;
    let trace = args.trace.as_deref().map(GameTrace::open).transpose()?;
    let scope = args
        .scope
        .clone()
        .or_else(|| trace.as_ref().and_then(|t| t.scope.clone()))
        .context("which logic? give mission:<name>")?;
    let mut client;
    let state = match &trace {
        Some(t) => StateOf::Trace(t),
        None if args.live => {
            client = crate::live_cmd::LinkArgs::of_game(&args.game_dir).connect()?;
            StateOf::Game(&mut client)
        }
        None => StateOf::Run {
            events: &args.events,
            wait: args.wait,
        },
    };
    let (goals, warnings) = why::ask(
        &game,
        &index,
        ws.as_ref(),
        &scope,
        state,
        args.message.as_deref(),
    )?;
    for w in &warnings {
        eprintln!("warning: {w}");
    }
    if args.json {
        out!("{}", serde_json::to_string_pretty(&goals)?);
        return Ok(());
    }
    for line in why::lines(&goals) {
        out!("{line}");
    }
    Ok(())
}
