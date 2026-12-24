//! Lua 5.0 bytecode (`lua`): the name, the decompiler and the virtual machine.
#![no_main]

use doctor_toolkit::resource::lua::{self, Chunk, LuaChunk, vm::Vm};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(chunk) = LuaChunk::parse(data) {
        let _ = chunk.file_name();
    }
    let Ok(chunk) = Chunk::parse(data) else {
        return;
    };
    let _ = lua::decompile(&chunk);
    let mut vm = Vm::new();
    vm.step_limit = 20_000;
    let _ = vm.run_chunk(&chunk);
});
