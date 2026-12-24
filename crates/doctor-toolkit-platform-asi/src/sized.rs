//! Structures of the interface that say their own size: a mod built with an
//! older header gives a shorter one, with a newer header a longer one.

use std::mem::{MaybeUninit, size_of};

/// Reads a structure of a mod of `size` bytes, at least `least` (the size it
/// had first): the fields the mod does not have are zero, the ones this
/// platform does not know are left out. `None` when it is too short.
///
/// # Safety
/// `from` must be readable for `size` bytes, and zeros must be a valid value
/// of the fields of `T` after `least`.
pub unsafe fn read<T: Copy>(from: *const T, size: u32, least: u32) -> Option<T> {
    if size < least {
        return None;
    }
    let mut out = MaybeUninit::<T>::zeroed();
    // SAFETY: the caller's promise; not more than `T` is long.
    unsafe {
        out.as_mut_ptr()
            .cast::<u8>()
            .copy_from_nonoverlapping(from.cast(), size_of::<T>().min(size as usize));
        Some(out.assume_init())
    }
}

/// Writes a structure into a buffer of a mod of `size` bytes, at least
/// `least`; returns how many bytes were filled. What is past them in a longer
/// buffer is left alone. `None` when the buffer is too short.
///
/// # Safety
/// `to` must be writable for `size` bytes.
pub unsafe fn write<T: Copy>(to: *mut T, size: u32, least: u32, value: &T) -> Option<u32> {
    if size < least {
        return None;
    }
    let len = size_of::<T>().min(size as usize);
    // SAFETY: the caller's promise; not more than `T` is long.
    unsafe {
        to.cast::<u8>()
            .copy_from_nonoverlapping(std::ptr::from_ref(value).cast(), len);
    }
    Some(len as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A structure that began with two words and has four now.
    #[repr(C)]
    #[derive(Clone, Copy, Debug, PartialEq)]
    struct Grown {
        size: u32,
        first: u32,
        later: [u32; 2],
    }
    const LEAST: u32 = 8;

    #[test]
    fn older_newer_and_too_short_structures() {
        let whole = [16u32, 7, 8, 9, 10];
        let p = whole.as_ptr().cast::<Grown>();
        // SAFETY: the array has at least the bytes said.
        unsafe {
            assert_eq!(read(p, 4, LEAST), None);
            assert_eq!(read(p, 8, LEAST).unwrap().later, [0, 0]);
            assert_eq!(read(p, 12, LEAST).unwrap().later, [8, 0]);
            assert_eq!(read(p, 16, LEAST).unwrap().later, [8, 9]);
            assert_eq!(read(p, 20, LEAST).unwrap().later, [8, 9]);

            let value = Grown {
                size: 16,
                first: 1,
                later: [2, 3],
            };
            let mut out = [99u32; 5];
            let to = out.as_mut_ptr().cast::<Grown>();
            assert_eq!(write(to, 4, LEAST, &value), None);
            assert_eq!(write(to, 8, LEAST, &value), Some(8));
            assert_eq!(out, [16, 1, 99, 99, 99]);
            let to = out.as_mut_ptr().cast::<Grown>();
            assert_eq!(write(to, 20, LEAST, &value), Some(16));
            assert_eq!(out, [16, 1, 2, 3, 99]);
        }
    }
}
