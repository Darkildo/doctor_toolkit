//! Single-shot optical test. On explicit request only, read the current
//! render target before a known HUD path, and again at the game's frame
//! boundary. Never store pixels in the log/trace or retain COM references.

use super::{Object, addr, win};
use crate::d3d;

#[derive(Default)]
pub(super) enum Probe {
    #[default]
    Off,
    Armed,
    Failed(&'static str),
    Before {
        at: u32,
        image: Image,
    },
}

pub(super) struct Image {
    device: usize,
    target: usize,
    width: usize,
    height: usize,
    pixels: Vec<u32>,
    back: (u32, u32),
}

impl Probe {
    pub fn arm(&mut self, name: &str) {
        if name.starts_with("hud_") {
            let config = crate::config();
            *self = if config.draw_merge > 0 || config.draw_filter || config.draw_ab > 0 {
                Self::Failed("disable merge/filter/AB")
            } else {
                Self::Armed
            };
        }
    }

    pub fn draw(&mut self, device: Object, at: u32) {
        if matches!(self, Self::Armed) {
            // SAFETY: the live device passed to DrawPrimitive on its own
            // thread. With merge=0 only unhooked methods are called here.
            *self = match unsafe { read(device) } {
                Ok(image) => Self::Before { at, image },
                Err(reason) => Self::Failed(reason),
            };
        }
    }

    pub fn finish(&mut self) {
        let result = match std::mem::take(self) {
            Self::Off => return,
            Self::Failed(reason) => Err(reason),
            Self::Armed => Err("no HUD candidate"),
            Self::Before { at, image } => {
                // SAFETY: same checked device slot and frame boundary as
                // the post effects. Never call through a saved pointer.
                let device = unsafe { win::read::<u32>(addr::DEVICE) } as usize;
                if device != image.device {
                    Err("device changed")
                } else {
                    // SAFETY: as above; all objects released before return.
                    unsafe { read(device as Object) }.and_then(|after| image.diff(at, after))
                }
            }
        };
        match result {
            Ok(line) => crate::log(&line),
            Err(reason) => crate::log(&format!("hud-pixels: unavailable ({reason})")),
        }
    }
}

impl Image {
    fn diff(&self, at: u32, after: Image) -> Result<String, &'static str> {
        if (self.target, self.width, self.height) != (after.target, after.width, after.height) {
            return Err("target changed");
        }
        let (w, h) = (self.width, self.height);
        let mut bounds = [w, h, 0, 0];
        let mut grid = [0u32; 9];
        for (i, (a, b)) in self.pixels.iter().zip(after.pixels).enumerate() {
            if (a ^ b) & 0x00ff_ffff != 0 {
                let (x, y) = (i % w, i / w);
                bounds[0] = bounds[0].min(x);
                bounds[1] = bounds[1].min(y);
                bounds[2] = bounds[2].max(x + 1);
                bounds[3] = bounds[3].max(y + 1);
                grid[(3 * y / h) * 3 + 3 * x / w] += 1;
            }
        }
        let changed = grid.iter().sum::<u32>();
        if changed == 0 {
            bounds = [0; 4];
        }
        Ok(format!(
            "hud-pixels: draw={at} size={w}x{h} back={}x{} rgb_changed={changed} xyxy={bounds:?} grid3={grid:?}",
            after.back.0, after.back.1
        ))
    }
}

/// # Safety
/// device must be the current game device on the drawing thread, without
/// the merger (which can interpose on GetRenderTarget etc.).
unsafe fn read(device: Object) -> Result<Image, &'static str> {
    let mut target = std::ptr::null_mut();
    let mut copy = std::ptr::null_mut();
    // SAFETY: live D3D9 objects, local out pointers; successful calls
    // return owned references. No use of pitch/pixels after UnlockRect.
    unsafe {
        if d3d::get_render_target(device, 0, &mut target) < 0 || target.is_null() {
            return Err("no render target");
        }
        let result = (|| {
            let mut desc = d3d::SurfaceDesc::default();
            if d3d::surface_desc(target, &mut desc) < 0
                || !matches!(desc.format, 21 | 22)
                || desc.multisample != 0
                || desc.pool != 0
                || !(640..=4096).contains(&desc.width)
                || !(360..=2160).contains(&desc.height)
            {
                return Err("unsupported target");
            }
            if d3d::create_offscreen_plain_surface(
                device,
                desc.width,
                desc.height,
                desc.format,
                2,
                &mut copy,
                std::ptr::null_mut(),
            ) < 0
                || copy.is_null()
            {
                copy = std::ptr::null_mut();
                return Err("CreateOffscreenPlainSurface");
            }
            if d3d::get_render_target_data(device, target, copy) < 0 {
                return Err("GetRenderTargetData");
            }
            let mut lock = d3d::LockedRect::default();
            if d3d::lock_rect(copy, &mut lock, std::ptr::null(), 0x10) < 0 {
                return Err("LockRect");
            }
            let width = desc.width as usize;
            let height = desc.height as usize;
            let mut pixels = Vec::new();
            if !lock.data.is_null()
                && (4 * width as i32..=1 << 20).contains(&lock.pitch)
                && lock.pitch as usize <= isize::MAX as usize / height
                && lock.data.is_aligned()
                && lock.pitch % 4 == 0
                && pixels.try_reserve_exact(width * height).is_ok()
            {
                for row in 0..height {
                    let ptr = lock.data.add(row * (lock.pitch as usize / 4));
                    pixels.extend_from_slice(std::slice::from_raw_parts(ptr, width));
                }
            }
            if d3d::unlock_rect(copy) < 0 || pixels.len() != width * height {
                return Err("invalid surface mapping");
            }
            let mut buffer = std::ptr::null_mut();
            let mut back = d3d::SurfaceDesc::default();
            if d3d::get_back_buffer(device, 0, 0, 0, &mut buffer) >= 0 && !buffer.is_null() {
                d3d::surface_desc(buffer, &mut back);
                d3d::release(buffer);
            }
            Ok(Image {
                back: (back.width, back.height),
                device: device as usize,
                target: target as usize,
                width,
                height,
                pixels,
            })
        })();
        d3d::clear(&mut copy);
        d3d::release(target);
        result
    }
}
