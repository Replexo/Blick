// Copyright (c) 2026 Blick contributors
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Plays an audiobook: its cover, chapters, speed and a sleep timer

use std::cell::{Cell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gst::prelude::*;

/// Side of the cover, in pixels
const COVER: i32 = 320;

use crate::audiobook::{self, Audiobook, Place};
use crate::deps::*;
use crate::util::gettext::*;
use crate::widgets::video_player::{format_time, volume};

const SKIP: f64 = 10.;
const SPEEDS: &[f64] = &[0.8, 1., 1.2, 1.4, 1.6, 1.8, 2.];
/// Minutes until it pauses; 0 is never
const SLEEP: &[u32] = &[0, 15, 30, 45, 60];

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct LpAudiobookPlayer {
        pub(super) title: adw::WindowTitle,
        pub(super) cover: gtk::Picture,
        /// The cover, or headphones for a book without
        pub(super) cover_stack: gtk::Stack,
        pub(super) chapter: gtk::Label,
        pub(super) scale: gtk::Scale,
        pub(super) elapsed: gtk::Label,
        pub(super) left: gtk::Label,
        pub(super) play_button: gtk::Button,
        pub(super) contents: gtk::ListBox,
        pub(super) contents_button: gtk::MenuButton,
        pub(super) speed: gtk::DropDown,
        pub(super) sleep: gtk::DropDown,

        pub(super) playbin: RefCell<Option<gst::Element>>,
        pub(super) watch: RefCell<Option<gst::bus::BusWatchGuard>>,
        pub(super) book: RefCell<Option<Audiobook>>,
        pub(super) track: Cell<usize>,
        /// Chapters inside an M4B file: where each starts, and its name
        pub(super) chapters: RefCell<Vec<(f64, String)>>,
        /// Seconds to go to once the track is ready
        pub(super) resume: Cell<Option<f64>>,
        pub(super) playing: Cell<bool>,
        pub(super) finished: Cell<bool>,
        pub(super) ticks: Cell<u32>,
        pub(super) timer: RefCell<Option<glib::SourceId>>,
        pub(super) sleep_timer: RefCell<Option<glib::SourceId>>,
        /// Moving the slider from here, not by hand
        pub(super) updating: Cell<bool>,
        pub(super) inhibit: Cell<u32>,
        pub(super) closed: RefCell<Option<Box<dyn Fn()>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LpAudiobookPlayer {
        const NAME: &'static str = "LpAudiobookPlayer";
        type Type = super::LpAudiobookPlayer;
        type ParentType = adw::Bin;
    }

    impl ObjectImpl for LpAudiobookPlayer {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build();
        }

        fn dispose(&self) {
            self.obj().stop();
        }
    }

    impl WidgetImpl for LpAudiobookPlayer {}
    impl BinImpl for LpAudiobookPlayer {}
}

glib::wrapper! {
    pub struct LpAudiobookPlayer(ObjectSubclass<imp::LpAudiobookPlayer>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for LpAudiobookPlayer {
    fn default() -> Self {
        glib::Object::new()
    }
}

fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class("flat");
    button.add_css_class("circular");
    button.set_valign(gtk::Align::Center);
    button
}

impl LpAudiobookPlayer {
    fn build(&self) {
        let imp = self.imp();
        let header = adw::HeaderBar::new();
        let back = gtk::Button::from_icon_name("glance-back-symbolic");
        back.set_tooltip_text(Some(&gettext("Back")));
        back.connect_clicked(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| obj.close()
        ));
        header.pack_start(&back);
        header.set_title_widget(Some(&imp.title));

        imp.contents.add_css_class("navigation-sidebar");
        imp.contents.connect_row_activated(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            move |_, row| {
                obj.imp().contents_button.popdown();
                obj.go_to_part(row.index() as usize);
            }
        ));
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroll.set_propagate_natural_height(true);
        scroll.set_max_content_height(480);
        scroll.set_size_request(280, -1);
        scroll.set_child(Some(&imp.contents));
        let popover = gtk::Popover::new();
        popover.set_child(Some(&scroll));
        imp.contents_button.set_popover(Some(&popover));
        imp.contents_button.set_icon_name("glance-contents-symbolic");
        imp.contents_button.set_tooltip_text(Some(&gettext("Chapters")));
        header.pack_end(&imp.contents_button);

        // A square of one size, with a cover or without
        let square = || {
            let square = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            square.set_size_request(COVER, COVER);
            square.add_css_class("gallery-sizer");
            square
        };
        imp.cover.set_content_fit(gtk::ContentFit::Cover);
        let frame = gtk::Overlay::new();
        frame.set_child(Some(&square()));
        frame.add_overlay(&imp.cover);
        frame.set_overflow(gtk::Overflow::Hidden);
        frame.add_css_class("comic-cover");
        imp.cover_stack.set_halign(gtk::Align::Center);
        imp.cover_stack.set_valign(gtk::Align::Center);
        imp.cover_stack.set_vexpand(true);
        imp.cover_stack.add_named(&frame, Some("cover"));
        let headphones = gtk::Image::from_icon_name("glance-headphones-symbolic");
        headphones.set_pixel_size(96);
        headphones.set_hexpand(true);
        headphones.add_css_class("dimmed");
        let empty = square();
        empty.append(&headphones);
        empty.set_overflow(gtk::Overflow::Hidden);
        empty.add_css_class("comic-cover");
        imp.cover_stack.add_named(&empty, Some("none"));
        imp.chapter.add_css_class("title-2");
        imp.chapter.set_ellipsize(gtk::pango::EllipsizeMode::End);

        imp.scale.set_draw_value(false);
        imp.scale.set_hexpand(true);
        imp.scale.update_property(&[gtk::accessible::Property::Label(&gettext("Position"))]);
        imp.scale.connect_value_changed(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            move |scale| {
                if !obj.imp().updating.get() {
                    obj.seek(scale.value());
                }
            }
        ));
        for label in [&imp.elapsed, &imp.left] {
            label.add_css_class("numeric");
            label.add_css_class("dimmed");
        }
        imp.left.set_hexpand(true);
        imp.left.set_halign(gtk::Align::End);
        let times = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        times.append(&imp.elapsed);
        times.append(&imp.left);

        let controls = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        controls.set_halign(gtk::Align::Center);
        let previous = icon_button("glance-left-symbolic", &gettext("Previous Chapter"));
        let backwards = icon_button("glance-skip-back-symbolic", &gettext("Back 10 Seconds"));
        let forwards = icon_button("glance-skip-forward-symbolic", &gettext("Forward 10 Seconds"));
        let next = icon_button("glance-right-symbolic", &gettext("Next Chapter"));
        imp.play_button.add_css_class("circular");
        imp.play_button.add_css_class("suggested-action");
        imp.play_button.set_size_request(56, 56);
        imp.play_button.connect_clicked(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| obj.set_playing(!obj.imp().playing.get())
        ));
        for (button, action) in [(&previous, -1), (&next, 1)] {
            button.connect_clicked(glib::clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| obj.step(action)
            ));
        }
        for (button, seconds) in [(&backwards, -SKIP), (&forwards, SKIP)] {
            button.connect_clicked(glib::clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| obj.skip(seconds)
            ));
        }
        for button in [&previous, &backwards, &imp.play_button, &forwards, &next] {
            controls.append(button);
        }

        let names: Vec<String> = SPEEDS.iter().map(|speed| format!("{speed} ×")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        imp.speed.set_model(Some(&gtk::StringList::new(&names)));
        imp.speed.set_tooltip_text(Some(&gettext("Speed")));
        let kept = settings().double("audiobook-speed");
        imp.speed.set_selected(SPEEDS.iter().position(|speed| (speed - kept).abs() < 0.01).unwrap_or(1) as u32);
        imp.speed.connect_selected_notify(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                let _ = settings().set_double("audiobook-speed", obj.rate());
                if let Some(position) = obj.position() {
                    obj.seek(position);
                }
            }
        ));
        let names: Vec<String> = SLEEP
            .iter()
            .map(|minutes| match minutes {
                0 => gettext("Sleep Timer Off"),
                minutes => ngettext("Sleep in {} Minute", "Sleep in {} Minutes", *minutes),
            })
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        imp.sleep.set_model(Some(&gtk::StringList::new(&names)));
        imp.sleep.set_tooltip_text(Some(&gettext("Sleep Timer")));
        imp.sleep.connect_selected_notify(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| obj.start_sleep_timer()
        ));
        let extras = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        extras.set_halign(gtk::Align::Center);
        extras.append(&imp.speed);
        extras.append(&imp.sleep);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.set_margin_top(24);
        content.set_margin_bottom(24);
        content.set_margin_start(24);
        content.set_margin_end(24);
        content.append(&imp.cover_stack);
        content.append(&imp.chapter);
        content.append(&imp.scale);
        content.append(&times);
        content.append(&controls);
        content.append(&extras);
        let clamp = adw::Clamp::new();
        clamp.set_maximum_size(560);
        clamp.set_child(Some(&content));
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroller.set_child(Some(&clamp));
        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&scroller));
        self.set_child(Some(&view));
        self.set_focusable(true);

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                match key {
                    gdk::Key::space => obj.set_playing(!obj.imp().playing.get()),
                    gdk::Key::Left => obj.skip(-SKIP),
                    gdk::Key::Right => obj.skip(SKIP),
                    gdk::Key::Escape => obj.close(),
                    _ => return glib::Propagation::Proceed,
                }
                glib::Propagation::Stop
            }
        ));
        self.add_controller(keys);
    }

    /// Calls `f` when the player is left
    pub fn connect_closed(&self, f: impl Fn() + 'static) {
        self.imp().closed.replace(Some(Box::new(f)));
    }

    pub fn close(&self) {
        self.stop();
        if let Some(closed) = self.imp().closed.borrow().as_ref() {
            closed();
        }
    }

    /// Plays `book` from where it was left
    pub fn open(&self, book: Audiobook) {
        self.stop();
        let imp = self.imp();
        imp.title.set_title(&book.title);
        imp.cover.set_paintable(gdk::Paintable::NONE);
        let place = audiobook::places().get(&book.id).copied().filter(|place| !place.finished).unwrap_or_default();
        let first = book.tracks[0].clone();
        let track = place.track.min(book.tracks.len() - 1);
        let single = book.tracks.len() == 1;
        imp.book.replace(Some(book));
        imp.chapters.replace(Vec::new());
        imp.finished.set(false);
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let source = first.clone();
                let (bytes, chapters) = gio::spawn_blocking(move || {
                    (audiobook::cover(&source), if single { audiobook::chapters(&source) } else { Vec::new() })
                })
                .await
                .unwrap_or_default();
                let imp = obj.imp();
                if imp.book.borrow().as_ref().is_none_or(|book| book.tracks[0] != first) {
                    return;
                }
                let texture = bytes.and_then(|bytes| gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)).ok());
                imp.cover.set_paintable(texture.as_ref());
                imp.cover_stack.set_visible_child_name(if texture.is_some() { "cover" } else { "none" });
                imp.chapters.replace(chapters);
                obj.fill_contents();
            }
        ));
        self.play_track(track, place.seconds, true);
        self.grab_focus();
    }

    /// Starts track `number` at `seconds`
    fn play_track(&self, number: usize, seconds: f64, playing: bool) {
        self.drop_pipeline();
        let imp = self.imp();
        let Some(uri) = imp
            .book
            .borrow()
            .as_ref()
            .and_then(|book| book.tracks.get(number).map(|track| gio::File::for_path(track).uri()))
        else {
            return;
        };
        imp.track.set(number);
        imp.resume.set(Some(seconds));
        crate::gst_ready();
        let built = gst::ElementFactory::make("playbin3").property("uri", uri.as_str()).build();
        let Ok(playbin) = built else {
            imp.chapter.set_label(&gettext("Playing audiobooks needs GStreamer's base plugins"));
            return;
        };
        // Only the sound: the cover inside is a video stream to GStreamer
        playbin.set_property_from_str("flags", "audio+soft-volume");
        playbin.set_property("volume", volume().max(0.05).powi(3));
        // Voices keep their pitch at other speeds
        if let Ok(tempo) = gst::ElementFactory::make("scaletempo").build() {
            playbin.set_property("audio-filter", &tempo);
        }
        if let Some(bus) = playbin.bus() {
            let watch = bus.add_watch_local(glib::clone!(
                #[weak(rename_to = obj)]
                self,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move |_, message| {
                    obj.message(message);
                    glib::ControlFlow::Continue
                }
            ));
            imp.watch.replace(watch.ok());
        }
        let _ = playbin.set_state(gst::State::Paused);
        imp.playbin.replace(Some(playbin));
        self.fill_contents();
        self.set_playing(playing);
        if imp.timer.borrow().is_none() {
            let timer = glib::timeout_add_local(
                std::time::Duration::from_millis(500),
                glib::clone!(
                    #[weak(rename_to = obj)]
                    self,
                    #[upgrade_or]
                    glib::ControlFlow::Break,
                    move || {
                        obj.tick();
                        glib::ControlFlow::Continue
                    }
                ),
            );
            imp.timer.replace(Some(timer));
        }
    }

    fn message(&self, message: &gst::Message) {
        let imp = self.imp();
        match message.view() {
            gst::MessageView::AsyncDone(_) => {
                if let Some(seconds) = imp.resume.take()
                    && (seconds > 0. || self.rate() != 1.)
                {
                    self.seek(seconds);
                }
                self.show_position();
            }
            gst::MessageView::Eos(_) => {
                let count = imp.book.borrow().as_ref().map_or(0, |book| book.tracks.len());
                if imp.track.get() + 1 < count {
                    self.play_track(imp.track.get() + 1, 0., true);
                } else {
                    imp.finished.set(true);
                    self.save();
                    self.close();
                }
            }
            gst::MessageView::Error(error) => {
                tracing::warn!("Audiobook: {} ({:?})", error.error(), error.debug());
                self.set_playing(false);
                imp.chapter.set_label(&error.error().to_string());
            }
            _ => {}
        }
    }

    /// The parts to choose from: chapters of a single file, or the files
    fn parts(&self) -> Vec<String> {
        let imp = self.imp();
        let book = imp.book.borrow();
        let Some(book) = book.as_ref() else {
            return Vec::new();
        };
        if book.tracks.len() > 1 {
            return book.tracks.iter().map(|track| crate::comic::title(track)).collect();
        }
        imp.chapters.borrow().iter().map(|(_, name)| name.clone()).collect()
    }

    /// Which of [`Self::parts`] plays
    fn part(&self) -> usize {
        let imp = self.imp();
        if imp.book.borrow().as_ref().is_some_and(|book| book.tracks.len() > 1) {
            return imp.track.get();
        }
        let position = self.position().unwrap_or(0.) + 0.5;
        imp.chapters.borrow().iter().rposition(|(start, _)| *start <= position).unwrap_or(0)
    }

    fn go_to_part(&self, index: usize) {
        let imp = self.imp();
        if imp.book.borrow().as_ref().is_some_and(|book| book.tracks.len() > 1) {
            self.play_track(index, 0., imp.playing.get());
        } else if let Some((start, _)) = imp.chapters.borrow().get(index) {
            self.seek(*start);
        }
        self.grab_focus();
    }

    fn step(&self, step: isize) {
        let parts = self.parts().len();
        if let Some(next) = self.part().checked_add_signed(step).filter(|next| *next < parts) {
            self.go_to_part(next);
        }
    }

    fn fill_contents(&self) {
        let imp = self.imp();
        imp.contents.remove_all();
        let parts = self.parts();
        for part in &parts {
            let label = gtk::Label::new(Some(part));
            label.set_xalign(0.);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            imp.contents.append(&label);
        }
        imp.contents_button.set_visible(parts.len() > 1);
        self.show_position();
    }

    fn rate(&self) -> f64 {
        SPEEDS.get(self.imp().speed.selected() as usize).copied().unwrap_or(1.)
    }

    /// Seconds into the track
    fn position(&self) -> Option<f64> {
        let imp = self.imp();
        if let Some(seconds) = imp.resume.get() {
            return Some(seconds);
        }
        let position = imp.playbin.borrow().as_ref()?.query_position::<gst::ClockTime>()?;
        Some(position.nseconds() as f64 / 1e9)
    }

    fn duration(&self) -> Option<f64> {
        let duration = self.imp().playbin.borrow().as_ref()?.query_duration::<gst::ClockTime>()?;
        Some(duration.nseconds() as f64 / 1e9)
    }

    fn seek(&self, seconds: f64) {
        let imp = self.imp();
        // Not ready yet: it starts there
        if imp.resume.get().is_some() {
            imp.resume.set(Some(seconds));
            return;
        }
        let time = gst::ClockTime::from_nseconds((seconds.max(0.) * 1e9) as u64);
        if let Some(playbin) = imp.playbin.borrow().as_ref() {
            let _ = playbin.seek(
                self.rate(),
                gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                gst::SeekType::Set,
                time,
                gst::SeekType::None,
                gst::ClockTime::NONE,
            );
        }
    }

    fn skip(&self, seconds: f64) {
        if let Some(position) = self.position() {
            let end = self.duration().unwrap_or(f64::MAX);
            self.seek((position + seconds).clamp(0., (end - 1.).max(0.)));
            self.show_position();
        }
    }

    fn set_playing(&self, playing: bool) {
        let imp = self.imp();
        let Some(playbin) = imp.playbin.borrow().clone() else {
            return;
        };
        let _ = playbin.set_state(if playing { gst::State::Playing } else { gst::State::Paused });
        imp.playing.set(playing);
        imp.play_button.set_icon_name(if playing { "glance-pause-symbolic" } else { "glance-play-symbolic" });
        imp.play_button.set_tooltip_text(Some(&if playing { gettext("Pause") } else { gettext("Play") }));
        let app = gio::Application::default().and_downcast::<gtk::Application>();
        if let Some(app) = app {
            if playing && imp.inhibit.get() == 0 {
                let window = self.root().and_downcast::<gtk::Window>();
                imp.inhibit.set(app.inhibit(
                    window.as_ref(),
                    gtk::ApplicationInhibitFlags::SUSPEND,
                    Some(&gettext("Playing an audiobook")),
                ));
            } else if !playing && imp.inhibit.get() != 0 {
                app.uninhibit(imp.inhibit.take());
            }
        }
        if !playing {
            self.save();
        }
    }

    fn start_sleep_timer(&self) {
        let imp = self.imp();
        if let Some(timer) = imp.sleep_timer.take() {
            timer.remove();
        }
        let minutes = SLEEP.get(imp.sleep.selected() as usize).copied().unwrap_or(0);
        if minutes == 0 {
            return;
        }
        let timer = glib::timeout_add_seconds_local_once(
            minutes * 60,
            glib::clone!(
                #[weak(rename_to = obj)]
                self,
                move || {
                    let imp = obj.imp();
                    imp.sleep_timer.take();
                    obj.set_playing(false);
                    imp.sleep.set_selected(0);
                }
            ),
        );
        imp.sleep_timer.replace(Some(timer));
    }

    fn tick(&self) {
        let imp = self.imp();
        if !imp.playing.get() {
            return;
        }
        self.show_position();
        // Every ten seconds, so a crash loses little
        imp.ticks.set(imp.ticks.get().wrapping_add(1));
        if imp.ticks.get().is_multiple_of(20) {
            self.save();
        }
    }

    fn show_position(&self) {
        let imp = self.imp();
        let position = self.position().unwrap_or(0.);
        let time = |seconds: f64| format_time(gst::ClockTime::from_seconds(seconds.max(0.) as u64));
        if let Some(duration) = self.duration().filter(|duration| *duration > 0.) {
            imp.updating.set(true);
            imp.scale.set_range(0., duration);
            imp.scale.set_value(position);
            imp.updating.set(false);
            // As long as it takes at this speed
            imp.left.set_label(&format!("−{}", time((duration - position) / self.rate())));
        }
        imp.elapsed.set_label(&time(position));
        let part = self.part();
        imp.contents.select_row(imp.contents.row_at_index(part as i32).as_ref());
        imp.chapter.set_label(self.parts().get(part).map_or("", String::as_str));
    }

    fn save(&self) {
        let imp = self.imp();
        let (Some(book), Some(seconds)) = (imp.book.borrow().clone(), self.position()) else {
            return;
        };
        let finished = imp.finished.get();
        audiobook::save_place(&book.id, Place { track: imp.track.get(), seconds, finished, at: 0 });
    }

    fn drop_pipeline(&self) {
        let imp = self.imp();
        imp.watch.take();
        if let Some(playbin) = imp.playbin.take() {
            crate::widgets::video_player::set_state_in_background(&playbin, gst::State::Null);
        }
    }

    /// Ends playing and keeps the place
    fn stop(&self) {
        let imp = self.imp();
        if imp.playbin.borrow().is_some() {
            if !imp.finished.get() {
                self.set_playing(false);
            } else if imp.inhibit.get() != 0
                && let Some(app) = gio::Application::default().and_downcast::<gtk::Application>()
            {
                app.uninhibit(imp.inhibit.take());
            }
        }
        self.drop_pipeline();
        for timer in [imp.timer.take(), imp.sleep_timer.take()].into_iter().flatten() {
            timer.remove();
        }
        imp.playing.set(false);
        imp.book.take();
    }
}

fn settings() -> gio::Settings {
    gio::Settings::new(crate::config::APP_ID)
}
