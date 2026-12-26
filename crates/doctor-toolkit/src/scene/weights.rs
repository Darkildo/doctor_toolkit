//! Vertices of a skinned mesh that no bone moves. The readers leave their
//! weights at zero and [`fill`] gives them those of the mesh around them: a
//! button or a forgotten vertex then moves with what it sits on, instead of
//! staying behind at the first joint of the file.

use std::collections::HashMap;

use crate::resource::mesh_build::PartGeometry;

/// Weights a reader leaves for a vertex the file gives none.
pub(crate) const NONE: super::VertexSkin = ([0; 4], [0.0; 4]);

/// Weighted vertices a loose piece is compared with.
const SAMPLES: usize = 4096;

fn weighted(skin: &super::VertexSkin) -> bool {
    skin.1.iter().any(|w| *w > 0.0)
}

/// Gives every vertex of `g` without weights the weights of the closest
/// vertex along the mesh; a piece with none at all moves as one with the
/// vertex nearest to it; a part without any weight goes to joint `first`.
/// Returns how many vertices had none.
pub(crate) fn fill(g: &mut PartGeometry, first: u16) -> usize {
    let Some(skin) = &mut g.skin else { return 0 };
    let missing = skin.iter().filter(|s| !weighted(s)).count();
    if missing == 0 {
        return 0;
    }
    if missing == skin.len() {
        skin.fill(([first, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]));
        return missing;
    }
    // Corners split by a seam are one place.
    let mut places: HashMap<[u32; 3], u32> = HashMap::new();
    let place: Vec<u32> = g
        .positions
        .iter()
        .map(|p| {
            let next = places.len() as u32;
            *places.entry(p.map(|v| (v + 0.0).to_bits())).or_insert(next)
        })
        .collect();
    let mut of_place: Vec<Option<super::VertexSkin>> = vec![None; places.len()];
    let mut at = vec![[0f32; 3]; places.len()];
    for (v, &p) in place.iter().enumerate() {
        at[p as usize] = g.positions[v];
        if weighted(&skin[v]) {
            of_place[p as usize] = Some(skin[v]);
        }
    }
    let samples: Vec<usize> = {
        let all: Vec<usize> = (0..of_place.len())
            .filter(|&p| of_place[p].is_some())
            .collect();
        let step = all.len().div_ceil(SAMPLES).max(1);
        all.into_iter().step_by(step).collect()
    };
    let mut beside: Vec<Vec<u32>> = vec![Vec::new(); places.len()];
    for t in &g.triangles {
        let t = t.map(|v| place[v as usize]);
        for (a, b) in [(0, 1), (1, 2), (2, 0)] {
            if of_place[t[a] as usize].is_none() || of_place[t[b] as usize].is_none() {
                beside[t[a] as usize].push(t[b]);
                beside[t[b] as usize].push(t[a]);
            }
        }
    }
    // Outwards from the vertices with weights.
    let spread = |from: Vec<usize>, of_place: &mut Vec<Option<super::VertexSkin>>| {
        let mut front = from;
        while !front.is_empty() {
            let mut next = Vec::new();
            for p in front {
                let own = of_place[p];
                for &q in &beside[p] {
                    if of_place[q as usize].is_none() {
                        of_place[q as usize] = own;
                        next.push(q as usize);
                    }
                }
            }
            front = next;
        }
    };
    let start = (0..of_place.len())
        .filter(|&p| of_place[p].is_some())
        .collect();
    spread(start, &mut of_place);
    // Pieces of their own.
    for p in 0..of_place.len() {
        if of_place[p].is_some() {
            continue;
        }
        let distance = |q: usize| -> f32 { (0..3).map(|k| (at[p][k] - at[q][k]).powi(2)).sum() };
        let near = samples
            .iter()
            .copied()
            .min_by(|&a, &b| distance(a).total_cmp(&distance(b)));
        of_place[p] = near.and_then(|q| of_place[q]);
        spread(vec![p], &mut of_place);
    }
    for (v, &p) in place.iter().enumerate() {
        if !weighted(&skin[v]) {
            skin[v] = of_place[p as usize].unwrap_or(([first, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]));
        }
    }
    missing
}

/// What the author is told about them.
pub(crate) fn warning(what: &str, count: usize) -> String {
    format!(
        "{what}: {count} vertices without bone weights take those of the mesh next to them; \
         look at how they move, or weight them in the editor"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loose_vertices_move_with_what_is_near() {
        let one = |j: u16| ([j, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]);
        // A strip from x = 0 to 3 whose last vertices have no weights, and a
        // triangle of its own near the start.
        let mut g = PartGeometry {
            positions: vec![
                [0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [2.0, 0.0, 0.0],
                [2.0, 1.0, 0.0],
                [3.0, 0.0, 0.0],
                [3.0, 1.0, 0.0],
                [0.1, 0.0, 0.5],
                [0.2, 0.0, 0.5],
                [0.1, 0.1, 0.5],
            ],
            skin: Some(vec![
                one(4),
                one(4),
                one(7),
                one(7),
                NONE,
                NONE,
                NONE,
                NONE,
                NONE,
            ]),
            triangles: vec![[0, 2, 1], [2, 3, 1], [2, 4, 3], [4, 5, 3], [6, 7, 8]],
            ..Default::default()
        };
        assert_eq!(fill(&mut g, 0), 5);
        let joints: Vec<u16> = g.skin.as_ref().unwrap().iter().map(|s| s.0[0]).collect();
        assert_eq!(joints, [4, 4, 7, 7, 7, 7, 4, 4, 4]);
        assert_eq!(fill(&mut g, 0), 0);
        g.skin = Some(vec![NONE; 9]);
        assert_eq!(fill(&mut g, 3), 9);
        assert_eq!(g.skin.unwrap()[8], one(3));
    }
}
