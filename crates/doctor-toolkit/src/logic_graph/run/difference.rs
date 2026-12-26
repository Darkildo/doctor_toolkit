//! Strict comparison of two deterministic simulations. Game traces keep
//! their own tolerance and inference rules in `versus`.

use super::{Entry, Took, What, Who};

/// Index in both ordered journals. Either side can have ended there.
/// Unknown reactions, manual assumptions and warnings in the compared
/// prefix prevent a conclusion about how the game should behave.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunComparison {
    pub first: Option<usize>,
    pub uncertain: bool,
}

fn same_actor(a: &Who, b: &Who) -> bool {
    match (&a.guid, &b.guid) {
        (Some(left), Some(right)) => left == right && a.class == b.class && a.kind == b.kind,
        _ => a == b,
    }
}

// Permit roundoff on JSON readback, not the game recorder's clock skew.
fn same_time(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9
}

fn same_event(a: &What, b: &What) -> bool {
    match (a, b) {
        (
            What::Send {
                from,
                hash,
                to,
                target,
                engine,
                depth,
                cause,
                ..
            },
            What::Send {
                from: f,
                hash: h,
                to: t,
                target: dst,
                engine: e,
                depth: d,
                cause: c,
                ..
            },
        ) => {
            hash == h
                && target == dst
                && engine == e
                && depth == d
                && cause == c
                && same_actor(from, f)
                && to.len() == t.len()
                && to.iter().zip(t).all(|(a, b)| same_actor(a, b))
        }
        (
            What::Schedule { from, message, due },
            What::Schedule {
                from: f,
                message: m,
                due: d,
            },
        ) => message == m && same_actor(from, f) && same_time(*due, *d),
        (
            What::Deliver {
                to,
                message,
                from,
                took,
                reaction,
                why,
            },
            What::Deliver {
                to: t,
                message: m,
                from: f,
                took: k,
                reaction: r,
                why: w,
            },
        ) => {
            same_actor(to, t)
                && same_actor(from, f)
                && message == m
                && took == k
                && reaction == r
                && why == w
        }
        (
            What::Variable {
                hash,
                old,
                value,
                by,
                ..
            },
            What::Variable {
                hash: h,
                old: o,
                value: v,
                by: b,
                ..
            },
        ) => hash == h && old == o && value == v && same_actor(by, b),
        _ => a == b,
    }
}

fn uncertain(entry: &Entry) -> bool {
    matches!(
        &entry.what,
        What::Warning { .. }
            | What::Deliver {
                took: Took::Partly | Took::Unknown | Took::Manual,
                ..
            }
    )
}

/// Compare events in delivery order, including scheduled time and target.
/// A changed order in the actor table alone is not a behaviour change.
pub fn compare_runs(expected: &[Entry], actual: &[Entry]) -> RunComparison {
    let mut result = RunComparison::default();
    for index in 0..expected.len().max(actual.len()) {
        let left = expected.get(index);
        let right = actual.get(index);
        result.uncertain |= left.is_some_and(uncertain) || right.is_some_and(uncertain);
        if !left
            .zip(right)
            .is_some_and(|(a, b)| same_time(a.time, b.time) && same_event(&a.what, &b.what))
        {
            result.first = Some(index);
            break;
        }
    }
    result
}

impl Entry {
    /// Object that can be inspected for this event. Actor numbers from a
    /// saved journal are local to its run. Resolve those by GUID only.
    pub fn subject(&self) -> Option<&Who> {
        match &self.what {
            What::Send { from, to, .. } if from.actor.is_none() && to.len() == 1 => to.first(),
            What::Send { from, .. } | What::Schedule { from, .. } => Some(from),
            What::Deliver { to, .. } => Some(to),
            What::Variable { by, .. } => Some(by),
            _ => None,
        }
    }
}
