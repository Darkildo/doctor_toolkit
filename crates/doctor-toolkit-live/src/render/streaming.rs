//! PC WorldGraphPartition defaults, verified at binding time. Changing
//! only a constant reference leaves all other uses of the float alone.
pub const STOCK: [u32; 3] = [200, 500, 2000];
pub const KEEP: u32 = 5;
pub const MIN: [u32; 3] = [150, 375, 1500];
pub const MAX: [u32; 3] = [250, 625, 2500];

pub fn parse(input: &str) -> Option<[u32; 3]> {
    let mut items = input.split(',');
    let mut out = STOCK;
    for i in 0..3 {
        out[i] = items.next()?.trim().parse().ok()?;
        if !(MIN[i]..=MAX[i]).contains(&out[i]) {
            return None;
        }
    }
    items.next().is_none().then_some(out)
}

/// The check is optional: other graphics fixes should keep working if
/// another module already owns this particular instruction sequence.
pub const BINDING: u32 = 0x0088_CA4D;
pub const LOADS: [usize; 4] = [4, 18, 32, 58];
pub const SOURCE: [u32; 4] = [0x00E4_48CC, 0x00E4_48D8, 0x00D6_0D0C, 0x00D5_779C];
pub const SIZE: usize = 0x97 - 0x4d;

/// The game binds one radius by mask 1, 2, 4 or the map fallback.
/// Expect the exact PC code, including conditional branches, the map
/// fallback and both stores. Reject a modified site before any write.
fn expected() -> [u8; SIZE] {
    let mut out = [0; SIZE];
    for (i, start) in LOADS.into_iter().enumerate() {
        out[start..start + 4].copy_from_slice(&[0xf3, 0x0f, 0x10, 0x05]);
        out[start + 4..start + 8].copy_from_slice(&SOURCE[i].to_le_bytes());
        if i < 3 {
            out[start - 4..start].copy_from_slice(&[0xa8, 1 << i, 0x74, 10]);
            out[start + 8..start + 10].copy_from_slice(&[0xeb, 36 - 14 * i as u8]);
        }
    }
    out[42..50].copy_from_slice(&[0xf3, 0x0f, 0x10, 0x05, 0xe8, 0x1a, 0xd6, 0]);
    out[50..58].copy_from_slice(&[0xf3, 0x0f, 0x11, 0x87, 0x48, 2, 0, 0]);
    out[66..74].copy_from_slice(&[0xf3, 0x0f, 0x11, 0x87, 0x4c, 2, 0, 0]);
    out
}

/// Return one checked replacement for a single page of code.
/// References of unmodified settings stay with the original game.
pub fn replacement(bytes: &[u8], values: [u32; 4], addresses: [u32; 4]) -> Option<[u8; SIZE]> {
    let mut site = expected();
    if bytes != site || !(KEEP..=9).contains(&values[3]) {
        return None;
    }
    for i in 0..4 {
        if i < 3 && !(MIN[i]..=MAX[i]).contains(&values[i]) {
            return None;
        }
        if values[i] != STOCK.get(i).copied().unwrap_or(KEEP) {
            let start = LOADS[i] + 4;
            site[start..start + 4].copy_from_slice(&addresses[i].to_le_bytes());
        }
    }
    Some(site)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_requested_references_change() {
        let data = expected();
        let pointers = [100, 200, 300, 400];
        let mut settings = [200, 500, 2000, 5];
        assert_eq!(replacement(&data, settings, pointers), Some(data));
        settings[0] = 250;
        settings[3] = 9;
        let result = replacement(&data, settings, pointers).unwrap();
        assert_eq!(&result[8..12], &100u32.to_le_bytes());
        assert_eq!(&result[12..62], &data[12..62]);
        assert_eq!(&result[62..66], &400u32.to_le_bytes());
        for i in 0..SIZE {
            let mut other = data;
            other[i] ^= 1;
            assert_eq!(replacement(&other, settings, pointers), None);
        }
    }
    #[test]
    fn invalid_config_does_not_apply_a_partial_override() {
        for s in [
            "220,500",
            "220,450,0",
            "180,400,2000,0",
            "300,500,2000",
            "150, 626, 1800",
        ] {
            assert!(parse(s).is_none());
        }
        assert_eq!(parse("250, 625, 2500"), Some(MAX));
        let cfg = super::super::RenderConfig::parse("world_keep=10\nworld_radius=250,0,1500");
        assert_eq!(cfg.world_radius, STOCK);
        assert_eq!(cfg.world_keep, KEEP);
    }
}
