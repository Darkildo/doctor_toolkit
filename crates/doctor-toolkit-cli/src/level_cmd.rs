//! Level commands: zones, coverage of the 3D view, and object edits
//! (duplicate, remove, add with an existing or cloned model).

mod building;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};

use doctor_toolkit::game::{GameInstance, ResourceIndex};
use doctor_toolkit::import::collision;
use doctor_toolkit::level::edit::{self, ModelChoice};
use doctor_toolkit::level::refs;
use doctor_toolkit::level::{
    Catalog, Coverage, Level, LevelSource, Location, Lookup, Overrides, Presets, Scope, Zone,
};
use doctor_toolkit::resource::hkx::collision::CollisionKind;
use doctor_toolkit::resource::simgroup::Guid;

use crate::workspace_cmd::{self, EditMode, ReadMode};

#[derive(Subcommand)]
pub enum LevelCommand {
    /// Place a parametric house or a saved interior template, with triangle collision
    Building(building::Args),
    /// List the zones (streams with SimGroups) under a path, e.g. `gf2/miami/local/bonita`
    List {
        game_dir: PathBuf,
        /// Only zones whose name starts with this path
        prefix: Option<String>,
    },
    /// List the presets of zones: every level at near detail, its districts, missions, checkpoints
    ///
    /// A preset is computed from the world grid of its level (near detail,
    /// coarser copies, interiors, streams the logic turns on). `level info`
    /// and `level objects` take one as `preset:<id>`, the editor as a word
    /// of `DOCTOR_TOOLKIT_GUI_LEVEL`.
    Presets {
        game_dir: PathBuf,
        /// Only the presets of this level (`gf2/miami`, or `miami`)
        level: Option<String>,
        /// List the streams of every preset
        #[arg(long)]
        streams: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// What the 3D level view can show: objects, models, meshes, scope
    ///
    /// Each argument is a zone, a directory of zones or a preset
    /// (`preset:<id>`, see `level presets`); they are loaded together as one
    /// level. `--each` reports every zone separately, `--levels` every level
    /// (`gf2/miami`, `mp_mall/mp_mall`, …) as a whole.
    Info {
        game_dir: PathBuf,
        zones: Vec<String>,
        /// Report each zone separately
        #[arg(long)]
        each: bool,
        /// Report every level of the game, all its zones loaded together
        #[arg(long, conflicts_with_all = ["zones", "each"])]
        levels: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        read: ReadMode,
    },
    /// List the placed objects of zones with their models and meshes
    Objects {
        game_dir: PathBuf,
        zones: Vec<String>,
        /// Only objects whose class or name contains this text
        #[arg(long)]
        filter: Option<String>,
        /// Only objects within `--radius` of this point `X,Y,Z`, nearest first
        #[arg(long, value_name = "X,Y,Z", allow_hyphen_values = true)]
        near: Option<String>,
        /// Radius for `--near` in metres
        #[arg(long, default_value_t = 30.0)]
        radius: f32,
        #[command(flatten)]
        read: ReadMode,
    },
    /// Duplicate an object of a SimGroup (the copy shares its attribute packets)
    Duplicate {
        #[command(flatten)]
        object: ObjectArgs,
        /// Move the copy by `X,Y,Z`
        #[arg(long, value_name = "X,Y,Z", allow_hyphen_values = true)]
        offset: Option<String>,
        /// Put the copy into this SimGroup (of any level) instead of the
        /// object's own; a model the game does not find from there is cloned
        #[arg(long, value_name = "STREAM#RESOURCE")]
        to: Option<String>,
        #[command(flatten)]
        mode: EditMode,
    },
    /// Remove an object of a SimGroup
    Remove {
        #[command(flatten)]
        object: ObjectArgs,
        #[command(flatten)]
        mode: EditMode,
    },
    /// Copy a place of the game somewhere else: every resource and object of
    /// the streams `--from` into the new stream TO, moved by `--offset`
    ///
    /// Resources are cloned under new ids (models, collision, materials and
    /// textures of the copy are its own), objects get new GUIDs and the
    /// cloned models, navigation graphs and cover points move with them.
    /// Messages sent and heard inside the copy get `--prefix`; `--venue
    /// OLD:NEW` gives the copy another venue number. The new stream gets a
    /// cell of the world grid of `--level` around the moved cells of the
    /// sources (loaded by distance).
    CopyZone {
        game_dir: PathBuf,
        /// The new stream, e.g. `gf2/queens/doctor/bank_copy`
        to: String,
        /// A stream to copy (repeatable), e.g. `gf2/queens/local/hank/high/venue_026`
        #[arg(long = "from", required = true)]
        from: Vec<String>,
        /// The stream the new one depends on
        #[arg(long)]
        parent: String,
        /// The level whose world grid gets the cell, e.g. `gf2/queens`
        #[arg(long)]
        level: String,
        /// `X,Y,Z` to move everything by
        #[arg(long, value_name = "X,Y,Z", allow_hyphen_values = true)]
        offset: String,
        /// `OLD:NEW` venue number
        #[arg(long, value_name = "OLD:NEW")]
        venue: Option<String>,
        /// Prefix of the messages of the copy
        #[arg(long)]
        prefix: Option<String>,
        /// An object of another stream to copy along, `STREAM#RESOURCE:OBJECT`
        /// (repeatable), with its model: a venue's shell in the `medium` zone
        /// of its district (a `ZoneRenderLOD` with the venue's number)
        #[arg(long = "also", value_name = "STREAM#RESOURCE:OBJECT")]
        also: Vec<String>,
        /// Owner of the new venue (family name, e.g. `rosato_carmine`) [default: the original's]
        #[arg(long, requires = "venue")]
        owner: Option<String>,
        #[command(flatten)]
        mode: EditMode,
    },
    /// Add an object: a copy of a template object with another model and position
    ///
    /// The model is an existing metamodel (`--model`, it must be in the
    /// SimGroup's stream or an ancestor) or a clone of one made in the
    /// SimGroup's stream (`--clone-model STREAM:INDEX`, with the meshes of
    /// its own stream). New objects have the collision of their model; with
    /// `--collision KIND` the clone gets new collision of its own.
    Add {
        #[command(flatten)]
        object: ObjectArgs,
        /// Stream of the template object when it is in another SimGroup
        #[arg(long, value_name = "STREAM", requires = "template_resource")]
        template_stream: Option<String>,
        #[arg(long, value_name = "INDEX")]
        template_resource: Option<usize>,
        /// Show this metamodel (hexadecimal id)
        #[arg(long, value_name = "ID", conflicts_with = "clone_model")]
        model: Option<String>,
        /// Show a clone of the metamodel `STREAM:INDEX`
        #[arg(long, value_name = "STREAM:INDEX")]
        clone_model: Option<String>,
        /// Give the clone new collision built from its meshes: `mesh`,
        /// `hull` or `box`
        #[arg(long, value_name = "KIND", requires = "clone_model")]
        collision: Option<CollisionKind>,
        /// Build that collision from this glTF file instead of the clone's meshes
        #[arg(long, value_name = "FILE", requires = "collision")]
        collision_from: Option<PathBuf>,
        /// Position `X,Y,Z` (Y is up)
        #[arg(long, value_name = "X,Y,Z", allow_hyphen_values = true)]
        position: Option<String>,
        /// Add the object even if its class cannot show the model (the game
        /// may crash, see docs/levels.md)
        #[arg(long)]
        force: bool,
        #[command(flatten)]
        mode: EditMode,
    },
}

/// An object of a SimGroup resource.
#[derive(Args)]
pub struct ObjectArgs {
    pub game_dir: PathBuf,
    /// Stream name, e.g. `gf2/miami/local/bonita/high/terrain06`
    pub stream: String,
    /// Index of the SimGroup resource in the stream
    pub resource: usize,
    /// Index of the object (for `add`: the template object)
    pub object: usize,
}

pub fn run(command: LevelCommand) -> Result<()> {
    match command {
        LevelCommand::Building(args) => building::place(args),
        LevelCommand::List { game_dir, prefix } => list(&game_dir, prefix.as_deref()),
        LevelCommand::Presets {
            game_dir,
            level,
            streams,
            json,
        } => presets(&game_dir, level.as_deref(), streams, json),
        LevelCommand::Info {
            game_dir,
            zones,
            each,
            levels,
            json,
            read,
        } => info(&game_dir, &zones, each, levels, json, &read),
        LevelCommand::Objects {
            game_dir,
            zones,
            filter,
            near,
            radius,
            read,
        } => {
            let near = near.as_deref().map(parse_floats).transpose()?;
            objects(
                &game_dir,
                &zones,
                filter.as_deref(),
                near.map(|p| (p, radius)),
                &read,
            )
        }
        LevelCommand::Duplicate {
            object,
            offset,
            to,
            mode,
        } => {
            let offset = offset.as_deref().map(parse_floats).transpose()?;
            let (game, index, group) = open_group(&object, &mode)?;
            let mut ws = workspace_cmd::open_for_edit(&game, &mode)?;
            let taken = all_guids(&game, &index);
            if let Some(to) = to {
                let to = doctor_toolkit::zone_ops::parse_group(&game, &to)?;
                let made = doctor_toolkit::level::many::copy_to(
                    &game,
                    &index,
                    &mut ws,
                    &[(group.into(), object.object)],
                    &to,
                    offset.unwrap_or_default(),
                    &|g: &Guid| taken.contains(g),
                )?;
                let stream = edit::group_stream(&game, &ws, &to)?;
                for (copy, guid) in &made.objects {
                    out!(
                        "object {} copied to {stream} as {copy} ({guid})",
                        object.object
                    );
                }
                for (model, clone) in &made.models {
                    out!("model {model:08x} cloned as {clone:08x}");
                }
                return workspace_cmd::finish_edit(&game, &mut ws, &mode, vec![stream]);
            }
            let (copy, guid) = edit::duplicate(
                &game,
                &mut ws,
                group,
                object.object,
                offset.unwrap_or_default(),
                &|g: &Guid| taken.contains(g),
            )?;
            out!("object {} duplicated as {copy} ({guid})", object.object);
            workspace_cmd::finish_edit(&game, &mut ws, &mode, vec![object.stream.clone()])
        }
        LevelCommand::CopyZone {
            game_dir,
            to,
            from,
            parent,
            level,
            offset,
            venue,
            prefix,
            also,
            owner,
            mode,
        } => {
            let o = parse_floats(&offset)?;
            let venue = venue
                .as_deref()
                .map(|v| -> Result<(i32, i32)> {
                    let (a, b) = v
                        .split_once(':')
                        .ok_or_else(|| anyhow::anyhow!("--venue OLD:NEW, not {v}"))?;
                    Ok((a.trim().parse()?, b.trim().parse()?))
                })
                .transpose()?;
            let (game, index) = open_index_with(&game_dir, mode.workspace_dir.as_deref())?;
            let mut ws = workspace_cmd::open_for_edit(&game, &mode)?;
            let taken = all_guids(&game, &index);
            let done = doctor_toolkit::level::copy_zone::copy_zone(
                &game,
                &index,
                &mut ws,
                &doctor_toolkit::level::copy_zone::ZoneCopy {
                    from,
                    to: to.clone(),
                    parent,
                    level,
                    offset: o,
                    venue,
                    prefix,
                    also,
                    owner: owner
                        .as_deref()
                        .map(doctor_toolkit::level::venues::family_hash),
                    follow: Vec::new(),
                },
                &|g: &Guid| taken.contains(g),
            )?;
            out!(
                "{}: {} resource(s), {} SimGroup(s) with {} object(s) ({} moved), {} graph(s), {} cover point(s), {} venue attribute(s)",
                done.stream,
                done.resources,
                done.groups,
                done.objects,
                done.moved,
                done.graphs,
                done.points,
                done.venues
            );
            for (old, new) in &done.messages {
                out!("message {old} -> {new}");
            }
            if let Some((lo, hi)) = done.cell {
                out!("world grid cell {lo:?} .. {hi:?}");
            }
            if let Some(guid) = &done.venue_guid {
                out!("venue record {guid} (Building.5 of the copied buildings)");
            }
            workspace_cmd::finish_edit(&game, &mut ws, &mode, vec![to])
        }
        LevelCommand::Remove { object, mode } => {
            let (game, _, group) = open_group(&object, &mode)?;
            let mut ws = workspace_cmd::open_for_edit(&game, &mode)?;
            let removed = edit::current_group(&game, &ws, group)?
                .objects
                .get(object.object)
                .map(|o| o.guid);
            edit::remove(&game, &mut ws, group, object.object)?;
            out!("object {} removed", object.object);
            let left = refs::references_to(&game, &ws, &removed.into_iter().collect())?;
            if !left.is_empty() {
                out!(
                    "warning: {} attribute(s) of other objects still refer to it:",
                    left.len()
                );
                for r in left.iter().take(20) {
                    out!("  {r}");
                }
                if left.len() > 20 {
                    out!("  … {} more", left.len() - 20);
                }
            }
            workspace_cmd::finish_edit(&game, &mut ws, &mode, vec![object.stream.clone()])
        }
        LevelCommand::Add {
            object,
            template_stream,
            template_resource,
            model,
            clone_model,
            collision,
            collision_from,
            position,
            force,
            mode,
        } => {
            let (game, index, group) = open_group(&object, &mode)?;
            let template_group = match (template_stream, template_resource) {
                (Some(s), Some(r)) => Location {
                    stream: find_stream(&game, &s)?,
                    resource: r,
                },
                _ => group,
            };
            let model = match (model, clone_model) {
                (Some(id), _) => ModelChoice::Existing(
                    u32::from_str_radix(id.trim_start_matches("0x"), 16)
                        .with_context(|| format!("`{id}` is not a hexadecimal id"))?,
                ),
                (None, Some(at)) => {
                    let (s, r) = at
                        .rsplit_once(':')
                        .with_context(|| format!("`{at}`: STREAM:INDEX expected"))?;
                    let at = Location {
                        stream: find_stream(&game, s)?,
                        resource: r
                            .parse()
                            .with_context(|| format!("`{r}` is not an index"))?,
                    };
                    match collision {
                        Some(kind) => {
                            let mesh = match &collision_from {
                                Some(path) => {
                                    let model = doctor_toolkit::scene::read_file(path)
                                        .with_context(|| {
                                            format!("cannot read {}", path.display())
                                        })?;
                                    Some(std::sync::Arc::new(collision::mesh_from_gltf(&model)))
                                }
                                None => None,
                            };
                            ModelChoice::CloneWithCollision(at, kind, mesh)
                        }
                        None => ModelChoice::Clone(at),
                    }
                }
                (None, None) => ModelChoice::Template,
            };
            let position = position.as_deref().map(parse_floats).transpose()?;
            let mut ws = workspace_cmd::open_for_edit(&game, &mode)?;
            let taken = all_guids(&game, &index);
            let added = edit::add(
                &game,
                &index,
                &mut ws,
                group,
                (template_group, object.object),
                model,
                position,
                &|g: &Guid| taken.contains(g),
                !force,
            )?;
            for key in &added.cloned {
                out!("cloned {key}");
            }
            out!(
                "added object {} ({}){}",
                added.object,
                added.guid,
                added
                    .model
                    .map_or_else(String::new, |m| format!(" showing metamodel {m:08x}"))
            );
            if collision.is_none() {
                out!("note: the new object has the collision of its model (see docs/levels.md)");
            }
            workspace_cmd::finish_edit(&game, &mut ws, &mode, vec![object.stream.clone()])
        }
    }
}

pub(crate) fn find_stream(game: &GameInstance, name: &str) -> Result<usize> {
    game.find_stream(name)
        .with_context(|| format!("stream `{name}` not found"))
}

pub(crate) fn parse_floats(text: &str) -> Result<[f32; 3]> {
    let parts: Vec<&str> = text.split(',').map(str::trim).collect();
    if parts.len() != 3 {
        bail!("`{text}`: X,Y,Z expected");
    }
    let mut out = [0.0; 3];
    for (o, p) in out.iter_mut().zip(parts) {
        *o = p
            .parse()
            .with_context(|| format!("`{p}` is not a number"))?;
    }
    Ok(out)
}

pub(crate) fn open_index(game_dir: &std::path::Path) -> Result<(GameInstance, ResourceIndex)> {
    open_index_with(game_dir, None)
}

/// The game with the new streams of the workspace in `workspace_dir` (the
/// default one for `None`) staged, and its index.
pub(crate) fn open_index_with(
    game_dir: &std::path::Path,
    workspace_dir: Option<&std::path::Path>,
) -> Result<(GameInstance, ResourceIndex)> {
    let game = workspace_cmd::staged(GameInstance::open(game_dir)?, workspace_dir);
    let (index, errors) = game.build_index(|_| {});
    if let Some((stream, error)) = errors.first() {
        eprintln!(
            "warning: {} unreadable stream(s), first {}: {error}",
            errors.len(),
            game.streams()[*stream].rel_path
        );
    }
    Ok((game, index))
}

fn open_group(
    args: &ObjectArgs,
    mode: &EditMode,
) -> Result<(GameInstance, ResourceIndex, Location)> {
    let (game, index) = open_index_with(&args.game_dir, mode.workspace_dir.as_deref())?;
    let group = Location {
        stream: find_stream(&game, &args.stream)?,
        resource: args.resource,
    };
    Ok((game, index, group))
}

/// GUIDs of every SimGroup object of the game, so that new GUIDs are unique.
pub(crate) fn all_guids(
    game: &GameInstance,
    index: &ResourceIndex,
) -> std::collections::HashSet<Guid> {
    edit::game_guids(game, index)
}

fn list(game_dir: &std::path::Path, prefix: Option<&str>) -> Result<()> {
    let (game, index) = open_index(game_dir)?;
    let catalog = Catalog::new(&game, &index);
    let zones: Vec<_> = match prefix {
        Some(p) => catalog.under(p.trim_end_matches('/')).collect(),
        None => catalog.zones.iter().collect(),
    };
    out!("{:>9} {:>6} {:>6}  zone", "size", "meshes", "models");
    for z in &zones {
        out!(
            "{:>9} {:>6} {:>6}  {}",
            format!("{:.1}M", z.bytes as f64 / 1048576.0),
            z.meshes,
            z.metamodels,
            z.name
        );
    }
    out!("{} zone(s)", zones.len());
    Ok(())
}

fn presets(
    game_dir: &std::path::Path,
    level: Option<&str>,
    streams: bool,
    json: bool,
) -> Result<()> {
    let (game, index) = open_index(game_dir)?;
    let catalog = Catalog::new(&game, &index);
    let all = Presets::of_game(&game, &catalog);
    let levels: Vec<_> = match level {
        Some(name) => vec![
            all.level(name.trim_end_matches('/'))
                .with_context(|| format!("no level `{name}` (see `level presets`)"))?,
        ],
        None => all.levels.iter().collect(),
    };
    if json {
        out!("{}", serde_json::to_string_pretty(&levels)?);
        return Ok(());
    }
    out!("{:>6} {:>10}  preset", "zones", "size");
    for level in levels {
        for preset in level.iter() {
            out!(
                "{:>6} {:>10}  {:<40}  {}",
                preset.zones(),
                format!("{:.1} MB", preset.megabytes()),
                preset.id,
                preset.title
            );
            if streams {
                for stream in &preset.streams {
                    out!("{:>18} {stream}", "");
                }
            }
        }
        if !level.from_grid {
            out!(
                "{:>18} ({} has no world grid: by the names of the folders)",
                "",
                level.level
            );
        }
    }
    Ok(())
}

/// The zones a word names: a zone, a directory of zones or `preset:<id>`.
fn zones_of<'a>(game: &GameInstance, catalog: &'a Catalog, word: &'a str) -> Result<Vec<&'a Zone>> {
    let word = word.trim_end_matches('/');
    let found: Vec<&Zone> = match word.strip_prefix("preset:") {
        Some(id) => {
            let presets = Presets::of_game(game, catalog);
            let streams: Vec<String> = presets
                .resolve(id)
                .with_context(|| format!("no preset `{id}` (see `level presets`)"))?
                .into_iter()
                .map(str::to_owned)
                .collect();
            catalog
                .zones
                .iter()
                .filter(|z| streams.binary_search(&z.name).is_ok())
                .collect()
        }
        None => catalog.under(word).collect(),
    };
    if found.is_empty() {
        bail!("no zone at `{word}` (see `level list`)");
    }
    Ok(found)
}

fn info(
    game_dir: &std::path::Path,
    zones: &[String],
    each: bool,
    levels: bool,
    json: bool,
    read: &ReadMode,
) -> Result<()> {
    let started = Instant::now();
    let (game, index, ws) = read.open_index(game_dir)?;
    let game = Arc::new(game);
    let catalog = Catalog::new(&game, &index);
    let lookup = Arc::new(Lookup::new(&index));
    let parents = game.stream_parents()?;
    let indexed = started.elapsed();
    let mut sets: Vec<(String, Vec<usize>)> = Vec::new();
    if levels {
        for level in catalog.levels() {
            sets.push((
                level.to_owned(),
                catalog.under(level).map(|z| z.stream).collect(),
            ));
        }
    } else {
        if zones.is_empty() {
            bail!("name a zone or a directory of zones, or pass --levels");
        }
        let mut all = Vec::new();
        for z in zones {
            let found = zones_of(&game, &catalog, z)?;
            if each {
                for zone in found {
                    sets.push((zone.name.clone(), vec![zone.stream]));
                }
            } else {
                all.extend(found.iter().map(|z| z.stream));
            }
        }
        if !each {
            sets.push((zones.join(" + "), all));
        }
    }
    let mut total = Coverage::default();
    let mut rows = Vec::new();
    for (name, streams) in sets {
        let t = Instant::now();
        let scope = Scope::new(&game, &parents, &streams);
        let source = Arc::new(LevelSource::new(
            game.clone(),
            lookup.clone(),
            Overrides::of_level(&game, ws.as_ref(), &lookup, &streams),
            scope,
        ));
        let level = Level::load(source, &streams)?;
        let c = level.coverage();
        let elapsed = t.elapsed();
        add(&mut total, &c);
        if json {
            rows.push(
                serde_json::json!({ "level": name, "coverage": c, "load_ms": elapsed.as_millis() }),
            );
        } else {
            print_coverage(&name, &c, elapsed);
        }
    }
    if json {
        out!("{}", serde_json::to_string_pretty(&rows)?);
    } else if levels || each {
        print_coverage("total", &total, started.elapsed());
    }
    eprintln!(
        "index {:.1} s, total {:.1} s",
        indexed.as_secs_f64(),
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

fn add(total: &mut Coverage, c: &Coverage) {
    total.streams += c.streams;
    total.simgroups += c.simgroups;
    total.objects += c.objects;
    total.placed += c.placed;
    total.with_model += c.with_model;
    total.rendered += c.rendered;
    total.rendered_placed += c.rendered_placed;
    total.model_missing += c.model_missing;
    total.model_out_of_scope += c.model_out_of_scope;
    total.model_without_mesh += c.model_without_mesh;
    total.models += c.models;
    total.meshes += c.meshes;
    total.meshes_missing += c.meshes_missing;
    total.meshes_out_of_scope += c.meshes_out_of_scope;
    total.instances += c.instances;
    total.trees += c.trees;
    total.points += c.points;
}

fn print_coverage(name: &str, c: &Coverage, elapsed: std::time::Duration) {
    let pct = |a: usize, b: usize| {
        if b == 0 {
            0.0
        } else {
            100.0 * a as f64 / b as f64
        }
    };
    out!("{name}");
    out!(
        "  {} zone(s), {} in scope, {} SimGroup(s), loaded in {} ms",
        c.streams,
        c.scope_streams,
        c.simgroups,
        elapsed.as_millis()
    );
    out!(
        "  objects {}: placed {}, with a model {}, drawn {} ({:.1} % of models)",
        c.objects,
        c.placed,
        c.with_model,
        c.rendered,
        pct(c.rendered, c.with_model)
    );
    out!(
        "  models {}: missing {}, out of scope {}, without a mesh {}",
        c.models,
        c.model_missing,
        c.model_out_of_scope,
        c.model_without_mesh
    );
    out!(
        "  meshes {}: missing {}, out of scope {}; instances {}, trees {}, points {}",
        c.meshes,
        c.meshes_missing,
        c.meshes_out_of_scope,
        c.instances,
        c.trees,
        c.points
    );
}

fn objects(
    game_dir: &std::path::Path,
    zones: &[String],
    filter: Option<&str>,
    near: Option<([f32; 3], f32)>,
    read: &ReadMode,
) -> Result<()> {
    let (game, index, ws) = read.open_index(game_dir)?;
    let game = Arc::new(game);
    let catalog = Catalog::new(&game, &index);
    let mut streams = Vec::new();
    for z in zones {
        streams.extend(zones_of(&game, &catalog, z)?.iter().map(|z| z.stream));
    }
    let parents = game.stream_parents()?;
    let scope = Scope::new(&game, &parents, &streams);
    let lookup = Arc::new(Lookup::new(&index));
    let shown = Overrides::of_level(&game, ws.as_ref(), &lookup, &streams);
    let source = Arc::new(LevelSource::new(game.clone(), lookup, shown, scope));
    let level = Level::load(source.clone(), &streams)?;
    let filter = filter.map(str::to_lowercase);
    let mut names: std::collections::HashMap<u32, String> = Default::default();
    let mut listed: Vec<(usize, &doctor_toolkit::level::LevelObject, f32)> = Vec::new();
    for (g, group) in level.groups.iter().enumerate() {
        for o in &group.objects {
            let distance = match (near, o.transform) {
                (Some((p, _)), Some(m)) if o.has_matrix => {
                    let d: f32 = (0..3).map(|i| (m[3][i] - p[i]).powi(2)).sum();
                    d.sqrt()
                }
                (Some(_), _) => continue,
                (None, _) => 0.0,
            };
            if near.is_some_and(|(_, r)| distance > r) {
                continue;
            }
            listed.push((g, o, distance));
        }
    }
    if near.is_some() {
        listed.sort_by(|a, b| a.2.total_cmp(&b.2));
    }
    for (g, o, distance) in listed {
        let group = &level.groups[g];
        let stream = game.streams()[group.location.stream].stream_name();
        {
            let class = o.class_name.unwrap_or("?");
            if let Some(f) = &filter
                && !class.to_lowercase().contains(f)
                && !o.name.to_lowercase().contains(f)
            {
                continue;
            }
            let at = match o.transform {
                Some(m) if o.has_matrix => format!("{:.1} {:.1} {:.1}", m[3][0], m[3][1], m[3][2]),
                Some(_) => "origin".to_owned(),
                None => "-".to_owned(),
            };
            // One the workspace adds has no number in the stream file.
            let place = match group.location.is_added() {
                true => "new".to_owned(),
                false => group.location.resource.to_string(),
            };
            let mut line = format!(
                "{g}:{} {stream} #{place} {class} {:?} at {at}",
                o.index, o.name
            );
            if near.is_some() {
                line += &format!(" ({distance:.1} m)");
            }
            if let Some(id) = o.model {
                let m = &level.models[&id];
                let meshes: Vec<String> = m
                    .desc
                    .pieces
                    .iter()
                    .map(|p| {
                        let name = names
                            .entry(p.mesh)
                            .or_insert_with(|| {
                                source
                                    .mesh(p.mesh)
                                    .map(|m| m.name)
                                    .unwrap_or_else(|_| format!("{:08x} (not found)", p.mesh))
                            })
                            .clone();
                        match p.lod {
                            Some([a, b]) => format!("{name} [{a}..{b})"),
                            None => name,
                        }
                    })
                    .collect();
                line += &format!(" model {id:08x}: {}", meshes.join(", "));
                if !m.desc.trees.is_empty() {
                    line += &format!(", {} tree(s)", m.desc.trees.len());
                }
            }
            out!("{line}");
        }
    }
    Ok(())
}
