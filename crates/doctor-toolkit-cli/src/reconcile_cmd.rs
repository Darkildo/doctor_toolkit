//! `mods compare` and `mods reconcile`: two mods field by field, and the
//! patch that settles what they disagree about.

use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::Args;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::mods::ModManager;
use doctor_toolkit::mods::compare::{Comparison, FieldState};
use doctor_toolkit::mods::reconcile::{Choices, Disputes, Reconciled};
use doctor_toolkit::workspace::ResourceKey;

/// `mods compare`.
#[derive(Args)]
pub struct CompareArgs {
    pub game_dir: PathBuf,
    /// The two installed mods
    pub first: String,
    pub second: String,
    /// Only this resource (repeat for more) [default: all both mods have]
    #[arg(long = "resource", value_name = "KEY")]
    resources: Vec<ResourceKey>,
    /// Only the fields the mods give different values
    #[arg(long)]
    differing: bool,
    /// Print JSON
    #[arg(long)]
    json: bool,
}

/// `mods reconcile`.
#[derive(Args)]
pub struct ReconcileArgs {
    pub game_dir: PathBuf,
    /// The two installed mods
    pub first: String,
    pub second: String,
    /// The mod whose side is taken where `--take` says nothing
    #[arg(long, value_name = "MOD")]
    prefer: Option<String>,
    /// The side of one disputed place, as the list names it (repeat for more)
    #[arg(long = "take", value_name = "PLACE=MOD")]
    take: Vec<String>,
    /// Write the patch to this file
    #[arg(short, long, value_name = "FILE")]
    output: Option<PathBuf>,
    /// Install the patch, last in the load order
    #[arg(long, conflicts_with = "output")]
    pub install: bool,
    /// Name of the patch [default: the names of both mods]
    #[arg(long)]
    name: Option<String>,
    /// Id of the patch [default: patch-FIRST-SECOND]
    #[arg(long)]
    id: Option<String>,
    /// Version of the patch [default: 1.0.0]
    #[arg(long = "mod-version", value_name = "VERSION")]
    version: Option<String>,
}

fn print_comparison(seen: &Comparison, differing: bool) {
    let count = |state| seen.count(state);
    out!(
        "{}  differ {}, same {}, only {} {}, only {} {}",
        seen.key,
        count(FieldState::Differ),
        count(FieldState::Same),
        seen.first,
        count(FieldState::First),
        seen.second,
        count(FieldState::Second),
    );
    for field in &seen.fields {
        if differing && field.state != FieldState::Differ {
            continue;
        }
        let text = |value: &Option<String>| value.clone().unwrap_or_else(|| "-".to_owned());
        out!("  {}", field.field);
        if field.original.is_some() {
            out!("    was      {}", text(&field.original));
        }
        for (id, value) in [(&seen.first, &field.first), (&seen.second, &field.second)] {
            if value.is_some() {
                out!("    {id}: {}", text(value));
            }
        }
    }
    if seen.more > 0 {
        out!("  and {} more field(s)", seen.more);
    }
}

pub fn compare(game: &GameInstance, mods: &ModManager, args: &CompareArgs) -> Result<()> {
    let keys = match args.resources.is_empty() {
        true => mods.shared_keys(&args.first, &args.second)?,
        false => args.resources.clone(),
    };
    let seen = keys
        .iter()
        .map(|key| mods.compare(game, key, &args.first, &args.second))
        .collect::<doctor_toolkit::Result<Vec<_>>>()?;
    if args.json {
        out!("{}", serde_json::to_string_pretty(&seen)?);
        return Ok(());
    }
    if seen.is_empty() {
        out!("the mods have no resource in common");
    }
    for seen in &seen {
        print_comparison(seen, args.differing);
    }
    Ok(())
}

fn print_disputes(found: &Disputes, first: &str, second: &str) {
    if found.is_empty() {
        out!("the mods disagree about nothing: no patch is needed");
        return;
    }
    for place in &found.places {
        out!("{}", place.place);
        out!("    {first}: {}", place.first);
        out!("    {second}: {}", place.second);
        if place.lost_with_it > 0 {
            out!(
                "    taken whole: {} change(s) only one of the mods makes may be lost \
                 (see `mods compare`)",
                place.lost_with_it
            );
        }
    }
    for key in &found.merged {
        out!(
            "{key}  nothing disputed, but one mod replaces the other's changes: a patch keeps both"
        );
    }
    out!(
        "choose with --prefer MOD or --take PLACE=MOD, and write the patch with --output FILE \
         or --install"
    );
}

fn print_patch(done: &Reconciled) {
    for (place, id) in &done.settled {
        out!("  {place}  -> {id}");
    }
    for note in &done.notes {
        out!("  note: {note}");
    }
}

/// Lists the disputes, or makes the patch; the id of the patch when it was
/// installed.
pub fn reconcile(
    game: &GameInstance,
    mods: &mut ModManager,
    args: &ReconcileArgs,
) -> Result<Option<String>> {
    let (first, second) = (args.first.as_str(), args.second.as_str());
    let mut choices = Choices {
        prefer: args.prefer.clone(),
        ..Choices::default()
    };
    for text in &args.take {
        let (place, id) = Choices::parse(text)?;
        choices.places.insert(place, id);
    }
    if args.output.is_none() && !args.install {
        if choices != Choices::default() {
            bail!("say where the patch goes: --output FILE or --install");
        }
        print_disputes(&mods.disputes(game, first, second)?, first, second);
        return Ok(None);
    }
    let mut info = mods.patch_info(first, second);
    for (own, given) in [
        (&mut info.name, &args.name),
        (&mut info.id, &args.id),
        (&mut info.version, &args.version),
    ] {
        if let Some(given) = given {
            own.clone_from(given);
        }
    }
    let Some(output) = &args.output else {
        let (done, report) = mods.install_patch(game, first, second, &choices, &info)?;
        crate::mods_cmd::print_install(&report);
        print_patch(&done);
        return Ok(Some(report.id));
    };
    let done = mods.reconcile(game, first, second, &choices, &info, output)?;
    out!(
        "wrote {} ({} bytes): {} {}, format version {}",
        output.display(),
        done.file_size,
        done.manifest.id,
        done.manifest.version,
        done.manifest.format_version
    );
    print_patch(&done);
    Ok(None)
}
