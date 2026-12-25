//! Motion search of the encoder: which macroblock type and vector each
//! macroblock of an inter frame gets, and how they are written. Everything is
//! predicted from the previous picture: no vector, the vector of a first or
//! second neighbour, a vector of its own, or no prediction at all.

use rayon::prelude::*;

use super::Picture;
use super::mc::{self, Filters, Mv};
use super::model::Model;
use super::rac::{RangeEncoder, bit_cost, tree_path};
use super::tables::*;

pub(super) const NO_VECTOR: u8 = 0;
pub(super) const INTRA: u8 = 1;
const DELTA: u8 = 2;
const FIRST: u8 = 3;
const SECOND: u8 = 4;

/// The filters of a stream without a filter header: bilinear.
pub(super) const FILTERS: Filters = Filters {
    mode: 0,
    sample_variance_threshold: 0,
    max_vector_length: 0,
    selection: 0,
    deblock: None,
};

/// The longest difference the bitstream codes, quarters of a pixel.
const LONGEST: i32 = 255;

/// What a macroblock is made from.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Choice {
    pub kind: u8,
    pub mv: Mv,
    /// Context of the type: 0 two neighbour vectors, 1 none, 2 one.
    ctx: u8,
    /// Type of the macroblock before.
    last: u8,
    /// The vector minus its prediction, for a vector of its own.
    delta: [i32; 2],
}

/// Sizes of a frame in macroblocks.
#[derive(Debug, Clone, Copy)]
pub(super) struct Grid {
    pub cols: usize,
    pub rows: usize,
}

/// Neighbour vectors as the decoder finds them: context, the two vectors and
/// the prediction of a new one.
fn neighbours(done: &[Choice], grid: Grid, row: usize, col: usize) -> (u8, [Mv; 2], Mv) {
    let mut found = [Mv::default(); 2];
    let mut count = 0;
    let mut near = false;
    for (pos, d) in CANDIDATE_PREDICTOR_POS.iter().enumerate() {
        let (x, y) = (col as isize + d[0] as isize, row as isize + d[1] as isize);
        if x < 0 || y < 0 || x >= grid.cols as isize {
            continue;
        }
        let mb = &done[y as usize * grid.cols + x as usize];
        if mb.kind == INTRA || mb.mv == found[0] || mb.mv == Mv::default() {
            continue;
        }
        found[count] = mb.mv;
        count += 1;
        if count == 2 {
            break;
        }
        near = pos < 2;
    }
    let ctx = if count == 2 { 0 } else { count as u8 + 1 };
    (ctx, found, if near { found[0] } else { Mv::default() })
}

/// A probability a vector is written with.
#[derive(Clone, Copy)]
enum Slot {
    Long(usize),
    Sign(usize),
    Short(usize, usize),
    Bit(usize, usize),
}

fn probability(m: &Model, slot: Slot) -> u8 {
    match slot {
        Slot::Long(c) => m.vector_dct[c],
        Slot::Sign(c) => m.vector_sig[c],
        Slot::Short(c, n) => m.vector_pdv[c][n],
        Slot::Bit(c, n) => m.vector_fdv[c][n],
    }
}

fn probability_mut(m: &mut Model, slot: Slot) -> &mut u8 {
    match slot {
        Slot::Long(c) => &mut m.vector_dct[c],
        Slot::Sign(c) => &mut m.vector_sig[c],
        Slot::Short(c, n) => &mut m.vector_pdv[c][n],
        Slot::Bit(c, n) => &mut m.vector_fdv[c][n],
    }
}

/// The decisions that write a vector difference.
fn delta_bits(delta: [i32; 2], mut put: impl FnMut(Slot, bool)) {
    for (c, &d) in delta.iter().enumerate() {
        let size = d.unsigned_abs();
        put(Slot::Long(c), size > 7);
        if size > 7 {
            for bit in [0, 1, 2, 7, 6, 5, 4] {
                put(Slot::Bit(c, bit), size >> bit & 1 != 0);
            }
            if size & 0xF0 != 0 {
                put(Slot::Bit(c, 3), size >> 3 & 1 != 0);
            }
        } else {
            for (node, bit) in tree_path(&PVA_TREE, size as u8) {
                put(Slot::Short(c, usize::from(node)), bit);
            }
        }
        if d != 0 {
            put(Slot::Sign(c), d < 0);
        }
    }
}

/// Cost of the type `kind` after `last`, 1/256 bit.
fn kind_cost(probs: &[u8; 10], last: u8, kind: u8) -> u32 {
    if kind == last {
        return bit_cost(probs[0], true);
    }
    let path = tree_path(&PMBT_TREE, kind);
    let tree: u32 = path
        .iter()
        .map(|&(p, bit)| bit_cost(probs[usize::from(p)], bit))
        .sum();
    bit_cost(probs[0], false) + tree
}

/// Sum of absolute differences of a 16×16 block of luma against `prev` moved
/// by whole pixels.
fn sad_whole(src: &Picture, prev: &Picture, x: usize, y: usize, mv: (i32, i32), stop: u32) -> u32 {
    let w = src.width;
    let from = (y as i32 + mv.1) as usize * w + (x as i32 + mv.0) as usize;
    let mut sum = 0;
    for r in 0..16 {
        let a = &src.planes[0][(y + r) * w + x..][..16];
        let b = &prev.planes[0][from + r * w..][..16];
        sum += a
            .iter()
            .zip(b)
            .map(|(a, b)| u32::from(a.abs_diff(*b)))
            .sum::<u32>();
        if sum >= stop {
            break;
        }
    }
    sum
}

/// The same for any vector, with the interpolation of the decoder.
fn sad(src: &Picture, prev: &Picture, x: usize, y: usize, mv: Mv) -> u32 {
    let w = src.width;
    let mut block = [0u8; 64];
    let mut sum = 0;
    for b in 0..4 {
        let (bx, by) = (x + (b & 1) * 8, y + (b >> 1) * 8);
        mc::predict(
            &mut block,
            0,
            8,
            &prev.planes[0],
            w,
            src.height,
            bx,
            by,
            mv,
            true,
            &FILTERS,
        );
        for r in 0..8 {
            let a = &src.planes[0][(by + r) * w + bx..][..8];
            sum += a
                .iter()
                .zip(&block[r * 8..])
                .map(|(a, b)| u32::from(a.abs_diff(*b)))
                .sum::<u32>();
        }
    }
    sum
}

/// The best vector for the macroblock at pixel `(x, y)`, without regard to
/// its cost in bits; `starts` are places worth a look.
fn search(src: &Picture, prev: &Picture, x: usize, y: usize, starts: &[Mv]) -> (Mv, u32) {
    let still = sad(src, prev, x, y, Mv::default());
    // A level of brightness a pixel: noise.
    if still <= 256 {
        return (Mv::default(), still);
    }
    let (left, up) = (-(x as i32), -(y as i32));
    let (right, down) = ((src.width - 16 - x) as i32, (src.height - 16 - y) as i32);
    let mut best = (0, 0);
    let mut best_sad = still;
    let look = |at: (i32, i32), best: &mut (i32, i32), best_sad: &mut u32| -> bool {
        if at.0 < left || at.0 > right || at.1 < up || at.1 > down {
            return false;
        }
        let s = sad_whole(src, prev, x, y, at, *best_sad);
        let better = s < *best_sad;
        if better {
            (*best, *best_sad) = (at, s);
        }
        better
    };
    for mv in starts {
        look(
            (i32::from(mv.x) / 4, i32::from(mv.y) / 4),
            &mut best,
            &mut best_sad,
        );
    }
    const AROUND: [(i32, i32); 8] = [
        (-1, 0),
        (1, 0),
        (0, -1),
        (0, 1),
        (-1, -1),
        (1, -1),
        (-1, 1),
        (1, 1),
    ];
    for step in [8, 4, 2, 1] {
        for _ in 0..8 {
            let centre = best;
            let mut moved = false;
            for d in AROUND {
                let at = (centre.0 + d.0 * step, centre.1 + d.1 * step);
                moved |= look(at, &mut best, &mut best_sad);
            }
            if !moved {
                break;
            }
        }
    }
    let mut mv = Mv {
        x: (best.0 * 4) as i16,
        y: (best.1 * 4) as i16,
    };
    for step in [2, 1] {
        let centre = mv;
        for d in AROUND {
            let at = Mv {
                x: centre.x + (d.0 * step) as i16,
                y: centre.y + (d.1 * step) as i16,
            };
            let s = sad(src, prev, x, y, at);
            if s < best_sad {
                (mv, best_sad) = (at, s);
            }
        }
    }
    (mv, best_sad)
}

/// How far the four luma blocks are from flat ones: what a macroblock without
/// prediction has to code.
fn activity(src: &Picture, x: usize, y: usize) -> u32 {
    (0..4)
        .map(|b| {
            let (bx, by) = (x + (b & 1) * 8, y + (b >> 1) * 8);
            let rows = || (0..8).map(|r| &src.planes[0][(by + r) * src.width + bx..][..8]);
            let mean = (rows().flatten().map(|v| u32::from(*v)).sum::<u32>() + 32) / 64;
            rows()
                .flatten()
                .map(|v| u32::from(*v).abs_diff(mean))
                .sum::<u32>()
        })
        .sum()
}

/// Chooses type and vector of every macroblock. `before` are the choices of
/// the frame before (or none), `quantizer` the AC step.
pub(super) fn plan(
    src: &Picture,
    prev: &Picture,
    grid: Grid,
    model: &Model,
    before: &[Choice],
    quantizer: u8,
) -> Vec<Choice> {
    let found: Vec<(Mv, u32)> = (0..grid.cols * grid.rows)
        .into_par_iter()
        .map(|i| {
            let (row, col) = (i / grid.cols, i % grid.cols);
            let mut starts = [Mv::default(); 5];
            if !before.is_empty() {
                let at = |r: usize, c: usize| before[r * grid.cols + c].mv;
                starts = [
                    at(row, col),
                    at(row.saturating_sub(1), col),
                    at(row, col.saturating_sub(1)),
                    at((row + 1).min(grid.rows - 1), col),
                    at(row, (col + 1).min(grid.cols - 1)),
                ];
            }
            search(src, prev, col * 16, row * 16, &starts)
        })
        .collect();

    // Bits are worth about half a quantizer step of difference each.
    let lambda = |cost: u32| (u64::from(cost) * u64::from(quantizer.max(2)) / 512) as u32;
    let mut out: Vec<Choice> = Vec::with_capacity(found.len());
    let mut last = NO_VECTOR;
    for (i, &(own, own_sad)) in found.iter().enumerate() {
        let (row, col) = (i / grid.cols, i % grid.cols);
        let (x, y) = (col * 16, row * 16);
        let (ctx, near, base) = neighbours(&out, grid, row, col);
        let probs = &model.mb_type[usize::from(ctx)][usize::from(last)];
        let still = if own == Mv::default() {
            own_sad
        } else {
            sad(src, prev, x, y, Mv::default())
        };
        let mut best = Choice {
            kind: NO_VECTOR,
            ctx,
            last,
            ..Choice::default()
        };
        let mut best_cost = still + lambda(kind_cost(probs, last, NO_VECTOR));
        let mut offer = |kind: u8, mv: Mv, delta: [i32; 2], cost: u32| {
            if cost < best_cost {
                best_cost = cost;
                best = Choice {
                    kind,
                    mv,
                    delta,
                    ctx,
                    last,
                };
            }
        };
        if still > 256 {
            for (kind, mv) in [(FIRST, near[0]), (SECOND, near[1])] {
                if mv != Mv::default() {
                    let s = if mv == own {
                        own_sad
                    } else {
                        sad(src, prev, x, y, mv)
                    };
                    offer(kind, mv, [0; 2], s + lambda(kind_cost(probs, last, kind)));
                }
            }
            let delta = [
                i32::from(own.x) - i32::from(base.x),
                i32::from(own.y) - i32::from(base.y),
            ];
            if own != Mv::default() && delta.iter().all(|d| d.abs() <= LONGEST) {
                let mut bits = kind_cost(probs, last, DELTA);
                delta_bits(delta, |slot, bit| {
                    bits += bit_cost(probability(model, slot), bit)
                });
                offer(DELTA, own, delta, own_sad + lambda(bits));
            }
            // The level of every block costs more than that of a difference.
            let bits = kind_cost(probs, last, INTRA) + 40 * 256;
            offer(
                INTRA,
                Mv::default(),
                [0; 2],
                activity(src, x, y) + lambda(bits),
            );
        }
        last = best.kind;
        out.push(best);
    }
    out
}

/// Writes the model updates that pay for themselves, in the order the decoder
/// reads them, and applies them.
pub(super) fn write_models(plan: &[Choice], m: &mut Model, c: &mut RangeEncoder) {
    // Types: one of the sixteen known sets for each context, or as it was.
    let cost_with = |model: &Model| {
        let mut cost = [0u64; 3];
        for ch in plan {
            let ctx = usize::from(ch.ctx);
            let probs = &model.mb_type[ctx][usize::from(ch.last)];
            cost[ctx] += u64::from(kind_cost(probs, ch.last, ch.kind));
        }
        cost
    };
    m.derive_mb_types();
    let keep = cost_with(m);
    let mut best = keep.map(|k| (k + u64::from(bit_cost(174, false)), None));
    for (set, stats) in PRE_DEF_MB_TYPE_STATS.iter().enumerate() {
        let mut other = m.clone();
        other.mb_types_stats = *stats;
        other.derive_mb_types();
        for (best, cost) in best.iter_mut().zip(cost_with(&other)) {
            let cost = cost + u64::from(bit_cost(174, true)) + 4 * 256;
            if cost < best.0 {
                *best = (cost, Some(set));
            }
        }
    }
    for (ctx, (_, set)) in best.into_iter().enumerate() {
        c.put_prob(174, set.is_some());
        if let Some(set) = set {
            c.puts(set as u32, 4);
            m.mb_types_stats[ctx] = PRE_DEF_MB_TYPE_STATS[set][ctx];
        }
        c.put_prob(254, false); // no single changes
    }
    m.derive_mb_types();

    // Vectors: how often each decision went either way.
    let index = |slot: Slot| match slot {
        Slot::Long(c) => c * 17,
        Slot::Sign(c) => c * 17 + 1,
        Slot::Short(c, n) => c * 17 + 2 + n,
        Slot::Bit(c, n) => c * 17 + 9 + n,
    };
    let mut counts = [[0u64; 2]; 34];
    for ch in plan.iter().filter(|c| c.kind == DELTA) {
        delta_bits(ch.delta, |slot, bit| {
            counts[index(slot)][usize::from(bit)] += 1;
        });
    }
    let mut update = |slot: Slot, pct: u8, c: &mut RangeEncoder| {
        let [zeros, ones] = counts[index(slot)];
        let cost =
            |p: u8| zeros * u64::from(bit_cost(p, false)) + ones * u64::from(bit_cost(p, true));
        let current = probability_mut(m, slot);
        // The best probability of a zero, as seven bits can say it.
        let all = (zeros + ones).max(1);
        let new = ((zeros * 256 / all) as u8 & !1).max(1);
        let pays = zeros + ones > 0
            && cost(new) + u64::from(bit_cost(pct, true)) + 7 * 256
                < cost(*current) + u64::from(bit_cost(pct, false));
        c.put_prob(pct, pays);
        if pays {
            c.puts_nn(new);
            *current = new;
        }
    };
    for comp in 0..2 {
        update(Slot::Long(comp), SIG_DCT_PCT[comp][0], c);
        update(Slot::Sign(comp), SIG_DCT_PCT[comp][1], c);
    }
    for comp in 0..2 {
        for node in 0..7 {
            update(Slot::Short(comp, node), PDV_PCT[comp][node], c);
        }
    }
    for comp in 0..2 {
        for node in 0..8 {
            update(Slot::Bit(comp, node), FDV_PCT[comp][node], c);
        }
    }
}

/// Writes the type and the vector of every macroblock.
pub(super) fn write_choices(plan: &[Choice], m: &Model, c: &mut RangeEncoder) {
    for ch in plan {
        let probs = m.mb_type[usize::from(ch.ctx)][usize::from(ch.last)];
        c.put_prob(probs[0], ch.kind == ch.last);
        if ch.kind != ch.last {
            c.tree(&PMBT_TREE, &probs, ch.kind);
        }
        if ch.kind == DELTA {
            delta_bits(ch.delta, |slot, bit| c.put_prob(probability(m, slot), bit));
        }
    }
}
