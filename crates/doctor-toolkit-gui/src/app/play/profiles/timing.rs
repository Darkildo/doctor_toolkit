//! One F5 attempt crosses the UI thread, multiple worker tasks and finally
//! the process monitor. A failed or cancelled task has no return value, so
//! keep the completed measurements separately until its callback runs.
use crate::app::shell::{Notes, Phase};
use doctor_toolkit::work::{self, IoBytes};
use doctor_toolkit_mods::i18n::{tr, trf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default, Clone)]
pub(in crate::app) struct Timing {
    started: Option<Instant>,
    waiting: Option<Instant>,
    samples: Arc<Mutex<Vec<Sample>>>,
}

struct Sample {
    phase: Phase,
    elapsed: Duration,
    bytes: IoBytes,
}

impl Timing {
    pub(super) fn start() -> Self {
        Self {
            started: Some(Instant::now()),
            ..Default::default()
        }
    }

    pub(super) fn preparing(&self) -> bool {
        self.started.is_some() && self.waiting.is_none()
    }

    /// Keep the caller's Work, including its cancellation flag. The
    /// synchronous save step on the UI thread needs a work of its own.
    pub(in crate::app) fn measure<T>(&self, phase: Phase, task: impl FnOnce() -> T) -> T {
        if !self.preparing() {
            return task();
        }
        let work = work::current().unwrap_or_default();
        let before = work.io_bytes();
        let start = Instant::now();
        let value = work.run(task);
        self.samples.lock().unwrap().push(Sample {
            phase,
            elapsed: start.elapsed(),
            bytes: work.io_bytes().since(before),
        });
        value
    }

    pub(in crate::app) fn flush(&self, notes: &mut Notes) {
        for sample in self.samples.lock().unwrap().drain(..) {
            let io = sample.bytes;
            notes.metric(
                sample.phase,
                trf(
                    "f5.step",
                    &[
                        ("ms", &sample.elapsed.as_millis()),
                        ("read", &io.read),
                        ("checked", &io.checked),
                        ("written", &io.written),
                    ],
                ),
            );
        }
    }

    pub(super) fn last_phase(&self) -> Phase {
        self.samples
            .lock()
            .unwrap()
            .last()
            .map_or(Phase::Prepare, |s| s.phase)
    }

    fn total(&self, notes: &mut Notes, phase: Phase, text: &str) {
        if let Some(start) = self.started {
            notes.metric(
                phase,
                trf(
                    "f5.total",
                    &[("state", &text), ("ms", &start.elapsed().as_millis())],
                ),
            );
        }
    }

    pub(super) fn ready(&self, notes: &mut Notes) {
        self.flush(notes);
        self.total(notes, Phase::Prepare, tr("f5.ready"));
    }

    pub(super) fn wait(&mut self, notes: &mut Notes) {
        self.flush(notes);
        if self.started.is_some() {
            self.waiting = Some(Instant::now());
        }
    }

    pub(in crate::app) fn stop(&mut self, notes: &mut Notes, phase: Phase, cancelled: bool) {
        if self.started.is_some() {
            self.flush(notes);
            self.total(
                notes,
                phase,
                tr(if cancelled {
                    "f5.cancelled"
                } else {
                    "f5.stopped"
                }),
            );
            *self = Self::default();
        }
    }

    pub(in crate::app::play) fn observed(&mut self, notes: &mut Notes, running: bool) {
        if let Some(since) = self.waiting.take() {
            notes.metric(
                Phase::Wait,
                trf("f5.wait", &[("ms", &since.elapsed().as_millis())]),
            );
            self.total(
                notes,
                Phase::Wait,
                tr(if running { "f5.running" } else { "f5.unseen" }),
            );
            *self = Self::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doctor_toolkit::work::Work;

    #[test]
    fn cancelled_work_keeps_counts_and_finished_runs_do_not_leak() {
        let mut notes = Notes::default();
        let mut clock = Timing::start();
        let task = Work::new();
        task.run(|| {
            clock.measure(Phase::Prepare, || {
                work::read_bytes(8);
                work::written_bytes(8);
            });
            let failed = clock.measure(Phase::Apply, || {
                work::checked_bytes(3);
                task.cancel();
                work::check()
            });
            assert!(failed.is_err());
        });
        let phase = clock.last_phase();
        assert!(phase == Phase::Apply);
        {
            let data = clock.samples.lock().unwrap();
            assert_eq!(data[0].bytes.written, 8);
            assert_eq!(
                data[1].bytes,
                IoBytes {
                    checked: 3,
                    ..Default::default()
                }
            );
        }
        clock.stop(&mut notes, phase, true);
        assert_eq!(notes.entries.len(), 3);
        assert!(
            notes
                .entries
                .back()
                .unwrap()
                .text
                .contains(tr("f5.cancelled"))
        );
        clock.measure(Phase::Launch, || ());
        clock.observed(&mut notes, true);
        clock.flush(&mut notes);
        assert_eq!(notes.entries.len(), 3);
    }

    #[test]
    fn process_observation_is_separate_from_requesting_launch_and_logged_once() {
        for running in [true, false] {
            let mut notes = Notes::default();
            let mut clock = Timing::start();
            clock.ready(&mut notes);
            clock.wait(&mut notes);
            assert_eq!(notes.entries.len(), 1);
            assert!(notes.entries[0].text.contains(tr("f5.ready")));
            clock.observed(&mut notes, running);
            clock.observed(&mut notes, !running);
            assert_eq!(notes.entries.len(), 3);
            assert!(notes.entries[2].text.contains(tr(if running {
                "f5.running"
            } else {
                "f5.unseen"
            })));
        }
    }
}
