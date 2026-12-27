//! Evidence for A/B provenance, not a guarantee of driver identity.
use crate::win::{self, Handle};
use std::ffi::c_void;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> Handle;
    fn GetProcAddress(module: Handle, name: *const u8) -> *const c_void;
    fn GetSystemDirectoryW(path: *mut u16, count: u32) -> u32;
    fn GetSystemWow64DirectoryW(path: *mut u16, count: u32) -> u32;
}

fn module(name: &str) -> Handle {
    let name: Vec<_> = name.encode_utf16().chain([0]).collect();
    // SAFETY: NUL-terminated UTF16.
    unsafe { GetModuleHandleW(name.as_ptr()) }
}

fn system_copy(dll: Handle) -> bool {
    if dll.is_null() {
        return false;
    }
    let mut name = [0u16; 512];
    // SAFETY: arrays provide the stated capacities in wide characters.
    unsafe {
        let n = win::GetModuleFileNameW(dll, name.as_mut_ptr(), 512) as usize;
        if n == 0 || n >= 512 {
            return false;
        }
        let path = String::from_utf16_lossy(&name[..n]);
        for system in [GetSystemDirectoryW, GetSystemWow64DirectoryW] {
            let n = system(name.as_mut_ptr(), 512) as usize;
            if n > 0
                && n < 512
                && path.eq_ignore_ascii_case(&format!(
                    "{}\\d3d9.dll",
                    String::from_utf16_lossy(&name[..n])
                ))
            {
                return true;
            }
        }
    }
    false
}

pub fn log(draw: usize) {
    let dll = module("d3d9.dll");
    let ntdll = module("ntdll.dll");
    let mut info = win::MemoryBasicInformation::default();
    // SAFETY: lookup only. No jump through the address being inspected.
    let (os, owned) = unsafe {
        let os = if ntdll.is_null() {
            "unknown"
        } else if !GetProcAddress(ntdll, c"wine_get_version".as_ptr().cast()).is_null() {
            "wine"
        } else {
            "windows"
        };
        let size = std::mem::size_of_val(&info);
        let owned = !dll.is_null()
            && win::VirtualQuery(draw as *const _, &mut info, size) == size
            && info.allocation_base == dll as usize;
        (os, owned)
    };
    crate::log(&format!(
        "draw-runtime: os={os} system_d3d9={} slot82_in_d3d9={}",
        u8::from(system_copy(dll)),
        u8::from(owned)
    ));
}
