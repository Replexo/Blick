// Copyright (c) 2026 Blick contributors
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Camera RAW photos, read with LibRaw: the full-size JPEG the camera put
//! inside, or else the picture developed from the sensor's data

use std::ffi::{CString, c_char, c_int, c_uint, c_void};
use std::path::Path;
use std::sync::OnceLock;

use crate::deps::*;
use crate::dynlib::Library;
use gio::prelude::*;

/// Canon, Nikon, Sony, Fujifilm, Olympus, Panasonic, Pentax, Samsung,
/// Hasselblad, Epson, Kodak, Minolta, Sigma, Phase One, Leica and Adobe
pub const EXTENSIONS: &[&str] = &[
    "dng", "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "raf", "orf", "rw2", "pef", "srw", "3fr", "erf",
    "kdc", "mrw", "x3f", "iiq", "rwl",
];

/// Previews smaller than this are only good for the camera's screen
const GOOD_PREVIEW: u32 = 1400;

pub fn is_raw(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| EXTENSIONS.contains(&ext.to_string_lossy().to_lowercase().as_str()))
}

/// `libraw_processed_image_t`, up to its data
#[repr(C)]
struct Processed {
    kind: c_int,
    height: u16,
    width: u16,
    colors: u16,
    bits: u16,
    size: c_uint,
}

const JPEG: c_int = 1;
const BITMAP: c_int = 2;

type Raw = *mut c_void;

struct Functions {
    init: unsafe extern "C" fn(c_uint) -> Raw,
    open: unsafe extern "C" fn(Raw, *const c_char) -> c_int,
    unpack_thumb: unsafe extern "C" fn(Raw) -> c_int,
    make_thumb: unsafe extern "C" fn(Raw, *mut c_int) -> *mut Processed,
    unpack: unsafe extern "C" fn(Raw) -> c_int,
    process: unsafe extern "C" fn(Raw) -> c_int,
    make_image: unsafe extern "C" fn(Raw, *mut c_int) -> *mut Processed,
    clear: unsafe extern "C" fn(*mut Processed),
    close: unsafe extern "C" fn(Raw),
}

fn functions() -> Option<&'static Functions> {
    static FUNCTIONS: OnceLock<Option<Functions>> = OnceLock::new();
    FUNCTIONS
        .get_or_init(|| {
            let library = Library::open(&[c"libraw_r-25.dll", c"libraw_r-24.dll", c"libraw_r-23.dll", c"libraw_r.so.25", c"libraw_r.so.24", c"libraw_r.so.23", c"libraw_r.so"])?;
            // SAFETY: the types are those of libraw.h
            unsafe {
                Some(Functions {
                    init: library.get(c"libraw_init")?,
                    open: library.get(c"libraw_open_file")?,
                    unpack_thumb: library.get(c"libraw_unpack_thumb")?,
                    make_thumb: library.get(c"libraw_dcraw_make_mem_thumb")?,
                    unpack: library.get(c"libraw_unpack")?,
                    process: library.get(c"libraw_dcraw_process")?,
                    make_image: library.get(c"libraw_dcraw_make_mem_image")?,
                    clear: library.get(c"libraw_dcraw_clear_mem")?,
                    close: library.get(c"libraw_close")?,
                })
            }
        })
        .as_ref()
}

/// The photo at `path` as a JPEG; blocks
pub fn picture(path: &Path) -> Option<Vec<u8>> {
    let f = functions()?;
    let name = CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    // SAFETY: `raw` is closed on every way out, and nothing uses it after
    unsafe {
        let raw = (f.init)(0);
        if raw.is_null() {
            return None;
        }
        let read = || {
            if (f.open)(raw, name.as_ptr()) != 0 {
                return None;
            }
            // LibRaw gives a preview without its own EXIF data the
            // camera's: the date, the settings and which way is up
            let preview = ((f.unpack_thumb)(raw) == 0).then(|| take(f, (f.make_thumb)(raw, std::ptr::null_mut()))).flatten();
            if preview.as_ref().is_some_and(|(_, longest)| *longest >= GOOD_PREVIEW) {
                return preview;
            }
            let developed = ((f.unpack)(raw) == 0 && (f.process)(raw) == 0)
                .then(|| take(f, (f.make_image)(raw, std::ptr::null_mut())))
                .flatten();
            developed.or(preview)
        };
        let result = read();
        (f.close)(raw);
        result.map(|(jpeg, _)| jpeg)
    }
}

/// A picture LibRaw made, as a JPEG with its longest side; frees it
unsafe fn take(f: &Functions, image: *mut Processed) -> Option<(Vec<u8>, u32)> {
    if image.is_null() {
        return None;
    }
    // SAFETY: the data, `size` bytes long, follows the header
    let result = unsafe {
        let head = &*image;
        let data = std::slice::from_raw_parts(image.cast::<u8>().add(size_of::<Processed>()), head.size as usize);
        let (width, height) = (i32::from(head.width), i32::from(head.height));
        match head.kind {
            JPEG => {
                let size = crate::library::jpeg_exif_of(data).and_then(|(_, size)| size);
                Some((data.to_vec(), size.map_or(0, |(width, height)| width.max(height))))
            }
            BITMAP if head.colors == 3 && head.bits == 8 && data.len() >= (width * height * 3) as usize => {
                gtk::gdk_pixbuf::Pixbuf::from_bytes(
                    &glib::Bytes::from(data),
                    gtk::gdk_pixbuf::Colorspace::Rgb,
                    false,
                    8,
                    width,
                    height,
                    width * 3,
                )
                .save_to_bufferv("jpeg", &[("quality", "95")])
                .ok()
                .map(|jpeg| (jpeg, width.max(height) as u32))
            }
            _ => None,
        }
    };
    unsafe { (f.clear)(image) };
    result
}

/// A loader for `file`, a RAW photo or any other
pub async fn loader(file: gio::File) -> glycin::Loader {
    if let Some(path) = file.path().filter(|path| is_raw(path))
        && let Some(jpeg) = gio::spawn_blocking(move || picture(&path)).await.ok().flatten()
    {
        return glycin::Loader::new_vec(jpeg);
    }
    glycin::Loader::new(file)
}
