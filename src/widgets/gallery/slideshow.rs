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

//! The photos of a page one after another, on the whole screen

use super::*;

/// How long each photo shows
const SHOWN: std::time::Duration = std::time::Duration::from_secs(5);
/// The controls and the pointer go away when it rests this long
const REST: std::time::Duration = std::time::Duration::from_millis(2500);

#[derive(Default)]
pub(super) struct Slideshow {
    pub(super) view: gtk::Overlay,
    stack: gtk::Stack,
    pictures: [gtk::Picture; 2],
    bar: gtk::Box,
    play: gtk::Button,
    photos: RefCell<Vec<PathBuf>>,
    at: Cell<usize>,
    playing: Cell<bool>,
    /// Counts the slides asked for, so only the last one asked shows
    turn: Cell<u32>,
    /// The next photo, loaded ahead
    ahead: RefCell<Option<(PathBuf, gdk::Texture)>>,
    advance: RefCell<Option<glib::SourceId>>,
    rest: RefCell<Option<glib::SourceId>>,
    pointer: Cell<(f64, f64)>,
    /// Whether the window was full screen already
    was_fullscreen: Cell<bool>,
    /// Whether the sidebar showed before
    sidebar: Cell<bool>,
    window: RefCell<Option<(gtk::Window, glib::SignalHandlerId)>>,
    awake: Cell<u32>,
}

impl imp::LpGallery {
    pub(super) fn build_slideshow(&self) {
        let show = &self.slideshow;
        let obj = self.obj();
        show.view.add_css_class("slideshow");
        show.view.set_focusable(true);
        show.stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        show.stack.set_transition_duration(800);
        for picture in &show.pictures {
            picture.set_content_fit(gtk::ContentFit::Contain);
            show.stack.add_child(picture);
        }
        show.view.set_child(Some(&show.stack));

        let button = |button: &gtk::Button, icon: &str, tooltip: &str, action: fn(&Self)| {
            button.set_icon_name(icon);
            button.set_tooltip_text(Some(tooltip));
            button.add_css_class("flat");
            button.add_css_class("circular");
            // The keys stay with the slideshow
            button.set_focus_on_click(false);
            button.set_focusable(false);
            button.connect_clicked(glib::clone!(
                #[weak]
                obj,
                move |_| action(obj.imp())
            ));
            show.bar.append(button);
        };
        button(&gtk::Button::new(), "glance-left-symbolic", &gettext("Previous Photo"), |imp| imp.step_slide(-1));
        button(&show.play, "glance-pause-symbolic", &gettext("Pause"), |imp| imp.toggle_slideshow());
        button(&gtk::Button::new(), "glance-right-symbolic", &gettext("Next Photo"), |imp| imp.step_slide(1));
        button(&gtk::Button::new(), "glance-close-symbolic", &gettext("Close"), |imp| imp.close_slideshow());
        show.bar.set_spacing(6);
        show.bar.add_css_class("osd");
        show.bar.add_css_class("toolbar");
        show.bar.set_halign(gtk::Align::Center);
        show.bar.set_valign(gtk::Align::End);
        show.bar.set_margin_bottom(24);
        show.view.add_overlay(&show.bar);

        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak]
            obj,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                let imp = obj.imp();
                match key {
                    gdk::Key::Escape => imp.close_slideshow(),
                    gdk::Key::space => imp.toggle_slideshow(),
                    gdk::Key::Left | gdk::Key::KP_Left => imp.step_slide(-1),
                    gdk::Key::Right | gdk::Key::KP_Right => imp.step_slide(1),
                    _ => return glib::Propagation::Proceed,
                }
                glib::Propagation::Stop
            }
        ));
        show.view.add_controller(keys);
        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion(glib::clone!(
            #[weak]
            obj,
            move |_, x, y| {
                // Also sent when only what is under the pointer changed
                if obj.imp().slideshow.pointer.replace((x, y)) != (x, y) {
                    obj.imp().wake_slideshow();
                }
            }
        ));
        show.view.add_controller(motion);
        let click = gtk::GestureClick::new();
        click.connect_released(glib::clone!(
            #[weak]
            obj,
            move |_, _, _, _| obj.imp().wake_slideshow()
        ));
        show.view.add_controller(click);
    }

    /// Plays the selected photos, or all of the page
    pub(super) fn start_slideshow(&self) {
        let show = &self.slideshow;
        if self.pages.visible_child_name().as_deref() != Some("grid") {
            return;
        }
        let selection = self.selection.borrow().clone();
        let photos: Vec<PathBuf> = self
            .shown()
            .iter()
            .filter(|item| !item.video && library::shelf(&item.path).is_none())
            .filter(|item| selection.is_empty() || selection.contains(&item.path))
            .map(|item| item.path.clone())
            .collect();
        if photos.is_empty() {
            self.toast(&gettext("There are no photos here to show"));
            return;
        }
        if self.select_button.is_active() {
            self.leave_selection();
        }
        show.photos.replace(photos);
        show.playing.set(true);
        show.ahead.replace(None);
        for picture in &show.pictures {
            picture.set_paintable(gdk::Paintable::NONE);
        }
        self.pages.set_visible_child_name("slideshow");
        show.sidebar.set(self.split.shows_sidebar());
        self.split.set_show_sidebar(false);
        show.view.grab_focus();
        if let Some(window) = self.obj().root().and_downcast::<gtk::Window>() {
            show.was_fullscreen.set(window.is_fullscreen());
            window.fullscreen();
            // Leaving full screen in any way ends it
            let obj = self.obj();
            let handler = window.connect_fullscreened_notify(glib::clone!(
                #[weak]
                obj,
                move |window| {
                    if !window.is_fullscreen() {
                        obj.imp().close_slideshow();
                    }
                }
            ));
            if let Some(app) = gio::Application::default().and_downcast::<gtk::Application>() {
                show.awake.set(app.inhibit(
                    Some(&window),
                    gtk::ApplicationInhibitFlags::IDLE,
                    Some(&gettext("Playing a slideshow")),
                ));
            }
            show.window.replace(Some((window, handler)));
        }
        self.sync_play_button();
        self.wake_slideshow();
        self.show_slide(0, 1);
    }

    pub(super) fn close_slideshow(&self) {
        let show = &self.slideshow;
        if self.pages.visible_child_name().as_deref() != Some("slideshow") {
            return;
        }
        show.turn.set(show.turn.get() + 1);
        show.playing.set(false);
        for timer in [show.advance.take(), show.rest.take()].into_iter().flatten() {
            timer.remove();
        }
        show.ahead.replace(None);
        show.view.set_cursor(None);
        self.pages.set_visible_child_name("grid");
        self.split.set_show_sidebar(show.sidebar.get());
        // Leaving full screen, which comes later, brings back the same
        if self.sidebar_before_fullscreen.get().is_some() && !show.was_fullscreen.get() {
            self.sidebar_before_fullscreen.set(Some(show.sidebar.get()));
        }
        if let Some((window, handler)) = show.window.take() {
            window.disconnect(handler);
            if !show.was_fullscreen.get() {
                window.unfullscreen();
            }
        }
        let awake = show.awake.replace(0);
        if awake != 0
            && let Some(app) = gio::Application::default().and_downcast::<gtk::Application>()
        {
            app.uninhibit(awake);
        }
        // Large pictures are not kept once the page has faded out
        let obj = self.obj();
        glib::timeout_add_local_once(
            std::time::Duration::from_millis(400),
            glib::clone!(
                #[weak]
                obj,
                move || {
                    let imp = obj.imp();
                    if imp.pages.visible_child_name().as_deref() != Some("slideshow") {
                        for picture in &imp.slideshow.pictures {
                            picture.set_paintable(gdk::Paintable::NONE);
                        }
                    }
                }
            ),
        );
        if let Some(row) = self.sidebar.selected_row() {
            row.grab_focus();
        }
    }

    fn sync_play_button(&self) {
        let playing = self.slideshow.playing.get();
        let play = &self.slideshow.play;
        play.set_icon_name(if playing { "glance-pause-symbolic" } else { "glance-play-symbolic" });
        play.set_tooltip_text(Some(&if playing { gettext("Pause") } else { gettext("Play") }));
    }

    fn toggle_slideshow(&self) {
        let show = &self.slideshow;
        show.playing.set(!show.playing.get());
        self.sync_play_button();
        self.wake_slideshow();
        if show.playing.get() {
            self.step_slide(1);
        } else if let Some(timer) = show.advance.take() {
            timer.remove();
        }
    }

    /// The photo after or before this one; past the last comes the first
    fn step_slide(&self, step: isize) {
        let show = &self.slideshow;
        let count = show.photos.borrow().len() as isize;
        if count > 0 {
            self.show_slide((show.at.get() as isize + step).rem_euclid(count) as usize, step);
        }
    }

    /// Shows the photo at `index`, or the next one in the way of `step`
    /// that can be read
    fn show_slide(&self, index: usize, step: isize) {
        let show = &self.slideshow;
        let turn = show.turn.get() + 1;
        show.turn.set(turn);
        if let Some(timer) = show.advance.take() {
            timer.remove();
        }
        let size = self.slide_size();
        let obj = self.obj();
        glib::spawn_future_local(glib::clone!(
            #[weak]
            obj,
            async move {
                let show = &obj.imp().slideshow;
                let photos = show.photos.borrow().clone();
                let count = photos.len();
                let current = || show.turn.get() == turn;
                let mut found = None;
                for tried in 0..count {
                    let at = (index as isize + step * tried as isize).rem_euclid(count as isize) as usize;
                    let path = &photos[at];
                    let ahead = show.ahead.take().filter(|(ready, _)| ready == path);
                    let texture = match ahead {
                        Some((_, texture)) => Some(texture),
                        None => load_slide(path, size).await,
                    };
                    if !current() {
                        return;
                    }
                    if let Some(texture) = texture {
                        found = Some((at, texture));
                        break;
                    }
                }
                let Some((at, texture)) = found else {
                    obj.imp().close_slideshow();
                    obj.imp().toast(&gettext("The photos could not be opened"));
                    return;
                };
                show.at.set(at);
                // Into the picture that does not show, which then fades in
                let [first, second] = &show.pictures;
                let visible = show.stack.visible_child();
                let picture = if visible.as_ref() == Some(first.upcast_ref()) { second } else { first };
                picture.set_paintable(Some(&texture));
                show.stack.set_visible_child(picture);
                if count < 2 {
                    return;
                }
                if show.playing.get() {
                    let timer = glib::timeout_add_local_once(
                        SHOWN,
                        glib::clone!(
                            #[weak]
                            obj,
                            move || {
                                obj.imp().slideshow.advance.take();
                                obj.imp().step_slide(1);
                            }
                        ),
                    );
                    show.advance.replace(Some(timer));
                }
                let next = &photos[(at + 1) % count];
                let texture = load_slide(next, size).await;
                if current()
                    && let Some(texture) = texture
                {
                    show.ahead.replace(Some((next.clone(), texture)));
                }
            }
        ));
    }

    /// Longest side photos are read at: the screen's
    fn slide_size(&self) -> i32 {
        let obj = self.obj();
        let monitor = obj
            .native()
            .and_then(|native| native.surface())
            .and_then(|surface| surface.display().monitor_at_surface(&surface));
        let side = monitor.map_or(1920, |monitor| monitor.geometry().width().max(monitor.geometry().height()));
        (side * obj.scale_factor()).clamp(1280, 3840)
    }

    /// Shows the controls and the pointer until it rests
    fn wake_slideshow(&self) {
        let show = &self.slideshow;
        show.bar.set_visible(true);
        show.view.set_cursor(None);
        if let Some(timer) = show.rest.take() {
            timer.remove();
        }
        let obj = self.obj();
        let timer = glib::timeout_add_local_once(
            REST,
            glib::clone!(
                #[weak]
                obj,
                move || {
                    let show = &obj.imp().slideshow;
                    show.rest.take();
                    show.bar.set_visible(false);
                    show.view.set_cursor_from_name(Some("none"));
                }
            ),
        );
        show.rest.replace(Some(timer));
    }
}

/// The photo at `path`, fetched first when it is only in the cloud
async fn load_slide(path: &Path, size: i32) -> Option<gdk::Texture> {
    if crate::cloud::is_missing(path)
        && let Err(err) = crate::cloud::fetch(path).await
    {
        tracing::warn!("Could not download a photo for the slideshow: {err}");
        return None;
    }
    match quick_thumbnail(path.to_path_buf(), size).await {
        Some(texture) => Some(texture),
        None => glycin_thumbnail(gio::File::for_path(path), size).await,
    }
}
