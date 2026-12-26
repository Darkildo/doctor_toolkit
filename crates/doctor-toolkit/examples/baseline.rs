//! The library's part of `tools/baseline.sh`: how long the game index, a
//! search and the build of one edit take, and the memory of it. Prints
//! `baseline NAME VALUE` lines. The game is only read; the project goes
//! into a temporary folder.
//!
//! ```text
//! cargo run --release -p doctor-toolkit --example baseline -- GAME_DIR
//! ```

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::navigation::GameIndex;
use doctor_toolkit::navigation::search::{Query, search};
use doctor_toolkit::project::{BuildOptions, NewProject, Project, create_from, manifest::Kind};
use doctor_toolkit::workspace::Workspace;

/// What people look for: a name, a pattern, a type, a hash, words that are
/// nowhere.
const QUERIES: [&str; 5] = [
    "building",
    "*danny*high*",
    "type:mesh crate",
    "0xaa5c8185",
    "nothing_is_called_so",
];
/// Each number is the median of so many runs.
const RUNS: usize = 9;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> Result<()> {
    let game_dir: PathBuf = std::env::args_os()
        .nth(1)
        .ok_or("usage: baseline GAME_DIR")?
        .into();
    let started = Instant::now();
    let game = GameInstance::open(&game_dir)?;
    say("game_open_ms", ms(started.elapsed()));
    let started = Instant::now();
    let index = GameIndex::build(&game, &|_, _| {});
    say("index_build_ms", ms(started.elapsed()));

    let mut worst = Duration::ZERO;
    for text in QUERIES {
        let query = Query::parse(text)?;
        let took = median(|| {
            let started = Instant::now();
            std::hint::black_box(search(&index, &query, 500));
            Ok(started.elapsed())
        })?;
        worst = worst.max(took);
    }
    say("search_slowest_ms", ms(worst));

    let dir = std::env::temp_dir().join(format!("doctor-toolkit-baseline-{}", std::process::id()));
    let result = build_one(&game, &dir);
    let _ = std::fs::remove_dir_all(&dir);
    result?;
    if let Some(peak) = peak_resident_mb() {
        say("library_peak_mb", peak);
    }
    Ok(())
}

/// A project of one text stream: one string of it changes, and the project
/// is built. Nothing is written into the game.
fn build_one(game: &GameInstance, dir: &Path) -> Result<()> {
    let stream = (game.streams().iter())
        .map(|s| s.stream_name())
        .find(|name| name.starts_with("gf2/text/"))
        .ok_or("the game has no text stream")?;
    let mut ws = Workspace::create(dir.join("workspace"), game)?;
    let new = NewProject {
        streams: vec![stream],
        ..Default::default()
    };
    let root = dir.join("project");
    create_from(game, &ws, None, &root, &new, None)?;
    let project = Project::open(&root)?;
    let file = (project.entries())
        .find(|(_, e, _)| e.kind == Kind::Strings)
        .map(|(id, ..)| root.join(id))
        .ok_or("the stream has no strings")?;
    let text = std::fs::read_to_string(&file)?;
    let mut run = 0;
    let took = median(|| {
        run += 1;
        let mut table: serde_json::Value = serde_json::from_str(&text)?;
        let language = table["languages"][0].as_str().ok_or("no language")?;
        let language = language.to_owned();
        table["entries"][0][language] = format!("Baseline {run}").into();
        std::fs::write(&file, serde_json::to_string_pretty(&table)?)?;
        let started = Instant::now();
        let report = project.build(game, &mut ws, &BuildOptions::default())?;
        let took = started.elapsed();
        if report.built.len() != 1 {
            return Err(format!("{report:?}").into());
        }
        Ok(took)
    })?;
    say("build_one_edit_ms", ms(took));
    Ok(())
}

fn median(mut run: impl FnMut() -> Result<Duration>) -> Result<Duration> {
    let mut times = (0..RUNS).map(|_| run()).collect::<Result<Vec<_>>>()?;
    times.sort();
    Ok(times[RUNS / 2])
}

fn ms(time: Duration) -> f64 {
    time.as_secs_f64() * 1000.0
}

fn say(name: &str, value: f64) {
    println!("baseline {name} {value:.1}");
}

/// The most memory the process had (Linux).
fn peak_resident_mb() -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find_map(|l| l.strip_prefix("VmHWM:"))?;
    let kb: f64 = line.split_whitespace().next()?.parse().ok()?;
    Some(kb / 1000.0)
}
