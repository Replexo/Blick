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
            let origin = self.origin.get();
            let (centre, scale, opacity) = match origin {
                Some(origin) => {
                    // The photo's middle moves to the thumbnail's, and it
                    // ends just inside it
                    let shown = clip.unwrap_or_else(|| graphene::Rect::new(0., 0., bounds.width(), bounds.height()));
                    let from = graphene::Point::new(
                        bounds.x() + shown.x() + shown.width() / 2.,
                        bounds.y() + shown.y() + shown.height() / 2.,
                    );
                    let to = origin.center();
                    let end = (origin.width() / shown.width().max(1.)).min(origin.height() / shown.height().max(1.));
                    let moved = graphene::Point::new(
                        from.x() + (to.x() - from.x()) * p,
                        from.y() + (to.y() - from.y()) * p,
                    );
                    // Scaled about the photo's own middle, not the widget's
                    let offset = graphene::Point::new(
                        bounds.center().x() - from.x(),
                        bounds.center().y() - from.y(),
                    );
                    let scale = 1. + (end - 1.) * p;
                    (
                        graphene::Point::new(moved.x() + offset.x() * scale, moved.y() + offset.y() * scale),
                        scale,
                        1.,
                    )
                }
                None => {
                    let from = bounds.center();
                    (graphene::Point::new(from.x(), from.y() + height * 0.3 * p), scale, 1. - progress)
                }
            };
            snapshot.save();
            snapshot.push_opacity(opacity);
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
    /// `clip`, in the widget's coordinates, is the part of it that shows
    pub fn set_focus(&self, focus: Option<(&gtk::Widget, Option<graphene::Rect>)>) {
        let imp = self.imp();
        if let Some((old, ..)) = imp.focus.take() {
            old.set_opacity(imp.focus_opacity.get());
        }
        imp.focus.replace(focus.map(|(widget, clip)| {
            // A photo is drawn from its own picture, and hidden itself so
            // nothing of it stays behind; anything else as it shows
            let picture = clip.and_then(|clip| {
                let image = widget.downcast_ref::<crate::widgets::LpImage>()?;
                image.picture_at(f64::from(clip.width().max(clip.height())))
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

    pub fn set_progress(&self, progress: f64) {
        self.imp().progress.set(progress);
        self.queue_draw();
    }
}
