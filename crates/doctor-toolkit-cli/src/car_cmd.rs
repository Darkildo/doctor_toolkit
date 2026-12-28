//! `car`: new cars with a model of their own, made after those of the game.
//! What it does is in [`doctor_toolkit::car`].

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand, ValueEnum};

use doctor_toolkit::car::density::{self, Caps, Period};
use doctor_toolkit::car::{self, CarSpec, Created, Place};
use doctor_toolkit::game::{GameAssets, GameInstance};
use doctor_toolkit::import::placement::{Pivot, Placement, UpAxis};
use doctor_toolkit::npc::Status;
use doctor_toolkit::resource::simgroup::Guid;
use doctor_toolkit::scene;
use doctor_toolkit::workspace::Workspace;

use crate::level_cmd;
use crate::workspace_cmd::{self, EditMode};

#[derive(Subcommand)]
pub enum CarCommand {
    /// List the cars a new one can be made after, or the lists of cars of
    /// the districts
    List(CarList),
    /// Preview or record traffic limits on DemographicRegion districts
    Density(CarDensity),
    /// Make a car with its own model after a car of the game: model, places
    /// of the wheels, hinges and seats, collision, dented and burnt-out
    /// look (recorded in the workspace as one operation)
    ///
    /// The file has an object for each part, named as the parts of the game:
    /// body, hood, trunk, door_fl, doorwin_fl, wheel_fl, wheel_fr, wheel_kl
    /// (or rl), wheel_kr…; every other object goes to the body. The car
    /// faces +Z, its left side is +X, the ground is Y = 0.
    Create(Box<CarCreate>),
    /// Check a car: model, bones and points, places of the wheels, collision
    Check(CarCheck),
}

#[derive(Args)]
pub struct CarList {
    game_dir: PathBuf,
    /// The lists of cars the districts under this level use (`gf2/cuba`)
    #[arg(long, value_name = "LEVEL")]
    traffic: Option<String>,
    /// Print as JSON
    #[arg(long)]
    json: bool,
    /// Workspace directory [default: <GAME_DIR>/_doctor_toolkit/workspace]
    #[arg(long, value_name = "DIR")]
    workspace_dir: Option<PathBuf>,
}

#[derive(Args)]
pub struct CarCheck {
    game_dir: PathBuf,
    /// Name of the car or GUID of its template
    car: String,
    /// Print as JSON
    #[arg(long)]
    json: bool,
    /// Workspace directory [default: <GAME_DIR>/_doctor_toolkit/workspace]
    #[arg(long, value_name = "DIR")]
    workspace_dir: Option<PathBuf>,
}

#[derive(Args)]
pub struct CarCreate {
    game_dir: PathBuf,
    /// The model: glTF, FBX, OBJ or USD
    file: PathBuf,
    /// The description as a JSON file instead of the options below
    #[arg(long, value_name = "FILE")]
    spec: Option<PathBuf>,
    /// Short name: small Latin letters, digits, `_`
    #[arg(long, required_unless_present = "spec")]
    id: Option<String>,
    /// The car of the game it is made after (`car list`)
    #[arg(long, required_unless_present = "spec")]
    base: Option<String>,
    /// Parts of the base that stay as they are; `wheels` for all four
    #[arg(long, value_name = "PART", value_delimiter = ',')]
    keep: Vec<String>,
    /// A place of a bone or a point, metres of the model (repeatable):
    /// `BP_seat_FL=0.4,0.1,0`
    #[arg(long = "point", value_name = "NAME=X,Y,Z", allow_hyphen_values = true)]
    points: Vec<String>,
    /// Mass in kilograms [default: that of the base]
    #[arg(long)]
    mass: Option<f32>,
    /// The axis of the file that is up
    #[arg(long, value_name = "AXIS", default_value = "y")]
    up: UpAxis,
    /// Turn the model about the vertical, degrees
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    turn: f32,
    /// Size of the model against the file: 0.01 for centimetres
    #[arg(long, default_value_t = 1.0)]
    scale: f32,
    /// Where the origin of the model is
    #[arg(long, value_name = "POINT", default_value = "file")]
    pivot: Pivot,
    /// Put a car here (repeatable): the point of the ground under it and a
    /// turn in degrees
    #[arg(
        long,
        value_name = "X,Y,Z[,TURN]",
        requires = "stream",
        allow_hyphen_values = true
    )]
    place: Vec<String>,
    /// The stream of the places: a level (`gf2/queens`) or a zone
    #[arg(long)]
    stream: Option<String>,
    /// Let it drive in the traffic of the districts under this level or
    /// part of a level (repeatable)
    #[arg(long, value_name = "LEVEL")]
    traffic: Vec<String>,
    /// How many of the 20 cells of each list of cars it takes [default: 1]
    #[arg(long, requires = "traffic")]
    traffic_cells: Option<u16>,
    /// Print what would be made and record nothing
    #[arg(long)]
    dry_run: bool,
    /// Print the description as JSON and make nothing
    #[arg(long)]
    print_spec: bool,
    /// Print what was made as JSON
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    mode: EditMode,
}

pub fn car(command: CarCommand) -> Result<()> {
    match command {
        CarCommand::List(args) => list(&args),
        CarCommand::Density(args) => density_command(&args),
        CarCommand::Create(args) => create(&args),
        CarCommand::Check(args) => check(&args),
    }
}

/// `X,Y,Z` or `X,Y,Z,TURN`.
fn place(text: &str, stream: &str) -> Result<Place> {
    let numbers = text
        .split(',')
        .map(|t| t.trim().parse::<f32>())
        .collect::<Result<Vec<f32>, _>>()
        .with_context(|| format!("`{text}`: X,Y,Z or X,Y,Z,TURN expected"))?;
    let (position, heading) = match numbers[..] {
        [x, y, z] => ([x, y, z], 0.0),
        [x, y, z, turn] => ([x, y, z], turn),
        _ => bail!("`{text}`: X,Y,Z or X,Y,Z,TURN expected"),
    };
    Ok(Place {
        stream: stream.to_owned(),
        group: None,
        position,
        heading,
    })
}

impl CarCreate {
    /// The description the options or the file give.
    fn description(&self) -> Result<CarSpec> {
        if let Some(path) = &self.spec {
            let json = std::fs::read_to_string(path)
                .with_context(|| format!("cannot read {}", path.display()))?;
            return serde_json::from_str(&json)
                .with_context(|| format!("{} is not a description", path.display()));
        }
        let (Some(id), Some(base)) = (&self.id, &self.base) else {
            bail!("give --id and --base, or --spec");
        };
        let points = self
            .points
            .iter()
            .map(|p| {
                let (name, at) = p
                    .split_once('=')
                    .with_context(|| format!("`{p}`: NAME=X,Y,Z expected"))?;
                Ok((name.trim().to_owned(), level_cmd::parse_floats(at)?))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        let stream = self.stream.as_deref().unwrap_or_default();
        Ok(CarSpec {
            id: id.clone(),
            base: base.clone(),
            keep: self.keep.clone(),
            points,
            mass: self.mass,
            placement: Placement {
                up: self.up,
                turn: self.turn,
                scale: self.scale,
                pivot: self.pivot,
            },
            places: self
                .place
                .iter()
                .map(|p| place(p, stream))
                .collect::<Result<_>>()?,
            traffic: self.traffic.clone(),
            traffic_cells: self.traffic_cells,
        })
    }
}

fn create(args: &CarCreate) -> Result<()> {
    let spec = args.description()?;
    spec.validate()?;
    if args.print_spec {
        out!("{}", serde_json::to_string_pretty(&spec)?);
        return Ok(());
    }
    let model = scene::read_file(&args.file)
        .with_context(|| format!("cannot read {}", args.file.display()))?;
    let game = Arc::new(GameInstance::open(&args.game_dir)?);
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    let (index, _) = game.build_index(|_| {});
    let mut assets = GameAssets::new(game.clone(), &index);
    let plan = car::plan(&game, &index, &ws, &mut assets, &model, &spec)?;
    if args.dry_run {
        print(&plan.report, args.json)?;
        return Ok(());
    }
    let taken = level_cmd::all_guids(&game, &index);
    let made = car::record(&game, &mut ws, plan, &spec, &|g: &Guid| taken.contains(g))?;
    print(&made, args.json)?;
    if args.json && !args.mode.direct {
        return Ok(());
    }
    let mut streams: Vec<String> = ws.changes().map(|c| c.key.stream.clone()).collect();
    streams.sort_unstable();
    streams.dedup();
    workspace_cmd::finish_edit(&game, &mut ws, &args.mode, streams)
}

fn print(made: &Created, json: bool) -> Result<()> {
    if json {
        out!("{}", serde_json::to_string_pretty(made)?);
        return Ok(());
    }
    let [w, h, l] = made.size;
    out!(
        "car {} after {}: {w:.2} x {h:.2} x {l:.2} m, wheels {:.2} m in radius, {} convex \
         pieces of collision, {} KB",
        made.id,
        made.base,
        made.wheel_radius,
        made.collision_pieces,
        made.weight / 1024
    );
    for o in &made.objects {
        out!(
            "  object {:<20} -> {:<12} {} triangles",
            o.object,
            o.part,
            o.triangles
        );
    }
    let of = |from: &str| -> Vec<&str> {
        let parts = made.parts.iter().filter(|p| p.from == from);
        parts.map(|p| p.part.as_str()).collect()
    };
    for (from, what) in [
        ("base", "parts of the base that stay"),
        ("none", "parts it does not have"),
    ] {
        let list = of(from);
        if !list.is_empty() {
            out!("  {what}: {}", list.join(", "));
        }
    }
    out!("  stream {}", made.stream);
    if !made.template.is_empty() {
        out!("  template {}", made.template);
    }
    for o in &made.placed {
        out!("  stands in {}: object {} {}", o.stream, o.object, o.guid);
    }
    for t in &made.traffic {
        out!("  drives in {}", t.districts.join(", "));
    }
    for w in &made.warnings {
        out!("note: {w}");
    }
    Ok(())
}

fn list(args: &CarList) -> Result<()> {
    let game = GameInstance::open(&args.game_dir)?;
    let ws = Workspace::for_game(&game, args.workspace_dir.as_deref())?;
    if let Some(level) = &args.traffic {
        let mut lists = car::traffic_lists(&game, &ws, std::slice::from_ref(level))?;
        lists.retain(|l| !l.districts.is_empty());
        if args.json {
            out!("{}", serde_json::to_string_pretty(&lists)?);
            return Ok(());
        }
        for l in &lists {
            out!("{} ({} free cells): {}", l.guid, l.free, l.cars.join(", "));
            for d in &l.districts {
                out!("  {d}");
            }
        }
        out!("{} list(s) of cars", lists.len());
        return Ok(());
    }
    let bases = car::bases(&game, &ws)?;
    if args.json {
        out!("{}", serde_json::to_string_pretty(&bases)?);
        return Ok(());
    }
    for b in &bases {
        out!(
            "{:<24} {:>5.0} kg  wheels {:.2} m  {}  {}",
            b.name,
            b.mass,
            b.wheel_radius,
            b.guid,
            b.stream.as_deref().unwrap_or("no model")
        );
    }
    out!("{} car(s)", bases.len());
    Ok(())
}

fn check(args: &CarCheck) -> Result<()> {
    let game = GameInstance::open(&args.game_dir)?;
    let ws = Workspace::for_game(&game, args.workspace_dir.as_deref())?;
    let checked = car::check(&game, &ws, &args.car)?;
    if args.json {
        out!("{}", serde_json::to_string_pretty(&checked)?);
    } else {
        out!("{} ({})", checked.name, checked.template);
        for item in &checked.items {
            let mark = match item.status {
                Status::Ok => "ok",
                Status::Problem => "PROBLEM",
                Status::NotChecked => "not checked",
            };
            out!("  {:<11} {:<10} {}", mark, item.what, item.text);
        }
    }
    if !checked.ok {
        bail!("the car has problems");
    }
    Ok(())
}

#[derive(Clone, Copy, ValueEnum)]
enum Time {
    Day,
    Night,
    Both,
    Weather,
    All,
}

#[derive(Args)]
pub struct CarDensity {
    game_dir: PathBuf,
    /// Stream or subtree (gf2/cuba/local, gf2/miami/local/amber)
    level: String,
    /// Limit to one district (32 hex digits, as shown by the preview)
    #[arg(long)]
    region: Option<Guid>,
    /// Both means day and night. All includes bad weather
    #[arg(long, value_enum, default_value = "both")]
    period: Time,
    /// Maximum moving cars, 1..13. Inherited and disabled counts stay unchanged
    #[arg(long)]
    cars: Option<i32>,
    /// Maximum pedestrians, 1..30. Inherited and disabled counts stay unchanged
    #[arg(long)]
    pedestrians: Option<i32>,
    /// Record one workspace operation. Default is a read-only preview
    #[arg(long)]
    record: bool,
    /// Print the before/after limits as JSON
    #[arg(long)]
    json: bool,
    /// Workspace directory [default: <GAME_DIR>/_doctor_toolkit/workspace]
    #[arg(long, value_name = "DIR")]
    workspace_dir: Option<PathBuf>,
}

fn density_command(args: &CarDensity) -> Result<()> {
    let periods: &[Period] = match args.period {
        Time::Day => &[Period::Day],
        Time::Night => &[Period::Night],
        Time::Both => &[Period::Day, Period::Night],
        Time::Weather => &[Period::Weather],
        Time::All => &Period::ALL,
    };
    let game = GameInstance::open(&args.game_dir)?;
    let dir = args
        .workspace_dir
        .clone()
        .unwrap_or_else(|| Workspace::default_dir(game.root()));
    if args.record {
        crate::workspace_cmd::lock(&dir)?;
    }
    let mut ws = Workspace::for_game(&game, Some(&dir))?;
    let caps = Caps {
        cars: args.cars,
        pedestrians: args.pedestrians,
    };
    let report = density::districts(
        &game,
        &mut ws,
        &args.level,
        args.region,
        periods,
        caps,
        args.record,
    )?;
    if args.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    out!(
        "Limits (min..max), -1 inherits the manager value. Actual population depends on the active district, routes and spawn points."
    );
    for d in &report.districts {
        let counts = |p: density::Population| {
            format!(
                "cars {}..{}, pedestrians {}..{}",
                p.cars.min, p.cars.max, p.pedestrians.min, p.pedestrians.max
            )
        };
        let mut line = counts(d.before);
        if d.before != d.after {
            line.push_str(&format!(" -> {}", counts(d.after)));
        }
        out!(
            "{} #{} {} {} {:?}  {line}",
            d.resource,
            d.object,
            d.guid,
            d.title,
            d.period
        );
    }
    match report.seq {
        Some(seq) => out!("Recorded workspace operation {seq}. Undo with workspace undo."),
        None if args.record => out!("No changes."),
        None => out!("Preview only. Use --record to update the workspace."),
    }
    Ok(())
}
