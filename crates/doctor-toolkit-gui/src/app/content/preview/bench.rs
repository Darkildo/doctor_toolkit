//! Exercise the real preview workers and egui uploads, one visible screen
//! at a time. This test never writes to the game or the user's cache.
use super::super::tests::stream_jobs;
use super::*;

fn peak_kib() -> Option<u64> {
    let data = std::fs::read_to_string("/proc/self/status").ok()?;
    data.lines()
        .find_map(|s| s.strip_prefix("VmHWM:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

#[test]
#[ignore = "reads EARS_GF2_DIR and requires a GPU"]
fn preview_screens_on_installation() {
    let Some(dir) = std::env::var_os("EARS_GF2_DIR") else {
        eprintln!("EARS_GF2_DIR is not set");
        return;
    };
    let stream = std::env::var("PREVIEW_BENCH_STREAM")
        .unwrap_or_else(|_| "gf2/globalfolder/characters/allcharacters".into());
    let game = Arc::new(GameInstance::open(&dir).unwrap());
    let index = Arc::new(game.build_index(|_| {}).0);
    let jobs = stream_jobs(&game, &stream);
    assert!(!jobs.is_empty());
    let passes = std::env::var("PREVIEW_BENCH_PASSES")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1);
    let gpu = crate::render::GpuContext::headless().expect("preview GPU");
    for pass in 1..=passes {
        let dir = tempfile::tempdir().unwrap();
        for phase in ["cold", "warm"] {
            let ctx = egui::Context::default();
            let mut previews = Previews::new(&ctx);
            previews.set_cache_root(Some(dir.path().into()));
            previews.set_gpu(Some(gpu.clone()));
            previews.set_source(game.clone(), index.clone(), None);
            let mut peak = 0;
            let mut ready = 0;
            let mut failed = 0;
            let start = Instant::now();
            let mut times = Vec::new();
            for screen in jobs.chunks(36) {
                let page = Instant::now();
                loop {
                    assert!(
                        page.elapsed() < Duration::from_secs(120),
                        "stalled preview screen"
                    );
                    let mut done = 0;
                    let mut errors = 0;
                    let mut output = ctx.run_ui(Default::default(), |_| {
                        done = 0;
                        errors = 0;
                        for job in screen {
                            match previews.get(job, false) {
                                Shown::Ready(_) => done += 1,
                                Shown::Failed(_) => errors += 1,
                                Shown::Pending => (),
                            }
                        }
                    });
                    output.textures_delta.clear();
                    previews.end_frame();
                    peak = peak.max(previews.memory());
                    if done + errors == screen.len() {
                        ready += done;
                        failed += errors;
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(8));
                }
                times.push(page.elapsed().as_millis());
                if times.len() == 1 {
                    eprintln!(
                        "preview {phase} pass={pass} first_screen_ms={} tiles={} failed={failed}",
                        times[0],
                        screen.len()
                    );
                }
            }
            times.sort_unstable();
            eprintln!(
                "preview {phase} pass={pass} ready={ready} failed={failed} total_ms={} screen_p50_ms={} screen_p95_ms={} thumbnails_peak_kib={} process_peak_kib={:?} cache_hits={}",
                start.elapsed().as_millis(),
                times[times.len() / 2],
                times[(times.len() - 1) * 95 / 100],
                peak >> 10,
                peak_kib(),
                previews.stats.from_disk
            );
            assert_eq!(ready + failed, jobs.len());
            assert!(peak <= MEMORY_BUDGET);
        }
    }
}
