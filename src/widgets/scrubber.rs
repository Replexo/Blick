// Copyright (c) 2026 Replexo
// Based on the scrubber of Verso by Jakob Hviid, MIT License
// <https://github.com/jakobhviid/verso>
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

//! The timeline's scrubber: a strip at the grid's right edge with the years
//! down it, each month a dot and a mark where the grid is. Pointing at it
//! names the month; a click or a drag goes to exactly the place it points
//! at. Each month takes the room the grid gives it, so the strip follows the
//! grid.

use std::cell::{Cell, RefCell};

use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::deps::*;

/// The strip's width
pub const WIDTH: i32 = 38;
const PAD: f32 = 14.;

/// Called with the place in the grid a click or drag points at
type Jump = Box<dyn Fn(f64)>;

/// A month of the timeline, with where it starts in the grid
#[derive(Debug, Clone)]
pub struct Month {
    pub year: i32,
    pub title: String,
    pub top: f64,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct LpScrubber {
        pub(super) months: RefCell<Vec<Month>>,
        /// Height of the whole grid and of the part in view
        pub(super) total: Cell<f64>,
        pub(super) viewport: Cell<f64>,
        /// The grid's scroll position
        pub(super) value: Cell<f64>,
        /// Where the pointer is, while over the strip
        pub(super) hover: Cell<Option<f32>>,
        pub(super) on_jump: RefCell<Option<Jump>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LpScrubber {
        const NAME: &'static str = "LpScrubber";
        type Type = super::LpScrubber;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for LpScrubber {}

    impl WidgetImpl for LpScrubber {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            match orientation {
                gtk::Orientation::Horizontal => (WIDTH, WIDTH, -1, -1),
                _ => (0, 0, -1, -1),
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let widget = self.obj();
            let months = self.months.borrow();
            let (width, height) = (widget.width() as f32, widget.height() as f32);
            if months.len() < 2 || height < 4. * PAD {
                return;
            }
            let range = widget.range();
            let ink = widget.color();
            let dim = gdk::RGBA::new(ink.red(), ink.green(), ink.blue(), 0.55);
            let faint = gdk::RGBA::new(ink.red(), ink.green(), ink.blue(), 0.3);
            let accent = crate::application::accent_rgba();

            // Each month a dot
            for month in months.iter() {
                let y = strip_y(height, month.top / range);
                snapshot.append_color(&faint, &graphene::Rect::new(width - 7., y, 3., 2.));
            }
            // Each year its label, where it has room
            let label_height = widget.create_pango_layout(Some("2000")).pixel_size().1 as f32;
            let mut last_label = f32::NEG_INFINITY;
            let mut last_year = None;
            for month in months.iter() {
                if last_year == Some(month.year) {
                    continue;
                }
                last_year = Some(month.year);
                let y = strip_y(height, month.top / range);
                // At least 24 px apart, so labels never touch
                if y - last_label < (label_height + 8.).max(24.) {
                    continue;
                }
                last_label = y;
                let layout = widget.create_pango_layout(None);
                layout.set_markup(&format!("<span size=\"small\">{}</span>", month.year));
                let (text_width, text_height) = layout.pixel_size();
                snapshot.save();
                snapshot.translate(&graphene::Point::new(
                    width - 11. - text_width as f32,
                    (y - text_height as f32 / 2.).max(0.),
                ));
                snapshot.append_layout(&layout, &dim);
                snapshot.restore();
            }
            // Where the grid is
            let y = strip_y(height, self.value.get() / range);
            snapshot.append_color(&accent, &graphene::Rect::new(width - 18., y - 1., 18., 3.));

            // The month pointed at, left of the strip over the grid
            if let Some(y) = self.hover.get() {
                snapshot.append_color(&ink, &graphene::Rect::new(0., y - 0.5, width, 1.));
                let place = fraction_at(height, y) * range;
                if let Some(month) = months.iter().rev().find(|month| month.top <= place).or(months.first()) {
                    let layout = widget.create_pango_layout(Some(&month.title));
                    let (text_width, text_height) = layout.pixel_size();
                    let (box_width, box_height) = (text_width as f32 + 12., text_height as f32 + 4.);
                    let top = (y - box_height / 2.).clamp(0., (height - box_height).max(0.));
                    let left = -box_width - 4.;
                    let rect = graphene::Rect::new(left, top, box_width, box_height);
                    snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(rect, box_height / 2.));
                    snapshot.append_color(&accent, &rect);
                    snapshot.pop();
                    snapshot.save();
                    snapshot.translate(&graphene::Point::new(left + 6., top + 2.));
                    snapshot.append_layout(&layout, &gdk::RGBA::WHITE);
                    snapshot.restore();
                }
            }
        }
    }
}

glib::wrapper! {
    pub struct LpScrubber(ObjectSubclass<imp::LpScrubber>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// Length of the months' part of a strip of `height`, between its pads
fn span(height: f32) -> f32 {
    (height - 2. * PAD).max(1.)
}

/// Where a fraction of the grid is down a strip of `height`
fn strip_y(height: f32, fraction: f64) -> f32 {
    PAD + fraction.clamp(0., 1.) as f32 * span(height)
}

/// The fraction of the grid at `y` down a strip of `height`
fn fraction_at(height: f32, y: f32) -> f64 {
    f64::from(((y - PAD) / span(height)).clamp(0., 1.))
}

impl Default for LpScrubber {
    fn default() -> Self {
        let scrubber: Self = glib::Object::builder()
            .property("halign", gtk::Align::End)
            .property("valign", gtk::Align::Fill)
            .property("visible", false)
            .build();
        scrubber.set_cursor_from_name(Some("pointer"));
        scrubber.update_property(&[gtk::accessible::Property::Label(&crate::util::gettext::gettext(
            "Timeline",
        ))]);

        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion(|controller, _, y| {
            if let Some(scrubber) = controller.widget().and_downcast::<Self>() {
                scrubber.imp().hover.set(Some(y as f32));
                scrubber.queue_draw();
            }
        });
        motion.connect_leave(|controller| {
            if let Some(scrubber) = controller.widget().and_downcast::<Self>() {
                scrubber.imp().hover.set(None);
                scrubber.queue_draw();
            }
        });
        scrubber.add_controller(motion);

        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(|gesture, _, y| {
            if let Some(scrubber) = gesture.widget().and_downcast::<Self>() {
                scrubber.jump(y as f32);
            }
        });
        drag.connect_drag_update(|gesture, _, dy| {
            let (Some(scrubber), Some((_, y))) =
                (gesture.widget().and_downcast::<Self>(), gesture.start_point())
            else {
                return;
            };
            let y = (y + dy) as f32;
            scrubber.imp().hover.set(Some(y));
            scrubber.jump(y);
        });
        scrubber.add_controller(drag);
        scrubber
    }
}

impl LpScrubber {
    /// How far the grid scrolls
    fn range(&self) -> f64 {
        let imp = self.imp();
        (imp.total.get() - imp.viewport.get()).max(1.)
    }

    fn jump(&self, y: f32) {
        let place = fraction_at(self.height() as f32, y) * self.range();
        if let Some(on_jump) = self.imp().on_jump.borrow().as_ref() {
            on_jump(place);
        }
    }

    /// The timeline's months and the grid's height; fewer than two months
    /// hide the strip
    /// Whether the pointer is over it or dragging it
    pub fn is_pointed(&self) -> bool {
        self.imp().hover.get().is_some()
    }

    pub fn set_months(&self, months: Vec<Month>, total: f64) {
        self.set_visible(months.len() >= 2);
        self.imp().months.replace(months);
        self.imp().total.set(total);
        self.queue_draw();
    }

    /// Where the grid is scrolled to, and how much of it shows
    pub fn set_view(&self, value: f64, viewport: f64) {
        let imp = self.imp();
        if imp.value.replace(value) != value || imp.viewport.replace(viewport) != viewport {
            self.queue_draw();
        }
    }

    /// Calls `jump` with the place in the grid the strip is clicked or
    /// dragged to
    pub fn connect_jump(&self, jump: impl Fn(f64) + 'static) {
        self.imp().on_jump.replace(Some(Box::new(jump)));
    }
}
