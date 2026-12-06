// SPDX-License-Identifier: GPL-3.0-or-later

//! A bin that shrinks and fades its child, for leaving a photo with a swipe
//!
//! At `progress` 0 the child shows as usual; towards 1 it shrinks to the
//! middle and fades out.

use adw::prelude::*;
use adw::subclass::prelude::*;

use crate::deps::*;

mod imp {
    use std::cell::Cell;

    use super::*;

    #[derive(Debug, Default)]
    pub struct LpShrinkBin {
        pub(super) progress: Cell<f64>,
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
            let scale = 1. - 0.55 * progress as f32;
            snapshot.save();
            snapshot.push_opacity(1. - 0.8 * progress);
            snapshot.translate(&graphene::Point::new(width / 2., height / 2.));
            snapshot.scale(scale, scale);
            snapshot.translate(&graphene::Point::new(-width / 2., -height / 2.));
            obj.snapshot_child(&child, snapshot);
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

    pub fn set_progress(&self, progress: f64) {
        self.imp().progress.set(progress);
        self.queue_draw();
    }
}
