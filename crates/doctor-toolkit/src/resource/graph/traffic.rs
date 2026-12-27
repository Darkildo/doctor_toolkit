//! Change ordinary traffic permissions on an explicit sequence of local
//! road links. Do not edit a property instance shared with unrelated links.
use super::{Graph, NO_PROPERTIES, PropertyValue, graph_flags, road::link_props};
use crate::{Error, Result};
use std::collections::BTreeSet;

impl Graph {
    /// Allow through traffic along the route, optionally also spawning.
    /// No new links. Validate on a copy so a missing return edge records nothing.
    pub fn permit_traffic(&mut self, route: &[u16], both_ways: bool, spawn: bool) -> Result<usize> {
        if self.flags & graph_flags::VEHICULAR == 0 || route.len() < 2 {
            return Err(Error::InvalidArgument(
                "traffic needs a vehicle graph and at least two nodes".into(),
            ));
        }
        let mut edges = BTreeSet::new();
        for pair in route.windows(2) {
            edges.insert((pair[0], pair[1]));
            if both_ways {
                edges.insert((pair[1], pair[0]));
            }
        }
        let mut copy = self.clone();
        let mut changed = 0;
        for (from, to) in edges {
            let link = copy
                .nodes
                .get_mut(from as usize)
                .and_then(|n| n.links.iter_mut().find(|e| e.to == to))
                .ok_or_else(|| {
                    Error::InvalidArgument(format!("missing street link {from} → {to}"))
                })?;
            let Some(i) = link.properties else {
                continue;
            };
            let invalid =
                || Error::InvalidArgument(format!("unexpected road properties at {from} → {to}"));
            let mut props = copy
                .property_instances
                .get(i as usize)
                .ok_or_else(invalid)?
                .clone();
            let set = copy
                .property_sets
                .get(props.set as usize)
                .ok_or_else(invalid)?;
            for (field, v) in set.fields.iter().zip(&mut props.values) {
                let mask = match field.name.0 {
                    link_props::NO_TRAFFIC => 0,
                    link_props::NO_SPAWN if spawn => !1,
                    _ => continue,
                };
                let PropertyValue::UInt(value) = v else {
                    return Err(invalid());
                };
                *value &= mask;
            }
            if copy.property_instances[i as usize] == props {
                continue;
            }
            let index = match copy.property_instances.iter().position(|p| p == &props) {
                Some(index) => index,
                None => {
                    if copy.property_instances.len() >= NO_PROPERTIES as usize {
                        return Err(Error::InvalidArgument("too many property instances".into()));
                    }
                    copy.property_instances.push(props);
                    copy.property_instances.len() - 1
                }
            };
            link.properties = Some(index as u16);
            changed += 1;
        }
        *self = copy;
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::{graph::road::RoadKind, simgroup::Guid};
    #[test]
    fn permission_keeps_spawn_chases_and_shared_streets_independent() {
        let mut g = Graph::new(Guid([4; 16]), graph_flags::VEHICULAR);
        for x in [0., 12., 24.] {
            g.add_node([x, 0., 0.], 0.5).unwrap();
        }
        let kind = RoadKind {
            lanes: 2,
            speed: 14.,
            no_traffic: true,
            no_chase: true,
            no_spawn: true,
        };
        let props = g.road_properties(kind).unwrap();
        for (a, b) in [(0, 1), (1, 0), (1, 2)] {
            g.add_link(a, b, 0).unwrap();
            g.nodes[a].links.last_mut().unwrap().properties = props;
        }
        let before = g.clone();
        assert!(g.permit_traffic(&[0, 1, 2], true, true).is_err());
        assert_eq!(g, before);
        assert_eq!(g.permit_traffic(&[0, 1], true, false).unwrap(), 2);
        let pass = g
            .road_properties(RoadKind {
                no_traffic: false,
                ..kind
            })
            .unwrap();
        assert_eq!(g.nodes[0].links[0].properties, pass);
        assert_eq!(g.nodes[1].links[0].properties, pass);
        assert_eq!(g.nodes[1].links[1].properties, props);
        assert_eq!(g.permit_traffic(&[0, 1], false, true).unwrap(), 1);
        let spawn = g
            .road_properties(RoadKind {
                no_traffic: false,
                no_spawn: false,
                ..kind
            })
            .unwrap();
        assert_eq!(g.nodes[0].links[0].properties, spawn);
        assert_eq!(g.nodes[1].links[0].properties, pass);
        assert_eq!(g.permit_traffic(&[0, 1], false, true).unwrap(), 0);
    }
}
