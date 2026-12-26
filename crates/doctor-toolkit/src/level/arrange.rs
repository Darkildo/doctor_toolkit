//! Non-writing plan for a multi-object placement. Only the translation
//! column changes. Indices always refer to the caller's original selection.
use super::RowMatrix;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
    Z,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    Min(Axis),
    Center(Axis),
    Max(Axis),
    Distribute(Axis),
    Ground,
}

impl Rule {
    pub fn component(self) -> usize {
        match self {
            Self::Min(a) | Self::Center(a) | Self::Max(a) | Self::Distribute(a) => a as usize,
            Self::Ground => 1,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Item {
    pub matrix: Option<RowMatrix>,
    pub hidden: bool,
    pub locked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    Hidden,
    Locked,
    NoPlacement,
    NoGround,
    Unchanged,
}

impl Item {
    pub fn movable(&self) -> Result<RowMatrix, Skip> {
        if self.hidden {
            return Err(Skip::Hidden);
        }
        if self.locked {
            return Err(Skip::Locked);
        }
        self.matrix
            .filter(|m| m.iter().flatten().all(|n| n.is_finite()))
            .ok_or(Skip::NoPlacement)
    }
}

#[derive(Default, Debug)]
pub struct Plan {
    pub moved: Vec<(usize, RowMatrix)>,
    pub skipped: Vec<(usize, Skip)>,
}

/// Align to an extreme or midrange, or space out origins between the two
/// outer objects. For Ground, the caller supplies the new Y of each origin
/// after subtracting the height of the bottom of its placed mesh.
pub fn plan(
    items: &[Item],
    rule: Rule,
    mut ground: impl FnMut(usize, &RowMatrix) -> Option<f32>,
) -> Plan {
    let mut out = Plan::default();
    let mut movable = Vec::new();
    for (i, item) in items.iter().enumerate() {
        match item.movable() {
            Ok(m) => movable.push((i, m)),
            Err(why) => out.skipped.push((i, why)),
        }
    }
    if movable.is_empty() {
        return out;
    }
    let axis = rule.component();
    movable.sort_by(|(_, a), (_, b)| a[3][axis].total_cmp(&b[3][axis]));
    let last = movable.len() - 1;
    let low = movable[0].1[3][axis];
    let high = movable[last].1[3][axis];
    for (rank, (i, mut m)) in movable.into_iter().enumerate() {
        let value = match rule {
            Rule::Min(_) => low,
            Rule::Max(_) => high,
            Rule::Center(_) => low.midpoint(high),
            Rule::Distribute(_) if rank == 0 || rank == last => m[3][axis],
            Rule::Distribute(_) => {
                let t = rank as f64 / last as f64;
                (f64::from(low) * (1. - t) + f64::from(high) * t) as f32
            }
            Rule::Ground => {
                let Some(y) = ground(i, &m).filter(|n| n.is_finite()) else {
                    out.skipped.push((i, Skip::NoGround));
                    continue;
                };
                y
            }
        };
        if (m[3][axis] - value).abs() < 0.0001 {
            out.skipped.push((i, Skip::Unchanged));
        } else {
            m[3][axis] = value;
            out.moved.push((i, m));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item(x: f32) -> Item {
        let mut matrix = crate::level::IDENTITY;
        matrix[3][0] = x;
        matrix[0][2] = 0.32;
        Item {
            matrix: Some(matrix),
            locked: false,
            hidden: false,
        }
    }
    #[test]
    fn protected_and_unplaced_objects_are_not_anchors() {
        let items = [
            Item {
                hidden: true,
                ..item(-100.)
            },
            item(10.),
            item(0.),
            item(2.),
            Item {
                locked: true,
                ..item(90.)
            },
            Item {
                matrix: None,
                ..item(7.)
            },
        ];
        let run = |rule| plan(&items, rule, |_, _| panic!("alignment needs no collision"));
        let spaced = run(Rule::Distribute(Axis::X));
        assert_eq!(spaced.moved, [(3, item(5.).matrix.unwrap())]);
        assert!(spaced.skipped.contains(&(0, Skip::Hidden)));
        assert!(spaced.skipped.contains(&(4, Skip::Locked)));
        assert!(spaced.skipped.contains(&(5, Skip::NoPlacement)));
        for (rule, x, count) in [
            (Rule::Min(Axis::X), 0., 2),
            (Rule::Max(Axis::X), 10., 2),
            (Rule::Center(Axis::X), 5., 3),
        ] {
            let out = run(rule);
            assert_eq!(out.moved.len(), count);
            assert!(out.moved.iter().all(|(_, m)| *m == item(x).matrix.unwrap()));
        }
    }
    #[test]
    fn ground_preserves_basis_and_missing_hits_are_explicit() {
        let items = [item(1.), item(2.), item(3.)];
        let out = plan(&items, Rule::Ground, |i, _| {
            [Some(-2.), None, Some(f32::NAN)][i]
        });
        assert_eq!(out.skipped, [(1, Skip::NoGround), (2, Skip::NoGround)]);
        let mut expected = item(1.).matrix.unwrap();
        expected[3][1] = -2.;
        assert_eq!(out.moved, [(0, expected)]);
    }
}
