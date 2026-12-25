use super::*;

fn bar(start_ms: u32, duration_ms: u32, text: &str) -> Bar {
    Bar {
        line: 0,
        start_ms,
        duration_ms,
        texts: BTreeMap::from([("en".to_owned(), text.to_owned())]),
    }
}

fn scale(voice: Option<f64>, bars: Vec<Bar>, answer: Option<f32>) -> Scale {
    Scale {
        title: "line".into(),
        origin: match answer {
            Some(_) => Origin::Choice {
                dialogue: "d".into(),
                node: 0,
            },
            None => Origin::Scene { entry: "a".into() },
        },
        voice,
        bars,
        answer,
        borders: true,
        problems: Vec::new(),
    }
    .judge()
}

fn names(s: &Scale) -> Vec<&'static str> {
    s.problems.iter().map(|p| p.parts().0).collect()
}

#[test]
fn what_does_not_fit_is_told() {
    let long = "word ".repeat(22); // 109 letters: 4 s to read
    let fits = scale(
        Some(6.0),
        vec![bar(0, 1000, "Hey."), bar(1000, 4500, &long)],
        None,
    );
    assert!(fits.problems.is_empty(), "{:?}", fits.problems);
    assert!((fits.length() - 6.0).abs() < 1e-9);

    let fast = scale(Some(6.0), vec![bar(0, 2000, &long)], None);
    assert_eq!(names(&fast), ["too_fast"]);
    let text = fast.problems[0].text();
    assert!(text.contains("shown for 2.0 s and needs 4.0 s"), "{text}");

    let past = scale(Some(2.0), vec![bar(1500, 1000, "Hey.")], None);
    assert_eq!(names(&past), ["past_end"]);
    let both = scale(
        Some(9.0),
        vec![bar(0, 2000, "One."), bar(1500, 1000, "Two.")],
        None,
    );
    assert_eq!(names(&both), ["overlap"]);
    // The time to answer is for all the answers together.
    let answers = vec![bar(0, 6000, &long), bar(0, 6000, &long)];
    assert!(names(&scale(None, answers.clone(), Some(12.0))).is_empty());
    assert_eq!(names(&scale(None, answers, Some(6.0))), ["short_answer"]);
}

#[test]
fn the_texts_of_problems_have_no_places_left() {
    let all = [
        Problem::TooFast {
            bar: 0,
            language: "en".into(),
            has: 1.0,
            needs: 2.0,
        },
        Problem::PastEnd { bar: 0, by: 1.0 },
        Problem::Overlap { bar: 0, by: 1.0 },
        Problem::ShortAnswer {
            language: "en".into(),
            has: 1.0,
            needs: 2.0,
        },
        Problem::LongerThanGame { now: 2.0, was: 1.0 },
        Problem::PastScene { by: 1.0 },
    ];
    let names: Vec<&str> = all.iter().map(|p| p.parts().0).collect();
    assert_eq!(names, Problem::NAMES);
    for p in &all {
        assert!(!p.text().contains('{'), "{}", p.text());
    }
}

#[test]
fn a_wave_has_the_peaks_of_its_parts() {
    let mut pcm = vec![0i16; 2000];
    pcm[1500] = -16384; // the second channel does not matter: frame 750
    let w = wave_of(&pcm, 2, 4);
    assert_eq!(w, [0.0, 0.0, 0.0, 0.5]);
    assert_eq!(wave_of(&pcm[..4], 2, 100).len(), 2);
    assert!(wave_of(&[], 1, 10).is_empty());
}

#[test]
fn a_speech_file_has_no_borders_to_move() {
    let o = Origin::Speech { entry: "x".into() };
    assert!(!o.has_borders());
    assert!(Origin::Movie { movie: "x".into() }.has_borders());
}

/// The game keeps its own rules: few of its lines are told.
#[test]
fn the_lines_of_the_game_fit() {
    let Ok(root) = std::env::var("EARS_GF2_DIR") else {
        return;
    };
    let game = GameInstance::open(&root).unwrap();
    let index = game.build_index(|_| ()).0;
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::create(dir.path().join("ws"), &game).unwrap();
    let told = std::cell::RefCell::new(BTreeMap::<&'static str, usize>::new());
    let shown = std::cell::RefCell::new(Vec::new());
    let count = |s: &Scale| {
        for p in &s.problems {
            shown
                .borrow_mut()
                .push(format!("{}: {}", s.title, p.text()));
            *told.borrow_mut().entry(p.parts().0).or_default() += 1;
        }
        s.bars.len()
    };
    // Speech files of one voice in every language.
    let files = crate::sound::archive_sounds(game.root(), Some("\\d_mob3")).unwrap();
    let (mut lines, mut texts) = (0, 0);
    for f in files.iter().step_by(4) {
        let s = of_speech(&game, &ws, &f.name).unwrap();
        lines += 1;
        texts += count(&s);
    }
    println!(
        "speech: {lines} files, {texts} with texts, {:?}",
        told.borrow()
    );
    assert!(lines > 50);
    let entry = &files[0].name;
    let snu = ws
        .current_file(&game, &FileKey::archive_entry(entry))
        .unwrap();
    let w = wave(&snu, 200).unwrap();
    assert_eq!(w.len(), 200);
    assert!(w.iter().any(|v| *v > 0.05) && w.iter().all(|v| *v <= 1.0));

    let catalog = Catalog::build(&game, &|_, _| ()).unwrap();
    let languages = Languages::load(&game, &ws, &index).unwrap();
    let (mut said, mut choices, mut timed) = (0, 0, 0);
    for d in &catalog.dialogues {
        let tree = dialogue::load(&game, Some(&ws), d).unwrap();
        for (_, s) in of_dialogue(&catalog, &game, &ws, &languages, d, &tree) {
            count(&s);
            match s.origin {
                Origin::Speech { .. } => said += 1,
                _ => choices += 1,
            }
            timed += usize::from(s.answer.is_some());
        }
    }
    println!(
        "dialogues: {said} lines, {choices} choices, {timed} timed, {:?}",
        told.borrow()
    );
    assert!(said > 500 && choices > 50);
    // The rules are those of the game: almost nothing of it breaks them.
    let bad: usize = told.borrow().values().sum();
    assert!(bad * 100 <= said, "{bad}: {:#?}", shown.borrow());
}
