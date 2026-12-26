//! `mods review`, `mods export-set` and `mods import-set`: what an update
//! changes, and a set of mods for another computer.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use clap::Args;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::mods::ModManager;
use doctor_toolkit::mods::collection::{CollectionFile, CollectionOptions, Origin};

/// `mods export-set`.
#[derive(Args)]
pub struct ExportSet {
    pub game_dir: PathBuf,
    /// The file to write, usually `.modset`
    #[arg(short, long)]
    output: PathBuf,
    /// Name of the set [default: the name of the file]
    #[arg(long)]
    name: Option<String>,
    #[arg(long, default_value = "")]
    description: String,
    /// Put the mods themselves into the file
    #[arg(long)]
    with_mods: bool,
    /// The disabled mods too
    #[arg(long)]
    all: bool,
}

/// `mods import-set`.
#[derive(Args)]
pub struct ImportSet {
    pub game_dir: PathBuf,
    /// The file of the set
    file: PathBuf,
    /// Look for the mods in this folder too (repeatable)
    #[arg(long = "from", value_name = "DIR")]
    folders: Vec<PathBuf>,
    /// Set it up without the mods that are not on this computer
    #[arg(long)]
    without_missing: bool,
    /// Only tell what is in the set and what would be done
    #[arg(long)]
    dry_run: bool,
}

/// Prints what the file `path` changes of the mod that is installed; `false`
/// when none is.
pub fn review(mods: &ModManager, path: &Path) -> Result<bool> {
    let Some(update) = mods.review_update(path)? else {
        return Ok(false);
    };
    for line in update.describe() {
        out!("{line}");
    }
    for (sign, keys) in [
        ("+", &update.new_resources),
        ("-", &update.removed_resources),
    ] {
        for key in keys.iter().take(20) {
            out!("  {sign} {key}");
        }
        if keys.len() > 20 {
            out!("  {sign} and {} more", keys.len() - 20);
        }
    }
    Ok(true)
}

pub fn export(mods: &ModManager, args: &ExportSet) -> Result<()> {
    let name = args.name.clone().unwrap_or_else(|| {
        let stem = args.output.file_stem().unwrap_or_default();
        stem.to_string_lossy().into_owned()
    });
    let set = mods.collection(&name, &args.description, args.all);
    let count = set.mods.len();
    let size = mods.export_collection(set, args.with_mods, &args.output)?;
    out!(
        "wrote {}: {count} mod(s){}, {size} bytes",
        args.output.display(),
        if args.with_mods {
            ""
        } else {
            " by name, version and checksum, without the mods themselves (`--with-mods`)"
        }
    );
    Ok(())
}

/// Returns the ids of the mods installed for the set.
pub fn import(game: &GameInstance, mods: &mut ModManager, args: &ImportSet) -> Result<Vec<String>> {
    let file = CollectionFile::open(&args.file)?;
    let plan = mods.plan_collection(&file, &args.folders)?;
    out!("{}: {} mod(s)", plan.name, plan.mods.len());
    for line in plan.description.lines() {
        out!("  {line}");
    }
    for (i, (m, origin)) in plan.mods.iter().enumerate() {
        let from = match origin {
            Origin::Installed => "installed".to_owned(),
            Origin::Inside => "in the file".to_owned(),
            Origin::Found { path } => path.display().to_string(),
            Origin::Missing { .. } => "MISSING".to_owned(),
        };
        out!(
            "{:>3}  {} {} ({}){}: {from}",
            i + 1,
            m.name,
            m.version,
            m.id,
            if m.enabled { "" } else { ", disabled" }
        );
    }
    let missing = plan.missing_lines();
    for line in &missing {
        out!("missing: {line}");
    }
    if !plan.switched_off.is_empty() {
        out!(
            "not in the set, switched off: {}",
            plan.switched_off.join(", ")
        );
    }
    if args.dry_run {
        return Ok(Vec::new());
    }
    if !missing.is_empty() && !args.without_missing {
        bail!(
            "{} mod(s) of the set are not on this computer; install them, name the folder with \
             their files (`--from DIR`) or go on `--without-missing`. Nothing was changed",
            missing.len()
        );
    }
    let options = CollectionOptions {
        folders: args.folders.clone(),
        without_missing: args.without_missing,
        agreed_code_only: false,
    };
    let report = mods.install_collection(game, &file, &options, &mut |step| out!("{step}"))?;
    for installed in &report.installed {
        crate::mods_cmd::print_install(installed);
    }
    out!("the mods are in the order of the set");
    Ok(report.installed.into_iter().map(|r| r.id).collect())
}
