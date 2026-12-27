//! Portable city expansion recipes. Never deploy into a game directory.
use anyhow::{Result, bail};
use clap::Subcommand;
use doctor_toolkit::{game::GameInstance, level::city::Project, workspace::Workspace};
use std::path::PathBuf;

#[derive(Subcommand)]
pub enum CityCommand {
    /// Print the 300 m Queens example project as editable JSON
    Template {
        /// Include the causeway, ring and access road from the Genna docks
        #[arg(long)]
        connected: bool,
    },
    /// Inspect plots, shared edges, reservations and geometry cost, optionally against a workspace
    Check {
        file: PathBuf,
        #[arg(long, value_name = "GAME")]
        game: Option<PathBuf>,
        #[arg(long, requires = "game", value_name = "DIR")]
        workspace_dir: Option<PathBuf>,
    },
    /// Add all blocks to one workspace in a single undo step
    Create {
        game_dir: PathBuf,
        file: PathBuf,
        #[arg(long, value_name = "DIR")]
        workspace_dir: Option<PathBuf>,
    },
}

pub fn run(command: CityCommand) -> Result<()> {
    match command {
        CityCommand::Template { connected } => out!(
            "{}",
            serde_json::to_string_pretty(&Project::template(connected)?)?
        ),
        CityCommand::Check {
            file,
            game,
            workspace_dir,
        } => {
            let project = Project::load(&file)?;
            let report = if let Some(path) = game {
                let game = GameInstance::open(path)?;
                let ws = Workspace::for_game(&game, workspace_dir.as_deref())?;
                project.check(&game, &ws)?
            } else {
                project.preview()?
            };
            out!("{}", serde_json::to_string_pretty(&report)?);
            if !report.conflicts.is_empty() {
                bail!("city has {} conflict(s)", report.conflicts.len());
            }
        }
        CityCommand::Create {
            game_dir,
            file,
            workspace_dir,
        } => {
            let project = Project::load(&file)?;
            let game = GameInstance::open(game_dir)?;
            let dir = workspace_dir.unwrap_or_else(|| Workspace::default_dir(game.root()));
            crate::workspace_cmd::lock(&dir)?;
            let mut ws = Workspace::for_game(&game, Some(&dir))?;
            let (index, _) = game.build_index(|_| {});
            let created = project.create(&game, &index, &mut ws)?;
            out!("{}", serde_json::to_string_pretty(&created)?);
        }
    }
    Ok(())
}
