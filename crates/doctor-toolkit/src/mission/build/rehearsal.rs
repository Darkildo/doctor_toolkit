//! Play the objects of an unrecorded mission. No game files or workspace
//! handles are required. The actual Item template is immaterial to messages.
use std::collections::HashMap;

use super::*;
use crate::logic_graph::run::{Input, Model, Run, RunInput, RunOptions, Stop, Switch, Until, What};
use crate::logic_graph::scope::LoadedGroup;

/// Replayable inputs for the script debugger.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Trial {
    /// Ring linked phones once while their goal is on screen.
    pub calls: bool,
    /// Lose the venue halfway through a defence, then recapture it.
    pub retake: bool,
    /// Simulated response time per objective.
    pub wait: u16,
    /// Bit n selects the alternate message of zero-based goal n.
    pub branches: u8,
    /// Simulate the death signal after the hostage appears.
    pub hostage_dead: bool,
    /// The player reaches extraction but the recruit never arrives.
    pub left_behind: bool,
}

/// A journal of the actual messages sent by the generated SimGroup.
/// External inputs are assumptions, not proof of NPC or map availability.
pub struct Rehearsal {
    pub messages: Vec<(f64, String)>,
    pub reached: bool,
    pub failed: bool,
    /// The last objective reached, one-based. Zero means the start stalled.
    pub goal: usize,
}

fn simulator(spec: &MissionSpec) -> Result<Run> {
    let checked = plan(spec)?;
    load_run(spec, checked, HashMap::new(), Vec::new())
}

fn load_run(
    spec: &MissionSpec,
    checked: Plan,
    mut entries: HashMap<u32, u32>,
    mut variables: Vec<(String, i32)>,
) -> Result<Run> {
    let (done, state) = variable_hashes(spec, &|_| false)?;
    let guids: Vec<_> = (1..=checked.planned.len())
        .map(|n| Guid((n as u128).to_be_bytes()))
        .collect();
    let mut group = SimGroup::empty();
    for (n, item) in checked.planned.iter().enumerate() {
        if item.make == Make::New {
            write_object(
                &mut group,
                item,
                guids[n],
                &guids,
                None,
                spec.rescue.as_ref().map(|_| Guid([255; 16])),
            )?;
        }
    }
    variables.extend(checked.variables.into_iter().map(|name| (name, 0)));
    entries.insert(done, string_id(&spec.done_variable()));
    entries.insert(state, string_id(&spec.state_variable()));
    Ok(Run::new(
        RunInput {
            groups: vec![LoadedGroup {
                location: Location {
                    stream: 0,
                    resource: 0,
                },
                stream: spec.level.clone(),
                group,
            }],
            chunks: HashMap::new(),
            variables,
            entries,
            around: Vec::new(),
        },
        RunOptions {
            lua: false,
            ..Default::default()
        },
    ))
}

fn entrances(run: &Run) -> impl Iterator<Item = Input> + '_ {
    run.actors()
        .iter()
        .enumerate()
        .filter(|(_, a)| {
            matches!(
                a.model,
                Model::Trigger {
                    switch: Switch::On,
                    ..
                }
            )
        })
        .map(|(n, _)| Input::Enter(format!("#{n}")))
}

fn advance(run: &mut Run, input: Option<Input>, seconds: f64) -> Result<()> {
    let now = run.time();
    if let Some(input) = input {
        run.schedule(now, input);
    }
    if matches!(run.run(Until::Time(now + seconds), 20000), Stop::Limit) {
        return Err(bad("mission rehearsal reached the event limit"));
    }
    Ok(())
}

pub fn rehearse(spec: &MissionSpec, trial: Trial) -> Result<Rehearsal> {
    let mut run = simulator(spec)?;
    let sent = |run: &Run, name: &str| {
        run.journal().iter().any(
            |e| matches!(&e.what, What::Send{message,..} if message.eq_ignore_ascii_case(name)),
        )
    };
    let failed = |run: &Run| sent(run, &spec.message("fail"));
    let delay = match spec.start {
        Start::Load { delay } => f64::from(delay),
        _ => 2.0,
    };
    advance(&mut run, Some(Input::Load), delay + 0.01)?;
    let start = match &spec.start {
        Start::Signal(s) => Some(Input::Message(s.message.clone())),
        Start::Place(_) => entrances(&run).next(),
        Start::Load { .. } => None,
    };
    let extra = if matches!(spec.start, Start::Signal(_)) {
        1.0
    } else {
        0.0
    };
    advance(&mut run, start, 2.1 + extra)?;
    let mut goal = 0;
    let mut next = Some(1);
    while let Some(number) = next {
        let n = number - 1;
        let g = &spec.goals[n];
        next = spec.successor(number);
        if failed(&run) || !sent(&run, &goal_shown(spec, n)) {
            break;
        }
        goal = n + 1;
        if trial.calls {
            for call in g.waves.iter().filter_map(|w| w.call.as_ref()) {
                advance(&mut run, Some(Input::Message(call.clone())), 0.0)?;
            }
        }
        advance(&mut run, None, f64::from(trial.wait))?;
        if failed(&run) {
            break;
        }
        if trial.branches & (1 << n) != 0
            && let Some(route) = spec.alternative(number)
            && let Some(message) = &route.when
        {
            advance(&mut run, Some(Input::Message(message.clone())), 0.6)?;
            next = Some(route.to);
            continue;
        }
        match &g.kind {
            GoalKind::Reach(_) => {
                let mut triggers = entrances(&run);
                let input = triggers.next();
                let host = triggers.next();
                drop(triggers);
                advance(&mut run, input, 0.6)?;
                if n == 2
                    && spec
                        .rescue
                        .as_ref()
                        .and_then(|r| r.bank.as_ref())
                        .is_some_and(|b| b.escort)
                {
                    if trial.left_behind {
                        if let Some(timeout) = spec.fail.as_ref().and_then(|f| f.time_limit) {
                            advance(&mut run, None, f64::from(timeout) + 1.)?;
                        }
                    } else {
                        advance(&mut run, host, 0.6)?;
                    }
                }
                if let Some(rescue) = &spec.rescue
                    && n == 0
                    && !failed(&run)
                {
                    if rescue.bank.is_none() && sent(&run, &rescue.unlock()) {
                        advance(&mut run, Some(Input::Message(spec.message("opened"))), 0.7)?;
                    }
                    if sent(&run, &spec.message("request")) && !failed(&run) {
                        advance(
                            &mut run,
                            Some(Input::Message(spec.message("host_spawned"))),
                            0.1,
                        )?;
                        if trial.hostage_dead {
                            advance(&mut run, Some(Input::Message(spec.message("dead"))), 1.2)?;
                        }
                    }
                }
            }
            GoalKind::Signal { signal, .. } => {
                advance(&mut run, Some(Input::Message(signal.message.clone())), 0.6)?
            }
            GoalKind::Own { venue, family, .. } => {
                advance(&mut run, Some(Input::Owner(*venue, family.clone())), 0.6)?
            }
            GoalKind::Hold {
                venue,
                family,
                seconds,
                ..
            } => {
                let duration = f64::from(*seconds);
                let capture = Input::Owner(*venue, family.clone());
                if run.owner(*venue) != Some(string_id(family.trim())) {
                    advance(&mut run, Some(capture.clone()), 0.0)?;
                }
                if trial.retake {
                    advance(&mut run, None, duration / 2.0)?;
                    advance(
                        &mut run,
                        Some(Input::Owner(*venue, "other".into())),
                        duration,
                    )?;
                    advance(&mut run, Some(capture), 0.0)?;
                }
                advance(&mut run, None, duration + 0.6)?;
            }
        }
    }
    let reached = sent(&run, &spec.message("reached"));
    if reached {
        advance(&mut run, None, 5.0)?;
    }
    Ok(Rehearsal {
        messages: run
            .journal()
            .iter()
            .filter_map(|entry| match &entry.what {
                What::Send { message, .. } => Some((entry.time, message.clone())),
                _ => None,
            })
            .collect(),
        reached,
        failed: failed(&run),
        goal,
    })
}

#[test]
fn saved_prerequisite_unlocks_a_job_once() {
    let mut spec = MissionSpec::example(false);
    spec.checkpoint = None;
    spec.start = Start::Place(super::super::Place::at([0.; 3]));
    let previous = "previous_done";
    let key = 0xacbc1234;
    let (done, state) = variable_hashes(&spec, &|_| false).unwrap();
    let load = |first, second| {
        let mut checked = plan(&spec).unwrap();
        checked.planned = planned_after(&spec, done, state, Some(key)).unwrap();
        checked.variables.retain(|v| v != &spec.done_variable());
        let mut run = load_run(
            &spec,
            checked,
            HashMap::from([(key, string_id(previous))]),
            vec![(previous.to_owned(), first), (spec.done_variable(), second)],
        )
        .unwrap();
        advance(&mut run, Some(Input::Load), 3.).unwrap();
        run
    };
    let mut locked = load(0, 0);
    assert_eq!(entrances(&locked).count(), 0);
    advance(
        &mut locked,
        Some(Input::Message(spec.message("unlock"))),
        1.,
    )
    .unwrap();
    assert_eq!(entrances(&locked).count(), 0);
    advance(
        &mut locked,
        Some(Input::Variable(previous.to_owned(), 1)),
        0.,
    )
    .unwrap();
    advance(
        &mut locked,
        Some(Input::Message(spec.message("unlock"))),
        1.,
    )
    .unwrap();
    assert_eq!(entrances(&locked).count(), 1);
    assert_eq!(entrances(&load(1, 0)).count(), 1);
    assert_eq!(entrances(&load(1, 1)).count(), 0);
}

#[test]
fn reloading_a_half_captured_market_pays_once_and_unblocks_the_bank() {
    use crate::level::city::{Project, campaign::Campaign};
    let project = Project::brooklyn().unwrap();
    let spec = Campaign::brooklyn()
        .unwrap()
        .preview(&project)
        .unwrap()
        .missions
        .remove(0);
    let load = |done| {
        let mut run = simulator(&spec).unwrap();
        advance(
            &mut run,
            Some(Input::Variable(spec.done_variable(), done)),
            0.,
        )
        .unwrap();
        advance(&mut run, Some(Input::Load), 3.).unwrap();
        run
    };
    let take =
        |run: &mut Run, id| advance(run, Some(Input::Owner(id, "corleone".into())), 2.).unwrap();
    let count = |run: &Run, what: &str| {
        run.journal()
            .iter()
            .filter(|e| matches!(&e.what, What::Send{message,..} if message ==what))
            .count()
    };
    let mut run = load(0);
    take(&mut run, 710);
    let place = entrances(&run).next().unwrap();
    advance(&mut run, Some(place.clone()), 4.).unwrap();
    assert_eq!(count(&run, "bkmarket_goal2"), 1);
    assert_eq!(count(&run, "bkmarket_reached"), 0);
    take(&mut run, 711);
    advance(&mut run, None, 6.).unwrap();
    assert_eq!(count(&run, "bkmarket_reached"), 1);
    assert_eq!(count(&run, "bkvault_unlock"), 1);
    advance(&mut run, Some(place.clone()), 5.).unwrap();
    take(&mut run, 710);
    take(&mut run, 711);
    assert_eq!(count(&run, "bkmarket_reached"), 1);
    let mut already_owned = load(0);
    take(&mut already_owned, 710);
    take(&mut already_owned, 711);
    // 2 s to start, 0.5 s between goals and 5 s before the next offer.
    advance(&mut already_owned, Some(place.clone()), 8.).unwrap();
    assert_eq!(count(&already_owned, "bkmarket_reached"), 1);
    assert_eq!(count(&already_owned, "bkvault_unlock"), 1);
    // The objective and the marker have `show` before `hide`: the other way
    // round they stay on the screen.
    let at = |run: &Run, what: &str| {
        run.journal()
            .iter()
            .find(|e| matches!(&e.what, What::Send{message,..} if message == what))
            .map(|e| e.time)
            .unwrap()
    };
    for n in 0..2 {
        let (show, hide) = (goal_shown(&spec, n), format!("bkmarket_hide{}", n + 1));
        assert!(at(&already_owned, &show) + 0.04 < at(&already_owned, &hide));
    }
    let mut saved = load(1);
    take(&mut saved, 710);
    take(&mut saved, 711);
    advance(&mut saved, Some(place), 5.).unwrap();
    assert_eq!(count(&saved, "bkmarket_reached"), 0);
    assert_eq!(entrances(&saved).count(), 0);
}

#[test]
fn a_venue_the_player_has_already_brings_no_wave() {
    let mut spec = MissionSpec::example(false);
    spec.checkpoint = None;
    spec.start = Start::Load { delay: 1. };
    let wave = spec
        .goals
        .iter()
        .flat_map(|g| &g.waves)
        .find(|w| w.call.is_none())
        .cloned()
        .unwrap_or_else(|| super::super::Wave {
            call: None,
            filter: "11111111111111111111111111111111".into(),
            posts: vec![[1.; 3]],
        });
    let mut goal = spec.goals[0].clone();
    goal.kind = GoalKind::Own {
        venue: 710,
        family: "corleone".into(),
        marker: None,
    };
    goal.waves = vec![wave];
    goal.on_complete = None;
    spec.goals = vec![goal];
    spec.routes.clear();
    let requests = |owned: bool| {
        let mut run = simulator(&spec).unwrap();
        if owned {
            advance(&mut run, Some(Input::Owner(710, "corleone".into())), 0.1).unwrap();
        }
        advance(&mut run, Some(Input::Load), 5.).unwrap();
        let request = spec.message("wave1_1");
        run.journal()
            .iter()
            .filter(|e| matches!(&e.what, What::Send{message,..} if *message == request))
            .count()
    };
    assert_eq!((requests(false), requests(true)), (1, 0));
}
