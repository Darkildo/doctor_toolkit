//! `release-check`: whether a mod can be given to players
//! (`doctor_toolkit::release`).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Args;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::mods::{self, ModInfo, Preview, Relations};
use doctor_toolkit::project::Project;
use doctor_toolkit::release::{self, Issue, Level, Params, Report, Source};
use doctor_toolkit::workspace::Workspace;

#[derive(Args)]
pub struct ReleaseCheck {
    game_dir: PathBuf,
    /// A finished mod file (.zip) [default: the changes of the workspace]
    #[arg(value_name = "MOD", conflicts_with_all = ["project", "workspace"])]
    file: Option<PathBuf>,
    /// A mod project: its sources, its description and the workspace it is
    /// built into
    #[arg(long, value_name = "DIR")]
    project: Option<PathBuf>,
    /// Workspace directory [default: the project's, else
    /// <GAME_DIR>/_doctor_toolkit/workspace]
    #[arg(long, visible_alias = "workspace-dir", value_name = "DIR")]
    workspace: Option<PathBuf>,
    /// The name the mod made of the workspace will have
    #[arg(long, default_value = "My mod", conflicts_with_all = ["project", "file"])]
    name: String,
    /// Its identifier [default: made from the name]
    #[arg(long, conflicts_with_all = ["project", "file"])]
    id: Option<String>,
    #[arg(long = "mod-version", default_value = "1.0.0", conflicts_with_all = ["project", "file"])]
    version: String,
    #[arg(long, default_value = "", conflicts_with_all = ["project", "file"])]
    author: String,
    #[arg(long, default_value = "", conflicts_with_all = ["project", "file"])]
    description: String,
    /// A mod it needs: `ID` or `ID=CONDITION` (repeat for more)
    #[arg(long = "depends", value_name = "ID[=CONDITION]", conflicts_with_all = ["project", "file"])]
    depends: Vec<String>,
    /// The PNG or JPEG picture the mod will have
    #[arg(long, conflicts_with = "file")]
    preview: Option<PathBuf>,
    /// Do not install the mod into a temporary copy of the game
    #[arg(long)]
    no_trial: bool,
    /// Folder for the temporary copy [default: the cache folder of the toolkit]
    #[arg(long, value_name = "DIR")]
    temp_dir: Option<PathBuf>,
    /// Print the report as JSON
    #[arg(long)]
    json: bool,
}

impl ReleaseCheck {
    fn info(&self) -> ModInfo {
        let condition = |text: &String| match text.split_once('=') {
            Some((id, condition)) => (id.trim().to_owned(), condition.trim().to_owned()),
            None => (text.trim().to_owned(), "*".to_owned()),
        };
        ModInfo {
            id: self
                .id
                .clone()
                .unwrap_or_else(|| mods::id_from_name(&self.name)),
            name: self.name.clone(),
            version: self.version.clone(),
            author: self.author.clone(),
            description: self.description.clone(),
            relations: Relations {
                depends: self.depends.iter().map(condition).collect(),
                ..Relations::default()
            },
            ..ModInfo::default()
        }
    }
}

fn open_workspace(dir: &Path) -> Result<Workspace> {
    if !Workspace::exists(dir) {
        bail!("no workspace in {}", dir.display());
    }
    Ok(Workspace::open_read_only(dir)?)
}

pub fn run(args: ReleaseCheck) -> Result<()> {
    let game = GameInstance::open(&args.game_dir)?;
    let preview = args
        .preview
        .as_ref()
        .map(|path| {
            let data = std::fs::read(path).with_context(|| format!("{}", path.display()))?;
            Ok::<_, anyhow::Error>(Preview::from_image(data)?)
        })
        .transpose()?;
    let params = Params {
        preview,
        trial: !args.no_trial,
        dir: args.temp_dir.clone(),
    };
    let default_dir = || Workspace::default_dir(game.root());
    let json = args.json;
    let mut progress = |what: &str| {
        if !json {
            eprintln!("{what}…");
        }
    };
    let report = if let Some(file) = &args.file {
        release::check(&game, Source::Package(file), &params, &mut progress)?
    } else if let Some(dir) = &args.project {
        let project = Project::open(dir)
            .with_context(|| format!("{} is not a mod project", dir.display()))?;
        let dir = args
            .workspace
            .clone()
            .or_else(|| project.workspace_dir())
            .unwrap_or_else(default_dir);
        let ws = open_workspace(&dir)?;
        let source = Source::Project {
            project: &project,
            ws: &ws,
        };
        release::check(&game, source, &params, &mut progress)?
    } else {
        let ws = open_workspace(&args.workspace.clone().unwrap_or_else(default_dir))?;
        let source = Source::Workspace {
            ws: &ws,
            info: &args.info(),
            keys: None,
        };
        release::check(&game, source, &params, &mut progress)?
    };
    if args.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print(&report);
    }
    if !report.ok {
        bail!("the mod cannot be released yet: {} error(s)", report.errors);
    }
    Ok(())
}

fn print(report: &Report) {
    let word = |i: &Issue| match i.level {
        Level::Error => "ERROR",
        Level::Warning => "warning",
        Level::Advice => "advice",
    };
    // What a problem does and what to do is said once for each kind.
    let mut said = std::collections::HashSet::new();
    for i in &report.issues {
        out!("{} [{}] {}: {}", word(i), i.code.name(), i.place, i.what);
        if said.insert(i.code) {
            out!("    {}", i.harm);
            out!("    What to do: {}", i.fix);
        }
    }
    if !report.issues.is_empty() {
        out!("");
    }
    if let Some(m) = &report.checked {
        out!(
            "{} {} ({}): {} resource(s), {} new stream(s), {} file(s), {} byte(s)",
            m.name,
            m.version,
            m.id,
            m.resources,
            m.streams,
            m.files,
            m.file_size
        );
    }
    if let Some(t) = &report.trial {
        out!(
            "installed into a copy of the game{}: {} file(s) written, {} resource(s) read back; \
             removed: {} file(s) compared, {}",
            match t.with.is_empty() {
                true => String::new(),
                false => format!(" with {}", t.with.join(", ")),
            },
            t.files_written,
            t.resources_read,
            t.files_compared,
            match t.restored {
                true => "all as before",
                false => "not all as before",
            }
        );
        if !t.variants.is_empty() {
            out!("the same with the variants: {}", t.variants.join("; "));
        }
    }
    out!(
        "{} error(s), {} warning(s), {} advice",
        report.errors,
        report.warnings,
        report.advice
    );
    if report.ok {
        out!("the mod can be released");
    }
}
