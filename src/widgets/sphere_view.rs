// Copyright (c) 2026 Blick contributors
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Looks around in a 360° photo: drag to turn, scroll to zoom

use std::cell::{Cell, RefCell};

use adw::subclass::prelude::*;
use gtk::prelude::*;

use crate::deps::*;

/// Drawn no wider than this, and stretched from there
const MAX_WIDTH: f32 = 1600.;
/// The photo's longest side kept in memory
const MAX_PHOTO: u32 = 8192;

/// The photo as RGB pixels
#[derive(Debug)]
struct Photo {
    pixels: glib::Bytes,
    width: usize,
    height: usize,
    stride: usize,
}

mod imp {
    use super::*;

    #[derive(Debug)]
    pub struct LpSphereView {
        pub(super) photo: RefCell<Option<Photo>>,
        /// Where it looks, in radians: around, and up or down
        pub(super) yaw: Cell<f32>,
        pub(super) pitch: Cell<f32>,
        /// Angle seen from top to bottom
        pub(super) angle: Cell<f32>,
        pub(super) start: Cell<(f32, f32)>,
        /// The last picture drawn, and for what
        #[allow(clippy::type_complexity)]
        pub(super) drawn: RefCell<Option<((i32, i32, f32, f32, f32), gdk::Texture)>>,
    }

    impl Default for LpSphereView {
        fn default() -> Self {
            Self {
                photo: RefCell::default(),
                yaw: Cell::default(),
                pitch: Cell::default(),
                angle: Cell::new(75_f32.to_radians()),
                start: Cell::default(),
                drawn: RefCell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LpSphereView {
        const NAME: &'static str = "LpSphereView";
        type Type = super::LpSphereView;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for LpSphereView {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_hexpand(true);
            obj.set_vexpand(true);
            obj.set_cursor_from_name(Some("grab"));

            let drag = gtk::GestureDrag::new();
            drag.connect_drag_begin(glib::clone!(
                #[weak]
                obj,
                move |gesture, _, _| {
                    // Not a swipe to the next photo
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    let imp = obj.imp();
                    imp.start.set((imp.yaw.get(), imp.pitch.get()));
                    obj.set_cursor_from_name(Some("grabbing"));
                }
            ));
            drag.connect_drag_update(glib::clone!(
                #[weak]
                obj,
                move |_, x, y| {
                    let imp = obj.imp();
                    let step = imp.angle.get() / obj.height().max(1) as f32;
                    let (yaw, pitch) = imp.start.get();
                    obj.look(yaw - x as f32 * step, pitch + y as f32 * step);
                }
            ));
            drag.connect_drag_end(glib::clone!(
                #[weak]
                obj,
                move |_, _, _| obj.set_cursor_from_name(Some("grab"))
            ));
            obj.add_controller(drag);

            let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
            scroll.connect_scroll(glib::clone!(
                #[weak]
                obj,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |_, _, y| {
                    obj.zoom(1. + y as f32 * 0.08);
                    glib::Propagation::Stop
                }
            ));
            obj.add_controller(scroll);

            let pinch = gtk::GestureZoom::new();
            let from = std::rc::Rc::new(Cell::new(1.));
            pinch.connect_begin(glib::clone!(
                #[weak]
                obj,
                #[strong]
                from,
                move |_, _| from.set(obj.imp().angle.get())
            ));
            pinch.connect_scale_changed(glib::clone!(
                #[weak]
                obj,
                move |_, scale| obj.set_angle(from.get() / scale as f32)
            ));
            obj.add_controller(pinch);
        }
    }

    impl WidgetImpl for LpSphereView {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let (width, height) = (obj.width(), obj.height());
            let photo = self.photo.borrow();
            let Some(photo) = photo.as_ref().filter(|_| width > 0 && height > 0) else {
                return;
            };
            let scale = (MAX_WIDTH / width as f32).min(obj.scale_factor() as f32);
            let (w, h) = ((width as f32 * scale) as i32, (height as f32 * scale) as i32);
            let key = (w.max(1), h.max(1), self.yaw.get(), self.pitch.get(), self.angle.get());
            let mut drawn = self.drawn.borrow_mut();
            if drawn.as_ref().is_none_or(|(old, _)| *old != key) {
                *drawn = Some((key, project(photo, key)));
            }
            if let Some((_, texture)) = drawn.as_ref() {
                snapshot.append_texture(texture, &graphene::Rect::new(0., 0., width as f32, height as f32));
            }
        }
    }
}

glib::wrapper! {
    pub struct LpSphereView(ObjectSubclass<imp::LpSphereView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl LpSphereView {
    /// The 360° photo in `file`
    pub async fn load(file: &gio::File) -> Option<Self> {
        let texture = match Self::texture(file).await {
            Ok(texture) => texture,
            Err(err) => {
                tracing::warn!("Could not load the 360° photo: {err}");
                return None;
            }
        };
        let mut downloader = gdk::TextureDownloader::new(&texture);
        downloader.set_format(gdk::MemoryFormat::R8g8b8);
        let (pixels, stride) = downloader.download_bytes();
        let photo = Photo { pixels, stride, width: texture.width() as usize, height: texture.height() as usize };
        let obj: Self = glib::Object::new();
        obj.imp().photo.replace(Some(photo));
        Some(obj)
    }

    async fn texture(file: &gio::File) -> Result<gdk::Texture, glycin::Error> {
        let mut image = glycin::Loader::new(file.clone()).load().await?;
        let request = glycin::FrameRequest::new().scale(MAX_PHOTO, MAX_PHOTO / 2);
        Ok(image.specific_frame(request).await?.texture())
    }

    fn look(&self, yaw: f32, pitch: f32) {
        let imp = self.imp();
        let limit = std::f32::consts::FRAC_PI_2;
        imp.yaw.set(yaw.rem_euclid(std::f32::consts::TAU));
        imp.pitch.set(pitch.clamp(-limit, limit));
        self.queue_draw();
    }

    /// Sees `factor` times as much as before
    fn zoom(&self, factor: f32) {
        self.set_angle(self.imp().angle.get() * factor);
    }

    fn set_angle(&self, angle: f32) {
        self.imp().angle.set(angle.clamp(20_f32.to_radians(), 110_f32.to_radians()));
        self.queue_draw();
    }
}

/// What is seen of `photo`, a map of the whole sphere, from its middle
fn project(photo: &Photo, (width, height, yaw, pitch, angle): (i32, i32, f32, f32, f32)) -> gdk::Texture {
    let (w, h) = (width as usize, height as usize);
    let mut out = vec![0_u8; w * h * 3];
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let rows = h.div_ceil(threads).max(1);
    let source: &[u8] = &photo.pixels;
    let (sin, cos) = pitch.sin_cos();
    // Size of a pixel one step away from the eye
    let step = 2. * (angle / 2.).tan() / h as f32;
    std::thread::scope(|scope| {
        for (part, rows_out) in out.chunks_mut(rows * w * 3).enumerate() {
            scope.spawn(move || {
                for (y, row) in rows_out.chunks_exact_mut(w * 3).enumerate() {
                    let up = (h as f32 / 2. - (part * rows + y) as f32 - 0.5) * step;
                    // Turned up or down by the pitch
                    let (rise, ahead) = (up * cos + sin, cos - up * sin);
                    for (x, pixel) in row.chunks_exact_mut(3).enumerate() {
                        let side = (x as f32 + 0.5 - w as f32 / 2.) * step;
                        let around = side.atan2(ahead) + yaw;
                        let above = rise.atan2(side.hypot(ahead));
                        // The middle of the photo is straight ahead
                        let u = (around / std::f32::consts::TAU + 0.5).rem_euclid(1.) * photo.width as f32;
                        let v = (0.5 - above / std::f32::consts::PI) * photo.height as f32;
                        sample(photo, source, u - 0.5, v - 0.5, pixel);
                    }
                }
            });
        }
    });
    gdk::MemoryTexture::new(width, height, gdk::MemoryFormat::R8g8b8, &glib::Bytes::from_owned(out), w * 3).upcast()
}

/// The colour at (`u`, `v`), between the four pixels around it; the left and
/// right edges meet
fn sample(photo: &Photo, source: &[u8], u: f32, v: f32, out: &mut [u8]) {
    let (left, top) = (u.floor(), v.floor());
    let (fx, fy) = (((u - left) * 256.) as u32, ((v - top) * 256.) as u32);
    let x0 = (left as i64).rem_euclid(photo.width as i64) as usize;
    let x1 = (x0 + 1) % photo.width;
    let y0 = (top.max(0.) as usize).min(photo.height - 1);
    let y1 = ((top + 1.).max(0.) as usize).min(photo.height - 1);
    let at = |x: usize, y: usize| &source[y * photo.stride + x * 3..][..3];
    let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
    for (i, value) in out.iter_mut().enumerate() {
        let above = u32::from(a[i]) * (256 - fx) + u32::from(b[i]) * fx;
        let below = u32::from(c[i]) * (256 - fx) + u32::from(d[i]) * fx;
        *value = ((above * (256 - fy) + below * fy) >> 16) as u8;
    }
}
