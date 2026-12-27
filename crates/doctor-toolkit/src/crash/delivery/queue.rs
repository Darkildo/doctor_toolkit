//! A single atomic file under the user's state directory; never trust a
//! game's local reporting preferences or configuration to opt a player in.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::transport::{self, Outcome};
use super::{CrashEvent, Error, Receipt, Result, endpoint, game, invalid};

pub const MAX_PENDING: usize = 32;
const MAX_HISTORY: usize = 4096;
const MAX_ATTEMPTS: usize = 6;
const RETRY_DELAY: [u64; MAX_ATTEMPTS] = [60, 300, 1800, 7200, 21600, 86400];

#[derive(Debug, Clone)]
pub struct Queue {
    dir: PathBuf,
    destination: Option<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub automatic: bool,
    pub pending: usize,
    /// Earliest retry or initial attempt, in Unix seconds.
    pub next_retry: Option<u64>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Flush {
    pub sent: usize,
    pub pending: usize,
    pub failed: usize,
}

#[derive(Serialize, Deserialize)]
struct Job {
    key: String,
    event: CrashEvent,
    automatic: bool,
    attempts: usize,
    next_retry: u64,
}

#[derive(Serialize, Deserialize)]
struct Decision {
    key: String,
    receipt: Option<Receipt>,
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    destination: String,
    automatic_after: Option<String>,
    pending: Vec<Job>,
    history: Vec<Decision>,
}

impl State {
    fn remember(&mut self, key: String, receipt: Option<Receipt>) {
        self.history.retain(|d| d.key != key);
        self.history.push(Decision { key, receipt });
        if self.history.len() > MAX_HISTORY {
            self.history.remove(0);
            // Dropping old local keys must never re-enable sending old files.
            if self.automatic_after.is_some() {
                self.automatic_after = Some(crate::report::timestamp(SystemTime::now()));
            }
        }
    }

    fn acknowledged(&self, key: &str) -> Option<&Decision> {
        self.history.iter().find(|d| d.key == key)
    }

    fn pending(&self, key: &str) -> bool {
        self.pending.iter().any(|j| j.key == key)
    }

    fn eligible(&self, event: &CrashEvent) -> bool {
        self.automatic_after.as_ref().is_some_and(|after| {
            event.timestamp > *after
                && event.timestamp <= crate::report::timestamp(SystemTime::now())
        })
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Queue {
    pub fn open() -> Result<Self> {
        let home = crate::report::log_dir().ok_or_else(|| invalid("no user state directory"))?;
        Ok(Self {
            dir: home.join("delivery"),
            destination: endpoint(),
        })
    }

    fn lock_file(&self, name: &str) -> Result<File> {
        std::fs::create_dir_all(&self.dir).map_err(|e| Error::io(&self.dir, e))?;
        let path = self.dir.join(name);
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|e| Error::io(path, e))
    }

    // The state lock serializes short disk operations between applications.
    // The network worker holds a separate lock so consent changes never wait for HTTP.
    fn with_state<T>(
        &self,
        write: bool,
        action: impl FnOnce(&mut State) -> Result<T>,
    ) -> Result<T> {
        let lock = self.lock_file("state.lock")?;
        lock.lock().map_err(|e| Error::io(&self.dir, e))?;
        let path = self.dir.join("queue-v1.json");
        let mut state: State = match std::fs::read(&path) {
            // Nothing in a damaged file can be trusted, the grant least of
            // all: keep it aside and start without consent.
            Ok(raw) => match serde_json::from_slice(&raw) {
                Ok(state) => state,
                Err(_) => {
                    crate::atomic::rename(&path, &self.dir.join("queue-v1.damaged.json"))
                        .map_err(|e| Error::io(&path, e))?;
                    State::default()
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::default(),
            Err(e) => return Err(Error::io(&path, e)),
        };
        // Consent and outstanding requests are specific to the origin
        // shown when the player made the choice. Never retarget a report.
        // A build without a receiver shares this folder: it sends nothing,
        // and leaves both as the build that has one wrote them.
        if let Some(destination) = &self.destination
            && *destination != state.destination
        {
            state.destination.clone_from(destination);
            state.automatic_after = None;
            state.pending.clear();
        }
        let out = action(&mut state)?;
        if write {
            let bytes =
                serde_json::to_vec(&state).map_err(|_| invalid("invalid crash report queue"))?;
            crate::atomic::write(&path, &bytes)?;
        }
        Ok(out)
    }

    pub fn status(&self) -> Result<Status> {
        self.with_state(false, |s| {
            Ok(Status {
                automatic: s.automatic_after.is_some(),
                pending: s.pending.len(),
                next_retry: s.pending.iter().map(|j| j.next_retry).min(),
            })
        })
    }

    /// The switch applies only to future events. Disabling it cancels
    /// automatic retries and leaves explicitly requested submissions intact.
    pub fn set_automatic(&self, enabled: bool) -> Result<()> {
        self.with_state(true, |s| {
            if enabled {
                if self.destination.is_none() {
                    return Err(invalid("no crash receiver configured"));
                }
                s.automatic_after
                    .get_or_insert_with(|| crate::report::timestamp(SystemTime::now()));
            } else {
                s.automatic_after = None;
                s.pending.retain(|j| !j.automatic);
            }
            Ok(())
        })
    }

    pub fn reviewed(&self, key: &str) -> Result<bool> {
        self.with_state(false, |s| {
            Ok(s.pending(key) || s.acknowledged(key).is_some())
        })
    }

    /// The exact payload previously approved, including its original event id.
    pub fn queued_event(&self, key: &str) -> Result<Option<CrashEvent>> {
        self.with_state(false, |s| {
            Ok(s.pending
                .iter()
                .find(|job| job.key == key)
                .map(|job| job.event.clone()))
        })
    }

    pub fn pending(&self, key: &str) -> Result<bool> {
        self.with_state(false, |s| Ok(s.pending(key)))
    }

    pub fn receipt(&self, key: &str) -> Result<Option<Receipt>> {
        self.with_state(false, |s| {
            Ok(s.acknowledged(key).and_then(|d| d.receipt.clone()))
        })
    }

    /// Keep a local file, suppress future automatic offers or retries.
    /// A player can change their mind and submit manually later.
    pub fn dismiss(&self, key: &str) -> Result<()> {
        self.with_state(true, |s| {
            s.pending.retain(|j| j.key != key);
            if s.acknowledged(key).is_none() {
                s.remember(key.into(), None);
            }
            Ok(())
        })
    }

    /// The offer to send was closed without an answer: none of these reports
    /// is offered again. What already waits for delivery is left alone.
    pub fn put_off(&self, keys: &[String]) -> Result<()> {
        self.with_state(true, |s| {
            for key in keys {
                if !s.pending(key) && s.acknowledged(key).is_none() {
                    s.remember(key.clone(), None);
                }
            }
            Ok(())
        })
    }

    /// `automatic = false` means a **specific, explicit** send-once request.
    /// True requires a separate active grant and removes optional names.
    pub fn enqueue(&self, key: &str, mut event: CrashEvent, automatic: bool) -> Result<bool> {
        if automatic {
            game::redact(&mut event);
        }
        event.validate().map_err(invalid)?;
        self.with_state(true, |s| {
            if s.pending(key)
                || s.acknowledged(key)
                    .is_some_and(|d| automatic || d.receipt.is_some())
                || (automatic && !s.eligible(&event))
            {
                return Ok(false);
            }
            if self.destination.is_none() {
                return Err(invalid("no crash receiver configured"));
            }
            if s.pending.len() >= MAX_PENDING {
                return Err(invalid("crash report queue is full"));
            }
            s.pending.push(Job {
                key: key.to_owned(),
                event,
                automatic,
                attempts: 0,
                next_retry: now(),
            });
            Ok(true)
        })
    }

    /// Blocking. From a dedicated worker only. Retry dates and event ids
    /// survive an interrupted request, a lost receipt and an application restart.
    pub fn flush(&self) -> Result<Flush> {
        self.dispatch(transport::send)
    }

    fn dispatch(&self, mut send: impl FnMut(&str, &CrashEvent) -> Outcome) -> Result<Flush> {
        let worker = self.lock_file("worker.lock")?;
        match worker.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Ok(Flush {
                    pending: self.status()?.pending,
                    ..Default::default()
                });
            }
            Err(TryLockError::Error(e)) => return Err(Error::io(&self.dir, e)),
        }
        let mut out = Flush::default();
        let Some(endpoint) = &self.destination else {
            return Ok(out);
        };
        let keys: Vec<_> = self.with_state(false, |s| {
            Ok(s.pending
                .iter()
                .filter(|j| j.next_retry <= now())
                .map(|j| j.key.clone())
                .collect())
        })?;
        for key in keys {
            let event = self.with_state(true, |s| {
                let Some(i) = s
                    .pending
                    .iter()
                    .position(|j| j.key == key && j.next_retry <= now())
                else {
                    return Ok(None);
                };
                if s.pending[i].attempts >= MAX_ATTEMPTS
                    || (s.pending[i].automatic && s.automatic_after.is_none())
                {
                    s.pending.remove(i);
                    s.remember(key.clone(), None);
                    out.failed += 1;
                    return Ok(None);
                }
                let job = &mut s.pending[i];
                job.next_retry = now() + RETRY_DELAY[job.attempts];
                job.attempts += 1;
                if job.automatic {
                    game::redact(&mut job.event);
                }
                Ok(Some(job.event.clone()))
            })?;
            let Some(event) = event else {
                continue;
            };
            let result = send(endpoint, &event);
            self.with_state(true, |s| {
                let Some(i) = s
                    .pending
                    .iter()
                    .position(|j| j.key == key && j.event.event_id == event.event_id)
                else {
                    return Ok(());
                }; // Cancelled during the request.
                let receipt = match result {
                    Outcome::Accepted(receipt) => {
                        out.sent += 1;
                        Some(receipt)
                    }
                    Outcome::Retry if s.pending[i].attempts < MAX_ATTEMPTS => return Ok(()),
                    _ => {
                        out.failed += 1;
                        None
                    }
                };
                s.pending.remove(i);
                s.remember(key, receipt);
                Ok(())
            })?;
        }
        out.pending = self.status()?.pending;
        Ok(out)
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
