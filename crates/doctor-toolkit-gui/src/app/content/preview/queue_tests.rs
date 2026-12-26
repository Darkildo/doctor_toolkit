use super::*;

fn tile(i: u32) -> PreviewJob {
    PreviewJob {
        id: PreviewId {
            key: ResourceKey {
                stream: "gf2/page".into(),
                type_id: TYPE_TG4H,
                ids: [i; 4],
            },
            version: None,
        },
        kind: Kind::Texture,
        at: None,
    }
}

#[test]
fn scrolling_replaces_waiting_requests_and_cancels_only_hidden_work() {
    let dir = tempfile::tempdir().unwrap();
    doctor_toolkit::testing::write_game(dir.path()).unwrap();
    let game = Arc::new(GameInstance::open(dir.path()).unwrap());
    let index = Arc::new(game.build_index(|_| {}).0);
    let mut service = Previews::new(&egui::Context::default());
    service.set_source(game, index, None);
    // Take jobs ourselves to simulate a slow renderer deterministically.
    service.workers = 4;
    for i in 0..MAX_WAITING as u32 + 20 {
        service.get(&tile(i), false);
    }
    let focus = tile(9);
    service.get(&focus, true);
    service.get(&focus, true);
    service.end_frame();
    let (active, generation) = {
        let mut queue = lock(&service.shared.queue);
        assert_eq!(queue.waiting.len(), MAX_WAITING);
        assert_eq!(queue.waiting.front().unwrap().job.id, focus.id);
        let work: Vec<_> = (0..MAX_IN_FLIGHT).map(|_| queue.next().unwrap()).collect();
        assert_eq!(queue.running.len(), MAX_IN_FLIGHT);
        assert!(queue.next().is_none());
        (work, queue.generation)
    };
    let next = tile(9000);
    service.get(&focus, false);
    service.get(&next, false);
    service.end_frame();
    assert_eq!(service.entries.len(), 2);
    assert!(!active[0].1.is_cancelled());
    for (old, work) in &active[1..] {
        assert!(work.is_cancelled());
        service
            .tx
            .send(Done {
                generation,
                id: old.job.id.clone(),
                result: Err("obsolete".into()),
                edits: 1,
                elapsed: Duration::ZERO,
            })
            .unwrap();
    }
    service.get(&focus, false);
    service.get(&next, false);
    service.end_frame();
    assert_eq!(service.stats.failed, 0);
    {
        let mut queue = lock(&service.shared.queue);
        assert_eq!(queue.running.len(), 1);
        assert_eq!(queue.waiting.len(), 1);
        assert_eq!(queue.next().unwrap().0.job.id, next.id);
    }
    service.files_changed();
    assert!(active[0].1.is_cancelled());
    assert!(!service.busy());
    assert!(service.entries.is_empty());
}

#[test]
fn failed_entries_are_bounded_and_retry_only_resets_the_requested_version() {
    let mut service = Previews::new(&egui::Context::default());
    for i in 0..MAX_ENTRIES as u32 + 8 {
        let job = tile(i);
        service.entries.insert(
            job.id,
            Entry {
                state: State::Failed("bad".into()),
                bytes: 0,
                used: 0,
                look: 0,
                edits: 0,
            },
        );
    }
    service.end_frame();
    assert_eq!(service.entries.len(), MAX_ENTRIES);
    let failed: Vec<_> = service
        .entries
        .keys()
        .take(2)
        .map(|id| tile(id.key.ids[0]))
        .collect();
    service.retry(&failed[0]);
    service.retry(&failed[0]);
    assert!(matches!(service.get(&failed[0], false), Shown::Pending));
    assert!(service.failed(&failed[1]));
    assert_eq!(service.wanted.len(), 1);
}
