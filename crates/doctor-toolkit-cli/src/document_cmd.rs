//! `document`: a resource as text to read and edit (materials, collision,
//! effects, cover), shown, written to a file, set by paths or taken from a
//! file.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Args;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::import::file::FileTarget;
use doctor_toolkit::resource::doc::{self, Tree, TreeEdit, ops};
use doctor_toolkit::resource::names::type_tags;
use doctor_toolkit::workspace::{ResourceKey, Workspace};

use crate::workspace_cmd::{self, EditMode};

#[derive(Args)]
pub struct DocumentArgs {
    game_dir: PathBuf,
    /// Stream of the resource, e.g. `gf2/level`
    stream: String,
    /// The resource: its index in the stream, or `<type>:<id>`, e.g.
    /// `vfx:1a2b3c4d` (also one the workspace added)
    resource: String,
    /// Show only the part at this path, e.g. `params/g_TintColor0`
    #[arg(long, conflicts_with_all = ["set", "remove", "file"])]
    path: Option<String>,
    /// Write the document to this file instead of the screen
    #[arg(short, long, conflicts_with_all = ["set", "remove", "file", "path"])]
    output: Option<PathBuf>,
    /// Set the value at a path: `PATH=VALUE`, e.g.
    /// `params/g_TintColor0/value=[1, 0, 0, 1]`. A path is the names of
    /// fields, numbers (from 0) or names of items of lists, with `/` between
    /// them; `-` at its end adds an item to a list. The value is JSON or a
    /// text. May be repeated (one operation)
    #[arg(long, value_name = "PATH=VALUE")]
    set: Vec<String>,
    /// Take out the item or the field at a path (repeatable; after `--set`)
    #[arg(long, value_name = "PATH")]
    remove: Vec<String>,
    /// Take the whole document from this file
    #[arg(long, conflicts_with_all = ["set", "remove"])]
    file: Option<PathBuf>,
    /// Change only this resource. By default every copy of it in other
    /// streams gets the change: the game uses the copy it loaded first
    #[arg(long)]
    this_stream_only: bool,
    #[command(flatten)]
    mode: EditMode,
}

/// The resource `text` names in `stream`.
fn target(game: &GameInstance, ws: &Workspace, stream: &str, text: &str) -> Result<FileTarget> {
    if let Ok(key) = format!("{stream}:{text}").parse::<ResourceKey>() {
        if ws.change(&key).is_some_and(|c| c.is_added()) {
            return Ok(FileTarget::Added(key));
        }
        let at = game
            .find_stream(stream)
            .with_context(|| format!("stream `{stream}` not found"))?;
        let resource = key
            .find_in(game.open_stream(at)?.layout())
            .with_context(|| format!("the stream has no resource {text}"))?;
        return Ok(FileTarget::game(game, at, resource)?);
    }
    let at = game
        .find_stream(stream)
        .with_context(|| format!("stream `{stream}` not found"))?;
    let resource = text
        .parse::<usize>()
        .with_context(|| format!("`{text}` is neither a resource index nor `<type>:<id>`"))?;
    Ok(FileTarget::game(game, at, resource)?)
}

pub fn document(args: DocumentArgs) -> Result<()> {
    let game = GameInstance::open(&args.game_dir)?;
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    let target = target(&game, &ws, &args.stream, &args.resource)?;
    let type_id = target.key().type_id;
    if !doc::is_supported(type_id) {
        bail!(
            "{} is a {}; documents are made of {}",
            target.key(),
            type_tags().display(type_id),
            doc::TYPES
                .iter()
                .map(|t| type_tags().display(*t).to_string())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if args.set.is_empty() && args.remove.is_empty() && args.file.is_none() {
        let text = ops::show(&game, &ws, &target)?;
        if let Some(path) = &args.output {
            std::fs::write(path, &text).with_context(|| path.display().to_string())?;
            out!("{} -> {}", target.key(), path.display());
            return Ok(());
        }
        let tree = Tree::parse(&text)?;
        let part = match &args.path {
            Some(path) => tree
                .at(path)
                .with_context(|| format!("the document has nothing at `{path}`"))?,
            None => &tree,
        };
        out!("{}", part.to_text().trim_end());
        return Ok(());
    }
    let mut edits = args
        .set
        .iter()
        .map(|s| TreeEdit::parse(s))
        .collect::<doctor_toolkit::Result<Vec<_>>>()?;
    edits.extend(args.remove.iter().map(|p| TreeEdit::remove(p)));
    let text = match &args.file {
        Some(path) => {
            Some(std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?)
        }
        None => None,
    };
    let change = match &text {
        Some(text) => ops::Change::Text(text),
        None => ops::Change::Edits(&edits),
    };
    let done = ops::change(&game, &mut ws, target, change, !args.this_stream_only, None)?;
    for skipped in &done.skipped {
        out!("warning: copy left as it is: {skipped}");
    }
    if !done.changed {
        out!("nothing changed: {} already has this", done.resource);
        return Ok(());
    }
    out!("{}", done.label);
    out!(
        "{} of {} cop(y/ies) of the resource changed",
        done.changed_copies.len(),
        done.copies.len()
    );
    let mut streams: Vec<String> = done
        .changed_copies
        .iter()
        .filter_map(|k| k.parse::<ResourceKey>().ok())
        .map(|k| k.stream)
        .collect();
    streams.sort();
    streams.dedup();
    workspace_cmd::finish_edit(&game, &mut ws, &args.mode, streams)
}
