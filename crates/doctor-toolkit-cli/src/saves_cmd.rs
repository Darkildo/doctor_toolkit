//! `saves`: copies of the player's saves (`doctor_toolkit::save::snapshot`).

use std::path::PathBuf;

use anyhow::Result;
use clap::{Args, Subcommand};

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::install::{self, SearchRoots};
use doctor_toolkit::play::{self, LaunchMethod};
use doctor_toolkit::save::snapshot::{self, Reason, Snapshot, SnapshotOptions};

#[derive(Subcommand)]
pub enum SavesCommand {
    /// The copies made, the newest first, and where the saves are
    List(SavesArgs),
    /// Copy the saves now
    Make {
        #[command(flatten)]
        args: SavesArgs,
        /// A few words to know the copy by
        #[arg(long, default_value = "")]
        note: String,
    },
    /// Put the saves of a copy back; what is there now is copied first
    Restore {
        #[command(flatten)]
        args: SavesArgs,
        /// The copy, as `saves list` names it
        id: String,
    },
    /// Delete a copy
    Delete {
        #[command(flatten)]
        args: SavesArgs,
        id: String,
    },
}

#[derive(Args)]
pub struct SavesArgs {
    game_dir: PathBuf,
    /// The folder with the saves, or the `Documents` folder they are under
    /// [default: DOCTOR_TOOLKIT_SAVES_DIR, else found from how the game is started]
    #[arg(long, value_name = "DIR")]
    saves_dir: Option<PathBuf>,
    /// `WINEPREFIX` the game runs in
    #[arg(long, value_name = "DIR")]
    prefix: Option<PathBuf>,
    /// How many copies are kept
    #[arg(long, value_name = "N", default_value_t = snapshot::DEFAULT_KEEP)]
    keep: usize,
    /// Print JSON
    #[arg(long)]
    json: bool,
}

impl SavesArgs {
    fn options(&self) -> SnapshotOptions {
        SnapshotOptions {
            enabled: true,
            keep: self.keep,
            folder: self.saves_dir.clone(),
        }
    }

    fn method(&self, game: &GameInstance) -> LaunchMethod {
        match &self.prefix {
            Some(prefix) => LaunchMethod::Wine {
                prefix: Some(prefix.clone()),
                wine: None,
                dll_overrides: None,
            },
            None => play::auto_method(game.root(), &install::detect(&SearchRoots::from_env())),
        }
    }
}

fn line(s: &Snapshot) -> String {
    let why = match s.reason {
        Reason::Launch => "before a launch with mods",
        Reason::Manual => "made by hand",
        Reason::Restore => "before another copy was put back",
    };
    let note = match s.note.as_str() {
        "" => String::new(),
        note => format!(": {note}"),
    };
    format!("{}  {} file(s), {why}{note}", s.id, s.file_count())
}

pub fn run(command: SavesCommand) -> Result<()> {
    match command {
        SavesCommand::List(args) => {
            let game = GameInstance::open(&args.game_dir)?;
            let folders = snapshot::save_folders(game.root(), &args.method(&game), &args.options());
            let list = snapshot::list(game.root());
            if args.json {
                let value = serde_json::json!({ "folders": folders, "snapshots": list });
                out!("{}", serde_json::to_string_pretty(&value)?);
                return Ok(());
            }
            if folders.is_empty() {
                out!("no saves found (--saves-dir names their folder)");
            }
            for folder in &folders {
                out!("saves in {}", folder.display());
            }
            for s in &list {
                out!("{}", line(s));
            }
            if list.is_empty() {
                out!("no copies yet");
            }
        }
        SavesCommand::Make { args, note } => {
            let game = GameInstance::open(&args.game_dir)?;
            let method = args.method(&game);
            let made =
                snapshot::snapshot(game.root(), &method, &args.options(), Reason::Manual, &note)?;
            if args.json {
                out!("{}", serde_json::to_string_pretty(&made)?);
                return Ok(());
            }
            match made {
                Some(s) => out!("{}", line(&s)),
                None => out!("nothing to copy: no saves found, or the newest copy has the same"),
            }
        }
        SavesCommand::Restore { args, id } => {
            let game = GameInstance::open(&args.game_dir)?;
            let done = snapshot::restore(game.root(), &id, &args.options())?;
            if args.json {
                out!("{}", serde_json::to_string_pretty(&done)?);
                return Ok(());
            }
            out!("{} save(s) are as in {id}", done.files.len());
            for path in &done.removed {
                out!("not in that copy, taken away: {}", path.display());
            }
            if let Some(before) = &done.before {
                out!("what was there before is the copy {before}");
            }
        }
        SavesCommand::Delete { args, id } => {
            let game = GameInstance::open(&args.game_dir)?;
            snapshot::delete(game.root(), &id)?;
            out!("deleted {id}");
        }
    }
    Ok(())
}
