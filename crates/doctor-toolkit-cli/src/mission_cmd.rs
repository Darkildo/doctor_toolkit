//! `mission`: missions made from a description, and their check. What they do
//! is in [`doctor_toolkit::mission`], shared with the editor and the MCP
//! server.

use std::io::Read as _;
use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};
use clap::{Args, Subcommand};

use doctor_toolkit::mission::{self, Finding, MissionSpec, check::Severity};

use crate::workspace_cmd::{self, EditMode, ReadMode};

#[derive(Subcommand)]
pub enum MissionCommand {
    /// Make a mission from a description in JSON (see `mission example`)
    ///
    /// Records the objects, the strings of every language and the saved
    /// variable in the workspace as one undoable operation. The message,
    /// character, dialogue and weapon names of the description are looked up
    /// first.
    Create(Create),
    /// Check a mission: goals, end, failure, texts, markers, loaded saves
    ///
    /// Plays the logic of the mission without the game. Fails when the
    /// mission cannot be played.
    Check(Check),
    /// List the missions made with the toolkit
    List {
        game_dir: PathBuf,
        /// Print JSON
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        read: ReadMode,
    },
    /// Print a description to start from
    Example {
        /// With several goals, a reward and a failure
        #[arg(long, conflicts_with = "bank")]
        full: bool,
        /// Generate a rescue from the JSON plan of a new block
        #[arg(long, value_name = "FILE")]
        bank: Option<PathBuf>,
        /// Bank lot ID. Required if the plan includes several banks
        #[arg(long, requires = "bank")]
        lot: Option<u32>,
    },
}

#[derive(Args)]
pub struct Create {
    game_dir: PathBuf,
    /// File with the description; `-` reads the standard input
    from: PathBuf,
    /// Only check the description and list what would be made
    #[arg(long)]
    dry_run: bool,
    /// Make the mission even if it names things the game does not have
    #[arg(long)]
    force: bool,
    /// Print JSON
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    mode: EditMode,
}

#[derive(Args)]
pub struct Check {
    game_dir: PathBuf,
    /// Short name of the mission [default: every mission of the workspace]
    id: Option<String>,
    /// Print JSON
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    read: ReadMode,
}

pub fn run(command: MissionCommand) -> Result<()> {
    match command {
        MissionCommand::Create(args) => create(&args),
        MissionCommand::Check(args) => check(&args),
        MissionCommand::List {
            game_dir,
            json,
            read,
        } => {
            let (game, index, ws) = read.open_index(&game_dir)?;
            let found = mission::missions(&game, &index, ws.as_ref())?;
            if json {
                out!("{}", serde_json::to_string_pretty(&found)?);
                return Ok(());
            }
            for m in &found {
                out!("{:24} {:40} {}", m.id, m.title, m.group);
            }
            out!("{} mission(s)", found.len());
            Ok(())
        }
        MissionCommand::Example { full, bank, lot } => {
            let spec = if let Some(path) = bank {
                use doctor_toolkit::level::block::{self, Purpose};
                let plan = block::load(&path)?;
                let lot = match lot {
                    Some(id) => id,
                    None => {
                        let mut banks = plan
                            .lots
                            .iter()
                            .filter(|l| l.usage().purpose == Purpose::Bank);
                        let bank = banks.next().context("the block has no bank")?;
                        if banks.next().is_some() {
                            bail!("select a bank with --lot");
                        }
                        bank.id
                    }
                };
                mission::templates::bank_rescue(&plan, lot)?
            } else {
                MissionSpec::example(full)
            };
            out!("{}", serde_json::to_string_pretty(&spec)?);
            Ok(())
        }
    }
}

fn severity(s: Severity) -> &'static str {
    match s {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Note => "note",
    }
}

fn create(args: &Create) -> Result<()> {
    let text = if args.from.as_os_str() == "-" {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text)?;
        text
    } else {
        std::fs::read_to_string(&args.from).with_context(|| args.from.display().to_string())?
    };
    let spec = MissionSpec::from_json(&text)?;
    let plan = mission::plan(&spec)?;
    let (game, index) =
        crate::level_cmd::open_index_with(&args.game_dir, args.mode.workspace_dir.as_deref())?;
    if args.dry_run {
        let read = ReadMode {
            workspace_dir: args
                .mode
                .workspace_dir
                .clone()
                .filter(|d| doctor_toolkit::workspace::Workspace::exists(d)),
            ..ReadMode::default()
        };
        let (_, ws) = read.open(&args.game_dir)?;
        let findings = mission::check::check_spec(&game, &index, ws.as_ref(), &spec)?;
        if args.json {
            let doc = serde_json::json!({"plan": plan, "findings": findings});
            out!("{}", serde_json::to_string_pretty(&doc)?);
            return Ok(());
        }
        out!(
            "{} object(s): {}",
            plan.objects.len(),
            plan.objects.join(", ")
        );
        let strings: Vec<&str> = plan.strings.iter().map(|s| s.name.as_str()).collect();
        out!("strings: {}", strings.join(", "));
        out!("variables: {}", plan.variables.join(", "));
        print_findings(&findings);
        return Ok(());
    }
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    let findings = mission::check::check_spec(&game, &index, Some(&ws), &spec)?;
    let errors: Vec<&Finding> = findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .collect();
    if !errors.is_empty() && !args.force {
        for f in &errors {
            eprintln!("error: {}", f.text);
        }
        bail!("the mission was not made; correct the description or give --force");
    }
    let taken = crate::level_cmd::all_guids(&game, &index);
    let made = mission::create(&game, &index, &mut ws, &spec, &|g| taken.contains(g))?;
    let mut streams = vec![
        made.group
            .split(['#', ':'])
            .next()
            .unwrap_or_default()
            .to_owned(),
    ];
    streams.extend(made.stream.clone());
    if args.json {
        let doc = serde_json::json!({"created": made, "findings": findings});
        out!("{}", serde_json::to_string_pretty(&doc)?);
        // The answer stays one JSON document.
        if !args.mode.direct {
            return Ok(());
        }
    } else {
        let at = |class: &str| {
            made.object(class)
                .map_or_else(|| "-".to_owned(), |o| o.object.to_string())
        };
        let group = made.own_group.as_ref().unwrap_or(&made.group);
        if let Some(cp) = &spec.checkpoint {
            out!(
                "checkpoint {} (chapter {}): object {} of {}",
                cp.number,
                cp.chapter,
                at("Checkpoint"),
                made.group
            );
        }
        out!(
            "mission {}: {} object(s) of {group}; objective {}, marker {}, box {}",
            spec.id,
            made.objects.len(),
            at("UIHudObjective"),
            at("UIHudMiniMapMarker"),
            at("TriggerBox")
        );
        out!(
            "strings: {}; saved variable {} ({})",
            made.strings
                .iter()
                .map(|(n, t)| format!("{n} ({t} tables)"))
                .collect::<Vec<_>>()
                .join(", "),
            made.variable.0,
            made.variable.1
        );
        print_findings(&findings);
    }
    for w in &made.warnings {
        eprintln!("warning: {w}");
    }
    // The strings are in streams of their own.
    for t in doctor_toolkit::text::language_tables(&game, &index)? {
        streams.push(game.streams()[t.stream].stream_name());
    }
    workspace_cmd::finish_edit(&game, &mut ws, &args.mode, streams)
}

fn print_findings(findings: &[Finding]) {
    for f in findings {
        out!("{}: {}", severity(f.severity), f.text);
    }
}

fn check(args: &Check) -> Result<()> {
    let (game, index, ws) = args.read.open_index(&args.game_dir)?;
    let ids: Vec<String> = match &args.id {
        Some(id) => vec![id.clone()],
        None => mission::missions(&game, &index, ws.as_ref())?
            .into_iter()
            .map(|m| m.id)
            .collect(),
    };
    if ids.is_empty() {
        bail!(
            "no mission made with the toolkit; name one of your own by the start of its messages"
        );
    }
    let reports = ids
        .iter()
        .map(|id| mission::check(&game, &index, ws.as_ref(), id))
        .collect::<doctor_toolkit::Result<Vec<_>>>()?;
    if args.json {
        out!("{}", serde_json::to_string_pretty(&reports)?);
    } else {
        for r in &reports {
            out!("{} ({})", r.id, r.title);
            for (group, objects) in &r.groups {
                out!("  {objects} object(s) in {group}");
            }
            for g in &r.goals {
                out!(
                    "  goal {}: {} [{}]",
                    g.number,
                    g.text,
                    g.done_by.as_deref().unwrap_or("not done")
                );
            }
            for f in &r.findings {
                out!("  {}: {}", severity(f.severity), f.text);
            }
        }
    }
    let bad = reports.iter().filter(|r| !r.ok()).count();
    if bad > 0 {
        bail!("{bad} mission(s) cannot be played");
    }
    Ok(())
}
