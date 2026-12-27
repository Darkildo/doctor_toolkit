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
    let variables = checked
        .variables
        .into_iter()
        .map(|name| (name, 0))
        .collect();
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
            entries: HashMap::from([
                (done, string_id(&spec.done_variable())),
                (state, string_id(&spec.state_variable())),
            ]),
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
