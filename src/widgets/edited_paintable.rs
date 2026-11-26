// Copyright (c) 2026 Replexo
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <http://www.gnu.org/licenses/>.
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! A video's frames with the photo tabs' edits drawn on them

use std::cell::RefCell;

use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::deps::*;
use crate::editing::frame_view::FrameView;

mod imp {
    use super::*;

    #[derive(Debug, Default)]
    pub struct LpEditedPaintable {
        pub(super) frames: RefCell<Option<gdk::Paintable>>,
        pub(super) view: RefCell<FrameView>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LpEditedPaintable {
        const NAME: &'static str = "LpEditedPaintable";
        type Type = super::LpEditedPaintable;
        type Interfaces = (gdk::Paintable,);
    }

    impl ObjectImpl for LpEditedPaintable {}

    impl PaintableImpl for LpEditedPaintable {
        fn intrinsic_width(&self) -> i32 {
            self.size().map_or(0, |(width, _)| width.round() as i32)
        }

        fn intrinsic_height(&self) -> i32 {
            self.size().map_or(0, |(_, height)| height.round() as i32)
        }

        fn snapshot(&self, snapshot: &gdk::Snapshot, width: f64, height: f64) {
            let Some(frames) = self.frames.borrow().clone() else {
                return;
            };
            let Some(snapshot) = snapshot.downcast_ref::<gtk::Snapshot>() else {
                frames.snapshot(snapshot, width, height);
                return;
            };
            self.view.borrow().snapshot(&frames, snapshot, width, height);
        }
    }

    impl LpEditedPaintable {
        /// The edited size, once the video's size is known
        fn size(&self) -> Option<(f64, f64)> {
            let frames = self.frames.borrow().clone()?;
            let view = self.view.borrow();
            if view.is_identity() || view.frame_size.0 < 1. {
                let (width, height) = (frames.intrinsic_width(), frames.intrinsic_height());
                return (width > 0 && height > 0).then_some((width as f64, height as f64));
            }
            Some(view.size())
        }
    }
}

glib::wrapper! {
    pub struct LpEditedPaintable(ObjectSubclass<imp::LpEditedPaintable>)
        @implements gdk::Paintable;
}

impl LpEditedPaintable {
    /// Shows `frames`, the video, with the edits set later
    pub fn new(frames: &gdk::Paintable) -> Self {
        let obj: Self = glib::Object::new();
        obj.imp().frames.replace(Some(frames.clone()));
        frames.connect_invalidate_contents(glib::clone!(
            #[weak]
            obj,
            move |_| obj.invalidate_contents()
        ));
        frames.connect_invalidate_size(glib::clone!(
            #[weak]
            obj,
            move |_| obj.invalidate_size()
        ));
        obj
    }

    pub fn set_view(&self, view: FrameView) {
        self.imp().view.replace(view);
        self.invalidate_size();
        self.invalidate_contents();
    }
}
