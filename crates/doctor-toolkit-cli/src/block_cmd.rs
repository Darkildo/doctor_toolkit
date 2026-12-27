//! Generate and verify a city block without access to the game. Creation
//! uses the same validated plan and an undoable workspace operation.
use std::path::PathBuf;

use anyhow::Result;
use clap::Subcommand;
use doctor_toolkit::{
    game::GameInstance,
    level::{
        block::{self, BlockSpec},
        block_apply,
    },
    workspace::Workspace,
};

#[derive(Subcommand)]
pub enum BlockCommand {
    /// Print a starter JSON recipe, ready to edit and pass to generate
    Template,
    /// Print the deterministic preview as JSON without editing a workspace
    Generate {
        /// Recipe JSON. Uses the starter recipe if omitted
        #[arg(long, value_name = "FILE")]
        spec: Option<PathBuf>,
    },
    /// Check a recipe or preview JSON, including pins, clearance and roads
    Check { file: PathBuf },
    /// Add new land with a road and buildings as one workspace operation
    Create {
        game_dir: PathBuf,
        /// Recipe or unchanged JSON preview from block generate
        file: PathBuf,
        /// Place only buildings in this existing game stream on a flat, empty plot
        #[arg(long)]
        stream: Option<String>,
        /// Workspace directory [default: <GAME_DIR>/_doctor_toolkit/workspace]
        #[arg(long, value_name = "DIR")]
        workspace_dir: Option<PathBuf>,
    },
}

pub fn run(command: BlockCommand) -> Result<()> {
    match command {
        BlockCommand::Template => out!("{}", serde_json::to_string_pretty(&BlockSpec::default())?),
        BlockCommand::Generate { spec } => {
            let plan = match spec {
                Some(path) => block::load(&path)?,
                None => block::generate(&BlockSpec::default())?,
            };
            out!("{}", serde_json::to_string_pretty(&plan)?);
        }
        BlockCommand::Check { file } => {
            let plan = block::load(&file)?;
            let land = plan.district()?.build_land()?;
            out!(
                "{}: {} buildings, {} business reservations, {} land triangles",
                plan.spec.id,
                plan.lots.len(),
                plan.lots.iter().filter(|l| l.business).count(),
                land.triangles()
            );
            for warning in plan.warnings {
                out!("warning: {warning}");
            }
        }
        BlockCommand::Create {
            game_dir,
            file,
            stream,
            workspace_dir,
        } => {
            let plan = block::load(&file)?;
            let game = GameInstance::open(game_dir)?;
            let dir = workspace_dir.unwrap_or_else(|| Workspace::default_dir(game.root()));
            crate::workspace_cmd::lock(&dir)?;
            let mut ws = Workspace::for_game(&game, Some(&dir))?;
            let (index, _) = game.build_index(|_| {});
            let destination = if let Some(stream) = stream {
                out!(
                    "warning: only object origins and bounds of newly added models in the selected stream are checked. Inspect terrain, other geometry and neighbouring zones manually."
                );
                block_apply::apply(&game, &index, &mut ws, &plan, &stream)?;
                stream
            } else {
                let made = block_apply::create(&game, &index, &mut ws, &plan)?;
                for note in made.notes {
                    out!("note: {note}");
                }
                made.stream
            };
            for warning in plan.warnings {
                out!("warning: {warning}");
            }
            out!(
                "recorded {} buildings in {destination}, workspace {}",
                plan.lots.len(),
                dir.display()
            );
        }
    }
    Ok(())
}
