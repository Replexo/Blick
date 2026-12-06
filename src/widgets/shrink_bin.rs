// SPDX-License-Identifier: GPL-3.0-or-later

//! A bin that shrinks and fades its child, for leaving a photo with a swipe
//!
//! At `progress` 0 the child shows as usual; towards 1 it shrinks to the
//! middle and fades out, over a backdrop of what was shown before.

use adw::prelude::*;
use adw::subclass::prelude::*;

use crate::deps::*;

mod imp {
    use std::cell::Cell;

    use super::*;

    #[derive(Debug, Default)]
    pub struct LpShrinkBin {
        pub(super) progress: Cell<f64>,
        /// Drawn behind the shrinking child: what was shown before it
        pub(super) backdrop: std::cell::RefCell<Option<gdk::Paintable>>,
        /// The photo or video, which shrinks while the rest fades out
        pub(super) focus: std::cell::RefCell<Option<(gtk::Widget, gtk::WidgetPaintable, Option<graphene::Rect>)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LpShrinkBin {
        const NAME: &'static str = "LpShrinkBin";
        type Type = super::LpShrinkBin;
        type ParentType = adw::Bin;
    }

    impl ObjectImpl for LpShrinkBin {}

    impl WidgetImpl for LpShrinkBin {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let Some(child) = obj.child() else {
                return;
            };
            let progress = self.progress.get().clamp(0., 1.);
            if progress <= 0. {
                obj.snapshot_child(&child, snapshot);
                return;
            }
            let (width, height) = (obj.width() as f32, obj.height() as f32);
            if let Some(backdrop) = self.backdrop.borrow().as_ref() {
                backdrop.snapshot(snapshot, f64::from(width), f64::from(height));
            }
            let scale = 1. - 0.55 * progress as f32;
            let focus = self.focus.borrow();
            let bounds = focus
                .as_ref()
                .and_then(|(widget, paintable, clip)| {
                    Some((widget.compute_bounds(&*obj)?, paintable, *clip))
                });
            let Some((bounds, paintable, clip)) = bounds else {
                // Nothing to single out: everything shrinks
                snapshot.save();
                snapshot.push_opacity(1. - 0.5 * progress);
                snapshot.translate(&graphene::Point::new(width / 2., height / 2.));
                snapshot.scale(scale, scale);
                snapshot.translate(&graphene::Point::new(-width / 2., -height / 2.));
                obj.snapshot_child(&child, snapshot);
                snapshot.pop();
                snapshot.restore();
                return;
            };
            // The bars, strip and background fade out quickly
            snapshot.push_opacity((1. - progress * 3.).max(0.));
            obj.snapshot_child(&child, snapshot);
            snapshot.pop();
            // The photo shrinks about its middle
            let centre = bounds.center();
            snapshot.save();
            // and fades as it goes
            snapshot.push_opacity(1. - progress);
            snapshot.translate(&centre);
            snapshot.scale(scale, scale);
            snapshot.translate(&graphene::Point::new(
                -bounds.width() / 2.,
                -bounds.height() / 2.,
            ));
            // Only the photo, not the background around it
            if let Some(clip) = clip {
                snapshot.push_clip(&clip);
            }
            paintable.snapshot(snapshot, f64::from(bounds.width()), f64::from(bounds.height()));
            if clip.is_some() {
                snapshot.pop();
            }
            snapshot.pop();
            snapshot.restore();
        }
    }

    impl BinImpl for LpShrinkBin {}
}

glib::wrapper! {
    pub struct LpShrinkBin(ObjectSubclass<imp::LpShrinkBin>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Buildable, gtk::Accessible, gtk::ConstraintTarget;
}

impl Default for LpShrinkBin {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl LpShrinkBin {
    pub fn progress(&self) -> f64 {
        self.imp().progress.get()
    }

    /// What shows behind the child while it shrinks
    pub fn set_backdrop(&self, backdrop: Option<gdk::Paintable>) {
        self.imp().backdrop.replace(backdrop);
    }

    /// The widget that shrinks while everything else fades, or `None` to
    /// shrink everything
    /// `clip`, in the widget's coordinates, is the part of it that shows
    pub fn set_focus(&self, focus: Option<(&gtk::Widget, Option<graphene::Rect>)>) {
        self.imp().focus.replace(focus.map(|(widget, clip)| {
            (widget.clone(), gtk::WidgetPaintable::new(Some(widget)), clip)
        }));
    }

    pub fn set_progress(&self, progress: f64) {
        self.imp().progress.set(progress);
        self.queue_draw();
    }
}
