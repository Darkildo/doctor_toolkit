//! The listening side: `127.0.0.1:PORT`, one thread per client (at most a
//! few), Hello first.

use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::time::{Duration, Instant};

use doctor_toolkit_live::config::Config;
use doctor_toolkit_live::{
    Claim, ErrorCode, Hello, PROTOCOL_VERSION, Request, Response, kind, read_first_frame,
    read_frame, supported,
};

use crate::{Job, MODULE_VERSION, edition_state, frames, log, snapshot, submit};

/// Clients served at once.
const MAX_CLIENTS: u32 = 4;
/// How long a request may wait for the main thread. The game draws 1–2
/// frames a second under software rendering, and a loading screen can hold
/// the loop longer.
const MAIN_THREAD_WAIT: Duration = Duration::from_secs(20);
/// How long a request the main thread has begun may still take.
const ANSWER_WAIT: Duration = Duration::from_secs(3);
/// How long a new connection may take to say Hello: silent ones would hold
/// every place there is.
const HELLO_WAIT: Duration = Duration::from_secs(5);

static CLIENTS: AtomicU32 = AtomicU32::new(0);

pub fn run(config: Config) {
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, config.port);
    let listener = match TcpListener::bind(address) {
        Ok(l) => l,
        Err(e) => {
            log(&format!("cannot listen on {address}: {e}"));
            return;
        }
    };
    log(&format!("listening on {address}"));
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        if CLIENTS.load(Ordering::Relaxed) >= MAX_CLIENTS {
            continue;
        }
        CLIENTS.fetch_add(1, Ordering::Relaxed);
        let config = config.clone();
        let spawned = std::thread::Builder::new()
            .name("doctor_live client".into())
            .spawn(move || {
                let _ = std::panic::catch_unwind(move || serve(stream, &config));
                CLIENTS.fetch_sub(1, Ordering::Relaxed);
            });
        if spawned.is_err() {
            CLIENTS.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

fn serve(mut stream: TcpStream, config: &Config) {
    let _ = stream.set_nodelay(true);
    let mut greeted = false;
    loop {
        // Until the token is known, neither time nor memory is given away.
        let frame = if greeted {
            read_frame(&mut stream)
        } else {
            read_first_frame(&stream, HELLO_WAIT)
        };
        let Ok((header, payload)) = frame else {
            return;
        };
        if !supported(header.version) {
            let reply = Response::error(
                ErrorCode::Version,
                format!(
                    "the module speaks protocol 1 to {PROTOCOL_VERSION}, the request is version {}",
                    header.version
                ),
            );
            let _ = std::io::Write::write_all(&mut stream, &reply.to_frame(header.kind, header.id));
            return;
        }
        let reply = match Request::decode(header.kind, &payload) {
            Err(e) => Response::error(ErrorCode::BadRequest, e.to_string()),
            Ok(r) if r.since() > header.version => Response::error(
                ErrorCode::Unsupported,
                format!(
                    "this request needs protocol {}, the frame is version {}",
                    r.since(),
                    header.version
                ),
            ),
            Ok(Request::Hello { token, client }) => {
                if !config.token.is_empty() && token != config.token {
                    log(&format!("refused {client}: wrong token"));
                    Response::error(ErrorCode::Denied, "wrong token")
                } else {
                    greeted = true;
                    let (ok, text) = match edition_state() {
                        Ok(()) => (true, doctor_toolkit_live::edition::NAME.to_owned()),
                        Err(e) => (false, e),
                    };
                    Response::Hello(Hello {
                        protocol: PROTOCOL_VERSION,
                        module: MODULE_VERSION.to_owned(),
                        edition_ok: ok,
                        edition: text,
                        writes: config.writes,
                    })
                }
            }
            Ok(_) if !greeted => Response::error(ErrorCode::Denied, "send Hello first"),
            Ok(request) => match answer(request, config, header.version, &stream) {
                Some(r) => r,
                None => return,
            },
        };
        let kind = if header.kind == 0 {
            kind::HELLO
        } else {
            header.kind
        };
        if std::io::Write::write_all(
            &mut stream,
            &reply.to_frame_of(header.version, kind, header.id),
        )
        .is_err()
        {
            return;
        }
    }
}

/// Whether the client closed its side (it gave up waiting).
fn hung_up(stream: &TcpStream) -> bool {
    if stream.set_nonblocking(true).is_err() {
        return true;
    }
    let gone = match stream.peek(&mut [0u8; 1]) {
        Ok(n) => n == 0,
        Err(e) => e.kind() != std::io::ErrorKind::WouldBlock,
    };
    stream.set_nonblocking(false).is_err() || gone
}

/// The answer to `request`, or `None` when the client went away before the
/// main thread came round: then the request is not carried out.
fn answer(request: Request, config: &Config, version: u16, stream: &TcpStream) -> Option<Response> {
    if let Some(r) = answer_here(&request, config, version) {
        return Some(r);
    }
    let (tx, rx) = sync_channel(1);
    let claim = Arc::new(Claim::default());
    let job = Job {
        request,
        claim: Arc::clone(&claim),
        reply: tx,
    };
    if !submit(job) {
        return Some(Response::error(
            ErrorCode::Failed,
            "the job queue is closed",
        ));
    }
    let deadline = Instant::now() + MAIN_THREAD_WAIT;
    loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(r) => return Some(r),
            Err(RecvTimeoutError::Disconnected) => {
                return Some(Response::error(ErrorCode::Failed, "the module failed"));
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        let gone = hung_up(stream);
        if !gone && Instant::now() < deadline {
            continue;
        }
        if claim.give_up() {
            if gone {
                return None;
            }
            return Some(Response::error(
                ErrorCode::Timeout,
                "the game's main loop did not come round (paused, minimised or loading); nothing was done",
            ));
        }
        // The main thread is at it.
        return Some(rx.recv_timeout(ANSWER_WAIT).unwrap_or_else(|_| {
            Response::error(
                ErrorCode::Timeout,
                "the game began the request and has not finished it: look what became of it before asking again",
            )
        }));
    }
}

/// Answers that need no main thread, and refusals.
fn answer_here(request: &Request, config: &Config, version: u16) -> Option<Response> {
    if let Err(e) = edition_state() {
        return Some(Response::error(ErrorCode::Edition, e));
    }
    if request.writes() && !config.writes {
        return Some(Response::error(
            ErrorCode::Denied,
            "writes are switched off in doctor_live.cfg",
        ));
    }
    // Replies from the snapshot of the last frame.
    Some(match request {
        Request::Status => match snapshot() {
            Some(s) => Response::Status(s.status()),
            None => Response::error(
                ErrorCode::NotReady,
                format!("no frame of the main loop yet ({} so far)", frames()),
            ),
        },
        Request::Player => Response::Player(snapshot().and_then(|s| s.player)),
        Request::Camera => Response::Camera(snapshot().and_then(|s| s.camera)),
        // The journal is answered from its ring at once.
        Request::Events { after, kinds, max } => {
            let kinds = doctor_toolkit_live::journal::mask::for_version(*kinds, version);
            Response::Events(crate::journal::events(*after, kinds, *max))
        }
        // Debugging: state the hooks read (stage 35).
        Request::Break { rules, hold_s } => crate::debug::set_rules(rules.clone(), *hold_s),
        Request::Control(c) => crate::debug::control(*c),
        Request::Debug => Response::Debug(crate::debug::debug_state()),
        Request::SetCamera { camera } => crate::debug::set_camera(*camera),
        // The files the game opens (stage 46): counters of the hooks.
        Request::Files => Response::Files(crate::files::state()),
        // The streams composed from resource patches (stage 100), and a
        // record of the game's table of resources: checked reads.
        Request::Resources => Response::Resources(crate::resources::state()),
        Request::Resource { ids } => Response::Resource(crate::resources::loaded(*ids)),
        // The journal of edits of the world (stage 47) is the module's own.
        Request::ObjectEdits => crate::edit::edits(),
        Request::ObjectForget { guid } => crate::edit::forget(*guid),
        // The profile (stage 58): counters of the hooks, read here; the
        // sampler runs on this thread too.
        Request::Profile {
            reset,
            memory,
            sample_ms,
        } => crate::profile::answer(*reset, *memory, *sample_ms),
        _ => return None,
    })
}
