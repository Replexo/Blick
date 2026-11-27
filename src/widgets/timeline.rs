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

//! The gallery's timeline: rows of known heights, of which only the ones on
//! screen and a screen around them are built
//!
//! A list view guesses the height of rows it has not built yet, and month
//! headings are much lower than rows of photos, so its scroll position jumps
//! as rows come into view. Here every row's height is known up front, so
//! scrolling is steady and a point of the scrubber is an exact place.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::deps::*;

/// Builds the widget of the row at an index
type Builder = Box<dyn Fn(usize) -> gtk::Widget>;

mod imp {
    use super::*;

    #[derive(glib::Properties)]
    #[properties(wrapper_type = super::LpTimeline)]
    pub struct LpTimeline {
        #[property(override_interface = gtk::Scrollable, get, set = Self::set_hadjustment_inner, nullable)]
        pub(super) hadjustment: RefCell<Option<gtk::Adjustment>>,
        #[property(override_interface = gtk::Scrollable, get, set = Self::set_vadjustment_inner, nullable)]
        pub(super) vadjustment: RefCell<Option<gtk::Adjustment>>,
        #[property(override_interface = gtk::Scrollable, get, set, builder(gtk::ScrollablePolicy::Minimum))]
        pub(super) hscroll_policy: Cell<gtk::ScrollablePolicy>,
        #[property(override_interface = gtk::Scrollable, get, set, builder(gtk::ScrollablePolicy::Minimum))]
        pub(super) vscroll_policy: Cell<gtk::ScrollablePolicy>,

        /// Top of each row, and the total height last
        pub(super) tops: RefCell<Vec<i32>>,
        pub(super) builder: RefCell<Option<Builder>>,
        /// The rows built, by index
        pub(super) built: RefCell<HashMap<usize, gtk::Widget>>,
        pub(super) adjustment_handler: RefCell<Option<glib::SignalHandlerId>>,
        /// Scale drawn while the thumbnails grow or shrink
        pub(super) zoom_scale: Cell<f64>,
        pub(super) last_width: Cell<i32>,
        pub(super) on_width: RefCell<Option<Box<dyn Fn()>>>,
    }

    impl Default for LpTimeline {
        fn default() -> Self {
            Self {
                hadjustment: Default::default(),
                vadjustment: Default::default(),
                hscroll_policy: Cell::new(gtk::ScrollablePolicy::Minimum),
                vscroll_policy: Cell::new(gtk::ScrollablePolicy::Minimum),
                tops: Default::default(),
                builder: Default::default(),
                built: Default::default(),
                adjustment_handler: Default::default(),
                zoom_scale: Cell::new(1.),
                last_width: Cell::new(0),
                on_width: Default::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LpTimeline {
        const NAME: &'static str = "LpTimeline";
        type Type = super::LpTimeline;
        type ParentType = gtk::Widget;
        type Interfaces = (gtk::Scrollable,);
    }

    #[glib::derived_properties]
    impl ObjectImpl for LpTimeline {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().set_overflow(gtk::Overflow::Hidden);
        }

        fn dispose(&self) {
            for (_, widget) in self.built.borrow_mut().drain() {
                widget.unparent();
            }
        }
    }

    impl WidgetImpl for LpTimeline {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let scale = self.zoom_scale.get() as f32;
            if (scale - 1.).abs() > f32::EPSILON {
                snapshot.save();
                snapshot.scale(scale, scale);
                self.parent_snapshot(snapshot);
                snapshot.restore();
            } else {
                self.parent_snapshot(snapshot);
            }
        }

        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            match orientation {
                gtk::Orientation::Horizontal => (0, 0, -1, -1),
                _ => {
                    let total = self.total();
                    (0, total, -1, -1)
                }
            }
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            // A new width: the owner lays the rows out again, after this pass
            if self.last_width.replace(width) != width
                && let Some(on_width) = self.on_width.borrow().as_ref()
            {
                on_width();
            }
            if let Some(adjustment) = self.hadjustment.borrow().as_ref() {
                adjustment.configure(0., 0., width as f64, width as f64 * 0.1, width as f64 * 0.9, width as f64);
            }
            let total = self.total();
            let value = if let Some(adjustment) = self.vadjustment.borrow().as_ref() {
                let value = adjustment.value().clamp(0., (total - height).max(0) as f64);
                adjustment.configure(
                    value,
                    0.,
                    total.max(height) as f64,
                    height as f64 * 0.1,
                    height as f64 * 0.9,
                    height as f64,
                );
                value
            } else {
                0.
            };
            self.place_rows(width, height, value);
        }
    }

    impl ScrollableImpl for LpTimeline {}

    impl LpTimeline {
        pub(super) fn total(&self) -> i32 {
            self.tops.borrow().last().copied().unwrap_or(0)
        }

        fn set_hadjustment_inner(&self, adjustment: Option<gtk::Adjustment>) {
            self.hadjustment.replace(adjustment);
        }

        fn set_vadjustment_inner(&self, adjustment: Option<gtk::Adjustment>) {
            if let Some(old) = self.vadjustment.borrow().as_ref()
                && let Some(handler) = self.adjustment_handler.take()
            {
                old.disconnect(handler);
            }
            if let Some(adjustment) = &adjustment {
                let obj = self.obj();
                let handler = adjustment.connect_value_changed(glib::clone!(
                    #[weak]
                    obj,
                    move |_| obj.queue_allocate()
                ));
                self.adjustment_handler.replace(Some(handler));
            }
            self.vadjustment.replace(adjustment);
        }

        /// Builds the rows from a screen above to a screen below, drops the
        /// others, and puts each where it belongs
        fn place_rows(&self, width: i32, height: i32, value: f64) {
            let tops = self.tops.borrow();
            if tops.len() < 2 {
                return;
            }
            let rows = tops.len() - 1;
            let from = (value - height as f64).max(0.) as i32;
            let to = (value + 2. * height as f64) as i32;
            // First row whose bottom is below `from`
            let first = tops[1..].partition_point(|bottom| *bottom <= from);
            let mut last = first;
            while last < rows && tops[last] < to {
                last += 1;
            }

            let obj = self.obj();
            let mut built = self.built.borrow_mut();
            built.retain(|index, widget| {
                let keep = (first..last).contains(index);
                if !keep {
                    widget.unparent();
                }
                keep
            });
            for index in first..last {
                if !built.contains_key(&index)
                    && let Some(builder) = self.builder.borrow().as_ref()
                {
                    let widget = builder(index);
                    widget.set_parent(&*obj);
                    built.insert(index, widget);
                }
                if let Some(widget) = built.get(&index) {
                    let row_height = tops[index + 1] - tops[index];
                    let transform = gsk::Transform::new()
                        .translate(&graphene::Point::new(0., (tops[index] as f64 - value) as f32));
                    widget.allocate(width, row_height, -1, Some(transform));
                }
            }
        }
    }
}

glib::wrapper! {
    pub struct LpTimeline(ObjectSubclass<imp::LpTimeline>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Scrollable;
}

impl Default for LpTimeline {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl LpTimeline {
    /// Rows of `heights`, each built by `builder` when it comes near the
    /// screen; the scroll position stays where it is
    pub fn set_rows(&self, heights: &[i32], builder: impl Fn(usize) -> gtk::Widget + 'static) {
        let imp = self.imp();
        for (_, widget) in imp.built.borrow_mut().drain() {
            widget.unparent();
        }
        let mut tops = Vec::with_capacity(heights.len() + 1);
        let mut y = 0;
        tops.push(0);
        for height in heights {
            y += height;
            tops.push(y);
        }
        imp.tops.replace(tops);
        imp.builder.replace(Some(Box::new(builder)));
        self.queue_resize();
    }

    /// New heights for the same rows, as when the tiles grow with the
    /// window; the rows built stay
    pub fn set_heights(&self, heights: &[i32]) {
        let mut tops = Vec::with_capacity(heights.len() + 1);
        let mut y = 0;
        tops.push(0);
        for height in heights {
            y += height;
            tops.push(y);
        }
        self.imp().tops.replace(tops);
        self.queue_resize();
    }

    /// Calls `f` when the width changes
    pub fn connect_width_changed(&self, f: impl Fn() + 'static) {
        self.imp().on_width.replace(Some(Box::new(f)));
    }

    /// Draws the rows larger or smaller, for the zoom's animation
    pub fn set_zoom_scale(&self, scale: f64) {
        self.imp().zoom_scale.set(scale);
        self.queue_draw();
    }

    /// Height of all rows
    pub fn total_height(&self) -> i32 {
        self.imp().total()
    }

    /// Top of the row at `index`
    pub fn row_top(&self, index: usize) -> Option<i32> {
        self.imp().tops.borrow().get(index).copied()
    }

    /// The row at `y`, counted from the top of all rows
    pub fn row_at(&self, y: f64) -> Option<usize> {
        let tops = self.imp().tops.borrow();
        if tops.len() < 2 {
            return None;
        }
        let index = tops[1..].partition_point(|bottom| (*bottom as f64) <= y);
        Some(index.min(tops.len() - 2))
    }

    /// Scrolls so the row at `index` is at the top
    pub fn scroll_to_row(&self, index: usize) {
        if let (Some(top), Some(adjustment)) = (self.row_top(index), self.vadjustment()) {
            adjustment.set_value(top as f64);
        }
    }

    /// The rows built, which are the ones on screen and around it
    pub fn built_rows(&self) -> Vec<gtk::Widget> {
        self.imp().built.borrow().values().cloned().collect()
    }
}
