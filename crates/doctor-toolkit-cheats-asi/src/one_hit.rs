//! "One hit and down": the player's maximum of health is 1 while the item is
//! on, and the one he had comes back.

/// The maximum the item holds.
const ONE: f32 = 1.0;

/// The damage component whose maximum the mod holds, and the maximum the
/// player has without the item.
#[derive(Default)]
pub struct OneHit(Option<(u32, f32)>);

impl OneHit {
    /// Once a tick; `damage`: the player's damage component and its maximum
    /// now. The maximum to write, when it must change.
    pub fn tick(&mut self, on: bool, damage: Option<(u32, f32)>) -> Option<f32> {
        // A new life or another save: what was kept went with the component.
        self.0 = self.0.filter(|&(d, _)| Some(d) == damage.map(|(d, _)| d));
        let (component, now) = damage?;
        let max = match self.0 {
            // The mod's own 1 is still there.
            Some((_, max)) if now == ONE => max,
            // The game raised the maximum meanwhile.
            Some((_, max)) => raised(max, now),
            None => now,
        };
        if on {
            self.0 = Some((component, max));
            (now != ONE).then_some(ONE)
        } else {
            self.0.take().filter(|_| max != now).map(|_| max)
        }
    }
}

/// The maximum after the game wrote `now` over the mod's 1, when it was
/// `max`. A player made anew gets the whole maximum of his attribute
/// (`0x007A908D`); whether an upgrade adds to what is there is not known, so
/// a small number is taken for an addition to the 1.
fn raised(max: f32, now: f32) -> f32 {
    if now < max / 2.0 {
        max + (now - ONE)
    } else {
        now
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_maximum_comes_back() {
        let mut item = OneHit::default();
        assert_eq!(item.tick(false, Some((7, 4500.0))), None);
        assert_eq!(item.tick(true, Some((7, 4500.0))), Some(1.0));
        assert_eq!(item.tick(true, Some((7, 1.0))), None);
        assert_eq!(item.tick(false, Some((7, 1.0))), Some(4500.0));
        assert_eq!(item.tick(false, Some((7, 4500.0))), None);
    }

    #[test]
    fn an_upgrade_bought_meanwhile_is_kept() {
        for bought in [5000.0, 501.0] {
            let mut item = OneHit::default();
            item.tick(true, Some((7, 4500.0)));
            // The game writes 5000, or adds 500 to the 1 it finds.
            assert_eq!(item.tick(true, Some((7, bought))), Some(1.0));
            assert_eq!(item.tick(true, Some((7, 1.0))), None);
            assert_eq!(item.tick(false, Some((7, 1.0))), Some(5000.0), "{bought}");
        }
        // Bought and switched off within one tick.
        let mut item = OneHit::default();
        item.tick(true, Some((7, 4500.0)));
        assert_eq!(item.tick(false, Some((7, 5000.0))), None);
    }

    #[test]
    fn another_component_has_its_own_maximum() {
        let mut item = OneHit::default();
        item.tick(true, Some((7, 4500.0)));
        assert_eq!(item.tick(true, None), None);
        assert_eq!(item.tick(true, Some((8, 3000.0))), Some(1.0));
        assert_eq!(item.tick(false, Some((8, 1.0))), Some(3000.0));
        item.tick(true, Some((8, 3000.0)));
        assert_eq!(item.tick(false, Some((9, 4000.0))), None);
    }
}
