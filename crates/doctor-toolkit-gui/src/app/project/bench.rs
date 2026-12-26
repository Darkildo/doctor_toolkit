//! How long the Project panel holds the window with a big project; part of
//! `tools/baseline.sh`, not of the tests:
//!
//! ```text
//! cargo test -p doctor-toolkit-gui project_panel_baseline -- --ignored --nocapture
//! ```

use std::path::Path;
use std::time::{Duration, Instant};

use doctor_toolkit::project::cache;
use doctor_toolkit::project::manifest::{Entry, Kind, SourceManifest};
use doctor_toolkit::workspace::{ResourceKey, store};

use crate::app::shell_tests::fixture;

/// Entries of one stream folder.
const FOLDER: usize = 200;

/// Adds `count` raw entries to the project in `root`; every 50th was changed
/// since.
pub(super) fn add_entries(root: &Path, count: usize) {
    for first in (0..count).step_by(FOLDER) {
        let stream = format!("gf2/bench/{:05}", first / FOLDER);
        let dir = root.join("src").join(format!("{stream}.str"));
        std::fs::create_dir_all(&dir).unwrap();
        let mut manifest = SourceManifest::new(Some(stream.clone()));
        for i in first..count.min(first + FOLDER) {
            let file = format!("resource_{i:06}.bin");
            let data = i.to_le_bytes();
            std::fs::write(dir.join(&file), data).unwrap();
            let sha = match i % 50 {
                0 => "0".repeat(64),
                _ => store::sha256_hex(&data),
            };
            let id = i as u32 + 1;
            manifest.resources.push(Entry {
                name: format!("resource_{i:06}"),
                kind: Kind::Raw,
                type_tag: "bnk".into(),
                ids: format!("0x{id:08x}"),
                policy: "-".into(),
                exported: cache::digest(&[(&file, &sha)], None),
                files: vec![file],
                keys: vec![ResourceKey {
                    stream: stream.clone(),
                    type_id: doctor_toolkit::hash::sdbm(b"bnk"),
                    ids: [id; 4],
                }],
                base: None,
                template: Vec::new(),
                outputs: Vec::new(),
                storage: Vec::new(),
                added: Vec::new(),
            });
        }
        let path = dir.join(doctor_toolkit::project::manifest::STREAM_MANIFEST);
        manifest.write(&path).unwrap();
    }
}

#[test]
#[ignore = "a measurement"]
fn project_panel_baseline() {
    let passes = std::env::var("PROJECT_BENCH_PASSES")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1);
    let only = std::env::var("PROJECT_BENCH_ENTRIES")
        .ok()
        .and_then(|v| v.parse::<usize>().ok());
    for count in [1_000, 10_000, 100_000]
        .into_iter()
        .filter(|n| only.is_none_or(|m| m == *n))
    {
        let mut f = fixture(&format!("project-bench-{count}"));
        let ctx = f.ctx.clone();
        let root = f.base.join("Mod");
        f.app.new_document(&root, false, &ctx).unwrap();
        add_entries(&root, count);
        // The window waits for nothing here, as in the editor.
        f.app.tasks.in_background = true;
        for pass in 1..=passes {
            f.app.project = Default::default();
            println!("baseline project_pass entries={count} {pass}");
            let mut first = None;
            let started = Instant::now();
            f.app.project_open(root.clone());
            let opened = started.elapsed();
            // The window for five seconds, as when somebody looks at the panel.
            let mut frames: Vec<Duration> = Vec::new();
            let mut ready = Duration::ZERO;
            let mut warm = None;
            let mut warm_ready = None;
            // Until the entries are there, and five seconds of them.
            while warm_ready.is_none() || started.elapsed() < ready + Duration::from_secs(5) {
                assert!(started.elapsed() < Duration::from_secs(120));
                let frame = Instant::now();
                // The first pass builds the file manifest and hash cache. Ask
                // the same reader for a second pass after the UI has settled.
                if warm.is_none()
                    && !ready.is_zero()
                    && started.elapsed() >= ready + Duration::from_secs(1)
                {
                    warm = Some((frames.len(), frame));
                    f.app.project_refresh(&ctx);
                }
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| f.app.project_pane(ui));
                output.textures_delta.clear();
                frames.push(frame.elapsed());
                if first.is_none()
                    && let Some(entry) = f
                        .app
                        .project
                        .state
                        .known
                        .as_ref()
                        .and_then(|k| k.status.entries.first())
                {
                    let id = entry.id.clone();
                    f.app.project_reveal_entry(&id);
                    assert_eq!(f.app.project.selected.as_ref(), Some(&id));
                    first = Some(started.elapsed());
                }
                let known = f.app.project.state.known.as_ref();
                if ready.is_zero()
                    && known.is_some_and(|k| !k.partial && k.status.entries.len() == count)
                {
                    ready = started.elapsed();
                }
                if let Some((_, at)) = warm
                    && warm_ready.is_none()
                    && !f.app.project.state.looking()
                {
                    warm_ready = Some(at.elapsed());
                }
                std::thread::sleep(Duration::from_millis(16).saturating_sub(frame.elapsed()));
            }
            let ms = |d: Duration| d.as_secs_f64() * 1000.0;
            let (cold, cached) = frames.split_at_mut(warm.unwrap().0);
            for (phase, times) in [("cold", cold), ("warm", cached)] {
                times.sort_unstable();
                for (p, value) in [
                    ("p50", times[times.len() / 2]),
                    ("p95", times[(times.len() - 1) * 95 / 100]),
                    ("max", *times.last().unwrap()),
                ] {
                    println!(
                        "baseline project_{phase}_frame_{p}_ms entries={count} {:.2}",
                        ms(value)
                    );
                }
            }
            println!(
                "baseline project_cached_scan_ms entries={count} {:.0}",
                ms(warm_ready.unwrap())
            );
            frames.sort();
            println!(
                "baseline project_first_action_ms entries={count} {:.1}",
                ms(first.unwrap())
            );
            println!("baseline project_shown_ms entries={count} {:.0}", ms(ready));
            println!("baseline project_open_ms entries={count} {:.1}", ms(opened));
            println!(
                "baseline project_frame_median_ms entries={count} {:.2}",
                ms(frames[frames.len() / 2])
            );
            println!(
                "baseline project_frame_max_ms entries={count} {:.1}",
                ms(*frames.last().unwrap())
            );
        }
    }
}
