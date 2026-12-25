//! `venue patterns`, `venue create`, `venue check`: a new venue made after
//! one of the game. What they do is in [`doctor_toolkit::level::new_venue`].

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use clap::Args;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::level::new_venue::{self, Conversation, Host, VenuePlan};
use doctor_toolkit::npc::{Status, Text};
use doctor_toolkit::resource::simgroup::Guid;
use doctor_toolkit::workspace::Workspace;

use crate::level_cmd;
use crate::workspace_cmd::{self, EditMode};

#[derive(Args)]
pub struct VenuePatterns {
    game_dir: PathBuf,
    /// Root stream of the city, e.g. `gf2/queens`
    level: String,
    /// Those no venue can be made after too, with the reason
    #[arg(long)]
    all: bool,
    /// Print as JSON
    #[arg(long)]
    json: bool,
    /// Workspace directory [default: <GAME_DIR>/_doctor_toolkit/workspace]
    #[arg(long, value_name = "DIR")]
    workspace_dir: Option<PathBuf>,
}

#[derive(Args)]
pub struct VenueCheck {
    game_dir: PathBuf,
    /// Number of the venue
    id: i32,
    /// Print as JSON
    #[arg(long)]
    json: bool,
    /// Workspace directory [default: <GAME_DIR>/_doctor_toolkit/workspace]
    #[arg(long, value_name = "DIR")]
    workspace_dir: Option<PathBuf>,
}

#[derive(Args)]
pub struct VenueCreate {
    game_dir: PathBuf,
    /// The description as a JSON file instead of the options below
    #[arg(long, value_name = "FILE")]
    plan: Option<PathBuf>,
    /// Root stream of the city, e.g. `gf2/queens`
    #[arg(long, required_unless_present = "plan")]
    level: Option<String>,
    /// Number of the venue it is made after (`venue patterns`)
    #[arg(long, required_unless_present = "plan")]
    like: Option<i32>,
    /// Number of the new venue [default: a free one]
    #[arg(long)]
    id: Option<i32>,
    /// The point on the ground in front of its door, `X,Y,Z` (Y is up); the
    /// building is moved, not turned
    #[arg(
        long,
        value_name = "X,Y,Z",
        allow_hyphen_values = true,
        required_unless_present = "plan"
    )]
    entrance: Option<String>,
    /// Name on screen
    #[arg(long, required_unless_present = "plan")]
    name: Option<String>,
    /// Name in one language, `ru=…` (repeatable)
    #[arg(long, value_name = "CODE=TEXT", requires = "name")]
    name_lang: Vec<String>,
    /// Money per day [default: that of the pattern, as all below]
    #[arg(long)]
    income: Option<i32>,
    /// Crime ring by number, 0 for none
    #[arg(long)]
    ring: Option<i32>,
    /// The family that owns it at the start of the game
    #[arg(long)]
    owner: Option<String>,
    /// Guards at the start
    #[arg(long)]
    guards: Option<i32>,
    /// Most guards it can have
    #[arg(long)]
    max_guards: Option<i32>,
    /// Three venues next to it, `A,B,C`
    #[arg(long, value_delimiter = ',')]
    neighbours: Vec<i32>,
    /// Name of the host
    #[arg(long)]
    host_name: Option<String>,
    /// Name of the host in one language (repeatable)
    #[arg(long, value_name = "CODE=TEXT", requires = "host_name")]
    host_name_lang: Vec<String>,
    /// Health of the host
    #[arg(long)]
    host_health: Option<f32>,
    /// Stream of his conversation, made before
    #[arg(long, value_name = "STREAM")]
    dialogue: Option<String>,
    /// His first words in a new conversation; with any of these four options
    /// one is made, the rest is said in the words of the game
    #[arg(long, value_name = "TEXT")]
    greeting: Option<String>,
    /// The player's demand
    #[arg(long, value_name = "TEXT")]
    demand: Option<String>,
    /// He gives in
    #[arg(long, value_name = "TEXT")]
    agrees: Option<String>,
    /// He is not afraid enough
    #[arg(long, value_name = "TEXT")]
    refuses: Option<String>,
    /// The new stream [default: `<level>/new/venue_NNN`]
    #[arg(long)]
    stream: Option<String>,
    /// Print the description as JSON for --plan and stop
    #[arg(long)]
    print_plan: bool,
    /// Print what was made as JSON
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    mode: EditMode,
}

impl VenueCreate {
    fn description(&self) -> Result<VenuePlan> {
        if let Some(path) = &self.plan {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?;
            return serde_json::from_str(&text).with_context(|| format!("in {}", path.display()));
        }
        let plain = |t: &Option<String>| {
            t.as_ref().map(|t| Text {
                text: t.clone(),
                ..Default::default()
            })
        };
        let talk = Conversation {
            greeting: plain(&self.greeting),
            demand: plain(&self.demand),
            agrees: plain(&self.agrees),
            refuses: plain(&self.refuses),
        };
        let neighbours = match self.neighbours.as_slice() {
            [] => None,
            list => Some(
                <[i32; 3]>::try_from(list.to_vec())
                    .map_err(|_| anyhow::anyhow!("--neighbours takes three numbers"))?,
            ),
        };
        let entrance = self.entrance.as_deref().context("--entrance is needed")?;
        Ok(VenuePlan {
            level: self.level.clone().context("--level is needed")?,
            like: self.like.context("--like is needed")?,
            id: self.id,
            entrance: level_cmd::parse_floats(entrance)?,
            name: crate::npc_cmd::text(self.name.as_ref(), &self.name_lang)?
                .context("--name is needed")?,
            income: self.income,
            ring: self.ring,
            owner: self.owner.clone(),
            guards: self.guards,
            max_guards: self.max_guards,
            neighbours,
            host: Host {
                name: crate::npc_cmd::text(self.host_name.as_ref(), &self.host_name_lang)?,
                health: self.host_health,
                look: Default::default(),
                dialogue: self.dialogue.clone(),
                conversation: (talk != Conversation::default()).then_some(talk),
            },
            stream: self.stream.clone(),
        })
    }
}

pub fn patterns(args: &VenuePatterns) -> Result<()> {
    let game = GameInstance::open(&args.game_dir)?;
    let ws = Workspace::for_game(&game, args.workspace_dir.as_deref())?;
    let (index, _) = game.build_index(|_| {});
    let mut list = new_venue::patterns(&game, &index, &ws, &args.level)?;
    if !args.all {
        list.retain(|p| p.problems.is_empty());
    }
    if args.json {
        out!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(());
    }
    for p in &list {
        let [x, y, z] = p.entrance;
        out!(
            "{:5}  {:<27} {:<20} {:>6} a day  entrance {x:.1},{y:.1},{z:.1}",
            p.id,
            p.name.unwrap_or("-"),
            p.ring_name.unwrap_or("no ring"),
            p.income,
        );
        for problem in &p.problems {
            out!("       not a pattern: {problem}");
        }
    }
    out!("{} venue(s)", list.len());
    Ok(())
}

pub fn create(args: &VenueCreate) -> Result<()> {
    let plan = args.description()?;
    plan.validate()?;
    if args.print_plan {
        out!("{}", serde_json::to_string_pretty(&plan)?);
        return Ok(());
    }
    let game = GameInstance::open(&args.game_dir)?;
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    let (index, _) = game.build_index(|_| {});
    let taken = level_cmd::all_guids(&game, &index);
    let catalog = match plan.host.conversation {
        Some(_) => Some(crate::dialogue_cmd::catalog(&game, Some(&ws))?),
        None => None,
    };
    let made = new_venue::create(
        &game,
        &index,
        &mut ws,
        catalog.as_ref(),
        &plan,
        &|g: &Guid| taken.contains(g),
    )?;
    if args.json {
        out!("{}", serde_json::to_string_pretty(&made)?);
    } else {
        let e = &made.economy;
        out!("made venue {} ({}): {}", made.id, plan.name.text, made.guid);
        out!(
            "  {} a day, {} guard(s) of {}, owner {}, {}",
            e.income,
            e.guards,
            e.max_guards,
            e.owner,
            e.ring_name.unwrap_or("no ring")
        );
        out!("  host {}, name {}", made.host, made.text);
        if let Some(dialogue) = &made.dialogue {
            out!("  conversation {dialogue}");
        }
        for stream in &made.streams {
            out!("  stream {stream}");
        }
        for note in &made.notes {
            out!("note: {note}");
        }
        out!("next: venue check {}", made.id);
    }
    let mut streams: Vec<String> = ws.changes().map(|c| c.key.stream.clone()).collect();
    streams.sort_unstable();
    streams.dedup();
    if args.json && !args.mode.direct {
        return Ok(());
    }
    workspace_cmd::finish_edit(&game, &mut ws, &args.mode, streams)
}

pub fn check(args: &VenueCheck) -> Result<()> {
    let game = Arc::new(GameInstance::open(&args.game_dir)?);
    let ws = Workspace::for_game(&game, args.workspace_dir.as_deref())?;
    let (index, _) = game.build_index(|_| {});
    let found = new_venue::check(&game, &index, &ws, args.id, true)?;
    if args.json {
        out!("{}", serde_json::to_string_pretty(&found)?);
    } else {
        for item in &found.items {
            let mark = match item.status {
                Status::Ok => "ok",
                Status::Problem => "PROBLEM",
                Status::NotChecked => "not checked",
            };
            out!("{:<12} {mark:<12} {}", item.what, item.text);
        }
    }
    anyhow::ensure!(found.ok, "venue {} is not complete", args.id);
    Ok(())
}
