//! CPU-only analysis of a completed GF2DRAW1 trace. No calls on the
//! device, no object addresses used as code or compared between runs.
use std::collections::{BTreeMap, BTreeSet};

/// Return-address sequences observed in the PC executable. Stack sampling
/// is heuristic. Never use these to change drawing.
pub fn candidate(callers: &[u32], shader: u64, declaration: u64) -> bool {
    // Two VS/declaration pairs in HUD sprites. Some release builds
    // have few useful return addresses on the stack.
    if matches!(
        (shader, declaration),
        (0xbf4bdd9d7a9e3954 | 0xd9aa37735f41576f, 0x392295e0bfc45f8a)
            | (0x419808f30059ffc5, 0xb3c073610c3ef0db)
    ) {
        return true;
    }
    matches!(
        callers,
        [0x005d2080 | 0x005d225a, _, _, 0x004869c4, ..] | [0x0060ceb1, 0x0048ba9b, 0x0048b9e3, ..]
    )
}

pub fn fingerprint(words: &[u32]) -> u64 {
    words
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .fold(0xcbf29ce484222325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
        })
}

#[derive(Default)]
struct Group {
    draws: u32,
    instances: u64,
    singletons: u32,
    adjacent: u32,
    max_run: u32,
    changed: BTreeSet<usize>,
    callers: BTreeSet<u32>,
}

#[derive(Default)]
struct Hud {
    first: u32,
    target: u32,
    recognized: u32,
    depth_on: u32,
    other: u32,
    different_target: u32,
}

impl Hud {
    fn draw(&mut self, ordinal: u32, known: bool, target: u32, z: u32) {
        if self.first == 0 {
            if !known {
                return;
            }
            self.first = ordinal;
            self.target = target;
        }
        self.different_target += u32::from(target != self.target);
        self.depth_on += u32::from(z == 1);
        self.recognized += u32::from(known);
        self.other += u32::from(!known);
    }
}

/// A candidate pair requires equal indexed draw arguments and no observed
/// state changes except VS float registers. The marker on a setter is the
/// recorder's "same value" bit. Unobserved queries, buffer writes or state
/// blocks can still make a pair ineligible, so report an upper bound only.
pub fn summarize(words: &[u32]) -> Option<Vec<String>> {
    let mut rest = words.strip_prefix(&[0x4432_4647, 0x3157_4152])?;
    let mut ids = BTreeMap::new();
    let mut inputs = BTreeMap::new();
    let mut groups = BTreeMap::<(u32, u32), Group>::new();
    let mut freq = [1, 1];
    let (mut vs, mut decl, mut target, mut z) = (0, 0, 0, 0);
    let mut prev = None;
    let mut changed = BTreeSet::new();
    let mut constants = [None; 256];
    let mut run = 1;
    let mut calls: &[u32] = &[];
    let mut draws = 0;
    let mut hud = Hud::default();
    let mut frame = None;
    let mut done = false;
    while let [op, len, tail @ ..] = rest {
        let (a, t) = tail.split_at_checked(*len as usize)?;
        rest = t;
        if done {
            return None;
        }
        match (*op, a) {
            (0x100, [n]) if frame.is_none() => frame = Some(*n),
            (0x109, [n, _]) if frame == Some(n.wrapping_sub(1)) => done = true,
            (0x101 | 0x102, [ptr, code @ ..]) => {
                ids.insert((*op, *ptr), fingerprint(code));
                if *op == 0x102 {
                    let mut streams = [0; 2];
                    for e in code.chunks_exact(2) {
                        if let Some(size) = streams.get_mut((e[0] & 65535) as usize) {
                            *size += 1;
                        }
                    }
                    inputs.insert(*ptr, streams);
                }
            }
            (0x108, stack) => calls = stack,
            (0x103..=0x107 | 0x10a, _) => (),
            (94, [start, n, _, data @ ..]) => {
                let start = *start as usize;
                if data.len() % 4 != 0
                    || data.len() / 4 != *n as usize
                    || start > 256
                    || *n as usize > 256 - start
                {
                    return None;
                }
                for (i, v) in data.chunks_exact(4).enumerate() {
                    let index = start + i;
                    if let Some(old) = constants[index].replace(v)
                        && old != v
                    {
                        changed.insert(index);
                    }
                }
            }
            (81..=84, _) => {
                draws += 1;
                let known = *op == 81
                    && candidate(
                        calls,
                        ids.get(&(0x101, vs)).copied().unwrap_or_default(),
                        ids.get(&(0x102, decl)).copied().unwrap_or_default(),
                    );
                hud.draw(draws, known, target, z);
                let hardware =
                    freq[0] >> 30 == 1 && freq[0] & 0x3fff_ffff != 0 && freq[1] == 0x80000001;
                if *op == 82 && a.len() == 6 && vs != 0 && decl != 0 {
                    let g = groups.entry((vs, decl)).or_default();
                    if hardware {
                        let count = freq[0] & 0x3fff_ffff;
                        g.draws += 1;
                        g.instances += u64::from(count);
                        g.singletons += u32::from(count == 1);
                    }
                    let adjacent = freq == [1, 1] && prev == Some(a) && !changed.is_empty();
                    if adjacent {
                        run += 1;
                        g.adjacent += 1;
                        g.max_run = g.max_run.max(run);
                        g.changed.extend(&changed);
                    } else {
                        run = 1;
                    }
                    if (adjacent || hardware)
                        && let Some(&caller) = calls.get(1)
                    {
                        g.callers.insert(caller);
                    }
                    prev = (freq == [1, 1]).then_some(a);
                } else {
                    prev = None;
                }
                calls = &[];
                changed.clear();
            }
            (slot, _) => {
                match (slot, a) {
                    (37, [0, p]) => target = *p,
                    (57, [7, v, _]) => z = *v,
                    (87, [p, _]) => decl = *p,
                    (89, _) => decl = 0,
                    (92, [p, _]) => vs = *p,
                    (102, [slot @ 0..=1, f]) => freq[*slot as usize] = *f,
                    _ => (),
                }
                let same = match slot {
                    57 | 65 | 69 | 87 | 92 | 100 | 104 | 107 => a.last() == Some(&1),
                    109 => a.get(2) == Some(&1),
                    _ => false,
                };
                if !same {
                    prev = None;
                    changed.clear();
                }
            }
        }
    }
    if !rest.is_empty() || !done {
        return None;
    }
    let mut ranked: Vec<_> = groups
        .into_iter()
        .filter(|(_, g)| g.draws + g.adjacent > 0)
        .collect();
    // Include the game's own instancing paths even with few draws.
    ranked.sort_by_key(|(_, g)| std::cmp::Reverse((g.draws != 0, g.adjacent + g.draws)));
    let native: BTreeSet<_> = ranked
        .iter()
        .filter(|(_, g)| g.draws != 0)
        .filter_map(|((vs, decl), _)| Some((*ids.get(&(0x101, *vs))?, *ids.get(&(0x102, *decl))?)))
        .collect();
    let mut total = Group::default();
    let mut overlap = 0;
    let mut native_vs = 0;
    let mut stream_one_used = 0;
    let mut unknown = 0;
    for ((vs, decl), g) in &ranked {
        total.draws += g.draws;
        total.instances += g.instances;
        total.singletons += g.singletons;
        total.adjacent += g.adjacent;
        if inputs.get(decl).is_some_and(|s| s[1] > 0) {
            stream_one_used += g.adjacent;
        }
        if let (Some(&shader), Some(&layout)) = (ids.get(&(0x101, *vs)), ids.get(&(0x102, *decl))) {
            if native.contains(&(shader, layout)) {
                overlap += g.adjacent;
            }
            if native.iter().any(|(v, _)| *v == shader) {
                native_vs += g.adjacent;
            }
        } else {
            unknown += g.adjacent;
        }
    }
    let mut lines = vec![
        format!(
            "instancing: draws={draws} indexed_freq={} instances={} singleton={} adjacent_vs_only={} native_pair_overlap={overlap} native_vs_overlap={native_vs} stream1_used={stream_one_used} unknown_layout={unknown}",
            total.draws, total.instances, total.singletons, total.adjacent
        ),
        format!(
            "hud-tail: first={} recognized={} other={} depth_on={} other_target={}",
            hud.first, hud.recognized, hud.other, hud.depth_on, hud.different_target
        ),
    ];
    for ((vs, decl), g) in ranked.iter().take(12) {
        let shader = ids.get(&(0x101, *vs)).copied().unwrap_or_default();
        let layout = ids.get(&(0x102, *decl)).copied().unwrap_or_default();
        let streams = inputs.get(decl).copied().unwrap_or_default();
        lines.push(format!("instancing-group: vs={shader:016x} decl={layout:016x} inputs={streams:?} indexed_freq={} instances={} adjacent={} longest={} changed_c={:?} callers={:x?}",g.draws,g.instances,g.adjacent,g.max_run,g.changed,g.callers));
    }
    Some(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_incomplete_and_bad_lengths() {
        let mut words = vec![0x44324647, 0x31574152, 0x100, 1, 1];
        assert!(summarize(&words).is_none());
        words.extend([94, 3, 255, 2, 0, 0x109, 2, 2, 1]);
        assert!(summarize(&words).is_none());
        assert!(summarize(&[0x44324647, 0x31574152, 0x100, u32::MAX]).is_none());
    }
    #[test]
    fn separates_vs_changes_from_state_and_instanced_draws() {
        let mut words = vec![
            0x44324647, 0x31574152, 0x100, 1, 1, 0x101, 2, 1, 0x1234, 0x102, 3, 2, 0, 1, 92, 2, 1,
            0, 87, 2, 2, 0,
        ];
        let draw = [82, 6, 4, 0, 0, 12, 0, 4];
        for i in 0..4 {
            if i == 2 {
                words.extend([65, 3, 0, 44, 0]);
            }
            words.extend([94, 7, 3, 1, 0, i, 0, 0, 0]);
            words.extend(draw);
        }
        words.extend([102, 2, 0, 0x40000004, 102, 2, 1, 0x80000001]);
        words.extend(draw);
        words.extend([0x109, 2, 2, 1]);
        let lines = summarize(&words).unwrap();
        assert!(lines[0].contains(
            "indexed_freq=1 instances=4 singleton=0 adjacent_vs_only=2 native_pair_overlap=2"
        ));
        assert!(lines[2].contains("longest=2 changed_c={3}"));
    }

    #[test]
    #[ignore = "local GF2DRAW1 capture; no game data in git"]
    fn inspect_capture() {
        let bytes = std::fs::read(std::env::var("GF2_DRAW_FIXTURE").unwrap()).unwrap();
        let words = bytes
            .chunks_exact(4)
            .map(|w| u32::from_le_bytes(w.try_into().unwrap()))
            .collect::<Vec<_>>();
        for line in summarize(&words).unwrap() {
            println!("{line}");
        }
    }
}
