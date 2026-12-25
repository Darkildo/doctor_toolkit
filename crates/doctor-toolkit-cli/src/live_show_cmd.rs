//! `live show`: the changes of the workspace put into the running game
//! (protocol 10, [`doctor_toolkit::live::show`]).

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Args;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::live::show::{self, Options};
use doctor_toolkit::workspace::Workspace;

use crate::live_cmd::{LinkArgs, confirm};

#[derive(Args)]
pub struct ShowArgs {
    /// Only changes whose key (stream:type:ids) contains this text; without
    /// it all changes, and those undone in the workspace are taken back
    only: Option<String>,
    /// Workspace directory [default: that of --game]
    #[arg(long, value_name = "DIR")]
    workspace_dir: Option<PathBuf>,
    #[arg(long)]
    yes: bool,
    #[command(flatten)]
    link: LinkArgs,
}

pub fn run(args: ShowArgs) -> Result<()> {
    let ShowArgs {
        only,
        workspace_dir,
        yes,
        link,
    } = args;
    let dir = link
        .game_dir()
        .context("the changes come from the workspace of a game folder: add --game DIR")?;
    let game = GameInstance::open(dir)?;
    let ws_dir = workspace_dir.unwrap_or_else(|| Workspace::default_dir(game.root()));
    if !Workspace::exists(&ws_dir) {
        bail!("no workspace in {}", ws_dir.display());
    }
    let ws = Workspace::open_read_only(&ws_dir)?;
    confirm(yes, "show")?;
    let mut client = link.connect()?;
    let report = show::show(&mut client, &game, &ws, &Options { only })?;
    if link.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        for line in report.lines() {
            out!("{line}");
        }
    }
    Ok(())
}
