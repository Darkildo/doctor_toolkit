//! One connection owned by the writer. CLI readers open the file read-only.
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};
use doctor_crash_protocol::{CrashEvent, Receipt};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};

pub fn open(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(2))?;
    db.execute_batch(
        "PRAGMA foreign_keys = ON;
         PRAGMA synchronous = FULL;
         PRAGMA secure_delete = ON;
         CREATE TABLE IF NOT EXISTS signatures (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            source TEXT NOT NULL, build TEXT NOT NULL, code TEXT NOT NULL,
            module TEXT NOT NULL, offset TEXT NOT NULL,
            UNIQUE (source, build, code, module, offset)
         );
         CREATE TABLE IF NOT EXISTS events (
            event_id TEXT PRIMARY KEY NOT NULL,
            group_id INTEGER NOT NULL REFERENCES signatures(id),
            received INTEGER NOT NULL DEFAULT (unixepoch()),
            payload TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS events_group ON events(group_id, received);
         CREATE INDEX IF NOT EXISTS events_received ON events(received);",
    )?;
    Ok(db)
}

/// Use server time for retention. Client clocks may be wrong.
pub fn expire(db: &mut Connection, days: u32) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let count = tx.execute(
        "DELETE FROM events WHERE received < unixepoch() - ?1 * 86400",
        [days],
    )?;
    if count > 0 {
        tx.execute(
            "DELETE FROM signatures WHERE NOT EXISTS
             (SELECT 1 FROM events WHERE group_id = signatures.id)",
            [],
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub enum Accepted {
    Stored(Receipt),
    Replay(Receipt),
    Conflict,
}

/// Commit the signature and its event together. A lost HTTP reply can be
/// retried verbatim even after a restart. Never replace a different report.
pub fn record(db: &mut Connection, event: CrashEvent) -> Result<Accepted> {
    let payload = serde_json::to_string(&event)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let previous: Option<(i64, String)> = tx
        .query_row(
            "SELECT group_id, payload FROM events WHERE event_id = ?1",
            [&event.event_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((group_id, saved)) = previous {
        return Ok(if saved == payload {
            Accepted::Replay(Receipt {
                event_id: event.event_id,
                group_id,
            })
        } else {
            Accepted::Conflict
        });
    }

    let build = if event.source == "game" {
        &event.game_build
    } else {
        &event.toolkit_version
    };
    // TEXT preserves the complete unsigned offset, including on 32-bit hosts.
    let key = params![
        event.source,
        build,
        event.code.to_ascii_lowercase(),
        event.module.to_ascii_lowercase(),
        format!("{:#x}", event.offset)
    ];
    let new = tx.execute(
        "INSERT INTO signatures (source, build, code, module, offset)
         VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT DO NOTHING",
        key,
    )? != 0;
    let group_id: i64 = tx.query_row(
        "SELECT id FROM signatures WHERE source=?1 AND build=?2 AND code=?3 AND module=?4 AND offset=?5",
        key, |r| r.get(0),
    )?;
    tx.execute(
        "INSERT INTO events(event_id, group_id, payload) VALUES (?1, ?2, ?3)",
        params![event.event_id, group_id, payload],
    )?;
    tx.commit()?;
    if new {
        eprintln!("new crash group {group_id}");
    }
    Ok(Accepted::Stored(Receipt {
        event_id: event.event_id,
        group_id,
    }))
}

pub fn reader(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_secs(2))?;
    Ok(db)
}

pub fn groups(db: &Connection, limit: u32) -> Result<()> {
    let mut statement = db.prepare(
        "SELECT s.id, s.source, s.build, s.code, s.module, s.offset, count(*),
                datetime(min(e.received), 'unixepoch'), datetime(max(e.received), 'unixepoch'),
                group_concat(DISTINCT json_extract(e.payload, '$.toolkit_version'))
         FROM signatures s JOIN events e ON s.id=e.group_id
         GROUP BY s.id ORDER BY min(e.received) DESC, s.id DESC LIMIT ?1",
    )?;
    println!("group\tsource\tbuild\tcode\tmodule\toffset\tcount\tfirst_utc\tlast_utc\ttoolkit");
    print_rows(&mut statement, [limit])
}

pub fn events(db: &Connection, group: i64, limit: u32) -> Result<()> {
    let mut statement = db.prepare(
        "SELECT event_id, datetime(received, 'unixepoch'),
                json_extract(payload, '$.timestamp'), json_extract(payload, '$.toolkit_version'),
                json_extract(payload, '$.os'), json_extract(payload, '$.mode')
         FROM events WHERE group_id=?1 ORDER BY received DESC, rowid DESC LIMIT ?2",
    )?;
    println!("event_id\treceived_utc\tclient_utc\ttoolkit\tos\tmode");
    print_rows(&mut statement, (group, limit))
}

fn print_rows(
    statement: &mut rusqlite::Statement<'_>,
    params: impl rusqlite::Params,
) -> Result<()> {
    let count = statement.column_count();
    let mut rows = statement.query(params)?;
    while let Some(row) = rows.next()? {
        let mut fields = Vec::with_capacity(count);
        for i in 0..count {
            fields.push(match row.get_ref(i)? {
                rusqlite::types::ValueRef::Integer(n) => n.to_string(),
                _ => row.get::<_, String>(i)?,
            });
        }
        println!("{}", fields.join("\t"));
    }
    Ok(())
}

pub fn show(db: &Connection, id: &str) -> Result<()> {
    let json: String = db
        .query_row("SELECT payload FROM events WHERE event_id=?1", [id], |r| {
            r.get(0)
        })
        .optional()?
        .context("unknown event ID")?;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::from_str::<serde_json::Value>(&json)?)?
    );
    Ok(())
}
