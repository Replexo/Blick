// Copyright (c) 2026 Blick contributors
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

//! The Video tab of the editor: a preview that plays the kept range, the
//! trimmer, and saving with ffmpeg
//!
//! Crop, Adjust and Markup come from the photo editor's other tabs and are
//! handed in as [`FrameEdits`] when saving.

use std::cell::{Cell, OnceCell, RefCell};
use std::path::{Path, PathBuf};
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use glib::clone;
use gst::prelude::*;

use crate::deps::*;
use crate::util::gettext::*;
use crate::util::root::ParentWindow;
use crate::video_export::{self, FrameEdits, Quality, VideoEdit};
use crate::widgets::LpVideoTrimmer;
use crate::widgets::video_player::{
    format_time, in_background, seek_in_background, set_state_in_background, video_info,
};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct LpVideoEditor {
        pub(super) file: OnceCell<gio::File>,
        pub(super) duration: Cell<f64>,
        pub(super) edit: Cell<Option<VideoEdit>>,
        /// Called when the trim or the sound changes
        pub(super) on_changed: RefCell<Option<Box<dyn Fn()>>>,

        pub(super) playbin: OnceCell<gst::Element>,
        pub(super) bus_watch: RefCell<Option<gst::bus::BusWatchGuard>>,
        pub(super) playing: Cell<bool>,
        pub(super) tick: RefCell<Option<glib::SourceId>>,

        pub(super) picture: gtk::Picture,
        /// The video's frames, and the same with the other tabs' edits,
        /// which the picture shows
        pub(super) frames: OnceCell<gdk::Paintable>,
        pub(super) edited: OnceCell<crate::widgets::edited_paintable::LpEditedPaintable>,
        pub(super) frame_view: RefCell<crate::editing::frame_view::FrameView>,
        pub(super) time_badge: gtk::Label,
        pub(super) trimmer_bin: adw::Bin,
        pub(super) trimmer: OnceCell<LpVideoTrimmer>,
        pub(super) play_button: gtk::Button,
        pub(super) mute_button: gtk::ToggleButton,
        pub(super) range_label: gtk::Label,
        pub(super) reset_button: gtk::Button,
        pub(super) hint: gtk::Label,
        /// The trimmer shows single frames while a handle is held
        pub(super) zoomed: Cell<bool>,

        pub(super) saving: gtk::Revealer,
        pub(super) saving_title: gtk::Label,
        pub(super) progress: gtk::ProgressBar,
        pub(super) cancellable: RefCell<Option<gio::Cancellable>>,
        /// Mute as last given to the pipeline
        pub(super) muted: Cell<bool>,
        /// Counts seeks, so only the newest one runs
        pub(super) seek_generation: std::sync::Arc<std::sync::atomic::AtomicU64>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LpVideoEditor {
        const NAME: &'static str = "LpVideoEditor";
        type Type = super::LpVideoEditor;
        type ParentType = adw::Bin;
    }

    impl ObjectImpl for LpVideoEditor {
        fn constructed(&self) {
            crate::gst_ready();
            self.parent_constructed();
            self.build();
        }

        fn dispose(&self) {
            if let Some(source) = self.tick.take() {
                source.remove();
            }
            if let Some(cancellable) = self.cancellable.take() {
                cancellable.cancel();
            }
            self.bus_watch.take();
            if let Some(playbin) = self.playbin.get() {
                set_state_in_background(playbin, gst::State::Null);
            }
        }
    }

    impl WidgetImpl for LpVideoEditor {
        fn unmap(&self) {
            self.set_playing(false);
            self.parent_unmap();
        }
    }
    impl BinImpl for LpVideoEditor {}

    impl LpVideoEditor {
        fn build(&self) {
            let obj = self.obj();

            // Preview, with the time of the shown frame in a corner
            self.picture.set_content_fit(gtk::ContentFit::Contain);
            self.picture.set_hexpand(true);
            self.picture.set_vexpand(true);
            let click = gtk::GestureClick::new();
            click.connect_released(clone!(
                #[weak]
                obj,
                move |_, _, _, _| obj.imp().toggle_playing()
            ));
            self.picture.add_controller(click);
            self.time_badge.add_css_class("osd");
            self.time_badge.add_css_class("numeric");
            self.time_badge.add_css_class("caption");
            self.time_badge.add_css_class("video-time-badge");
            self.time_badge.set_halign(gtk::Align::Start);
            self.time_badge.set_valign(gtk::Align::Start);
            self.time_badge.set_margin_start(12);
            self.time_badge.set_margin_top(12);
            self.time_badge.set_visible(false);
            let preview = gtk::Overlay::new();
            preview.set_child(Some(&self.picture));
            preview.add_overlay(&self.time_badge);
            preview.set_margin_top(12);
            preview.set_margin_start(12);
            preview.set_margin_end(12);

            // Play, the kept range and Reset above the trimmer
            self.play_button.set_icon_name("glance-play-symbolic");
            self.play_button.set_tooltip_text(Some(&gettext("Play")));
            self.play_button.add_css_class("circular");
            self.play_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| obj.imp().toggle_playing()
            ));
            self.range_label.add_css_class("numeric");
            self.range_label.add_css_class("caption");
            let center = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            center.append(&self.play_button);
            center.append(&self.range_label);

            self.mute_button.set_icon_name("glance-volume-high-symbolic");
            self.mute_button.set_tooltip_text(Some(&gettext("Remove Sound")));
            self.mute_button.add_css_class("flat");
            self.mute_button.add_css_class("circular");
            self.mute_button.connect_toggled(clone!(
                #[weak]
                obj,
                move |button| {
                    let mute = button.is_active();
                    obj.imp().change(|edit| edit.mute = mute);
                }
            ));

            self.reset_button.set_label(&gettext("Reset"));
            self.reset_button.add_css_class("flat");
            self.reset_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| {
                    let imp = obj.imp();
                    let duration = imp.duration.get();
                    if let Some(trimmer) = imp.trimmer.get() {
                        trimmer.set_range(0., duration);
                    }
                    imp.change(|edit| *edit = VideoEdit::new(duration));
                }
            ));

            let row = gtk::CenterBox::new();
            row.set_start_widget(Some(&self.mute_button));
            row.set_center_widget(Some(&center));
            row.set_end_widget(Some(&self.reset_button));

            self.trimmer_bin.set_hexpand(true);
            self.trimmer_bin.set_child(Some(&adw::Spinner::new()));

            self.hint.add_css_class("caption");
            self.hint.add_css_class("dim-label");
            self.hint.set_wrap(true);
            self.hint.set_justify(gtk::Justification::Center);
            self.show_hint(false);

            let panel = gtk::Box::new(gtk::Orientation::Vertical, 8);
            panel.add_css_class("video-trim-panel");
            panel.set_margin_start(12);
            panel.set_margin_end(12);
            panel.set_margin_top(12);
            panel.set_margin_bottom(12);
            panel.append(&row);
            panel.append(&self.trimmer_bin);
            panel.append(&self.hint);

            let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
            content.append(&preview);
            content.append(&panel);

            // Saving progress over the tab
            self.saving_title.add_css_class("title-4");
            self.progress.set_show_text(true);
            self.progress.set_size_request(260, -1);
            let stop = gtk::Button::with_mnemonic(&gettext("_Cancel"));
            stop.add_css_class("pill");
            stop.set_halign(gtk::Align::Center);
            stop.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| {
                    if let Some(cancellable) = obj.imp().cancellable.borrow().as_ref() {
                        cancellable.cancel();
                    }
                }
            ));
            let inner = gtk::Box::new(gtk::Orientation::Vertical, 18);
            inner.set_margin_top(24);
            inner.set_margin_bottom(24);
            inner.set_margin_start(24);
            inner.set_margin_end(24);
            inner.append(&self.saving_title);
            inner.append(&self.progress);
            inner.append(&stop);
            let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
            card.add_css_class("card");
            card.set_halign(gtk::Align::Center);
            card.set_valign(gtk::Align::Center);
            card.append(&inner);
            let dim = adw::Bin::new();
            dim.add_css_class("saving-overlay");
            dim.set_child(Some(&card));
            self.saving.set_child(Some(&dim));
            self.saving
                .set_transition_type(gtk::RevealerTransitionType::Crossfade);
            self.saving.set_can_target(false);

            let overlay = gtk::Overlay::new();
            overlay.set_child(Some(&content));
            overlay.add_overlay(&self.saving);
            obj.set_child(Some(&overlay));

            // Space plays in this tab
            let shortcuts = gtk::ShortcutController::new();
            shortcuts.add_shortcut(gtk::Shortcut::new(
                Some(gtk::KeyvalTrigger::new(gdk::Key::space, gdk::ModifierType::empty())),
                Some(gtk::CallbackAction::new(clone!(
                    #[weak]
                    obj,
                    #[upgrade_or]
                    glib::Propagation::Proceed,
                    move |_, _| {
                        obj.imp().toggle_playing();
                        glib::Propagation::Stop
                    }
                ))),
            ));
            obj.add_controller(shortcuts);
        }

        pub(super) fn show_hint(&self, zoomed: bool) {
            self.zoomed.set(zoomed);
            self.hint
                .set_visible(zoomed || !self.edit().is_trimmed(self.duration.get()));
            self.hint.set_label(&if zoomed {
                gettext("Zoomed to single frames. Let go to zoom out, ← and → move one frame.")
            } else {
                gettext("Drag the ends to trim. Hold a handle or move it slowly to zoom to single frames.")
            });
        }

        pub(super) fn edit(&self) -> VideoEdit {
            self.edit
                .get()
                .unwrap_or_else(|| VideoEdit::new(self.duration.get()))
        }

        pub(super) fn change(&self, f: impl FnOnce(&mut VideoEdit)) {
            let mut edit = self.edit();
            f(&mut edit);
            if Some(edit) == self.edit.get() {
                return;
            }
            self.show_edit(edit);
            if let Some(callback) = self.on_changed.borrow().as_ref() {
                callback();
            }
        }

        pub(super) fn show_edit(&self, edit: VideoEdit) {
            self.edit.set(Some(edit));
            if self.mute_button.is_active() != edit.mute {
                self.mute_button.set_active(edit.mute);
            }
            self.mute_button.set_icon_name(if edit.mute {
                "glance-volume-muted-symbolic"
            } else {
                "glance-volume-high-symbolic"
            });
            // Only on a change, and off the main thread, see `in_background`
            if let Some(playbin) = self.playbin.get()
                && self.muted.replace(edit.mute) != edit.mute
            {
                let playbin = playbin.clone();
                let mute = edit.mute;
                in_background(move || {
                    playbin.set_property("mute", mute);
                });
            }
            // The start and end show under the trimmer's handles; here only
            // how long the kept part is
            let length = format_time(gst::ClockTime::from_seconds_f64((edit.end - edit.start).max(0.)));
            // Translators: How long the kept part of a video is, {} is a time like 0:08
            self.range_label.set_label(&gettext_f("Length {}", [length]));
            // The how-to goes once the trimmer has been used
            if edit.is_trimmed(self.duration.get()) && !self.zoomed.get() {
                self.hint.set_visible(false);
            }
            self.reset_button
                .set_sensitive(edit.is_trimmed(self.duration.get()) || edit.mute);
        }

        pub(super) fn toggle_playing(&self) {
            self.set_playing(!self.playing.get());
        }

        /// Plays the kept range from the playhead, or from its start
        pub(super) fn set_playing(&self, playing: bool) {
            let obj = self.obj();
            let Some(playbin) = self.playbin.get() else {
                return;
            };
            let edit = self.edit();
            if playing {
                let position = self.position();
                if position < edit.start || position >= edit.end - 0.05 {
                    self.seek(edit.start);
                }
                self.time_badge.set_visible(false);
            }
            self.playing.set(playing);
            set_state_in_background(
                playbin,
                if playing {
                    gst::State::Playing
                } else {
                    gst::State::Paused
                },
            );
            self.play_button.set_icon_name(if playing {
                "glance-pause-symbolic"
            } else {
                "glance-play-symbolic"
            });
            self.play_button.set_tooltip_text(Some(&if playing {
                gettext("Pause")
            } else {
                gettext("Play")
            }));
            if playing && self.tick.borrow().is_none() {
                let source = glib::timeout_add_local(
                    Duration::from_millis(40),
                    clone!(
                        #[weak]
                        obj,
                        #[upgrade_or]
                        glib::ControlFlow::Break,
                        move || {
                            let imp = obj.imp();
                            let position = imp.position();
                            if let Some(trimmer) = imp.trimmer.get() {
                                trimmer.set_position(position);
                            }
                            // Only the kept range plays
                            if position >= imp.edit().end {
                                imp.set_playing(false);
                                imp.seek(imp.edit().start);
                            }
                            glib::ControlFlow::Continue
                        }
                    ),
                );
                self.tick.replace(Some(source));
            } else if !playing && let Some(source) = self.tick.take() {
                source.remove();
            }
        }

        pub(super) fn position(&self) -> f64 {
            self.playbin
                .get()
                .and_then(|p| p.query_position::<gst::ClockTime>())
                .map_or(0., |p| p.seconds_f64())
        }

        pub(super) fn seek(&self, seconds: f64) {
            if let Some(playbin) = self.playbin.get() {
                seek_in_background(
                    playbin,
                    &self.seek_generation,
                    1.,
                    gst::ClockTime::from_seconds_f64(seconds.max(0.)),
                );
            }
        }

        pub(super) fn set_saving(&self, title: Option<&str>) {
            let saving = title.is_some();
            if let Some(title) = title {
                self.saving_title.set_label(title);
                self.progress.set_fraction(0.);
            }
            self.saving.set_reveal_child(saving);
            self.saving.set_can_target(saving);
        }
    }
}

glib::wrapper! {
    pub struct LpVideoEditor(ObjectSubclass<imp::LpVideoEditor>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl LpVideoEditor {
    pub fn new(file: &gio::File) -> Self {
        let obj: Self = glib::Object::new();
        let _ = obj.imp().file.set(file.clone());
        if let Err(err) = obj.build_preview(file) {
            tracing::warn!("Video editor preview failed: {err}");
        }
        glib::spawn_future_local(clone!(
            #[weak]
            obj,
            async move { obj.load_info().await }
        ));
        obj
    }

    fn file(&self) -> gio::File {
        self.imp().file.get().cloned().unwrap()
    }

    /// The trim and sound changes
    pub fn edit(&self) -> VideoEdit {
        self.imp().edit()
    }

    pub fn is_changed(&self) -> bool {
        self.edit().is_changed(self.imp().duration.get())
    }

    pub fn connect_changed(&self, f: impl Fn() + 'static) {
        self.imp().on_changed.replace(Some(Box::new(f)));
    }

    pub fn pause(&self) {
        self.imp().set_playing(false);
    }

    /// Plays or pauses the kept range, also from the other tabs
    pub fn set_playing(&self, playing: bool) {
        self.imp().set_playing(playing);
    }

    pub fn is_playing(&self) -> bool {
        self.imp().playing.get()
    }

    /// The playhead, in seconds
    pub fn position(&self) -> f64 {
        self.imp().position()
    }

    pub fn duration(&self) -> f64 {
        self.imp().duration.get()
    }

    /// Moves the playhead to `seconds`, inside the kept range
    pub fn seek(&self, seconds: f64) {
        let imp = self.imp();
        let edit = imp.edit();
        let seconds = seconds.clamp(edit.start, edit.end);
        imp.seek(seconds);
        if let Some(trimmer) = imp.trimmer.get() {
            trimmer.set_position(seconds);
        }
    }

    /// The video with the other tabs' edits, as it plays
    pub fn preview_paintable(&self) -> Option<gdk::Paintable> {
        self.imp().edited.get().map(|edited| edited.clone().upcast())
    }

    fn build_preview(&self, file: &gio::File) -> anyhow::Result<()> {
        let imp = self.imp();
        let sink = gst::ElementFactory::make("gtk4paintablesink").build()?;
        let paintable = sink.property::<gdk::Paintable>("paintable");
        let edited = crate::widgets::edited_paintable::LpEditedPaintable::new(&paintable);
        edited.set_view(imp.frame_view.borrow().clone());
        imp.picture.set_paintable(Some(&edited));
        let _ = imp.frames.set(paintable.clone());
        let _ = imp.edited.set(edited);
        let video_sink = if paintable
            .property::<Option<gdk::GLContext>>("gl-context")
            .is_some()
        {
            gst::ElementFactory::make("glsinkbin")
                .property("sink", &sink)
                .build()
                .unwrap_or(sink.clone())
        } else {
            sink
        };
        let flip = gst::ElementFactory::make("videoflip").build()?;
        flip.set_property_from_str("video-direction", "auto");
        let playbin = gst::ElementFactory::make("playbin3")
            .property("uri", file.uri().as_str())
            .property("video-sink", &video_sink)
            .property("video-filter", &flip)
            .build()?;
        let bus = playbin.bus().ok_or_else(|| anyhow::anyhow!("No bus"))?;
        let guard = bus.add_watch_local(clone!(
            #[weak(rename_to = obj)]
            self,
            #[upgrade_or]
            glib::ControlFlow::Break,
            move |_, message| {
                if let gst::MessageView::Eos(_) = message.view() {
                    let imp = obj.imp();
                    imp.set_playing(false);
                    imp.seek(imp.edit().start);
                }
                glib::ControlFlow::Continue
            }
        ))?;
        imp.bus_watch.replace(Some(guard));
        playbin.set_state(gst::State::Paused)?;
        let _ = imp.playbin.set(playbin);
        Ok(())
    }

    /// Duration and frame rate, then the trimmer
    async fn load_info(&self) {
        let uri = self.file().uri().to_string();
        let info = gio::spawn_blocking(move || video_info(&uri))
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
        let imp = self.imp();
        let mut duration = info.duration.map_or(0., |d| d.seconds_f64());
        // Some recordings have no length in their header, or one shorter
        // than the video; ffprobe reads the streams
        if let Some(path) = self.file().path()
            && let Ok(source) = video_export::probe(&path, &gio::Cancellable::new()).await
        {
            duration = duration.max(source.duration);
        }
        imp.duration.set(duration);
        let edit = VideoEdit::new(duration);

        let frame = info.frame_rate.map_or(1. / 30., |fps| 1. / fps.max(1.));
        let trimmer = LpVideoTrimmer::new(&self.file(), duration, frame);
        trimmer.connect_preview(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_, time| {
                let imp = obj.imp();
                imp.set_playing(false);
                imp.seek(time);
                imp.time_badge
                    .set_label(&format_time(gst::ClockTime::from_seconds_f64(time)));
                imp.time_badge.set_visible(true);
            }
        ));
        trimmer.connect_seek(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_, time| obj.imp().seek(time)
        ));
        trimmer.connect_range_changed(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_, start, end| {
                obj.imp().change(|edit| {
                    edit.start = start;
                    edit.end = end;
                })
            }
        ));
        trimmer.connect_zoom_changed(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_, zoomed| obj.imp().show_hint(zoomed)
        ));
        trimmer.set_frame_view(imp.frame_view.borrow().clone());
        imp.trimmer_bin.set_child(Some(&trimmer));
        let _ = imp.trimmer.set(trimmer);
        imp.show_edit(edit);
    }

    /// Runs `export` with the progress shown, and reports errors
    async fn run(
        &self,
        title: &str,
        export: impl AsyncFnOnce(gio::Cancellable, Box<dyn Fn(f64)>) -> Result<(), video_export::Error>,
    ) -> bool {
        let imp = self.imp();
        imp.set_playing(false);
        let cancellable = gio::Cancellable::new();
        imp.cancellable.replace(Some(cancellable.clone()));
        imp.set_saving(Some(title));
        let progress = imp.progress.clone();
        let result = export(
            cancellable,
            Box::new(move |fraction| progress.set_fraction(fraction)),
        )
        .await;
        imp.cancellable.take();
        imp.set_saving(None);
        match result {
            Ok(()) => true,
            Err(video_export::Error::Cancelled) => false,
            Err(err) => {
                let dialog = adw::AlertDialog::new(
                    Some(&gettext("Could Not Save Video")),
                    Some(&err.to_string()),
                );
                dialog.add_response("close", &gettext("_Close"));
                dialog.present(Some(self));
                false
            }
        }
    }

    fn input_path(&self) -> Option<PathBuf> {
        let path = self.file().path();
        if path.is_none() {
            self.show_toast(&gettext("Only videos in local folders can be edited"));
            return None;
        }
        // Without a length the kept range is empty, which would save an
        // empty video
        if self.imp().duration.get() <= 0. {
            self.show_toast(&gettext("The length of this video is unknown, so it can’t be saved"));
            return None;
        }
        path
    }

    fn show_toast(&self, text: &str) {
        self.window_inspect(|w| w.show_toast(text, adw::ToastPriority::High));
    }

    /// A free name next to the video, like `clip (Edited).mp4`
    fn suggested_name(&self, suffix: &str, extension: Option<&str>) -> gio::File {
        let file = self.file();
        let Some(path) = file.path() else {
            return file;
        };
        let stem = path
            .file_stem()
            .map(|x| x.to_string_lossy().to_string())
            .unwrap_or_default();
        let extension = extension
            .map(|x| x.to_string())
            .or_else(|| path.extension().map(|x| x.to_string_lossy().to_string()))
            .unwrap_or_else(|| "mp4".to_string());
        let dir = crate::library::save_dir(&path);
        for n in 1..100 {
            let name = if n == 1 {
                format!("{stem} ({suffix}).{extension}")
            } else {
                format!("{stem} ({suffix} {n}).{extension}")
            };
            let candidate = dir.join(name);
            if !candidate.exists() {
                return gio::File::for_path(candidate);
            }
        }
        // Never the video itself
        gio::File::for_path(dir.join(format!(
            "{stem} ({suffix} {}).{extension}",
            glib::real_time()
        )))
    }

    async fn choose_file(&self, suggested: &gio::File) -> Option<PathBuf> {
        let dialog = gtk::FileDialog::new();
        dialog.set_initial_file(Some(suggested));
        let window = self.root().and_downcast::<gtk::Window>();
        dialog.save_future(window.as_ref()).await.ok()?.path()
    }

    /// Saves a copy with the trim and `frames`, the other tabs' edits
    /// Saves the edited video as a new file; true once it is saved
    pub async fn save_copy(&self, frames: FrameEdits) -> bool {
        let Some(input) = self.input_path() else {
            return false;
        };
        // Translators: File name suffix of edited copies
        let suggested = self.suggested_name(&gettext("Edited"), None);
        let Some(output) = self.choose_file(&suggested).await else {
            return false;
        };
        let edit = self.edit();
        let saved = self
            .run(&gettext("Saving Video"), async |cancellable, progress| {
                video_export::save_edited(&input, &output, &edit, &frames, progress, &cancellable)
                    .await
            })
            .await;
        if saved {
            self.window_inspect(|w| w.show_specific_image(gio::File::for_path(&output)));
        }
        saved
    }

    /// Writes next to the original, moves the original to the trash or
    /// overwrites it when that is not possible; true once it is replaced
    pub async fn replace_original(&self, frames: FrameEdits) -> bool {
        let Some(input) = self.input_path() else {
            return false;
        };
        // A link is followed, so the video itself is replaced
        let input = std::fs::canonicalize(&input).unwrap_or(input);
        let temp = hidden_temp_path(&input);
        let edit = self.edit();
        let saved = self
            .run(&gettext("Saving Video"), async |cancellable, progress| {
                video_export::save_edited(&input, &temp, &edit, &frames, progress, &cancellable)
                    .await
            })
            .await;
        if !saved {
            let _ = std::fs::remove_file(&temp);
            return false;
        }
        let original = gio::File::for_path(&input);
        // Permissions, owner and other attributes stay those of the original
        if let Err(err) = original.copy_attributes(
            &gio::File::for_path(&temp),
            gio::FileCopyFlags::ALL_METADATA,
            gio::Cancellable::NONE,
        ) {
            tracing::warn!("Could not copy the video's attributes: {err}");
        }
        let _ = set_modified_now(&temp);
        if let Err(err) = original.trash_future(glib::Priority::DEFAULT).await {
            tracing::info!("Could not move the original to the trash, overwriting: {err}");
        }
        if let Err(err) = std::fs::rename(&temp, &input) {
            // The edited video stays, next to where the original was
            self.show_toast(&gettext_f(
                "Could not replace the original, the edited video is kept as {}: {}",
                [temp.to_string_lossy().to_string(), err.to_string()],
            ));
            return false;
        }
        // The folder reports the trashed original a moment later; showing the
        // video before that would move the viewer to its neighbour
        glib::timeout_future(Duration::from_millis(600)).await;
        self.window_inspect(|w| w.show_specific_image(original));
        true
    }

    pub async fn save_smaller(&self, frames: FrameEdits) {
        let Some(input) = self.input_path() else {
            return;
        };
        let edit = self.edit();
        let seconds = edit.end - edit.start;
        let bitrate = video_export::probe(&input, &gio::Cancellable::new())
            .await
            .ok()
            .and_then(|info| info.bitrate);

        // Quality choice with estimated sizes
        let choices = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let mut group: Option<gtk::CheckButton> = None;
        let mut buttons = Vec::new();
        for (quality, name) in [
            (Quality::Small, gettext("Small")),
            (Quality::Medium, gettext("Medium")),
            (Quality::Original, gettext("Original Quality")),
        ] {
            let size = glib::format_size(video_export::estimate_size(quality, seconds, bitrate, edit.mute));
            // Translators: A quality choice, {} are its name and estimated file size like “Small, about 12 MB”
            let button = gtk::CheckButton::with_label(&gettext_f("{}, about {}", [name, size.to_string()]));
            if let Some(group) = &group {
                button.set_group(Some(group));
            } else {
                group = Some(button.clone());
            }
            choices.append(&button);
            buttons.push((quality, button));
        }
        buttons[1].1.set_active(true);

        let dialog = adw::AlertDialog::new(
            Some(&gettext("Save Smaller Copy")),
            Some(&gettext("The copy is encoded again and keeps the original as it is.")),
        );
        dialog.set_extra_child(Some(&choices));
        dialog.add_responses(&[("cancel", &gettext("_Cancel")), ("save", &gettext("_Save…"))]);
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("save"));
        dialog.set_close_response("cancel");
        if dialog.choose_future(Some(self)).await != "save" {
            return;
        }
        let quality = buttons
            .iter()
            .find(|(_, b)| b.is_active())
            .map_or(Quality::Medium, |(q, _)| *q);

        let extension = video_export::smaller_extension().await;
        // Translators: File name suffix of smaller copies
        let suggested = self.suggested_name(&gettext("Smaller"), Some(extension));
        let Some(output) = self.choose_file(&suggested).await else {
            return;
        };
        let saved = self
            .run(&gettext("Saving Smaller Copy"), async |cancellable, progress| {
                video_export::save_smaller(&input, &output, &edit, &frames, quality, progress, &cancellable)
                    .await
            })
            .await;
        if saved {
            self.window_inspect(|w| w.show_specific_image(gio::File::for_path(&output)));
        }
    }

    /// Saves the shown frame next to the video and opens it in the photo
    /// editor
    /// The saving progress card, to show over the whole editor instead of
    /// only this tab
    pub fn take_saving_card(&self) -> gtk::Revealer {
        let saving = self.imp().saving.clone();
        if let Some(overlay) = saving.parent().and_downcast::<gtk::Overlay>() {
            overlay.remove_overlay(&saving);
        }
        saving
    }

    /// Shows the other tabs' edits on the player and the filmstrip
    pub fn set_frame_view(&self, view: crate::editing::frame_view::FrameView) {
        let imp = self.imp();
        if let Some(edited) = imp.edited.get() {
            edited.set_view(view.clone());
        }
        if let Some(trimmer) = imp.trimmer.get() {
            trimmer.set_frame_view(view.clone());
        }
        imp.frame_view.replace(view);
    }

    /// The shown frame without edits, and its time in seconds
    pub fn current_frame(&self) -> Option<(gdk::Texture, f64)> {
        let imp = self.imp();
        let texture = frame_texture(&imp.picture, imp.frames.get()?)?;
        Some((texture, imp.position()))
    }

    pub async fn save_frame(&self) {
        let imp = self.imp();
        let Some(texture) = imp.frames.get().and_then(|frames| frame_texture(&imp.picture, frames)) else {
            self.show_toast(&gettext("Could not take the frame"));
            return;
        };
        let time = format_time(gst::ClockTime::from_seconds_f64(imp.position())).replace(':', "-");
        // Translators: File name suffix of a saved video frame, {} is its time like 1-05
        let suggested = self.suggested_name(&gettext_f("Frame {}", [time]), Some("png"));
        let Some(target) = suggested.path() else {
            return;
        };
        if let Err(err) = texture.save_to_png(&target) {
            self.show_toast(&gettext_f("Could not save the frame: {}", [err.to_string()]));
            return;
        }
        self.window_inspect(|w| w.open_in_editor(gio::File::for_path(&target)));
    }
}

/// The current frame of `frames`, without edits, rendered for `picture`
fn frame_texture(picture: &gtk::Picture, frames: &gdk::Paintable) -> Option<gdk::Texture> {
    let paintable = frames.current_image();
    let (width, height) = (paintable.intrinsic_width(), paintable.intrinsic_height());
    if width <= 0 || height <= 0 {
        return None;
    }
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, width as f64, height as f64);
    let node = snapshot.to_node()?;
    let renderer = picture.native()?.renderer()?;
    Some(renderer.render_texture(
        node,
        Some(&graphene::Rect::new(0., 0., width as f32, height as f32)),
    ))
}

/// `.name.tmp.ext` next to `path`, hidden so the viewer does not list it
fn hidden_temp_path(path: &Path) -> PathBuf {
    let name = path
        .file_stem()
        .map(|x| x.to_string_lossy().to_string())
        .unwrap_or_default();
    let extension = path
        .extension()
        .map(|x| format!(".{}", x.to_string_lossy()))
        .unwrap_or_default();
    path.with_file_name(format!(".{name}.tmp{extension}"))
}

/// Marks `path` as changed now; the copied attributes carry the original's
/// time
fn set_modified_now(path: &Path) -> std::io::Result<()> {
    std::fs::File::options()
        .write(true)
        .open(path)?
        .set_modified(std::time::SystemTime::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_name_is_hidden() {
        assert_eq!(
            hidden_temp_path(Path::new("/a/clip.mp4")),
            Path::new("/a/.clip.tmp.mp4")
        );
    }
}
