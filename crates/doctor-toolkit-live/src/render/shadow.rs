//! Optional A/B experiment on the third *physical tile* of the sun atlas.
//! No changes to resources, shaders, projection or the game's shadow ranges.
//! Recognition uses only successful device calls on one device in this frame.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Off,
    Observe,
    Last,
}

impl Mode {
    pub fn parse(text: &str) -> Self {
        let mut values = text.lines().filter_map(|line| {
            let (k, v) = line.split('#').next()?.split_once('=')?;
            (k.trim() == "shadow_test").then_some(v.trim())
        });
        match (values.next(), values.next()) {
            (Some("observe"), None) => Self::Observe,
            (Some("last"), None) => Self::Last,
            _ => Self::Off,
        }
    }
}

pub const NULL: u32 = u32::from_le_bytes(*b"NULL");
pub const D24X8: u32 = 77;
pub const SIZE: u32 = 832;
const ONE: u32 = 1.0f32.to_bits();

#[derive(Default)]
struct Pass {
    colour: bool,
    depth: bool,
    tile: Option<usize>,
    clears: usize,
    ready: bool,
    seen: [bool; 3],
}

#[derive(Default)]
struct Counts {
    draws: [u64; 3],
    triangles: [u64; 3],
    skipped: u64,
    complete: u32,
    rejected: u32,
    rect: Option<[i32; 4]>,
}

#[derive(Default)]
pub struct Shadow {
    mode: Mode,
    pass: Pass,
    counts: Counts,
    owner: usize,
}

impl Shadow {
    pub fn new(mode: Mode, owner: usize) -> Self {
        Self {
            mode,
            owner,
            ..Self::default()
        }
    }

    pub fn enabled(&self) -> bool {
        self.mode != Mode::Off
    }
    pub fn stop(&mut self) {
        self.mode = Mode::Off;
        self.forget();
    }
    pub fn forget(&mut self) {
        self.pass = Pass::default();
    }

    pub fn surface(&mut self, device: usize, colour: bool, desc: Option<[u32; 3]>) {
        if device != self.owner {
            self.forget();
            return;
        }
        let format = if colour { NULL } else { D24X8 };
        let yes = desc == Some([format, SIZE, 3 * SIZE]);
        // A rebind (including the same pointer) starts a new sequence.
        self.pass = if colour {
            Pass {
                colour: yes,
                depth: self.pass.depth,
                ..Pass::default()
            }
        } else {
            Pass {
                depth: yes,
                colour: self.pass.colour,
                ..Pass::default()
            }
        };
    }

    pub fn viewport(&mut self, device: usize, v: Option<[u32; 6]>) {
        let p = &mut self.pass;
        p.ready = false;
        p.tile = None;
        if device != self.owner || !p.colour || !p.depth {
            self.forget();
            return;
        }
        if let Some([0, y, SIZE, SIZE, 0, ONE]) = v
            && p.clears < 3
            && y == p.clears as u32 * SIZE
        {
            p.tile = Some(p.clears);
        } else if v != Some([0, 0, SIZE, 3 * SIZE, 0, ONE]) {
            self.forget();
        }
    }

    pub fn clear(&mut self, device: usize, valid: bool, rect: Option<[i32; 4]>) {
        let p = &mut self.pass;
        let Some(tile) = p.tile else { return };
        let y = tile as i32 * SIZE as i32;
        let expected = [0, y, SIZE as i32, y + SIZE as i32];
        if device != self.owner || !valid || rect != Some(expected) || tile != p.clears {
            self.counts.rejected += 1;
            self.counts.rect = rect;
            self.forget();
            return;
        }
        p.clears += 1;
        p.ready = true;
    }

    /// Only DrawIndexedPrimitive of the two observed triangle topologies.
    /// The game's actual depth clear and every other device call still run.
    #[inline]
    pub fn indexed(&mut self, device: usize, kind: u32, count: u32, active: bool) -> bool {
        let p = &mut self.pass;
        if !p.ready {
            return false;
        }
        if device != self.owner || !matches!(kind, 4 | 5) || count == 0 {
            self.forget();
            return false;
        }
        let Some(tile) = p.tile else {
            return false;
        };
        self.counts.draws[tile] += 1;
        self.counts.triangles[tile] += u64::from(count);
        if tile == 2 && !p.seen[2] && p.seen[0] && p.seen[1] {
            self.counts.complete += 1;
        }
        p.seen[tile] = true;
        if active && self.mode == Mode::Last && tile == 2 && p.seen[0] && p.seen[1] {
            self.counts.skipped += 1;
            return true;
        }
        false
    }

    pub fn report(&mut self, active: bool, frames: u32) -> String {
        let c = std::mem::take(&mut self.counts);
        let variant = if self.mode == Mode::Observe {
            "observe"
        } else if active {
            "last"
        } else {
            "control"
        };
        format!(
            "shadow: variant={variant} frames={frames} complete={} draws={:?} primitives={:?} skipped={} rejected={} last_rejected_rect={:?}",
            c.complete, c.draws, c.triangles, c.skipped, c.rejected, c.rect
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bind(s: &mut Shadow) {
        s.surface(1, false, Some([D24X8, 832, 2496]));
        s.surface(1, true, Some([NULL, 832, 2496]));
    }
    fn tile(s: &mut Shadow, y: u32, ok: bool, active: bool) -> bool {
        s.viewport(1, Some([0, 0, 832, 2496, 0, ONE]));
        s.viewport(1, Some([0, y, 832, 832, 0, ONE]));
        s.clear(1, ok, Some([0, y as i32, 832, y as i32 + 832]));
        s.indexed(1, 5, 11, active)
    }
    #[test]
    fn only_a_complete_sequence_can_omit_draws() {
        for mode in [Mode::Off, Mode::Observe, Mode::Last] {
            let mut s = Shadow::new(mode, 1);
            bind(&mut s);
            assert!(!tile(&mut s, 1664, true, true));
            bind(&mut s);
            assert!(!tile(&mut s, 0, true, true));
            assert!(!tile(&mut s, 832, true, true));
            assert_eq!(tile(&mut s, 1664, true, true), mode == Mode::Last);
            assert!(!s.indexed(1, 4, 50, false));
            s.forget();
            assert!(!s.indexed(1, 5, 11, true));
        }
    }
    #[test]
    fn no_partial_clear_or_late_rebind() {
        let mut s = Shadow::new(Mode::Last, 1);
        for bad in 0..5 {
            bind(&mut s);
            if bad == 0 {
                s.surface(1, false, Some([D24X8, 832, 832]));
            }
            tile(&mut s, 0, true, true);
            tile(&mut s, 832, bad != 1, true);
            if bad == 2 {
                s.surface(1, false, Some([D24X8, 832, 2496]));
            }
            s.viewport(1, Some([0, 1664, 832, 832, 0, ONE]));
            s.clear(
                1,
                true,
                Some([0, 1664, if bad == 3 { 831 } else { 832 }, 2496]),
            );
            assert!(!s.indexed(if bad == 4 { 2 } else { 1 }, 5, 9, true));
        }
        assert_eq!(
            Mode::parse("shadow_test=last\nshadow_test=observe"),
            Mode::Off
        );
    }
}
