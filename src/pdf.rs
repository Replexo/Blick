// Copyright (c) 2026 Blick contributors
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! PDF books, drawn page by page with Poppler

use std::ffi::{CString, c_char, c_double, c_int, c_void};
use std::path::Path;
use std::sync::OnceLock;

use crate::deps::*;
use crate::dynlib::Library;

type Object = *mut c_void;

struct Functions {
    open: unsafe extern "C" fn(*const c_char, *const c_char, *mut *mut glib::ffi::GError) -> Object,
    pages: unsafe extern "C" fn(Object) -> c_int,
    page: unsafe extern "C" fn(Object, c_int) -> Object,
    size: unsafe extern "C" fn(Object, *mut c_double, *mut c_double),
    render: unsafe extern "C" fn(Object, *mut c_void),
}

fn functions() -> Option<&'static Functions> {
    static FUNCTIONS: OnceLock<Option<Functions>> = OnceLock::new();
    FUNCTIONS
        .get_or_init(|| {
            let library = Library::open(&[c"libpoppler-glib-8.dll", c"libpoppler-glib.so.8", c"libpoppler-glib.so"])?;
            // SAFETY: the types are those of poppler.h
            unsafe {
                Some(Functions {
                    open: library.get(c"poppler_document_new_from_file")?,
                    pages: library.get(c"poppler_document_get_n_pages")?,
                    page: library.get(c"poppler_document_get_page")?,
                    size: library.get(c"poppler_page_get_size")?,
                    render: library.get(c"poppler_page_render")?,
                })
            }
        })
        .as_ref()
}

/// An open PDF; each thread opens its own
pub struct Document(Object, &'static Functions);

impl Drop for Document {
    fn drop(&mut self) {
        // SAFETY: the one reference made in `open`
        unsafe { glib::gobject_ffi::g_object_unref(self.0.cast()) };
    }
}

impl Document {
    pub fn open(path: &Path) -> Result<Self, String> {
        let f = functions().ok_or("Reading PDF files needs Poppler, which is not installed")?;
        let uri = glib::filename_to_uri(path, None).map_err(|err| err.to_string())?;
        let uri = CString::new(uri.as_str()).map_err(|err| err.to_string())?;
        let mut error = std::ptr::null_mut();
        // SAFETY: `uri` lives through the call, and the error is freed
        unsafe {
            let document = (f.open)(uri.as_ptr(), std::ptr::null(), &mut error);
            if !error.is_null() {
                // Code 1 is a password that is needed or wrong
                let locked = (*error).code == 1;
                glib::ffi::g_error_free(error);
                if locked {
                    return Err("This PDF is protected with a password".into());
                }
            }
            if document.is_null() { Err("Could not open the PDF".into()) } else { Ok(Self(document, f)) }
        }
    }

    pub fn pages(&self) -> usize {
        // SAFETY: the document is open
        unsafe { (self.1.pages)(self.0) }.max(0) as usize
    }

    /// Page `number`, from 0, as a JPEG with a longest side of `longest`
    pub fn page(&self, number: usize, longest: f64) -> Option<Vec<u8>> {
        // SAFETY: the page is let go after it is drawn
        unsafe {
            let page = (self.1.page)(self.0, number as c_int);
            if page.is_null() {
                return None;
            }
            let drawn = self.draw(page, longest);
            glib::gobject_ffi::g_object_unref(page.cast());
            drawn
        }
    }

    unsafe fn draw(&self, page: Object, longest: f64) -> Option<Vec<u8>> {
        let (mut width, mut height) = (0., 0.);
        // SAFETY: `page` is a page of this document
        unsafe { (self.1.size)(page, &mut width, &mut height) };
        if !(width > 0. && height > 0.) {
            return None;
        }
        let scale = longest / f64::max(width, height);
        let (w, h) = (((width * scale).round() as i32).max(1), ((height * scale).round() as i32).max(1));
        let mut surface = cairo::ImageSurface::create(cairo::Format::Rgb24, w, h).ok()?;
        {
            let context = cairo::Context::new(&surface).ok()?;
            context.set_source_rgb(1., 1., 1.);
            context.paint().ok()?;
            context.scale(scale, scale);
            // SAFETY: draws on the context, which lives through the call
            unsafe { (self.1.render)(page, context.to_raw_none().cast()) };
        }
        surface.flush();
        let stride = surface.stride() as usize;
        let data = surface.data().ok()?;
        let rgb: Vec<u8> = (0..h as usize)
            .flat_map(|y| {
                data[y * stride..][..w as usize * 4].chunks_exact(4).flat_map(|pixel| {
                    let pixel = u32::from_ne_bytes([pixel[0], pixel[1], pixel[2], pixel[3]]);
                    [(pixel >> 16) as u8, (pixel >> 8) as u8, pixel as u8]
                })
            })
            .collect();
        gtk::gdk_pixbuf::Pixbuf::from_bytes(
            &glib::Bytes::from_owned(rgb),
            gtk::gdk_pixbuf::Colorspace::Rgb,
            false,
            8,
            w,
            h,
            w * 3,
        )
        .save_to_bufferv("jpeg", &[("quality", "90")])
        .ok()
    }
}
