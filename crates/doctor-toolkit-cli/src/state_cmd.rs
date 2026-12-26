//! `states`: the states of a metamodel, and changing them.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use clap::Args;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::import::new_states::NewStateChoice;
use doctor_toolkit::resource::metamodel::MetaModel;
use doctor_toolkit::state_ops::{self, StateEdit, StateInfo, written};
use doctor_toolkit::workspace::Workspace;

use crate::model_cmd::find_model;
use crate::workspace_cmd::{self, EditMode};

#[derive(Args)]
pub struct States {
    game_dir: PathBuf,
    /// Stream that holds the metamodel
    stream: String,
    /// The metamodel: its id (`metamodel:c06e926c`) or resource index
    metamodel: String,
    /// Add a state with the parts of another one:
    /// `S_hurt: health=1-50, like=State` (the first state without `like`)
    #[arg(long, value_name = "STATE: CONDITIONS")]
    add: Vec<NewStateChoice>,
    /// Rename a state
    #[arg(long, value_name = "STATE=NAME")]
    rename: Vec<String>,
    /// When a state is shown: `State: health=51-100`
    #[arg(long, value_name = "STATE: CONDITIONS")]
    when: Vec<NewStateChoice>,
    /// Add a transition with the parts of a state, shown when the object goes
    /// from one state to another: `T_hurt: State>S_hurt, like=S_hurt`
    /// (several states with `+`)
    #[arg(long, value_name = "NAME: FROM>TO, like=STATE")]
    transition: Vec<String>,
    /// Remove a state
    #[arg(long, value_name = "STATE")]
    remove: Vec<String>,
    /// Print what would be done without recording anything
    #[arg(long)]
    dry_run: bool,
    /// Print the result as JSON
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    mode: EditMode,
}

pub fn states(args: States) -> Result<()> {
    let game = GameInstance::open(&args.game_dir)?;
    let edits = args.add.len() + args.rename.len() + args.when.len();
    if edits + args.transition.len() + args.remove.len() == 0 {
        return show(game, &args);
    }
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    // The metamodel may be new in the workspace.
    let game = Arc::new(ws.stage(&game)?);
    let stream = game
        .find_stream(&args.stream)
        .with_context(|| format!("stream `{}` not found", args.stream))?;
    let resource = find_model(&game, stream, &args.metamodel)?;
    let first = {
        let data = ws.current_data(&game, stream, resource)?;
        let list = state_ops::list(&MetaModel::parse(&data).context("not a metamodel")?);
        list.into_iter().find(|s| !s.transition).map(|s| s.name)
    };
    let mut edits = Vec::new();
    let texts = |c: &NewStateChoice| c.when.iter().map(written).collect::<Vec<_>>();
    for a in &args.add {
        edits.push(StateEdit::Add {
            name: a.tag.clone(),
            like: (a.like.clone().or(first.clone())).context("the metamodel has no states")?,
            when: texts(a),
        });
    }
    for r in &args.rename {
        let (state, to) = r
            .split_once('=')
            .with_context(|| format!("`{r}`: write STATE=NAME"))?;
        edits.push(StateEdit::Rename {
            state: state.trim().to_owned(),
            to: to.trim().to_owned(),
        });
    }
    for w in &args.when {
        edits.push(StateEdit::When {
            state: w.tag.clone(),
            when: texts(w),
        });
    }
    for t in &args.transition {
        edits.push(transition(t)?);
    }
    for r in &args.remove {
        edits.push(StateEdit::Remove { state: r.clone() });
    }
    let (index, _) = game.build_index(|_| {});
    let report = state_ops::edit(
        &game,
        &mut ws,
        &index,
        stream,
        resource,
        &edits,
        args.dry_run,
    )?;
    if args.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print(&report.states);
        for n in &report.notes {
            out!("  {n}");
        }
        for w in &report.warnings {
            out!("  warning: {w}");
        }
        for c in &report.changed {
            out!("  changes {c}");
        }
    }
    if args.dry_run {
        return Ok(());
    }
    if report.changed.is_empty() {
        out!("nothing changed");
        return Ok(());
    }
    let streams = (report.changed.iter())
        .filter_map(|k| k.split_once(':').map(|(s, _)| s.to_owned()))
        .collect();
    workspace_cmd::finish_edit(&game, &mut ws, &args.mode, streams)
}

/// Lists the states as the workspace has them; nothing is written.
fn show(game: GameInstance, args: &States) -> Result<()> {
    let dir =
        (args.mode.workspace_dir.clone()).unwrap_or_else(|| Workspace::default_dir(game.root()));
    let ws = match Workspace::exists(&dir) {
        true => Some(Workspace::open_read_only(&dir)?),
        false => None,
    };
    let game = match &ws {
        Some(ws) => ws.stage(&game)?,
        None => game,
    };
    let stream = game
        .find_stream(&args.stream)
        .with_context(|| format!("stream `{}` not found", args.stream))?;
    let resource = find_model(&game, stream, &args.metamodel)?;
    let data = match &ws {
        Some(ws) => ws.current_data(&game, stream, resource)?,
        None => game.open_stream(stream)?.resource_data(resource)?,
    };
    let list = state_ops::list(&MetaModel::parse(&data).context("not a metamodel")?);
    if args.json {
        out!("{}", serde_json::to_string_pretty(&list)?);
    } else {
        print(&list);
    }
    Ok(())
}

/// `T_hurt: State>S_hurt, like=S_hurt`.
fn transition(text: &str) -> Result<StateEdit> {
    let wrong = || format!("`{text}`: write `T_hurt: State>S_hurt, like=S_hurt`");
    let (name, rest) = text.split_once(':').with_context(wrong)?;
    let (path, like) = rest.split_once(',').with_context(wrong)?;
    let (from, to) = path.split_once('>').with_context(wrong)?;
    let Some(like) = like.trim().strip_prefix("like=") else {
        bail!(wrong());
    };
    let names = |t: &str| {
        t.split('+')
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty())
            .collect()
    };
    Ok(StateEdit::Transition {
        name: name.trim().to_owned(),
        like: like.trim().to_owned(),
        from: names(from),
        to: names(to),
    })
}

fn print(states: &[StateInfo]) {
    for s in states {
        let when = match (s.transition, s.when.is_empty()) {
            (true, _) => "between states".to_owned(),
            (false, true) => "always".to_owned(),
            (false, false) => s.when.join(", "),
        };
        out!(
            "  {} ({when}): {}{}",
            s.name,
            s.parts.join(", "),
            if s.meshes.is_empty() {
                String::new()
            } else {
                format!("; {}", s.meshes.join(", "))
            }
        );
    }
}
