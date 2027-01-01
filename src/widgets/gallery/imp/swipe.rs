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

//! Opening a photo out of its tile, and swiping it down to close

use super::*;

/// A swipe let go faster than this, in pixels per millisecond, counts
/// however short it was; the speeds libadwaita's own swipes use
const FLICK_TOUCHPAD: f64 = 0.6;
const FLICK_TOUCH: f64 = 0.3;
/// Only the last moment before letting go tells the speed
const FLICK_HISTORY_MS: u32 = 150;
/// How far a finger moves before it is a swipe and not a tap; no more than
/// GTK's own, after which the photo's scrolling takes the finger
const TOUCH_THRESHOLD: f64 = 8.;

impl LpGallery {
    /// A two-finger swipe down on a photo that fits the window, or one
    /// finger on a touchscreen, shrinks it away and goes back to the grid;
    /// let go early, it comes back
    pub(super) fn connect_swipe_down(&self) {
        let obj = self.obj();
        let swipe = gtk::EventControllerScroll::new(
            gtk::EventControllerScrollFlags::BOTH_AXES,
        );
        swipe.set_propagation_phase(gtk::PropagationPhase::Capture);
        swipe.connect_scroll(glib::clone!(
            #[weak]
            obj,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |controller, dx, dy| {
                let imp = obj.imp();
                // A scroll still going from the grid, while the photo grows
                // in, would close it again at once
                if !imp.swipe_allowed.get() {
                    return glib::Propagation::Proceed;
                }
                let started = imp.swiping.get() && imp.viewer.progress() > 0.;
                let down = finger_sign(controller) * dy;
                if controller.unit() != gdk::ScrollUnit::Surface
                    || controller
                        .current_event_state()
                        .contains(gdk::ModifierType::CONTROL_MASK)
                    || (!started
                        && (down <= 0.
                            || dy.abs() <= dx.abs() * 1.5
                            || !imp.swipe_pointer.get().is_some_and(|(x, y)| imp.can_swipe_at(x, y))))
                {
                    return glib::Propagation::Proceed;
                }
                imp.swipe_by(down, controller.current_event_time());
                glib::Propagation::Stop
            }
        ));
        swipe.connect_scroll_begin(glib::clone!(
            #[weak]
            obj,
            move |_| {
                let imp = obj.imp();
                imp.swiping.set(false);
                // Also while the photo comes back from a swipe let go early
                imp.swipe_allowed
                    .set(imp.viewer.progress() <= 0. || imp.swipe_returning.get());
            }
        ));
        swipe.connect_scroll_end(glib::clone!(
            #[weak]
            obj,
            move |controller| {
                let imp = obj.imp();
                if imp.swipe_allowed.replace(false) {
                    imp.let_go(controller.current_event_time(), FLICK_TOUCHPAD);
                }
            }
        ));
        self.viewer.add_controller(swipe);
        self.connect_swipe_pointer();
        self.connect_touch_swipe();
    }

    /// The same with a finger on a touchscreen. A mouse drags the photo out
    /// to other apps instead
    fn connect_touch_swipe(&self) {
        let obj = self.obj();
        let drag = gtk::GestureDrag::new();
        drag.set_touch_only(true);
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        // How far down the finger was at the last move
        let last = Rc::new(Cell::new(0.));
        drag.connect_drag_begin(glib::clone!(
            #[weak]
            obj,
            move |gesture, x, y| {
                let imp = obj.imp();
                imp.swiping.set(false);
                let ready = imp.viewer.progress() <= 0. || imp.swipe_returning.get();
                if !ready || !imp.can_swipe_at(x, y) {
                    gesture.set_state(gtk::EventSequenceState::Denied);
                }
            }
        ));
        drag.connect_drag_update(glib::clone!(
            #[weak]
            obj,
            #[strong]
            last,
            move |gesture, dx, dy| {
                let imp = obj.imp();
                if !imp.swiping.get() {
                    if dx.hypot(dy) < TOUCH_THRESHOLD {
                        return;
                    }
                    // Sideways goes to the next photo
                    if dy <= dx.abs() * 1.5 {
                        gesture.set_state(gtk::EventSequenceState::Denied);
                        return;
                    }
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    last.set(dy);
                    imp.swiping.set(true);
                }
                imp.swipe_by(dy - last.replace(dy), gesture.current_event_time());
            }
        ));
        drag.connect_drag_end(glib::clone!(
            #[weak]
            obj,
            move |gesture, _, _| obj.imp().let_go(gesture.current_event_time(), FLICK_TOUCH)
        ));
        // A second finger zooms or turns the photo: it comes back
        drag.connect_cancel(glib::clone!(
            #[weak]
            obj,
            move |_, _| {
                let imp = obj.imp();
                if imp.swiping.replace(false) && imp.viewer.progress() > 0. {
                    imp.settle_swipe(false);
                }
            }
        ));
        self.viewer.add_controller(drag);
    }

    /// Whether a swipe down at this place takes the photo away: only over
    /// the photo, not the properties beside it, and not zoomed in or in a
    /// 360° photo, where it looks around or zooms
    fn can_swipe_at(&self, x: f64, y: f64) -> bool {
        let window = self.viewer.child().and_downcast::<crate::widgets::LpImageWindow>();
        let fits = window
            .and_then(|window| window.image_view().current_image())
            .is_none_or(|image| image.is_best_fit());
        fits && self
            .viewer
            .pick(x, y, gtk::PickFlags::DEFAULT)
            .is_some_and(|widget| {
                widget.ancestor(crate::widgets::LpImageView::static_type()).is_some()
                    && widget.ancestor(crate::widgets::sphere_view::LpSphereView::static_type()).is_none()
            })
    }

    /// The fingers moved the photo `down`
    fn swipe_by(&self, down: f64, time: u32) {
        if let Some(animation) = self.swipe_animation.take() {
            animation.pause();
        }
        self.swipe_returning.set(false);
        self.swiping.set(true);
        self.swipe_history.borrow_mut().push((time, down));
        if self.viewer.progress() <= 0. {
            let began = std::time::Instant::now();
            let tile = self.ready_grid();
            self.viewer.set_landing(tile);
            tracing::trace!(target: "blick::perf", "perf: grid behind a swipe ready in {:.2} ms", crate::perf::ms(began));
        }
        self.set_swipe((self.viewer.progress() + down / 400.).clamp(0., 1.));
    }

    /// The fingers let go: far enough down, or with a `flick` faster than
    /// that, the photo leaves
    fn let_go(&self, time: u32, flick: f64) {
        let speed = swipe_speed(&self.swipe_history.take(), time);
        let from = self.viewer.progress();
        if self.swiping.replace(false) && from > 0. {
            self.settle_swipe(leaves(from, speed, flick));
        }
    }

    /// Path of the photo or video shown
    fn shown_path(&self) -> Option<PathBuf> {
        let window = self.viewer.child().and_downcast::<crate::widgets::LpImageWindow>()?;
        window.image_view().current_file()?.path()
    }

    /// Gets the grid behind the photo ready to show: laid out as the
    /// window is now, with what was added since, and scrolled to the
    /// photo's thumbnail. Returns where that is, or `None` when the photo
    /// is not in the grid
    pub(in crate::widgets::gallery) fn ready_grid(&self) -> Option<graphene::Rect> {
        let grid = self.pages.child_by_name("grid").filter(|_| self.pages.width() > 0)?;
        // Thumbnails load only in a grid that is mapped; the pages go on
        // drawing just the photo
        if !grid.is_child_visible() {
            grid.set_child_visible(true);
            self.grid_live.set(true);
        }
        self.lay_out_grid(&grid);
        self.relayout();
        self.lay_out_grid(&grid);
        self.scroll_to_shown();
        self.lay_out_grid(&grid);
        self.wake_scroll_waiters();
        self.shown_tile()
    }

    /// Lays out the grid while the photo is in front, which the pages
    /// leave until it shows
    fn lay_out_grid(&self, grid: &gtk::Widget) {
        let (width, height) = (self.pages.width(), self.pages.height());
        grid.measure(gtk::Orientation::Horizontal, -1);
        grid.measure(gtk::Orientation::Vertical, width);
        grid.allocate(width, height, -1, None);
    }

    /// Scrolls the grid to the photo shown when its thumbnail is out of
    /// view, as after moving on to other photos
    fn scroll_to_shown(&self) {
        let (Some(path), Some(list)) = (self.shown_path(), self.list.borrow().clone()) else {
            return;
        };
        if self.stack.visible_child().is_none_or(|page| !list.is_ancestor(&page)) {
            return;
        }
        let index = self.rows.borrow().iter().position(
            |row| matches!(row, Row::Tiles(items, ..) if items.iter().any(|item| item.path == path)),
        );
        let place = index.and_then(|index| Some((list.row_top(index)?, list.row_top(index + 1)?)));
        let (Some((top, bottom)), Some(adjustment)) = (place, list.vadjustment()) else {
            return;
        };
        if let Some(value) = scroll_into_view(
            (f64::from(top), f64::from(bottom)),
            adjustment.value(),
            adjustment.page_size(),
            adjustment.upper(),
        ) {
            adjustment.set_value(value);
        }
    }

    /// Where the thumbnail of the photo shown is in the grid behind it
    fn shown_tile(&self) -> Option<graphene::Rect> {
        let path = self.shown_path()?;
        let mut found = None;
        for_each_tile(&self.stack.visible_child()?, &mut |tile| {
            if Path::new(tile.widget_name().as_str()) == path {
                found = Some(tile.clone());
            }
        });
        let tile = found?;
        let bounds = tile.compute_bounds(&self.pages)?;
        let view = tile
            .ancestor(gtk::ScrolledWindow::static_type())?
            .compute_bounds(&self.pages)?;
        bounds.intersection(&view).map(|_| bounds)
    }

    /// Draws the grid as it is now behind the photo, as thumbnails may
    /// still come in
    fn draw_grid_behind(&self) {
        let Some(grid) = self.pages.child_by_name("grid").filter(|grid| grid.is_mapped()) else {
            return;
        };
        self.lay_out_grid(&grid);
        let snapshot = gtk::Snapshot::new();
        self.pages.snapshot_child(&grid, &snapshot);
        let size = graphene::Size::new(self.pages.width() as f32, self.pages.height() as f32);
        if let Some(picture) = snapshot.to_paintable(Some(&size)) {
            self.viewer.set_backdrop(Some(picture));
        }
    }

    /// Opens `path`, growing out of `tile`, as Apple Photos does
    pub(in crate::widgets::gallery) fn open_growing(&self, tile: &gtk::Widget, path: &Path) {
        let origin = tile.compute_bounds(&self.pages);
        // A video's player has no still picture to grow
        let video = crate::widgets::image_page::is_video(&gio::File::for_path(path))
            || library::shelf(path).is_some();
        if !video {
            self.viewer.set_origin(origin);
        }
        if let Some(open) = self.open.borrow().as_ref() {
            self.open_item(open, path);
        }
        if !video {
            self.grow_photo();
        }
    }

    /// The photo just opened grows out of its thumbnail, once it has
    /// loaded; until then the grid stays in view
    pub(in crate::widgets::gallery) fn grow_photo(&self) {
        let obj = self.obj();
        self.set_swipe(1.);
        let waited = Rc::new(Cell::new(0));
        let drawn = Rc::new(Cell::new(0));
        glib::timeout_add_local(
            std::time::Duration::from_millis(16),
            glib::clone!(
                #[weak]
                obj,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    let imp = obj.imp();
                    let loaded = imp
                        .viewer
                        .child()
                        .and_downcast::<crate::widgets::LpImageWindow>()
                        .and_then(|window| window.image_view().current_image())
                        .is_some_and(|image| image.is_loaded());
                    waited.set(waited.get() + 1);
                    // Drawn once on screen first, or its picture is blank
                    if loaded && drawn.get() < 2 {
                        drawn.set(drawn.get() + 1);
                        return glib::ControlFlow::Continue;
                    }
                    if !loaded && waited.get() < 60 {
                        return glib::ControlFlow::Continue;
                    }
                    // A video, or a photo that would not load: shown at once
                    if !loaded {
                        imp.set_swipe(0.);
                        imp.viewer.set_origin(None);
                        return glib::ControlFlow::Break;
                    }
                    if let Some(opened) = imp.opened_at.take() {
                        crate::perf::after_draw(&obj, "open photo", opened);
                    }
                    // Measured now that the photo is there
                    imp.set_swipe(0.);
                    imp.set_swipe(1.);
                    let target = adw::CallbackAnimationTarget::new(glib::clone!(
                        #[weak]
                        obj,
                        move |value| obj.imp().set_swipe(value)
                    ));
                    let animation = adw::TimedAnimation::new(&imp.viewer, 1., 0., 320, target);
                    animation.set_easing(adw::Easing::EaseOutCubic);
                    animation.connect_done(glib::clone!(
                        #[weak]
                        obj,
                        move |_| {
                            obj.imp().set_swipe(0.);
                            obj.imp().viewer.set_origin(None);
                        }
                    ));
                    animation.play();
                    imp.swipe_animation.replace(Some(animation));
                    glib::ControlFlow::Break
                }
            ),
        );
    }

    /// The photo, let go, opens fully or shrinks away back to the grid
    pub(in crate::widgets::gallery) fn settle_swipe(&self, leave: bool) {
        let obj = self.obj();
        let imp = self;
        let from = imp.viewer.progress();
        let to = if leave { 1. } else { 0. };
        // Back into its thumbnail, looked up again as the grid may have
        // changed under the fingers
        let thumbnail = imp
            .viewer
            .landing()
            .filter(|_| leave)
            .map(|before| imp.ready_grid().unwrap_or(before));
        if thumbnail.is_some() {
            imp.viewer.set_landing(thumbnail);
        }
        imp.swipe_returning.set(!leave);
        {
            {
                let target = adw::CallbackAnimationTarget::new(glib::clone!(
                    #[weak]
                    obj,
                    move |value| obj.imp().set_swipe(from + (to - from) * value)
                ));
                let animation = adw::TimedAnimation::new(
                    &imp.viewer,
                    0.,
                    1.,
                    if thumbnail.is_some() { 280 } else { 200 },
                    target,
                );
                animation.set_easing(adw::Easing::EaseOutCubic);
                animation.connect_done(glib::clone!(
                    #[weak]
                    obj,
                    move |_| {
                        let imp = obj.imp();
                        imp.swipe_returning.set(false);
                        let viewer_shown =
                            imp.pages.visible_child_name().as_deref() == Some("viewer");
                        if !viewer_shown {
                            imp.set_swipe(0.);
                            imp.viewer.set_origin(None);
                        } else if !leave {
                            imp.viewer.set_origin(None);
                        } else if leave {
                            imp.go_back();
                            // Shown again as usual once the grid is in
                            // front; while it still fades in, the photo
                            // would flash up at its full size
                            glib::timeout_add_local(
                                std::time::Duration::from_millis(50),
                                glib::clone!(
                                    #[weak]
                                    obj,
                                    #[upgrade_or]
                                    glib::ControlFlow::Break,
                                    move || {
                                        let imp = obj.imp();
                                        if imp.pages.is_transition_running() {
                                            return glib::ControlFlow::Continue;
                                        }
                                        // Another photo opened since grows
                                        // out of its own thumbnail
                                        if !imp.viewer.has_origin() {
                                            imp.set_swipe(0.);
                                        }
                                        glib::ControlFlow::Break
                                    }
                                ),
                            );
                        }
                    }
                ));
                animation.play();
                imp.swipe_animation.replace(Some(animation));
            }
        }
    }

    pub(super) fn connect_swipe_pointer(&self) {
        let obj = self.obj();
        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion(glib::clone!(
            #[weak]
            obj,
            move |_, x, y| obj.imp().swipe_pointer.set(Some((x, y)))
        ));
        self.viewer.add_controller(motion);
    }

    /// How far a swipe down shrank the photo; the viewer's top bar fades
    /// out at once rather than shrink with it
    pub(super) fn set_swipe(&self, progress: f64) {
        let window = self
            .viewer
            .child()
            .and_downcast::<crate::widgets::LpImageWindow>();
        // Only the photo or video shrinks; the rest fades
        if progress > 0. && self.viewer.progress() <= 0. {
            let view = window.as_ref().map(|window| window.image_view());
            let focus = view.as_ref().and_then(|view| {
                // A video's frame, its buttons left behind; the image under
                // it is empty while it plays
                let frame = view.current_page().and_then(|page| {
                    // What is in the page, as the sliding view sets the
                    // opacity of the page itself
                    let content = page.first_child()?;
                    let (frame, bounds) = page.video()?.shown_frame(&content)?;
                    Some((content, bounds, Some(frame)))
                });
                frame.or_else(|| {
                    let image = view.current_image()?;
                    let bounds = image.displayed_bounds();
                    Some((image.upcast::<gtk::Widget>(), bounds, None))
                })
            });
            self.viewer
                .set_focus(focus.as_ref().map(|(widget, clip, picture)| (widget, Some(*clip), picture.clone())));
        } else if progress <= 0. {
            self.viewer.set_focus(None);
            self.viewer.set_landing(None);
            // The grid rests again unless it is in front
            if self.grid_live.replace(false)
                && self.pages.visible_child_name().as_deref() != Some("grid")
                && let Some(grid) = self.pages.child_by_name("grid")
            {
                grid.set_child_visible(false);
            }
        }
        if progress > 0. && self.grid_live.get() {
            self.draw_grid_behind();
        }
        self.viewer.set_progress(progress);
        let Some(header) = window.map(|window| window.headerbar()) else {
            return;
        };
        if progress > 0. {
            let opacity = match self.swipe_header_opacity.get() {
                Some(opacity) => opacity,
                None => {
                    let opacity = header.opacity();
                    self.swipe_header_opacity.set(Some(opacity));
                    opacity
                }
            };
            let shown = if self.viewer.has_origin() { 1. - progress } else { 1. - (progress * 4.).min(1.) };
            header.set_opacity(opacity * shown);
        } else if let Some(opacity) = self.swipe_header_opacity.take() {
            header.set_opacity(opacity);
        }
    }
}

/// Speed of the fingers when they let go at `time`, in pixels per
/// millisecond, from how far they moved at which times
fn swipe_speed(moves: &[(u32, f64)], time: u32) -> f64 {
    let recent: Vec<_> = moves
        .iter()
        .filter(|(at, _)| time.saturating_sub(*at) <= FLICK_HISTORY_MS)
        .collect();
    let (Some(first), Some(last)) = (recent.first(), recent.last()) else {
        return 0.;
    };
    let took = last.0.saturating_sub(first.0);
    if took == 0 {
        return 0.;
    }
    recent[1..].iter().map(|(_, by)| by).sum::<f64>() / f64::from(took)
}

/// Whether a photo swiped down as far as `progress` leaves once let go
fn leaves(progress: f64, speed: f64, flick: f64) -> bool {
    // Flicked back up, it stays
    if speed.abs() > flick { speed > 0. && progress > 0.03 } else { progress > 0.3 }
}

/// Where to scroll so the row from `top` to `bottom` is in the middle, or
/// `None` when some of it is in view already
fn scroll_into_view((top, bottom): (f64, f64), value: f64, page: f64, upper: f64) -> Option<f64> {
    if bottom > value && top < value + page {
        return None;
    }
    Some(((top + bottom - page) / 2.).clamp(0., (upper - page).max(0.)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quick_flick_leaves_and_a_slow_one_comes_back() {
        let moves = |by: f64| (0..5).map(|n| (1000 + n * 10, by)).collect::<Vec<_>>();
        let quick = swipe_speed(&moves(10.), 1045);
        assert_eq!(quick, 1.);
        assert!(leaves(0.1, quick, FLICK_TOUCHPAD));
        assert!(!leaves(0.1, swipe_speed(&moves(2.), 1045), FLICK_TOUCHPAD));
        // Far enough down, slowly, and flicked back up from there
        assert!(leaves(0.4, 0., FLICK_TOUCHPAD));
        assert!(!leaves(0.4, swipe_speed(&moves(-10.), 1045), FLICK_TOUCHPAD));
        // Held still before letting go: no flick
        assert_eq!(swipe_speed(&moves(10.), 1300), 0.);
        assert_eq!(swipe_speed(&[], 0), 0.);
    }

    #[test]
    fn the_grid_scrolls_only_to_rows_out_of_view() {
        assert_eq!(scroll_into_view((100., 200.), 0., 800., 5000.), None);
        assert_eq!(scroll_into_view((750., 850.), 0., 800., 5000.), None);
        assert_eq!(scroll_into_view((2000., 2100.), 0., 800., 5000.), Some(1650.));
        assert_eq!(scroll_into_view((4900., 5000.), 0., 800., 5000.), Some(4200.));
        assert_eq!(scroll_into_view((0., 100.), 3000., 800., 5000.), Some(0.));
    }
}
