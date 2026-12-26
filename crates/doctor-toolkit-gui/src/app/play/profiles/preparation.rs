//! Profile progress, including the hand-off from the worker to launch.
use super::*;

pub(super) enum Preparation {
    Checking,
    Copying(SpacePlan),
}

impl Panel {
    pub(super) fn progress(&self, ui: &mut egui::Ui, job: &crate::jobs::Job) {
        ui.horizontal_wrapped(|ui| {
            ui.spinner();
            if ui
                .add_enabled(job.can_cancel(), egui::Button::new(tr("wizard.cancel")))
                .clicked()
            {
                job.work.cancel();
            }
            ui.label(job.text());
        });
        if let Some(value) = job.fraction() {
            ui.add(egui::ProgressBar::new(value).show_percentage());
        }
        if let Some(Preparation::Copying(plan)) = &self.preparation {
            ui.separator();
            plan.ui(ui, &self.settings);
        }
    }
}

impl BrowserApp {
    /// Retain the plan while the heavy step runs and handle a cancellation
    /// that arrived between worker completion and dispatch on the UI thread.
    pub(super) fn profile_task<T: Send + 'static>(
        &mut self,
        step: Preparation,
        task: impl FnOnce() -> Result<T> + Send + 'static,
        then: impl FnOnce(&mut Self, Ended<T>) + Send + 'static,
    ) {
        let phase = match &step {
            Preparation::Checking => Phase::Check,
            Preparation::Copying(_) => Phase::Prepare,
        };
        let label = if phase == Phase::Check {
            tr("diagnostic.check")
        } else {
            tr("diagnostic.copy")
        };
        if let Some(panel) = &mut self.play.profiles {
            panel.review = None;
            panel.preparation = Some(step);
            panel.cancelled = false;
            panel.error = None;
        }
        self.log_step(phase, Level::Info, label.into());
        let started = self.run_task(
            label.into(),
            Touches::Nothing,
            move || task().map(|value| (value, doctor_toolkit::work::current())),
            move |app, result| {
                let ended = match result {
                    Ended::Done((_, Some(work))) if work.is_cancelled() => Ended::Cancelled,
                    Ended::Done((value, _)) => Ended::Done(value),
                    Ended::Cancelled => Ended::Cancelled,
                    Ended::Failed(error) => Ended::Failed(error),
                };
                if let Some(panel) = &mut app.play.profiles {
                    panel.preparation = None;
                    panel.cancelled = matches!(&ended, Ended::Cancelled);
                }
                then(app, ended);
            },
        );
        if !started {
            if let Some(panel) = &mut self.play.profiles {
                panel.preparation = None;
            }
            self.play.timing.stop(&mut self.notes, phase, false);
        }
    }
}
