//! Point tables (`points`).
#![no_main]

use doctor_toolkit::resource::points::PointTable;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = PointTable::parse(data);
});
