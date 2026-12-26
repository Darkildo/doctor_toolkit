//! Online SQLite backup. The receiving service keeps its writer. Only a
//! verified, closed snapshot becomes visible under the requested name.
use anyhow::{Context, Result, bail, ensure};
use rusqlite::backup::{Backup, StepResult};
use std::path::Path;
use std::time::{Duration, Instant};

use crate::store;

fn vacant(output: &Path) -> Result<()> {
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let mut name = output.as_os_str().to_owned();
        name.push(suffix);
        match std::fs::symlink_metadata(&name) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
            Ok(_) => bail!("choose a new backup name without existing SQLite files"),
        }
    }
    Ok(())
}

pub(super) fn save(source: &Path, output: &Path) -> Result<()> {
    vacant(output)?;
    let dir = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let file = tempfile::NamedTempFile::new_in(dir)?;
    {
        let reader = store::reader(source)?;
        reader.prepare(
            "SELECT e.event_id, e.payload, s.id FROM events e JOIN signatures s ON s.id=e.group_id",
        )?;
        let mut dest = rusqlite::Connection::open(file.path())?;
        let copy = Backup::new(&reader, &mut dest)?;
        let started = Instant::now();
        loop {
            match copy.step(256)? {
                StepResult::Done => break,
                StepResult::More => std::thread::yield_now(),
                StepResult::Busy | StepResult::Locked => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                _ => bail!("unexpected SQLite backup state"),
            }
            ensure!(
                started.elapsed() < Duration::from_secs(120),
                "SQLite backup timed out, retry when writes subside"
            );
        }
    }
    let (events, groups): (i64, i64) = {
        let db = store::reader(file.path())?;
        let check: String = db.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        ensure!(check == "ok", "backup failed integrity check");
        ensure!(
            !db.prepare("PRAGMA foreign_key_check")?.exists([])?,
            "backup contains broken references"
        );
        db.query_row(
            "SELECT (SELECT count(*) FROM events), (SELECT count(*) FROM signatures)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?
    };
    file.as_file().sync_all()?;
    vacant(output)?;
    file.persist_noclobber(output)
        .context("cannot publish backup")?;
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    println!("Verified backup: {events} events, {groups} groups");
    Ok(())
}
