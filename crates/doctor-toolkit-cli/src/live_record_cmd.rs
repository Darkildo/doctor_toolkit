//! `live record`: what the running game does, written into a file to
//! compare it with a run of the logic without the game.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use clap::Args;

use doctor_toolkit::live::record::Recorder;

use crate::live_cmd::LinkArgs;

#[derive(Args)]
pub struct RecordArgs {
    /// The file to write (JSON)
    pub out: PathBuf,
    /// Seconds to record; the file is also saved every few seconds, so
    /// Ctrl+C keeps what there is
    #[arg(long, short, default_value_t = 60.0)]
    pub seconds: f64,
    /// What the trace is of, for whoever reads it
    #[arg(long, default_value = "")]
    pub title: String,
    /// The logic it is recorded for (`mission:<name>`, …): `logic-compare`
    /// takes it from the file
    #[arg(long)]
    pub scope: Option<String>,
    #[command(flatten)]
    pub link: LinkArgs,
}

pub fn run(args: &RecordArgs) -> Result<()> {
    if !args.seconds.is_finite() || args.seconds <= 0.0 {
        bail!("--seconds must be more than zero");
    }
    // Names make the file readable without the game.
    let names = args.link.names(args.link.game_dir().is_some())?;
    let mut client = args.link.connect()?;
    if !client.has_journal() {
        bail!(
            "the module in the game speaks protocol {} and has no journal: install the module of this toolkit",
            client.version()
        );
    }
    let mut recorder = Recorder::new();
    let save = |recorder: &Recorder| -> Result<()> {
        let mut trace = recorder.trace().clone();
        trace.title.clone_from(&args.title);
        trace.scope.clone_from(&args.scope);
        if let Some(names) = &names {
            trace.name(names);
        }
        Ok(trace.save(&args.out)?)
    };
    let end = Instant::now() + Duration::from_secs_f64(args.seconds);
    let mut saved = Instant::now();
    let mut broken = None;
    while Instant::now() < end {
        if let Err(e) = recorder.poll(&mut client) {
            broken = Some(e);
            break;
        }
        if saved.elapsed() >= Duration::from_secs(5) {
            save(&recorder)?;
            saved = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    save(&recorder)?;
    let t = recorder.trace();
    if let Some(e) = broken {
        if t.events.is_empty() {
            return Err(e.into());
        }
        eprintln!("the link ended: {e}; what was recorded is saved");
    }
    out!(
        "{}: {} messages in {:.1} s of game time ({} not kept by the module), {} streams, {} variables, checkpoint {}",
        args.out.display(),
        t.events.len(),
        t.seconds(),
        t.lost,
        t.streams.len(),
        t.variables.len(),
        t.checkpoints
            .last()
            .and_then(|c| c.number)
            .map_or_else(|| "-".to_owned(), |n| n.to_string())
    );
    Ok(())
}
