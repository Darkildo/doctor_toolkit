//! Evidence about streaming, independent of geometry. A saved set is an
//! editor scenario, never proof that two streams cannot coexist in game.
use crate::level::ZoneSet;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loading {
    SameStream,
    Prerequisite,
    SharedSet,
    DifferentSets,
    Unknown,
}

#[derive(Default)]
pub(super) struct Scenarios {
    pub parents: HashMap<String, Vec<String>>,
    pub sets: Vec<ZoneSet>,
}

impl Scenarios {
    fn needs(&self, stream: &str, dependency: &str) -> bool {
        let mut seen = HashSet::new();
        let mut queue = vec![stream];
        while let Some(name) = queue.pop() {
            if name == dependency {
                return true;
            }
            if seen.insert(name)
                && let Some(parents) = self.parents.get(name)
            {
                queue.extend(parents.iter().map(String::as_str));
            }
        }
        false
    }

    pub(super) fn check(&self, a: &str, b: &str) -> Loading {
        if a == b {
            return Loading::SameStream;
        }
        if self.needs(a, b) || self.needs(b, a) {
            return Loading::Prerequisite;
        }
        let (mut first, mut second) = (false, false);
        for set in &self.sets {
            let has = |target| set.streams.iter().any(|name| name == target);
            let (left, right) = (has(a), has(b));
            if left && right {
                return Loading::SharedSet;
            }
            first |= left;
            second |= right;
        }
        if first && second {
            Loading::DifferentSets
        } else {
            Loading::Unknown
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_scenarios_do_not_prove_exclusion_and_toc_cycles_terminate() {
        let mut data = Scenarios::default();
        for name in ["a", "b"] {
            data.sets.push(ZoneSet {
                name: name.to_string(),
                streams: vec![name.into()],
            });
        }
        assert_eq!(data.check("a", "b"), Loading::DifferentSets);
        data.sets[0].streams.push("b".into());
        assert_eq!(data.check("a", "b"), Loading::SharedSet);
        data.parents.insert("a".into(), vec!["c".into()]);
        data.parents
            .insert("c".into(), vec!["b".into(), "a".into()]);
        assert_eq!(data.check("a", "b"), Loading::Prerequisite);
        assert_eq!(data.check("a", "d"), Loading::Unknown);
    }
}
