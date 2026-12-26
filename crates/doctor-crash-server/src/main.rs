//! An ingest-only HTTP port behind a TLS proxy, and a local read-only CLI.
mod backup;
mod dashboard;
mod store;

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::mpsc::{self, SyncSender};
use std::time::{Duration, Instant};

use anyhow::Result;
use axum::extract::{DefaultBodyLimit, FromRequest, Request, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use clap::{Parser, Subcommand};
use doctor_crash_protocol::{CrashEvent, MAX_BYTES, Receipt};
use tokio::sync::oneshot;

use store::Accepted;

#[derive(Parser)]
#[command(version, about)]
struct Options {
    /// Local SQLite path. Only serve may create a database.
    #[arg(long)]
    db: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Listen only on IPv4 loopback. A reverse proxy must terminate TLS.
    Serve {
        #[arg(long, default_value_t = 8787)]
        port: u16,
        /// Days to keep events, measured from server receipt.
        #[arg(long, default_value_t = 90, value_parser = clap::value_parser!(u32).range(1..))]
        days: u32,
    },
    /// Write a self-contained, aggregate HTML report to stdout.
    Dashboard {
        /// UTC calendar days, including today.
        #[arg(long, default_value_t = 14, value_parser = clap::value_parser!(u32).range(1..=90))]
        days: u32,
        /// Restrict the dashboard to one signature.
        #[arg(long, value_parser = clap::value_parser!(i64).range(1..))]
        group: Option<i64>,
        /// Maximum rows per ranking.
        #[arg(long, default_value_t = 25, value_parser = clap::value_parser!(u32).range(1..=250))]
        limit: u32,
        #[command(flatten)]
        comparison: dashboard::Comparison,
    },
    /// List groups, newest first. Times are receipt times in UTC.
    Groups {
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
    /// List the most recent event IDs in a group.
    Events {
        group: i64,
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
    /// Print one accepted JSON summary.
    Show { event_id: String },
    /// Save a verified, consistent SQLite snapshot to a new local file.
    Backup { output: PathBuf },
}

fn main() -> Result<()> {
    let Options { db, command } = Options::parse();
    match command {
        Command::Serve { port, days } => {
            let mut db = store::open(&db)?;
            store::expire(&mut db, days)?;
            let (send, receive) = mpsc::sync_channel(16);
            std::thread::spawn(move || writer(db, days, receive));
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(async {
                    let listener =
                        tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
                    eprintln!("listening on {}", listener.local_addr()?);
                    let app = Router::new()
                        .route("/v1/crashes", post(ingest))
                        .layer(DefaultBodyLimit::max(MAX_BYTES))
                        .with_state(send);
                    axum::serve(listener, app).await?;
                    Ok(())
                })
        }
        Command::Dashboard {
            days,
            group,
            limit,
            comparison,
        } => {
            let html = dashboard::render(&mut store::reader(&db)?, days, group, limit, comparison)?;
            std::io::Write::write_all(&mut std::io::stdout().lock(), html.as_bytes())?;
            Ok(())
        }
        Command::Groups { limit } => store::groups(&store::reader(&db)?, limit),
        Command::Events { group, limit } => store::events(&store::reader(&db)?, group, limit),
        Command::Show { event_id } => store::show(&store::reader(&db)?, &event_id),
        Command::Backup { output } => backup::save(&db, &output),
    }
}

struct Write {
    event: CrashEvent,
    reply: oneshot::Sender<Accepted>,
}

fn writer(mut db: rusqlite::Connection, days: u32, requests: mpsc::Receiver<Write>) {
    const DAY: Duration = Duration::from_secs(86400);
    let mut next = Instant::now() + DAY;
    loop {
        if Instant::now() >= next {
            if store::expire(&mut db, days).is_err() {
                eprintln!("could not expire old events");
            }
            next = Instant::now() + DAY;
        }
        match requests.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(Write { event, reply }) => match store::record(&mut db, event) {
                Ok(result) => {
                    // A client may disconnect between commit and acknowledgement.
                    let _ = reply.send(result);
                }
                Err(_) => eprintln!("could not store crash event"),
            },
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
            Err(mpsc::RecvTimeoutError::Timeout) => (),
        }
    }
}

async fn ingest(
    State(queue): State<SyncSender<Write>>,
    request: Request,
) -> Result<(StatusCode, Json<Receipt>), StatusCode> {
    // Drop parser diagnostics. Neither the response nor logs echo client data.
    let Json(event) = tokio::time::timeout(
        Duration::from_secs(8),
        Json::<CrashEvent>::from_request(request, &()),
    )
    .await
    .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
    .map_err(|rejection| rejection.status())?;
    event
        .validate()
        .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
    let (reply, result) = oneshot::channel();
    queue
        .try_send(Write { event, reply })
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    match result.await.map_err(|_| StatusCode::SERVICE_UNAVAILABLE)? {
        Accepted::Stored(receipt) => Ok((StatusCode::CREATED, Json(receipt))),
        Accepted::Replay(receipt) => Ok((StatusCode::OK, Json(receipt))),
        Accepted::Conflict => Err(StatusCode::CONFLICT),
    }
}
