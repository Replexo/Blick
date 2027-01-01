// Copyright (c) 2026 Blick contributors
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Libraries for single formats, loaded when the first such file is opened,
//! so Blick also runs where they are not installed

use std::ffi::{CStr, c_void};

pub struct Library(*mut c_void);

// SAFETY: a handle is only used to look functions up, which is thread-safe
unsafe impl Send for Library {}
unsafe impl Sync for Library {}

impl Library {
    /// The first of `names` that is installed; it stays loaded
    pub fn open(names: &[&CStr]) -> Option<Self> {
        names.iter().find_map(|name| {
            // SAFETY: `name` ends with a zero byte
            #[cfg(unix)]
            let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
            #[cfg(windows)]
            let handle = unsafe {
                windows_sys::Win32::System::LibraryLoader::LoadLibraryA(name.as_ptr().cast())
            };
            (!handle.is_null()).then_some(Self(handle))
        })
    }

    /// The function called `name`
    ///
    /// # Safety
    /// `T` must be the function's own pointer type.
    pub unsafe fn get<T: Copy>(&self, name: &CStr) -> Option<T> {
        const { assert!(size_of::<T>() == size_of::<*mut c_void>()) };
        #[cfg(unix)]
        let symbol = unsafe { libc::dlsym(self.0, name.as_ptr()) };
        #[cfg(windows)]
        let symbol: *mut c_void = unsafe {
            windows_sys::Win32::System::LibraryLoader::GetProcAddress(self.0, name.as_ptr().cast())
                .map_or(std::ptr::null_mut(), |f| f as *mut c_void)
        };
        (!symbol.is_null()).then(|| unsafe { std::mem::transmute_copy(&symbol) })
    }
}

/// Gives memory the allocator keeps free back to the system, after large
/// pictures were let go
pub fn trim_memory() {
    // SAFETY: malloc_trim only returns free memory to the system
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::malloc_trim(0);
    }
}
