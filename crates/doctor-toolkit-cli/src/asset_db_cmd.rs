//! Access a packed snapshot without installing anything into the game.
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use doctor_toolkit::asset_db::Database;
use doctor_toolkit::game::{GameInstance, ResourceIndex};

#[derive(Subcommand)]
pub enum AssetDbCommand {
    /// Import streams and tables from a game into a new database directory
    Build {
        game_dir: PathBuf,
        database: PathBuf,
    },

    /// Show file counts and storage sizes from the database index
    Info {
        database: PathBuf,
        /// List all original paths and their sizes in bytes
        #[arg(long)]
        files: bool,
    },

    /// Reconstruct and verify the original files in memory
    Verify { database: PathBuf },

    /// Check every byte, resource index entry and TOC dependency against a game
    Compare {
        database: PathBuf,
        game_dir: PathBuf,
    },

    /// Show resource counts and sizes by type without extracting any files
    Types {
        database: PathBuf,
        #[arg(long)]
        markdown: bool,
    },

    /// List resources in one stream by name, e.g. gf2/frontend
    List {
        database: PathBuf,
        stream: String,
        /// Only resources of this type, by tag or hexadecimal id
        #[arg(long = "type")]
        type_filter: Option<String>,
    },

    /// Restore the original .str and .toc files into a new directory
    Extract {
        database: PathBuf,
        destination: PathBuf,
    },
}

pub fn run(command: AssetDbCommand) -> Result<()> {
    match command {
        AssetDbCommand::Build { game_dir, database } => {
            let game = GameInstance::open(game_dir)?;
            let db = Database::build(&game, &database)?;
            summary(&database, &db);
        }
        AssetDbCommand::Info { database, files } => {
            let db = Database::open(&database)?;
            summary(&database, &db);
            if files {
                for file in db.files() {
                    out!("{:>12}  {}", file.len, file.rel_path);
                    if crate::output::closed() {
                        break;
                    }
                }
            }
        }
        AssetDbCommand::Verify { database } => {
            let db = Database::open(&database)?;
            db.verify()?;
            out!("verified {} file(s)", db.files().len());
        }
        AssetDbCommand::Compare { database, game_dir } => {
            compare(&database, &game_dir)?;
        }
        AssetDbCommand::Types { database, markdown } => {
            crate::game_types(&GameInstance::open_database(database)?, markdown)?;
        }
        AssetDbCommand::List {
            database,
            stream,
            type_filter,
        } => {
            let game = GameInstance::open_database(database)?;
            let index = game
                .find_stream(&stream)
                .with_context(|| format!("unknown stream {stream}"))?;
            let wanted = crate::parse_type(type_filter.as_deref())?;
            crate::list_stream(&game.open_stream(index)?, wanted);
        }
        AssetDbCommand::Extract {
            database,
            destination,
        } => {
            let db = Database::open(&database)?;
            db.extract(&destination)?;
            out!(
                "restored {} file(s) in {}",
                db.files().len(),
                destination.display()
            );
        }
    }
    Ok(())
}

fn summary(path: &Path, db: &Database) {
    let stats = db.stats();
    out!(
        "{}: {} stream(s), {} table(s) of contents",
        path.display(),
        stats.streams,
        stats.tocs
    );
    out!(
        "original: {} bytes, database: {} bytes",
        stats.original_bytes,
        stats.packed_bytes
    );
}

fn checked_index(game: &GameInstance) -> Result<ResourceIndex> {
    let (index, errors) = game.build_index(|_| {});
    if let Some((stream, error)) = errors.into_iter().next() {
        return Err(error)
            .with_context(|| format!("cannot index {}", game.streams()[stream].rel_path));
    }
    Ok(index)
}

fn compare(database: &Path, game_dir: &Path) -> Result<()> {
    let source = GameInstance::open(game_dir)?;
    let db = Database::open(database)?;
    let count = source.streams().len() + source.tocs().len();
    ensure!(
        db.files().len() == count,
        "game has {count} files, database has {}",
        db.files().len()
    );
    for file in source.streams().iter().chain(source.tocs()) {
        let data = db.read(&file.rel_path)?;
        let original = std::fs::read(&file.path)
            .with_context(|| format!("cannot read {}", file.path.display()))?;
        ensure!(data == original, "bytes differ for {}", file.rel_path);
    }
    let virtual_game = GameInstance::from_database(db);
    for (original, packed) in [
        (source.streams(), virtual_game.streams()),
        (source.tocs(), virtual_game.tocs()),
    ] {
        ensure!(
            original
                .iter()
                .map(|f| &f.rel_path)
                .eq(packed.iter().map(|f| &f.rel_path)),
            "file order differs"
        );
    }
    let index = checked_index(&virtual_game)?;
    ensure!(
        checked_index(&source)?.entries == index.entries,
        "resource indexes differ"
    );
    ensure!(
        source.stream_parents()? == virtual_game.stream_parents()?,
        "TOC dependencies differ"
    );
    out!(
        "matched {count} file(s) byte for byte, {} resource(s) and all TOC dependencies",
        index.entries.len()
    );
    Ok(())
}
