//! `district`: new land for a city. What it does is in
//! [`doctor_toolkit::level::new_district`].

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use clap::{Args, Subcommand};

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::level::new_district::{self, DistrictPlan, Piece, Street, Surface};
use doctor_toolkit::npc::Status;
use doctor_toolkit::resource::simgroup::Guid;
use doctor_toolkit::workspace::Workspace;

use crate::level_cmd;
use crate::workspace_cmd::{self, EditMode};

#[derive(Subcommand)]
pub enum DistrictCommand {
    /// Make a new district (recorded in the workspace as one operation)
    ///
    /// The description is a JSON file (`--plan`), or the options for a
    /// rectangle of land and its roads; `--print-plan` writes the JSON of
    /// the options, to go on with.
    Create(Box<DistrictCreate>),
    /// Check a district without the game: its zone, land, graphs, place
    Check(DistrictCheck),
}

#[derive(Args)]
pub struct DistrictCreate {
    game_dir: PathBuf,
    /// The description as a JSON file instead of the options below
    #[arg(long, value_name = "FILE")]
    plan: Option<PathBuf>,
    /// Root stream of the city, e.g. `gf2/queens`
    #[arg(long, required_unless_present = "plan")]
    level: Option<String>,
    /// A word for its names: small letters, digits, `_`
    #[arg(long, required_unless_present = "plan")]
    id: Option<String>,
    /// A flat piece of land, `X0,Z0,X1,Z1,HEIGHT`, with `:grass` or `:road`
    /// for what it looks like (repeatable)
    #[arg(long, value_name = "PIECE", allow_hyphen_values = true)]
    land: Vec<String>,
    /// The middle line of a road, `X,Z/X,Z/…` (repeatable)
    #[arg(long, value_name = "LINE", allow_hyphen_values = true)]
    road: Vec<String>,
    /// The grid that loads it: `high` (about 180 m), `medium` (450 m), `low`
    /// (1,800 m)
    #[arg(long)]
    lod: Option<String>,
    /// Print the description as JSON for --plan and stop
    #[arg(long)]
    print_plan: bool,
    /// Print what was made as JSON
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    mode: EditMode,
}

#[derive(Args)]
pub struct DistrictCheck {
    game_dir: PathBuf,
    /// Its stream, e.g. `gf2/queens/new/dock`
    stream: String,
    /// Print as JSON
    #[arg(long)]
    json: bool,
    /// Workspace directory [default: <GAME_DIR>/_doctor_toolkit/workspace]
    #[arg(long, value_name = "DIR")]
    workspace_dir: Option<PathBuf>,
}

/// `N` numbers separated by commas.
fn numbers<const N: usize>(text: &str) -> Result<[f32; N]> {
    let all: Vec<f32> = text
        .split(',')
        .map(|v| {
            v.trim()
                .parse()
                .with_context(|| format!("`{v}` is no number"))
        })
        .collect::<Result<_>>()?;
    let given = all.len();
    all.try_into()
        .map_err(|_| anyhow::anyhow!("{N} numbers expected, {given} given"))
}

fn piece(text: &str) -> Result<Piece> {
    let (place, surface) = text.split_once(':').unwrap_or((text, "paving"));
    let [x0, z0, x1, z1, height] =
        numbers(place).with_context(|| format!("--land {text}: X0,Z0,X1,Z1,HEIGHT expected"))?;
    let surface = Surface::ALL
        .into_iter()
        .find(|s| s.slug() == surface.trim())
        .with_context(|| format!("--land {text}: `paving`, `road` or `grass` expected"))?;
    Ok(Piece {
        min: [x0, z0],
        max: [x1, z1],
        height,
        slope: None,
        bottom: None,
        surface,
    })
}

fn road(text: &str) -> Result<Street> {
    let points = text
        .split('/')
        .map(numbers)
        .collect::<Result<_>>()
        .with_context(|| format!("--road {text}: X,Z/X,Z/… expected"))?;
    Ok(Street::new(points))
}

impl DistrictCreate {
    fn description(&self) -> Result<DistrictPlan> {
        if let Some(path) = &self.plan {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?;
            let mut plan: DistrictPlan =
                serde_json::from_str(&text).with_context(|| format!("in {}", path.display()))?;
            // The model lies beside the description.
            if let Some(model) = &mut plan.model
                && let Some(dir) = path.parent()
            {
                model.file = dir.join(&model.file);
            }
            return Ok(plan);
        }
        Ok(DistrictPlan {
            level: self.level.clone().context("--level is needed")?,
            id: self.id.clone().context("--id is needed")?,
            land: self.land.iter().map(|t| piece(t)).collect::<Result<_>>()?,
            model: None,
            roads: self.road.iter().map(|t| road(t)).collect::<Result<_>>()?,
            walks: Vec::new(),
            connect: Vec::new(),
            lod: self.lod.clone(),
            stream: None,
        })
    }
}

pub fn district(command: DistrictCommand) -> Result<()> {
    match command {
        DistrictCommand::Create(args) => create(&args),
        DistrictCommand::Check(args) => check(&args),
    }
}

fn create(args: &DistrictCreate) -> Result<()> {
    let plan = args.description()?;
    plan.validate()?;
    if args.print_plan {
        out!("{}", serde_json::to_string_pretty(&plan)?);
        return Ok(());
    }
    let game = Arc::new(GameInstance::open(&args.game_dir)?);
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    let (index, _) = game.build_index(|_| {});
    let taken = level_cmd::all_guids(&game, &index);
    let made = new_district::create(&game, &index, &mut ws, &plan, &|g: &Guid| taken.contains(g))?;
    if args.json {
        out!("{}", serde_json::to_string_pretty(&made)?);
        if !args.mode.direct {
            return Ok(());
        }
    } else {
        let size = |k: usize| made.max[k] - made.min[k];
        out!(
            "made district {}: {:.0} × {:.0} m, {} triangle(s)",
            plan.id,
            size(0),
            size(2),
            made.triangles
        );
        out!("  stream {}", made.stream);
        for (what, key) in [
            ("cars", &made.roads),
            ("pavements", &made.pavements),
            ("ground", &made.ground),
        ] {
            if let Some(key) = key {
                out!("  graph of {what} {key}");
            }
        }
        for note in &made.notes {
            out!("note: {note}");
        }
        out!("next: district check {}", made.stream);
    }
    let mut streams: Vec<String> = ws.changes().map(|c| c.key.stream.clone()).collect();
    streams.sort_unstable();
    streams.dedup();
    workspace_cmd::finish_edit(&game, &mut ws, &args.mode, streams)
}

fn check(args: &DistrictCheck) -> Result<()> {
    let game = Arc::new(GameInstance::open(&args.game_dir)?);
    let ws = Workspace::for_game(&game, args.workspace_dir.as_deref())?;
    let (index, _) = game.build_index(|_| {});
    let found = new_district::check(&game, &index, &ws, &args.stream, true)?;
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
    anyhow::ensure!(found.ok, "{} is not complete", found.stream);
    Ok(())
}
