//! Optional PC partition settings. Installed once during module load, before
//! the first world is constructed. No game files or loaded cells are edited.
use doctor_toolkit_live::render::{RenderConfig, streaming::*};
use std::sync::OnceLock;
static VALUES: OnceLock<[f32; 4]> = OnceLock::new();

pub fn install(config: &RenderConfig, done: &mut Vec<String>) {
    if config.world_radius == STOCK && config.world_keep == KEEP {
        return;
    }
    let [h, m, l] = config.world_radius;
    let values = [h, m, l, config.world_keep];
    let stable = VALUES.get_or_init(|| values.map(|n| n as f32));
    let pointers = std::array::from_fn(|i| std::ptr::addr_of!(stable[i]) as u32);
    // SAFETY: render::check already verified the exact image header and
    // extent. This entire sequence and its source constants are mapped
    // inside that image. No other threads execute the game at startup.
    let bytes = unsafe { std::slice::from_raw_parts(BINDING as *const u8, SIZE) };
    let original = SOURCE.map(|address| unsafe { std::ptr::read_unaligned(address as *const f32) });
    if original==[200.,500.,2000.,5.]
        && let Some(code)=replacement(bytes,values,pointers)
        // SAFETY: replacement requires an exact match of the entire
        // binding site. The backing floats live for the module lifetime.
        && unsafe{crate::win::patch(BINDING,&code)}
    {
        done.push(format!(
            "world radii {h}/{m}/{l} m, resident priority +{}",
            config.world_keep
        ));
    } else {
        done.push("world radii NOT applied (unrecognized or unavailable binding)".into());
    }
}
