//! Portable city expansion recipes. Never deploy into a game directory.
use anyhow::{Result, bail};
use clap::Subcommand;
use doctor_toolkit::{
    game::GameInstance,
    level::city::{Project, campaign::Campaign},
    workspace::Workspace,
};
use std::path::PathBuf;

#[derive(Subcommand)]
pub enum CityCommand {
    /// Print an editable Queens project (300 m island by default)
    Template {
        /// Include the causeway, ring and access road from the Genna docks
        #[arg(long)]
        connected: bool,
        /// Brooklyn waterfront with its own approach to Queens
        #[arg(long, conflicts_with = "connected")]
        brooklyn: bool,
        /// Print the companion Brooklyn campaign instead of a city
        #[arg(long, conflicts_with_all = ["connected", "brooklyn"])]
        campaign: bool,
    },
    /// Inspect plots, shared edges, reservations and geometry cost, optionally against a workspace
    Check {
        file: PathBuf,
        /// Resolve and preview businesses, shelters and missions
        #[arg(long, value_name = "RECIPE")]
        campaign: Option<PathBuf>,
        #[arg(long, value_name = "GAME")]
        game: Option<PathBuf>,
        #[arg(long, requires = "game", value_name = "DIR")]
        workspace_dir: Option<PathBuf>,
    },
    /// Read Brooklyn job flags and current owners from a PC save, using the installed campaign in this workspace
    Progress {
        game_dir: PathBuf,
        save: PathBuf,
        #[arg(long, value_name = "DIR")]
        workspace_dir: Option<PathBuf>,
    },
    /// Install a strategy campaign bound to the named pins of a city project
    Campaign {
        game_dir: PathBuf,
        file: PathBuf,
        recipe: PathBuf,
        /// Attach to the installed shells in this workspace, without rebuilding the city
        #[arg(long)]
        existing: bool,
        #[arg(long, value_name = "DIR")]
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
        CityCommand::Template {
            connected,
            brooklyn,
            campaign,
        } => {
            if campaign {
                out!("{}", serde_json::to_string_pretty(&Campaign::brooklyn()?)?);
                return Ok(());
            }
            let project = if brooklyn {
                Project::brooklyn()?
            } else {
                Project::template(connected)?
            };
            out!("{}", serde_json::to_string_pretty(&project)?);
        }
        CityCommand::Check {
            file,
            campaign,
            game,
            workspace_dir,
        } => {
            let project = Project::load(&file)?;
            let recipe = campaign.as_deref().map(Campaign::load).transpose()?;
            let (report, story) = if let Some(path) = game {
                let game = GameInstance::open(path)?;
                let ws = Workspace::for_game(&game, workspace_dir.as_deref())?;
                (
                    project.check(&game, &ws)?,
                    recipe.map(|r| r.check(&project, &game, &ws)).transpose()?,
                )
            } else {
                (
                    project.preview()?,
                    recipe.map(|r| r.preview(&project)).transpose()?,
                )
            };
            if let Some(story) = story {
                let mut value = serde_json::to_value(&report)?;
                value["campaign"] = serde_json::to_value(story)?;
                out!("{}", serde_json::to_string_pretty(&value)?);
            } else {
                out!("{}", serde_json::to_string_pretty(&report)?);
            }
            if !report.conflicts.is_empty() {
                bail!("city has {} conflict(s)", report.conflicts.len());
            }
        }
        CityCommand::Progress {
            game_dir,
            save,
            workspace_dir,
        } => {
            let game = GameInstance::open(game_dir)?;
            let dir = workspace_dir.unwrap_or_else(|| Workspace::default_dir(game.root()));
            let ws = Workspace::open_read_only(&dir)?;
            let (index, _) = game.build_index(|_| {});
            let Some(journal) =
                doctor_toolkit::level::city::campaign::Journal::read(&game, &index, &ws)?
            else {
                bail!(
                    "no Brooklyn missions in the Queens dictionary. Open the installed campaign workspace"
                )
            };
            let snapshot = doctor_toolkit::npc::families::read_snapshot(&save)?;
            out!(
                "{}",
                serde_json::to_string_pretty(&journal.progress(&snapshot)?)?
            );
        }
        CityCommand::Campaign {
            game_dir,
            file,
            recipe,
            existing,
            workspace_dir,
        } => {
            let project = Project::load(&file)?;
            let campaign = Campaign::load(&recipe)?;
            let game = GameInstance::open(game_dir)?;
            let dir = workspace_dir.unwrap_or_else(|| Workspace::default_dir(game.root()));
            crate::workspace_cmd::lock(&dir)?;
            let mut ws = Workspace::for_game(&game, Some(&dir))?;
            let (index, _) = game.build_index(|_| {});
            let installed = campaign.install(&project, &game, &index, &mut ws, existing)?;
            out!("{}", serde_json::to_string_pretty(&installed)?);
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
