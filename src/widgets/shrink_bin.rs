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
        /// A still picture of it is drawn instead, and the widget itself
        /// is hidden, so nothing of it stays behind
        /// and whether the picture is the photo alone, the size of `clip`
        pub(super) focus: std::cell::RefCell<Option<(gtk::Widget, gdk::Paintable, Option<graphene::Rect>, bool)>>,
        /// The widget's own opacity, given back when the focus ends
        pub(super) focus_opacity: Cell<f64>,
        /// Where the photo goes as it shrinks, such as the thumbnail it
        /// grows out of; `None` drops it down from the middle
        pub(super) origin: Cell<Option<graphene::Rect>>,
        /// The thumbnail a photo swiped down goes back into, straight from
        /// where it was
        pub(super) landing: Cell<Option<graphene::Rect>>,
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
                // Growing out of a thumbnail, the grid gives way to the
                // window's own background as the photo grows
                let growing = self.origin.get().is_some();
                if growing {
                    snapshot.push_opacity(progress);
                }
                backdrop.snapshot(snapshot, f64::from(width), f64::from(height));
                if growing {
                    snapshot.pop();
                }
            }
            let scale = 1. - 0.55 * progress as f32;
            let focus = self.focus.borrow();
            let bounds = focus
                .as_ref()
                .and_then(|(widget, paintable, clip, own)| {
                    Some((widget.compute_bounds(&*obj)?, paintable, *clip, *own))
                });
            let Some((bounds, paintable, clip, own)) = bounds else {
                // Growing out of a thumbnail, before the photo is there
                if self.origin.get().is_some() {
                    return;
                }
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
            // Growing out of a thumbnail, they come in with the photo
            let fade = if self.origin.get().is_some() { 1. - progress } else { (1. - progress * 3.).max(0.) };
            snapshot.push_opacity(fade);
            obj.snapshot_child(&child, snapshot);
            snapshot.pop();
            // The photo shrinks and slides down, as if pushed away by the
            // fingers, fading as it goes; or it shrinks into its thumbnail
            let p = progress as f32;
            let middle = bounds.center();
            // Where the widget's middle goes, and its scale, so that the
            // photo in it fills `thumbnail`, as it does there
            let shown = clip.unwrap_or_else(|| graphene::Rect::new(0., 0., bounds.width(), bounds.height()));
            let fill = |thumbnail: graphene::Rect| {
                (thumbnail.width() / shown.width().max(1.)).max(thumbnail.height() / shown.height().max(1.))
            };
            let seat = |thumbnail: graphene::Rect| {
                let end = fill(thumbnail);
                // The photo's middle is not always the widget's
                let offset = (
                    bounds.width() / 2. - shown.center().x(),
                    bounds.height() / 2. - shown.center().y(),
                );
                let to = thumbnail.center();
                (graphene::Point::new(to.x() + offset.0 * end, to.y() + offset.1 * end), end)
            };
            let between = |(from, a): (graphene::Point, f32), (to, b): (graphene::Point, f32), t: f32| {
                let point =
                    graphene::Point::new(from.x() + (to.x() - from.x()) * t, from.y() + (to.y() - from.y()) * t);
                (point, a + (b - a) * t)
            };
            let pushed = (graphene::Point::new(middle.x(), middle.y() + height * 0.3 * p), scale);
            // It stays solid on the way out of its thumbnail or back into it
            let thumbnail = self.origin.get().or(self.landing.get());
            let ((centre, scale), opacity) = match thumbnail {
                Some(thumbnail) => (between((middle, 1.), seat(thumbnail), p), 1.),
                None => (pushed, 1. - progress),
            };
            // Cropped to the thumbnail's shape on the way there
            let visible = thumbnail.map_or(shown, |thumbnail| {
                let end = fill(thumbnail).max(f32::EPSILON);
                let width = shown.width() + (thumbnail.width() / end - shown.width()) * p;
                let height = shown.height() + (thumbnail.height() / end - shown.height()) * p;
                let middle = shown.center();
                graphene::Rect::new(middle.x() - width / 2., middle.y() - height / 2., width, height)
            });
            snapshot.save();
            snapshot.push_opacity(opacity);
            snapshot.translate(&centre);
            snapshot.scale(scale, scale);
            snapshot.translate(&graphene::Point::new(
                -bounds.width() / 2.,
                -bounds.height() / 2.,
            ));
            // Only the photo, not the background around it
            if clip.is_some() {
                snapshot.push_clip(&visible);
            }
            match clip {
                Some(clip) if own => {
                    snapshot.translate(&graphene::Point::new(clip.x(), clip.y()));
                    paintable.snapshot(snapshot, f64::from(clip.width()), f64::from(clip.height()));
                }
                _ => paintable.snapshot(snapshot, f64::from(bounds.width()), f64::from(bounds.height())),
            }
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
    /// `clip`, in the widget's coordinates, is the part of it that shows,
    /// and `picture` what is in it, when that is known
    pub fn set_focus(&self, focus: Option<(&gtk::Widget, Option<graphene::Rect>, Option<gdk::Paintable>)>) {
        let imp = self.imp();
        if let Some((old, ..)) = imp.focus.take() {
            old.set_opacity(imp.focus_opacity.get());
        }
        imp.focus.replace(focus.map(|(widget, clip, picture)| {
            // A photo is drawn from its own picture, and hidden itself so
            // nothing of it stays behind; anything else as it shows
            let picture = picture.or_else(|| {
                let image = widget.downcast_ref::<crate::widgets::LpImage>()?;
                image.picture_at(f64::from(clip?.width().max(clip?.height())))
            });
            imp.focus_opacity.set(widget.opacity());
            let own = picture.is_some();
            let paintable = match picture {
                Some(picture) => {
                    widget.set_opacity(0.);
                    picture
                }
                None => gtk::WidgetPaintable::new(Some(widget)).upcast(),
            };
            (widget.clone(), paintable, clip, own)
        }));
    }

    /// Where the photo shrinks to, in this widget's coordinates
    /// Whether the photo grows out of, or shrinks into, a thumbnail
    pub fn has_origin(&self) -> bool {
        self.imp().origin.get().is_some()
    }

    pub fn set_origin(&self, origin: Option<graphene::Rect>) {
        self.imp().origin.set(origin);
        self.queue_draw();
    }

    /// The thumbnail the photo goes back into, in this widget's
    /// coordinates; `None` lets it fade out below the middle
    pub fn set_landing(&self, landing: Option<graphene::Rect>) {
        self.imp().landing.set(landing);
        self.queue_draw();
    }

    pub fn landing(&self) -> Option<graphene::Rect> {
        self.imp().landing.get()
    }

    pub fn set_progress(&self, progress: f64) {
        self.imp().progress.set(progress);
        self.queue_draw();
    }
}
