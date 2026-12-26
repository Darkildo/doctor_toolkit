//! One step from any number of placements. An edge belongs to a concrete
//! placement, not to the digest of the bytes shared by its aliases.
use super::{GameIndex, RecordId, Ref, ResourceKey, harvest};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Coverage {
    pub unreadable_streams: usize,
    pub unreadable_records: usize,
    /// Records of formats for which we cannot inspect outgoing links.
    pub unscanned_records: usize,
    /// References with no matching record, counted once per source/field.
    pub unresolved: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dependency<'a> {
    /// This end belongs to the selected set.
    pub placement: RecordId,
    /// The other end, absent for an unresolved outgoing reference.
    pub other: Option<RecordId>,
    pub incoming: bool,
    pub reference: &'a Ref,
}

#[derive(Default, Debug)]
pub struct Dependencies<'a> {
    /// Edges shared by two selected endpoints are included in each
    /// direction so both the incoming and outgoing filters are accurate.
    pub links: Vec<Dependency<'a>>,
    pub missing: Vec<ResourceKey>,
}

impl GameIndex {
    /// Compare the base index with the streams currently on disk (or the
    /// immutable hashes of a snapshot). A workspace view isn't a base.
    pub fn matches_game(&self, game: &crate::game::GameInstance) -> bool {
        !self.workspace_view
            && self.root == game.root()
            && self.chunks.len() == game.streams().len()
            && self.chunks.iter().enumerate().all(|(i, chunk)| {
                chunk.rel_path == game.streams()[i].rel_path
                    && chunk.stamp == super::Stamp::for_stream(game, i).unwrap_or_default()
            })
    }

    /// A lower bound on unknown dependencies. Even a readable format
    /// might contain fields the parser doesn't yet recognise.
    pub fn dependency_coverage(&self) -> Coverage {
        let mut result = Coverage::default();
        for chunk in &self.chunks {
            result.unreadable_streams += usize::from(chunk.error.is_some());
            for record in &chunk.records {
                if record.error.is_some() {
                    result.unreadable_records += 1;
                } else if !harvest::scans_links(record.header.type_id) {
                    result.unscanned_records += 1;
                }
            }
        }
        result.unresolved = self.links.resolved.iter().filter(|v| v.is_empty()).count();
        result
    }

    /// Keep each field and placement even in a cycle or when two aliases
    /// resolve to the same target. Repeated input keys are inspected once.
    pub fn dependencies<'a>(
        &self,
        keys: impl IntoIterator<Item = &'a ResourceKey>,
    ) -> Dependencies<'_> {
        let mut result = Dependencies::default();
        let mut seen = BTreeSet::new();
        for key in keys {
            if !seen.insert(key) {
                continue;
            }
            let mut found = false;
            for &id in self
                .links
                .by_key
                .get(&(key.type_id, key.ids))
                .into_iter()
                .flatten()
            {
                if self.stream_name(self.stream_of(id)) != key.stream {
                    continue;
                }
                found = true;
                for (reference, targets) in self.uses(id) {
                    let outgoing = |other| Dependency {
                        placement: id,
                        incoming: false,
                        other,
                        reference,
                    };
                    if targets.is_empty() {
                        result.links.push(outgoing(None));
                    } else {
                        result
                            .links
                            .extend(targets.iter().map(|&target| outgoing(Some(target))));
                    }
                }
                for &(source, field) in self.used_by(id) {
                    result.links.push(Dependency {
                        placement: id,
                        incoming: true,
                        other: Some(source),
                        reference: &self.record(source).refs[field as usize],
                    });
                }
            }
            if !found {
                result.missing.push(key.clone());
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::navigation::{Record, Target, index::Chunk};

    fn record(id: u32, links: &[u32]) -> Record {
        let mut record = Record::default();
        record.header.ids = [id; 4];
        record.header.type_id = 42;
        record.refs = links
            .iter()
            .map(|&target| Ref {
                target: Target::Resource {
                    type_id: 42,
                    id: target,
                },
                label: format!("id{target}"),
            })
            .collect();
        record
    }

    #[test]
    fn cycles_aliases_missing_keys_and_unsupported_types_stay_visible() {
        let mut index = GameIndex {
            stream_names: vec!["a".into(), "b".into(), "damaged".into()],
            chunks: vec![
                Chunk {
                    records: vec![record(1, &[2, 999]), record(2, &[1])],
                    ..Default::default()
                },
                Chunk {
                    records: vec![
                        record(1, &[2, 999]),
                        Record {
                            error: Some("bad".into()),
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                },
                Chunk {
                    error: Some("bad".into()),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        index.link();
        let a = index.key(RecordId(0));
        let b = index.key(RecordId(2));
        let absent = ResourceKey {
            stream: "gone".into(),
            ..a.clone()
        };
        let paths = index.dependencies([&a, &b, &a, &absent]);
        assert_eq!(paths.missing, [absent]);
        assert_eq!(paths.links.len(), 5);
        assert_eq!(paths.links.iter().filter(|e| e.incoming).count(), 1);
        assert_eq!(paths.links.iter().filter(|e| e.other.is_none()).count(), 2);
        assert_eq!(
            paths
                .links
                .iter()
                .filter(|e| e.placement == RecordId(2))
                .count(),
            2
        );
        assert_eq!(
            index.dependency_coverage(),
            Coverage {
                unreadable_streams: 1,
                unreadable_records: 1,
                unscanned_records: 3,
                unresolved: 2
            }
        );
    }
}
