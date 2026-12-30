//! Where the player has to stand: pure geometry.

pub type V3 = [f32; 3];
/// Rows right, up, forward, translation, as the game keeps a matrix.
pub type M4 = [f32; 16];

/// How far from the spot of the crew, how much higher or lower, and how far
/// from the direction of the work (cosine) the player may be.
pub const REACH: f32 = 1.1;
const HEIGHT: f32 = 1.3;
const FACING: f32 = 0.35;

pub fn row(m: &M4, i: usize) -> V3 {
    [m[i * 4], m[i * 4 + 1], m[i * 4 + 2]]
}

/// A spot in the world and the direction the work is done in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub at: V3,
    pub ahead: V3,
}

/// The spot of an object from its local point. In every object of the game
/// the men stand in front of or behind it and look along its Z.
pub fn spot(object: &M4, local: V3) -> Spot {
    let at = std::array::from_fn(|i| {
        local[0] * object[i] + local[1] * object[4 + i] + local[2] * object[8 + i] + object[12 + i]
    });
    let sign = if local[2] > 0.0 { -1.0 } else { 1.0 };
    let (x, z) = (object[8] * sign, object[10] * sign);
    let l = (x * x + z * z).sqrt().max(1e-6);
    Spot {
        at,
        ahead: [x / l, 0.0, z / l],
    }
}

/// How far the player is from the spot when he can work there.
pub fn reached(spot: &Spot, player: &M4) -> Option<f32> {
    let (at, ahead) = (row(player, 3), row(player, 2));
    let (x, y, z) = (at[0] - spot.at[0], at[1] - spot.at[1], at[2] - spot.at[2]);
    let away = (x * x + z * z).sqrt();
    let facing = ahead[0] * spot.ahead[0] + ahead[2] * spot.ahead[2];
    (away <= REACH && y.abs() <= HEIGHT && facing >= FACING).then_some(away)
}

/// The matrix of the work itself: a metre ahead of the spot.
pub fn target(spot: &Spot) -> M4 {
    let (f, p) = (spot.ahead, spot.at);
    [
        f[2],
        0.0,
        -f[0],
        0.0, //
        0.0,
        1.0,
        0.0,
        0.0, //
        f[0],
        0.0,
        f[2],
        0.0, //
        p[0] + f[0],
        p[1],
        p[2] + f[2],
        1.0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const TURNED: M4 = [
        0.0, 0.0, -1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 10.0, 2.0, 5.0, 1.0,
    ];

    #[test]
    fn a_man_stands_behind_and_looks_ahead() {
        let s = spot(&TURNED, [0.0, 0.1, -1.5]);
        assert_eq!(s.at, [8.5, 2.1, 5.0]);
        assert_eq!(s.ahead, [1.0, 0.0, 0.0]);
        let s = spot(&TURNED, [0.0, 0.1, 1.0]);
        assert_eq!((s.at[0], s.ahead[0]), (11.0, -1.0));
    }

    #[test]
    fn the_player_has_to_be_near_and_to_face_it() {
        let s = spot(&TURNED, [0.0, 0.0, -1.5]);
        let mut p = TURNED;
        p[12] = 8.0;
        assert_eq!(reached(&s, &p), Some(0.5));
        p[8] = -1.0;
        assert_eq!(reached(&s, &p), None);
        p[8] = 1.0;
        p[12] = 6.0;
        assert_eq!(reached(&s, &p), None);
    }
}
