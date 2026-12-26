//! Variants of mods: `mods variants` for the player, `project variants` for
//! the author.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use clap::{Args, Subcommand};

use doctor_toolkit::mods::ModManager;
use doctor_toolkit::mods::info::variants_of;
use doctor_toolkit::mods::variants::{Pick, parse_choice};
use doctor_toolkit::project::Project;
use doctor_toolkit::project::variants::VariantsChange;

use crate::project_cmd::Target;

/// `mods variants`: shows the groups of an installed mod, or chooses.
pub fn choose(mods: &mut ModManager, id: &str, wanted: &[String]) -> Result<bool> {
    let changed = !wanted.is_empty() && mods.choose(id, &parse_choice(wanted)?)?;
    let Some(m) = mods.get(id) else {
        bail!("no mod `{id}` is installed");
    };
    let groups = variants_of(m.package(), &m.choice);
    if groups.is_empty() {
        out!("mod `{id}` has no variants");
    }
    for group in &groups {
        let how = match group.pick {
            Pick::One => "one of",
            Pick::Any => "any of",
        };
        out!("{}: {} ({how})", group.id, group.name);
        for line in group.description.lines() {
            out!("    {line}");
        }
        for v in &group.variants {
            let mark = if v.chosen { "[x]" } else { "[ ]" };
            out!("  {mark} {}: {}", v.id, v.name);
            for line in v.description.lines() {
                out!("        {line}");
            }
        }
    }
    if let Some(first) = groups.first().filter(|_| wanted.is_empty()) {
        let last = &first.variants[first.variants.len() - 1].id;
        out!("choose with `--variant {}={last}`", first.id);
    }
    Ok(changed)
}

/// `project variants`.
#[derive(Subcommand)]
pub enum VariantsCommand {
    /// Show the groups of variants and what each variant changes
    List {
        /// Project folder [default: the current folder]
        #[arg(default_value = ".")]
        project: PathBuf,
    },
    /// Add a group of variants, or change one
    Group {
        project: PathBuf,
        /// Id of the group: lower-case letters, digits, `-` and `_`
        id: String,
        #[command(flatten)]
        words: Words,
        /// `one`: the player takes exactly one; `any`: any number, none too
        #[arg(long, value_parser = ["one", "any"])]
        pick: Option<String>,
        /// What the player gets without choosing, comma-separated ids
        /// [default: the first of a group of `one`, none of a group of `any`]
        #[arg(long, value_delimiter = ',')]
        default: Option<Vec<String>>,
    },
    /// Add a variant to a group, or change one
    Add {
        project: PathBuf,
        group: String,
        id: String,
        #[command(flatten)]
        words: Words,
        /// Take what this mod file (.zip) changes as the variant
        #[arg(long, value_name = "MOD.zip")]
        file: Option<PathBuf>,
    },
    /// Take a variant or a whole group out of the project; its files stay
    Remove {
        project: PathBuf,
        group: String,
        variant: Option<String>,
    },
    /// Lay a variant on the workspace of the project to edit it: what is
    /// recorded from then on belongs to the variant, until `save` or `close`
    Edit {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        group: String,
        #[arg(long)]
        variant: String,
    },
    /// Write what the workspace has more than the mod into the open variant
    /// and bring the workspace back to the mod
    Save {
        #[command(flatten)]
        target: Target,
    },
    /// Give up the edits of the open variant
    Close {
        #[command(flatten)]
        target: Target,
    },
}

/// Name and description of a group or a variant.
#[derive(Args)]
pub struct Words {
    /// Shown to the player [default: the id]
    #[arg(long)]
    name: Option<String>,
    #[arg(long)]
    description: Option<String>,
}

pub fn run(command: VariantsCommand) -> Result<()> {
    match command {
        VariantsCommand::List { project } => list(&Project::open(&project)?),
        VariantsCommand::Group {
            project,
            id,
            words,
            pick,
            default,
        } => change(
            &project,
            VariantsChange::Group {
                id,
                name: words.name,
                description: words.description,
                pick: pick.map(|p| match p.as_str() {
                    "any" => Pick::Any,
                    _ => Pick::One,
                }),
                default: default.map(|d| d.into_iter().filter(|id| !id.is_empty()).collect()),
            },
        ),
        VariantsCommand::Add {
            project,
            group,
            id,
            words,
            file,
        } => {
            let mut opened = Project::open(&project)?;
            opened.change_variants(VariantsChange::Variant {
                group: group.clone(),
                id: id.clone(),
                name: words.name,
                description: words.description,
            })?;
            if let Some(file) = file {
                let to = opened.take_variant_file(&group, &id, &file)?;
                out!("wrote {}", to.display());
            }
            list(&opened)
        }
        VariantsCommand::Remove {
            project,
            group,
            variant,
        } => change(&project, VariantsChange::Remove { group, variant }),
        VariantsCommand::Edit {
            target,
            group,
            variant,
        } => {
            let (project, game, mut ws) = target.open_to_edit()?;
            for note in project.edit_variant(&game, &mut ws, &group, &variant)? {
                out!("note: {note}");
            }
            out!(
                "the workspace {} holds the mod with the variant `{variant}` of `{group}`: edit \
                 it, then `project variants save` or `close`",
                ws.dir().display()
            );
            Ok(())
        }
        VariantsCommand::Save { target } => {
            let (project, _, mut ws) = target.open_to_edit()?;
            let saved = project.save_variant(&mut ws)?;
            if let Some(file) = &saved.file {
                out!(
                    "wrote {}: {} resource(s), {} new stream(s), {} file(s)",
                    file.display(),
                    saved.resources,
                    saved.streams,
                    saved.files
                );
            }
            for note in &saved.notes {
                out!("note: {note}");
            }
            out!("the workspace is the mod without variants again");
            Ok(())
        }
        VariantsCommand::Close { target } => {
            let (project, _, mut ws) = target.open_to_edit()?;
            project.close_variant(&mut ws)?;
            out!("the workspace is the mod without variants again; the variant is as it was");
            Ok(())
        }
    }
}

fn change(project: &Path, change: VariantsChange) -> Result<()> {
    let mut project = Project::open(project)?;
    project.change_variants(change)?;
    list(&project)
}

fn list(project: &Project) -> Result<()> {
    let groups = project.variants_view()?;
    if groups.is_empty() {
        out!("the project has no variants; `project variants group` adds a group");
    }
    for group in &groups {
        out!("{}: {} ({} of)", group.id, group.name, group.pick.name());
        for v in &group.variants {
            let what = match &v.file {
                None => "changes nothing".to_owned(),
                Some(file) => format!(
                    "{} resource(s), {} new stream(s), {} file(s) in {file}",
                    v.resources, v.streams, v.files
                ),
            };
            out!(
                "  {}: {}: {what}{}{}",
                v.id,
                v.name,
                if v.by_default { ", by default" } else { "" },
                if v.open { ", OPEN FOR EDITING" } else { "" }
            );
        }
    }
    Ok(())
}
