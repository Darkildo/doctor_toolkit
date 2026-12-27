//! Access a packed snapshot without installing anything into the game.
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use doctor_toolkit::asset_db::Database;
use doctor_toolkit::game::{GameInstance, ResourceIndex};

#[derive(Subcommand)]
pub enum AssetDbCommand {
    /// Maintain a library of snapshots backed by one shared set of four packs
    #[command(subcommand)]
    Library(LibraryCommand),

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
        AssetDbCommand::Library(action) => return library_action(action),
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

#[derive(Subcommand)]
pub enum LibraryCommand {
    /// Create a library with its initial snapshot
    Create(Import),
    /// Incrementally add a named snapshot without changing older snapshots
    Add(Import),
    /// List paths, fingerprints and sizes
    List { library: PathBuf },
    /// Read and verify every file of every snapshot
    Verify { library: PathBuf },
    /// Estimate unused pack ranges; rewrite and remove only with --apply
    Gc {
        library: PathBuf,
        /// Snapshot to remove (repeatable); projects referring to it will need their source
        #[arg(long = "drop")]
        remove: Vec<String>,
        /// Replace the library after verifying all retained snapshots. Close readers first.
        #[arg(long)]
        apply: bool,
    },
    /// Show what an interrupted cleanup or creation left beside a library, and finish it with --apply
    Recover {
        /// The library folder, also when it is missing
        library: PathBuf,
        /// Put back a library that was moved aside, then remove copies whose snapshots it all has
        #[arg(long)]
        apply: bool,
    },
}

#[derive(clap::Args)]
pub struct Import {
    library: PathBuf,
    /// Unique label such as unified_19
    name: String,
    /// Installed game directory, or snapshot directory with --database
    source: PathBuf,
    #[arg(long)]
    database: bool,
}

fn library_action(action: LibraryCommand) -> Result<()> {
    use doctor_toolkit::asset_db::library;
    let create = matches!(action, LibraryCommand::Create(_));
    let verify = matches!(action, LibraryCommand::Verify { .. });
    match action {
        LibraryCommand::Create(import) | LibraryCommand::Add(import) => {
            let game = if import.database {
                GameInstance::open_database(&import.source)?
            } else {
                GameInstance::open(&import.source)?
            };
            let run = if create {
                library::create
            } else {
                library::add
            };
            let report = run(&import.library, &import.name, &game)?;
            out!(
                "verified {}\n{} reused file recipe(s), {} new pack bytes",
                report.snapshot.display(),
                report.reused_files,
                report.added_pack_bytes
            );
        }
        LibraryCommand::List { library } | LibraryCommand::Verify { library } => {
            for (name, db) in library::open(&library)? {
                if verify {
                    db.verify()?;
                }
                out!(
                    "{}  {}  {} file(s), {} original bytes  {}{}",
                    name,
                    db.snapshot_sha256(),
                    db.files().len(),
                    db.stats().original_bytes,
                    db.root().display(),
                    if verify { "  verified" } else { "" }
                );
            }
            let stats = library::collect(&library, &[], false)?;
            out!(
                "{} shared pack bytes ({} unreachable)",
                stats.pack_bytes,
                stats.reclaimable_pack_bytes
            );
            unfinished_imports(&stats, false);
            let left = library::remnants(&library)?;
            print_remnants(&left, false);
            if !left.is_empty() {
                out!("see `asset-db library recover {}`", library.display());
            }
        }
        LibraryCommand::Recover { library, apply } => {
            let found = match apply {
                true => library::recover(&library)?,
                false => library::remnants(&library)?,
            };
            print_remnants(&found, apply);
            if found.is_empty() {
                out!("nothing is left beside {}", library.display());
            } else if !apply
                && found
                    .iter()
                    .any(|r| !matches!(r.state, library::State::Kept(_)))
            {
                out!("preview only; close programs that use the library and add --apply");
            }
        }
        LibraryCommand::Gc {
            library,
            remove,
            apply,
        } => {
            let report = library::collect(&library, &remove, apply)?;
            out!(
                "{}: keep [{}], drop [{}], {} of {} pack bytes reclaimable, {} index bytes removed",
                if report.applied {
                    "applied"
                } else if apply {
                    "unchanged"
                } else {
                    "preview only"
                },
                report.kept.join(", "),
                report.dropped.join(", "),
                report.reclaimable_pack_bytes,
                report.pack_bytes,
                report.removed_index_bytes
            );
            unfinished_imports(&report, apply);
        }
    }
    Ok(())
}

/// Names what an interrupted cleanup or creation left beside the library.
fn print_remnants(found: &[doctor_toolkit::asset_db::library::Remnant], done: bool) {
    use doctor_toolkit::asset_db::library::State;
    for remnant in found {
        let what = match (&remnant.state, done) {
            (State::Restorable, false) => "the library, moved aside: can be put back".to_owned(),
            (State::Restorable, true) => "put back".to_owned(),
            (State::Disposable, false) => "not needed any more: can be removed".to_owned(),
            (State::Disposable, true) => "removed".to_owned(),
            (State::Kept(why), _) => format!("kept: {why}"),
        };
        out!(
            "{}  {} bytes  {what}",
            remnant.path.display(),
            remnant.bytes
        );
    }
}

/// Names what an interrupted import left in the library.
fn unfinished_imports(report: &doctor_toolkit::asset_db::library::Collection, removed: bool) {
    for path in &report.unfinished {
        out!(
            "{} {}",
            if removed {
                "removed an unfinished import:"
            } else {
                "unfinished import, removed by the next `library add` or `library gc --apply`:"
            },
            path.display()
        );
    }
}
