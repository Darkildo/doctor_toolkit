//! Shared opt-in diagnostic window. All requests run on a worker; no thread
//! waits for the network when closing the application.
use crate::i18n::{tr, trf};
use doctor_toolkit::crash::{
    self, CrashReport,
    delivery::{self, CrashEvent, Queue},
};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone)]
enum Local {
    Game(Box<CrashReport>),
    Panic(PathBuf),
}

impl Local {
    fn path(&self) -> &Path {
        match self {
            Self::Game(r) => &r.path,
            Self::Panic(p) => p,
        }
    }

    fn preview(&self, names: bool) -> Result<CrashEvent, String> {
        match self {
            Self::Game(r) => delivery::game_event(r, names).map_err(|e| e.to_string()),
            Self::Panic(path) => {
                let meta = path.symlink_metadata().map_err(|e| e.to_string())?;
                if !meta.is_file() || meta.len() > 128 * 1024 {
                    return Err(tr("share.invalid").into());
                }
                let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
                let e: CrashEvent = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                if !matches!(e.source.as_str(), "editor" | "mods")
                    || e.code != "panic"
                    || e.validate().is_err()
                    || !e.mods.is_empty()
                    || !e.plugins.is_empty()
                {
                    return Err(tr("share.invalid").into());
                }
                Ok(e)
            }
        }
    }
}

fn local_reports(root: Option<&Path>) -> Vec<Local> {
    let mut reports = Vec::new();
    if let Some(dir) = doctor_toolkit::report::panic_summary::inbox()
        && let Ok(entries) = std::fs::read_dir(dir)
    {
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("panic-") && n.ends_with(".json"))
            {
                reports.push(Local::Panic(path));
            }
        }
    }
    if let Some(root) = root {
        reports.extend(
            crash::reports(root)
                .into_iter()
                // What is offered is the whole report.
                .filter(|r| !r.is_being_written())
                .map(|r| Local::Game(Box::new(r))),
        );
    }
    reports.sort_by_cached_key(|r| {
        std::cmp::Reverse(r.path().metadata().and_then(|m| m.modified()).ok())
    });
    reports
}

struct Preview {
    local: Local,
    key: String,
    event: CrashEvent,
    names: bool,
    receipt: Option<i64>,
    pending: bool,
}

impl Preview {
    fn load(q: &Queue, local: Local, key: String) -> Result<Self, String> {
        let queued = q.queued_event(&key).map_err(|e| e.to_string())?;
        let pending = queued.is_some();
        let mut event = match queued {
            Some(e) => e,
            None => local.preview(false)?,
        };
        let receipt = q.receipt(&key).map_err(|e| e.to_string())?.map(|r| {
            event.event_id = r.event_id;
            r.group_id
        });
        Ok(Self {
            local,
            key,
            event,
            names: false,
            receipt,
            pending,
        })
    }
}

struct Inbox {
    reports: Vec<Local>,
    offer: Option<Preview>,
}

#[derive(Default)]
pub struct Sharing {
    open: bool,
    /// The window opened by itself to offer a report.
    offered: bool,
    initialized: bool,
    root: Option<PathBuf>,
    last: Option<PathBuf>,
    reports: Vec<Local>,
    selected: Option<Preview>,
    automatic: bool,
    pending: usize,
    notice: String,
    retry: Option<Instant>,
    worker: Option<Receiver<Result<delivery::Flush, String>>>,
    rescan: bool,
    scanning: Option<Receiver<Result<Inbox, String>>>,
}

impl Sharing {
    pub fn button(&mut self, ui: &mut egui::Ui) {
        if ui.button(tr("share.title")).clicked() {
            self.open = true;
            self.rescan = true;
        }
    }

    pub fn show_report(&mut self, report: &CrashReport) {
        self.open = true;
        self.select(Local::Game(Box::new(report.clone())));
    }

    fn select(&mut self, local: Local) {
        self.notice.clear();
        self.selected = None;
        let result = (|| {
            let q = Queue::open().map_err(|e| e.to_string())?;
            let key = delivery::report_key(local.path()).map_err(|e| e.to_string())?;
            Preview::load(&q, local, key)
        })();
        match result {
            Ok(p) => self.selected = Some(p),
            Err(error) => self.notice = error,
        }
    }

    fn refresh(&mut self, q: &Queue) -> doctor_toolkit::Result<()> {
        let s = q.status()?;
        self.automatic = s.automatic;
        self.pending = s.pending;
        self.retry = if self.pending == 0 {
            None
        } else {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let delay = s.next_retry.unwrap_or(now).saturating_sub(now).min(86400);
            Instant::now().checked_add(Duration::from_secs(delay))
        };
        if let Some(p) = &mut self.selected {
            p.receipt = q.receipt(&p.key)?.map(|r| {
                p.event.event_id = r.event_id;
                r.group_id
            });
            p.pending = q.pending(&p.key)?;
            if p.pending
                && let Some(event) = q.queued_event(&p.key)?
            {
                p.event = event;
            }
        }
        Ok(())
    }

    fn scan(root: Option<&Path>) -> doctor_toolkit::Result<Inbox> {
        let reports = local_reports(root);
        let q = Queue::open()?;
        let mut offer = None;
        if delivery::endpoint().is_some() {
            let automatic = q.status()?.automatic;
            for local in &reports {
                let Ok(key) = delivery::report_key(local.path()) else {
                    continue;
                };
                if q.reviewed(&key)? {
                    continue;
                }
                if automatic {
                    if let Ok(event) = local.preview(false) {
                        if q.status()?.pending >= delivery::MAX_PENDING {
                            break;
                        }
                        q.enqueue(&key, event, true)?;
                    }
                } else {
                    offer = Preview::load(&q, local.clone(), key).ok();
                    if offer.is_some() {
                        break;
                    }
                }
            }
        }
        Ok(Inbox { reports, offer })
    }

    fn discover(&mut self, ctx: &egui::Context, running: bool) {
        if self.rescan && !running && self.scanning.is_none() {
            self.rescan = false;
            if self.open || delivery::endpoint().is_some() {
                let (tx, rx) = mpsc::channel();
                let ctx = ctx.clone();
                let root = self.root.clone();
                if std::thread::Builder::new()
                    .name("report-inbox".into())
                    .spawn(move || {
                        let _ = tx.send(Self::scan(root.as_deref()).map_err(|e| e.to_string()));
                        ctx.request_repaint();
                    })
                    .is_ok()
                {
                    self.scanning = Some(rx);
                } else {
                    self.notice = tr("share.failure").into();
                }
            }
        }
        let Some(rx) = &self.scanning else { return };
        let result = match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(tr("share.failure").into()),
            Ok(r) => r,
        };
        self.scanning = None;
        match result {
            Err(e) => self.notice = e,
            Ok(inbox) => {
                self.reports = inbox.reports;
                if let Err(e) = Queue::open().and_then(|q| self.refresh(&q)) {
                    self.notice = e.to_string();
                    return;
                }
                if !self.automatic
                    && !self.open
                    && let Some(p) = inbox.offer
                {
                    self.selected = Some(p);
                    self.open = true;
                    self.offered = true;
                }
            }
        }
        if self.rescan {
            ctx.request_repaint();
        }
    }

    fn flush(&mut self, ctx: &egui::Context) {
        if self.worker.is_some() || delivery::endpoint().is_none() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let started = std::thread::Builder::new()
            .name("diagnostics".into())
            .spawn(move || {
                let _ = tx.send(
                    Queue::open()
                        .and_then(|q| q.flush())
                        .map_err(|e| e.to_string()),
                );
                ctx.request_repaint();
            });
        self.retry = None;
        if started.is_ok() {
            self.worker = Some(rx);
        } else {
            self.notice = tr("share.failure").into();
        }
    }

    /// The caller supplies the last local report already known to its watcher.
    /// No file scan on ordinary frames, no network on a timer with an empty queue.
    pub fn update(
        &mut self,
        ctx: &egui::Context,
        root: Option<&Path>,
        last: Option<&Path>,
        running: bool,
    ) {
        if !self.initialized || self.root.as_deref() != root || self.last.as_deref() != last {
            if self.root.as_deref() != root {
                self.selected = None;
                self.scanning = None;
                self.reports.clear();
                self.notice.clear();
            }
            self.initialized = true;
            self.root = root.map(Path::to_owned);
            self.last = last.map(Path::to_owned);
            self.rescan = true;
        }
        self.discover(ctx, running);
        if let Some(rx) = &self.worker {
            let done = match rx.try_recv() {
                Ok(r) => Some(r),
                Err(mpsc::TryRecvError::Disconnected) => Some(Err(tr("share.failure").into())),
                _ => None,
            };
            if let Some(result) = done {
                self.worker = None;
                self.notice = match result {
                    Ok(r) => trf(
                        "share.done",
                        &[
                            ("sent", &r.sent),
                            ("pending", &r.pending),
                            ("failed", &r.failed),
                        ],
                    ),
                    Err(e) => e,
                };
                if let Err(e) = Queue::open().and_then(|q| self.refresh(&q)) {
                    self.notice = e.to_string();
                } else if self.retry.is_some_and(|t| t <= Instant::now()) {
                    // Another GUI may hold the dispatch lock, or a request arrived mid-batch.
                    self.retry = Some(Instant::now() + Duration::from_secs(2));
                }
            }
        }
        if let Some(retry) = self.retry
            && self.worker.is_none()
            && delivery::endpoint().is_some()
        {
            if retry <= Instant::now() {
                self.flush(ctx);
            } else {
                ctx.request_repaint_after(retry.saturating_duration_since(Instant::now()));
            }
        }
        if self.open {
            self.window(ctx);
        }
    }

    fn window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        egui::Window::new(tr("share.title"))
            .open(&mut open)
            .default_width(560.0)
            .vscroll(true)
            .show(ctx, |ui| {
                let endpoint = delivery::endpoint();
                ui.label(tr("share.scope"));
                if let Some(url) = &endpoint {
                    ui.monospace(url);
                } else {
                    ui.colored_label(crate::theme::status(ui, crate::WARN), tr("share.offline"));
                }
                let mut automatic = self.automatic;
                ui.add_enabled_ui(endpoint.is_some() || automatic, |ui| {
                    if ui.checkbox(&mut automatic, tr("share.auto")).changed()
                        && let Err(e) = Queue::open().and_then(|q| {
                            q.set_automatic(automatic)?;
                            self.refresh(&q)
                        })
                    {
                        self.notice = e.to_string();
                    }
                });
                ui.weak(tr("share.auto_hint"));
                ui.separator();
                let mut pick = None;
                egui::ScrollArea::vertical()
                    .id_salt("local reports")
                    .max_height(105.0)
                    .show(ui, |ui| {
                        for local in &self.reports {
                            let chosen = self
                                .selected
                                .as_ref()
                                .is_some_and(|p| p.local.path() == local.path());
                            let label = local
                                .path()
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy();
                            if ui.selectable_label(chosen, label.as_ref()).clicked() {
                                pick = Some(local.clone());
                            }
                        }
                    });
                if let Some(local) = pick {
                    self.select(local);
                }
                if let Some(p) = &mut self.selected {
                    ui.separator();
                    ui.strong(tr("share.preview"));
                    if matches!(p.local, Local::Game(_)) && !p.pending && p.receipt.is_none() {
                        let mut names = p.names;
                        if ui.checkbox(&mut names, tr("share.names")).changed() {
                            match p.local.preview(names) {
                                Ok(mut event) => {
                                    event.event_id.clone_from(&p.event.event_id);
                                    p.event = event;
                                    p.names = names;
                                }
                                Err(e) => self.notice = e,
                            }
                        }
                    }
                    let data = serde_json::to_string_pretty(&p.event).unwrap_or_default();
                    egui::ScrollArea::both()
                        .id_salt("outgoing")
                        .max_height(190.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(egui::RichText::new(&data).monospace().small())
                                    .selectable(true),
                            );
                        });
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(tr("share.copy")).clicked() {
                            ctx.copy_text(data.clone());
                        }
                        if ui.button(tr("share.save")).clicked()
                            && let Some(path) = rfd::FileDialog::new()
                                .add_filter("JSON", &["json"])
                                .set_file_name(format!("summary-{}.json", p.event.event_id))
                                .save_file()
                        {
                            use std::io::Write;
                            self.notice = match std::fs::File::create_new(&path)
                                .and_then(|mut file| file.write_all(data.as_bytes()))
                            {
                                Ok(()) => tr("share.saved").into(),
                                Err(e) => e.to_string(),
                            };
                        }
                    });
                    if let Some(id) = p.receipt {
                        ui.label(trf("share.received", &[("id", &id)]));
                    } else if !p.pending {
                        let mut sent = false;
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_enabled(
                                    endpoint.is_some(),
                                    egui::Button::new(tr("share.send")),
                                )
                                .clicked()
                            {
                                match Queue::open()
                                    .and_then(|q| q.enqueue(&p.key, p.event.clone(), false))
                                {
                                    Ok(new) => {
                                        sent = new;
                                        p.pending = new;
                                        self.rescan |= !new;
                                        ctx.request_repaint();
                                    }
                                    Err(e) => self.notice = e.to_string(),
                                }
                            }
                            if ui.button(tr("share.local")).clicked() {
                                match Queue::open().and_then(|q| q.dismiss(&p.key)) {
                                    Ok(()) => self.open = false,
                                    Err(e) => self.notice = e.to_string(),
                                }
                            }
                        });
                        if sent {
                            self.pending += 1;
                            self.retry = Some(Instant::now());
                            ctx.request_repaint();
                        }
                    }
                } else {
                    ui.weak(tr("share.pick"));
                }
                if self.worker.is_some() || self.scanning.is_some() {
                    ui.spinner();
                }
                if self.pending > 0 {
                    ui.label(trf("share.pending", &[("count", &self.pending)]));
                }
                if !self.notice.is_empty() {
                    ui.label(&self.notice);
                }
            });
        self.open &= open;
        if !self.open && std::mem::take(&mut self.offered) {
            // Closed: do not ask about the same reports at every start. They
            // stay in the list and can be sent from it.
            let keys: Vec<_> = self
                .reports
                .iter()
                .filter_map(|r| delivery::report_key(r.path()).ok())
                .collect();
            if let Err(e) = Queue::open().and_then(|q| q.put_off(&keys)) {
                self.notice = e.to_string();
            }
        }
    }
}
