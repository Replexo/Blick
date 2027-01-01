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
        pub(super) last_width: Cell<i32>,
        pub(super) on_width: RefCell<Option<Box<dyn Fn()>>>,
        /// While the zoom changes: where each thumbnail was, by its path,
        /// and the zoom's ratio, so each one grows or shrinks from there
        /// to its new place
        pub(super) zoom_from: RefCell<Option<(HashMap<String, graphene::Rect>, f64)>>,
        pub(super) zoom_progress: Cell<f64>,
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
                last_width: Cell::new(0),
                on_width: Default::default(),
                zoom_from: Default::default(),
                zoom_progress: Cell::new(1.),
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
            let from = self.zoom_from.borrow();
            let Some((old, ratio)) = from.as_ref() else {
                drop(from);
                self.parent_snapshot(snapshot);
                return;
            };
            // Like the iPhone: every thumbnail moves and grows or shrinks
            // from where it was to where it goes; titles keep their size
            let obj = self.obj();
            let t = self.zoom_progress.get().clamp(0., 1.) as f32;
            let lerp = |a: f32, b: f32| a + (b - a) * t;
            let mut child = obj.first_child();
            while let Some(row) = child {
                let mut tiles = Vec::new();
                collect_tiles(&row, &mut tiles);
                // Titles slide to their new place at their own size
                if tiles.is_empty() {
                    let key = row_key(&row);
                    match (row.compute_bounds(&*obj), key.and_then(|key| old.get(&key).copied())) {
                        (Some(to), from) => {
                            let r = *ratio as f32;
                            let start_y = from.map_or(to.y() / r, |from| from.y());
                            snapshot.save();
                            snapshot.translate(&graphene::Point::new(0., lerp(start_y, to.y()) - to.y()));
                            obj.snapshot_child(&row, snapshot);
                            snapshot.restore();
                        }
                        _ => obj.snapshot_child(&row, snapshot),
                    }
                }
                for tile in tiles {
                    let Some(to) = tile.compute_bounds(&*obj) else {
                        continue;
                    };
                    let name = tile.widget_name().to_string();
                    // One not shown before comes from where it would have
                    // been at the old size
                    let start = old.get(&name).copied().unwrap_or_else(|| {
                        let r = *ratio as f32;
                        graphene::Rect::new(to.x() / r, to.y() / r, to.width() / r, to.height() / r)
                    });
                    let rect = graphene::Rect::new(
                        lerp(start.x(), to.x()),
                        lerp(start.y(), to.y()),
                        lerp(start.width(), to.width()),
                        lerp(start.height(), to.height()),
                    );
                    // The row drawn clipped to this thumbnail, moved and
                    // scaled from its new place to where it is on the way
                    snapshot.save();
                    snapshot.translate(&graphene::Point::new(rect.x(), rect.y()));
                    snapshot.scale(
                        rect.width() / to.width().max(1.),
                        rect.height() / to.height().max(1.),
                    );
                    snapshot.translate(&graphene::Point::new(-to.x(), -to.y()));
                    snapshot.push_clip(&to);
                    obj.snapshot_child(&row, snapshot);
                    snapshot.pop();
                    snapshot.restore();
                }
                child = row.next_sibling();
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
            let began = std::time::Instant::now();
            let mut made = 0;
            for index in first..last {
                if !built.contains_key(&index)
                    && let Some(builder) = self.builder.borrow().as_ref()
                {
                    let widget = builder(index);
                    widget.set_parent(&*obj);
                    built.insert(index, widget);
                    made += 1;
                }
                if let Some(widget) = built.get(&index) {
                    let row_height = tops[index + 1] - tops[index];
                    let transform = gsk::Transform::new()
                        .translate(&graphene::Point::new(0., (tops[index] as f64 - value) as f32));
                    widget.allocate(width, row_height, -1, Some(transform));
                }
            }
            if made > 0 {
                tracing::trace!(target: "blick::perf", "perf: rows {made} built and placed in {:.2} ms", crate::perf::ms(began));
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
    /// Notes where each thumbnail is now, so the zoom to `ratio` times
    /// the size moves and scales each one to its new place
    pub fn start_zoom(&self, ratio: f64) {
        let imp = self.imp();
        let mut old = HashMap::new();
        let mut child = self.first_child();
        while let Some(row) = child {
            let mut tiles = Vec::new();
            collect_tiles(&row, &mut tiles);
            if tiles.is_empty()
                && let (Some(key), Some(bounds)) = (row_key(&row), row.compute_bounds(self))
            {
                old.insert(key, bounds);
            }
            for tile in tiles {
                if let Some(bounds) = tile.compute_bounds(self) {
                    old.insert(tile.widget_name().to_string(), bounds);
                }
            }
            child = row.next_sibling();
        }
        imp.zoom_from.replace(Some((old, ratio)));
        imp.zoom_progress.set(0.);
        self.queue_draw();
    }

    /// How far the zoom is, from 0 to 1, where it ends
    pub fn set_zoom_progress(&self, progress: f64) {
        let imp = self.imp();
        imp.zoom_progress.set(progress);
        if progress >= 1. {
            imp.zoom_from.replace(None);
        }
        self.queue_draw();
    }

    pub fn connect_width_changed(&self, f: impl Fn() + 'static) {
        self.imp().on_width.replace(Some(Box::new(f)));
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

/// The thumbnails inside `widget`, which the gallery marks
fn collect_tiles(widget: &gtk::Widget, out: &mut Vec<gtk::Widget>) {
    if widget.has_css_class("gallery-tile") {
        out.push(widget.clone());
        return;
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        collect_tiles(&current, out);
        child = current.next_sibling();
    }
}

/// A name for a row without thumbnails, such as a month title, from its text
fn row_key(widget: &gtk::Widget) -> Option<String> {
    fn texts(widget: &gtk::Widget, out: &mut String) {
        if let Some(label) = widget.downcast_ref::<gtk::Label>() {
            out.push_str(&label.label());
            out.push('|');
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            texts(&current, out);
            child = current.next_sibling();
        }
    }
    let mut out = String::from("title:");
    texts(widget, &mut out);
    (out.len() > 6).then_some(out)
}
