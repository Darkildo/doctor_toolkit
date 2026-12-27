//! Same model import, axis convention and transaction as the editor.
use super::{
    EditMode, Level, LevelSource, Lookup, Overrides, Scope, all_guids, find_stream,
    open_index_with, parse_floats, workspace_cmd,
};
use anyhow::{Context, Result, bail};
use doctor_toolkit::level::{
    IDENTITY,
    building::Building,
    building_access::{self, Leaf},
    building_library::{self, Layout},
    edit,
    place::{self, SampleKind},
};
use doctor_toolkit::resource::hkx::collision::CollisionKind;
use doctor_toolkit::{game::GameAssets, workspace::Workspace};
use std::{path::PathBuf, sync::Arc};

#[derive(clap::Args)]
pub struct Args {
    game_dir: PathBuf,
    /// Destination zone with a nearby static collision model.
    stream: String,
    /// Ground position of the centre, X,Y,Z (no automatic terrain snap).
    #[arg(long, allow_hyphen_values = true)]
    at: String,
    /// Saved JSON recipe from the editor, including furniture and access.
    #[arg(long, conflicts_with = "shell")]
    template: Option<PathBuf>,
    /// Built-in building, default guard.
    #[arg(long,value_parser=["guard","warehouse","tower"])]
    shell: Option<String>,
    /// Replace the interior on every storey.
    #[arg(long,value_parser=["empty","guard","office","storage"])]
    layout: Option<String>,
    #[arg(long,value_parser=["none","open","closed","locked"])]
    entrance: Option<String>,
    /// Trigger that unlocks and opens the door on approach.
    #[arg(long)]
    unlock: bool,
    /// Install a navigation graph.
    #[arg(long)]
    navigation: bool,
    /// Only preview the recipe and selected model template.
    #[arg(long, conflicts_with = "direct")]
    dry_run: bool,
    #[command(flatten)]
    mode: EditMode,
}

impl Args {
    fn recipe(&self) -> Result<Building> {
        let mut b = if let Some(path) = &self.template {
            let file = std::fs::File::open(path)?;
            if file.metadata()?.len() > 16384 {
                bail!("building template exceeds 16 KiB");
            }
            serde_json::from_reader(std::io::BufReader::new(file))?
        } else {
            match self.shell.as_deref() {
                Some("warehouse") => Building::warehouse(),
                Some("tower") => Building::lookout(),
                _ => Building::default(),
            }
        };
        b.furnishing = match self.layout.as_deref() {
            Some("empty") => Default::default(),
            Some("guard") => Layout::Guard.fit(&b),
            Some("office") => Layout::Office.fit(&b),
            Some("storage") => Layout::Storage.fit(&b),
            _ => b.furnishing,
        };
        if let Some(mode) = &self.entrance {
            b.access.leaf = match mode.as_str() {
                "locked" => Leaf::Locked,
                "closed" => Leaf::Closed,
                "open" => Leaf::Open,
                _ => Leaf::None,
            };
            b.access.trigger = false;
        }
        if self.unlock && b.access.leaf == Leaf::None {
            bail!("--unlock requires an entrance door");
        }
        b.access.trigger |= self.unlock;
        b.access.navigation |= self.navigation;
        if !b.valid() {
            bail!("invalid building dimensions or blocked passage in the template");
        }
        Ok(b)
    }
}

pub fn place(args: Args) -> Result<()> {
    let b = args.recipe()?;
    let at = parse_floats(&args.at)?;
    if !at.iter().all(|n| n.is_finite() && n.abs() <= 100000.) {
        bail!("invalid position");
    }
    let scene = b.scene()?;
    let (game, index) = open_index_with(&args.game_dir, args.mode.workspace_dir.as_deref())?;
    let game = Arc::new(game);
    let stream = find_stream(&game, &args.stream)?;
    let mut ws = if args.dry_run {
        Workspace::for_game(&game, args.mode.workspace_dir.as_deref())?
    } else {
        workspace_cmd::open_for_edit(&game, &args.mode)?
    };
    let scope = Scope::new(&game, &game.stream_parents()?, &[stream]);
    let lookup = Arc::new(Lookup::new(&index));
    let shown = Overrides::of_level(&game, Some(&ws), &lookup, &[stream]);
    let source = Arc::new(LevelSource::new(game.clone(), lookup, shown, scope));
    let level = Level::load(source, &[stream])?;
    let mut assets = GameAssets::new(game.clone(), &index);
    let name = format!("house_{}", ws.head() + 1);
    let mut why = None;
    let (sample, plan) = place::samples(&level, at, None)
        .into_iter()
        .filter(|s| {
            s.collision
                && !s.group.is_added()
                && matches!(s.kind, SampleKind::Static | SampleKind::Prop)
                && level.models.get(&s.model).is_some_and(|model| {
                    !model.desc.collisions.is_empty()
                        && model.desc.collisions.iter().all(|c| c.matrix == IDENTITY)
                })
        })
        .find_map(|s| {
            match place::plan(
                &game,
                &index,
                &ws,
                &mut assets,
                &scene,
                &name,
                &s,
                Some(CollisionKind::Mesh),
            ) {
                Ok(plan) => Some((s, plan)),
                Err(error) => {
                    why.get_or_insert(error);
                    None
                }
            }
        })
        .with_context(|| {
            why.map_or_else(
                || "zone has no suitable static collision model".into(),
                |e| e.to_string(),
            )
        })?;
    if args.dry_run {
        out!(
            "{}",
            serde_json::json!({"recipe":b,"at":at,"model":name,"sample_object":sample.object,"sample_resource":sample.group.resource})
        );
        return Ok(());
    }
    let guids = all_guids(&game, &index);
    let taken = |guid: &doctor_toolkit::resource::simgroup::Guid| guids.contains(guid);
    let placed = edit::as_one(
        &mut ws,
        |ws| {
            let placed = place::record(&game, &index, ws, &plan, &sample, at, &taken)?;
            let mut matrix = IDENTITY;
            matrix[3][..3].copy_from_slice(&at);
            edit::set_transform(&game, ws, placed.group, placed.object, matrix)?;
            building_access::install(&game, &index, ws, &b, at, &placed, &sample, &taken)?;
            building_library::install(&game, &index, ws, &b, at, &placed)?;
            Ok(placed)
        },
        |p| p.label.clone(),
    )?;
    out!(
        "{}",
        serde_json::json!({"guid":placed.guid,"model":format!("{:08x}",placed.model),"object":placed.object,"resource":placed.group.resource,"items":b.furnishing.items.len()})
    );
    workspace_cmd::finish_edit(
        &game,
        &mut ws,
        &args.mode,
        vec![game.streams()[stream].stream_name()],
    )?;
    Ok(())
}
