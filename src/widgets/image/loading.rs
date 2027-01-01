// Copyright (c) 2023-2026 Sophie Herold
// Copyright (c) 2024 Fina Wilke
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

use decoder::DecoderError;

use super::*;
use crate::widgets::LpEditWindow;

impl imp::LpImage {
    // Set filename when (re)loading image
    async fn set_file_loaded(&self, file: &gio::File) {
        // Do not check if same file since it might be set via initialized with
        // `Self::init` before
        self.file.replace(Some(file.clone()));
        self.reload_file_info().await;
        self.setup_file_monitor().await;
    }

    /// Set filename after filename changed
    async fn set_file_changed(&self, old_file: &gio::File, new_file: &gio::File) {
        let obj = self.obj();
        let old_filename_ext = old_file
            .basename()
            .map(|x| x.extension().map(|x| x.to_owned()));
        let new_filename_ext = new_file
            .basename()
            .map(|x| x.extension().map(|x| x.to_owned()));

        self.file.replace(Some(new_file.clone()));
        self.reload_file_info().await;

        // Reload if file extension changed since other decoding path might be
        // responsible now
        if old_filename_ext != new_filename_ext {
            obj.load(new_file).await;
            return;
        }

        self.setup_file_monitor().await;
    }

    async fn setup_file_monitor(&self) {
        let obj = self.obj();

        if let Some(file) = obj.file() {
            let monitor =
                file.monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE);
            if let Ok(m) = &monitor {
                m.connect_changed(glib::clone!(
                    #[weak]
                    obj,
                    move |_, file_a, file_b, event| {
                        obj.imp().file_changed(event, file_a, file_b);
                    }
                ));
            }

            self.file_monitor.replace(monitor.ok());
        }
    }

    /// Called when decoder sends update
    pub fn update(&self, update: DecoderUpdate) {
        let obj = self.obj();

        let span = tracing::debug_span!("update", image = obj.basename());
        let _guard = span.enter();

        match update {
            DecoderUpdate::Metadata(metadata) => {
                tracing::debug!("Received metadata");
                self.metadata.borrow_mut().merge(*metadata);
                self.emmit_metadata_changed();

                obj.reset_rotation();
                glib::spawn_future_local(glib::clone!(
                    #[weak(rename_to=obj)]
                    self,
                    async move { obj.check_editable().await },
                ));
            }
            DecoderUpdate::Dimensions => {
                tracing::debug!("Received dimensions: {:?}", self.untransformed_dimensions());
                obj.notify_image_size_available();
                self.configure_best_fit();
                self.request_tiles();
                self.configure_adjustments();
            }
            DecoderUpdate::Redraw => {
                self.set_loaded(true);
                for waiter in self.draw_waiters.take() {
                    let _ = waiter.try_send(true);
                }
                self.previous_frame_buffer.reset();

                obj.queue_draw();
                self.frame_buffer.rcu(|tiles| {
                    let mut new_tiles = (**tiles).clone();
                    new_tiles.cleanup(self.zoom_target.get(), self.preload_area());
                    new_tiles
                });
                if self.background_color.borrow().is_none() {
                    glib::spawn_future_local(glib::clone!(
                        #[weak]
                        obj,
                        async move {
                            let imp = obj.imp();

                            let color = imp.background_color_guess().await;
                            imp.set_background_color(color);
                            if obj.is_mapped() {
                                obj.queue_draw();
                            }
                        }
                    ));
                }
            }
            DecoderUpdate::Animated => {
                // Saving would keep only the first frame
                self.animated.set(true);
                if self.editable.replace(false) {
                    obj.notify_editable();
                }
                if self.still.get() {
                    // Just load the first frame
                    self.frame_buffer.next_frame();
                } else {
                    let callback_id = obj.add_tick_callback(glib::clone!(
                        #[weak(rename_to = obj)]
                        self,
                        #[upgrade_or]
                        glib::ControlFlow::Break,
                        move |_, clock| obj.tick_callback(clock)
                    ));
                    self.tick_callback.replace(Some(callback_id));
                }
            }
            DecoderUpdate::Error(err) => {
                for waiter in self.draw_waiters.take() {
                    let _ = waiter.try_send(false);
                }
                if obj.is_loaded() {
                    tracing::warn!("Error occured while loading additional data: {err:?}");
                } else {
                    obj.set_specific_error(err);
                }
            }
        }
    }

    /// Roughly called for every frame if image is visible
    ///
    /// We handle advancing to the next frame for animated GIFs etc here.
    fn tick_callback(&self, clock: &gdk::FrameClock) -> glib::ControlFlow {
        let obj = self.obj();

        // Do not animate if not visible
        if !obj.is_mapped() {
            self.last_animated_frame.set(None);
            return glib::ControlFlow::Continue;
        }

        let duration = if let Some(last_animated_frame) = self.last_animated_frame.get() {
            let elapsed = clock.frame_time() - last_animated_frame;
            std::time::Duration::from_micros(elapsed as u64)
        } else {
            self.last_animated_frame.set(Some(clock.frame_time()));
            std::time::Duration::ZERO
        };

        // Check if it's time to show the next frame
        if let Some(delay) = self.frame_buffer.frame_timeout(duration) {
            // Just draw since frame_timeout updated to new frame
            obj.queue_draw();
            // Adjust the time when the frame was shown by how much anwanted delay we
            // accumulated
            self.last_animated_frame
                .set(Some(clock.frame_time() - delay.as_micros() as i64));
            if let Some(decoder) = self.decoder.borrow().as_ref() {
                // Decode new frame and load it into buffer
                decoder.fill_frame_buffer();
            }
        }

        glib::ControlFlow::Continue
    }

    fn preload_area(&self) -> graphene::Rect {
        let viewport = self.viewport();
        viewport.inset_r(-viewport.width() / 3., -viewport.height() / 3.)
    }

    pub(super) fn request_tiles(&self) {
        if let Some(decoder) = self.decoder.borrow().as_ref()
            && self.zoom_animation().state() != adw::AnimationState::Playing
        {
            // Force minimum tile size of 1000x1000 since with smaller
            // tiles the tiled rendering advantage disappears
            let x_inset = f32::min(-3., (self.viewport().width() - 1000.) / 2.);
            let y_inset = f32::min(-3., (self.viewport().height() - 1000.) / 2.);

            decoder.request(crate::decoder::TileRequest {
                viewport: self.viewport().inset_r(x_inset, y_inset),
                area: self.preload_area(),
                zoom: self.zoom_target.get(),
            });
        }
    }

    /// File changed on drive
    fn file_changed(
        &self,
        event: gio::FileMonitorEvent,
        file_a: &gio::File,
        file_b: Option<&gio::File>,
    ) {
        let obj = self.obj().to_owned();

        match event {
            gio::FileMonitorEvent::Renamed => {
                if let Some(file) = file_b.cloned() {
                    tracing::debug!("Moved to {}", file.uri());

                    // current file got replaced with a new one
                    let file_replace = obj.file().is_some_and(|x| x.equal(&file));
                    if file_replace {
                        tracing::debug!("Image got replaced {}", file.uri());
                        glib::spawn_future_local(async move {
                            obj.load(&file).await;
                        });
                    } else {
                        let old_file = file_a.clone();
                        glib::spawn_future_local(async move {
                            if obj.is_error() {
                                // Tmp files might be renamed quickly after creation. In this case
                                // the original load fails, because the filename is already invalid.
                                // Therefore reload on name change loading caused an error.
                                obj.load(&file).await;
                            } else {
                                obj.imp().set_file_changed(&old_file, &file).await;
                            }
                        });
                    }
                }
            }
            gio::FileMonitorEvent::MovedIn => {
                tracing::debug!("Image got replaced by moving into dir {}", file_a.uri());
                glib::spawn_future_local(glib::clone!(
                    #[strong]
                    file_a,
                    async move {
                        obj.load(&file_a).await;
                    }
                ));
            }
            gio::FileMonitorEvent::ChangesDoneHint => {
                let obj = self.obj().to_owned();
                let file = file_a.clone();
                tracing::debug!("Image was edited {}", file.uri());
                glib::spawn_future_local(async move {
                    obj.load(&file).await;
                });
            }
            gio::FileMonitorEvent::Deleted
            | gio::FileMonitorEvent::MovedOut
            | gio::FileMonitorEvent::Unmounted => {
                tracing::debug!("File no longer available: {event:?} {}", file_a.uri());
                self.is_deleted.set(true);
                self.obj().notify_is_deleted();
            }
            _ => {}
        }
    }

    pub(super) fn is_error(&self) -> bool {
        self.specific_error.borrow().is_some()
    }

    fn set_loaded(&self, is_loaded: bool) {
        let obj = self.obj();

        if obj.is_loaded() != is_loaded {
            self.is_loaded.set(is_loaded);
            obj.notify_is_loaded();

            if is_loaded {
                obj.set_specific_error(None);
            }
        }
    }

    async fn check_editable(&self) {
        let obj = self.obj();

        if self.video_frame.get() {
            return;
        }

        let Some(mime_type) = obj.metadata().mime_type() else {
            return;
        };
        let mime_type = mime_type.as_str().to_string();
        let config = glycin::config::Config::cached().await;
        let editor = config.editor(&mime_type.as_str().into()).ok();

        let lossless_edit = editor.is_some_and(|editor| {
            LpEditWindow::REQUIRED_OPERATIONS
                .iter()
                .all(|x| editor.operations().contains(x))
        });
        let can_encode = editor.is_some_and(|editor| editor.is_creator());

        // The JPEG inside a RAW photo is what shows and what is edited: the
        // RAW file itself is never written over
        let raw = obj.file().and_then(|file| file.path()).is_some_and(|path| crate::raw::is_raw(&path));
        let copy_only = raw || match mime_type.as_str() {
            "image/avif" | "image/heif" | "image/svg+xml" | "image/svg+xml-compressed" => true,
            "image/webp" => match obj.file() {
                Some(file) => is_lossy_webp(&file).await,
                None => true,
            },
            _ => false,
        };

        if (lossless_edit || can_encode || copy_only) && !self.animated.get() {
            self.lossless_edit.set(lossless_edit && !copy_only);
            self.copy_only.set(copy_only);
            self.editable.set(true);
            obj.notify_editable();
        }
    }
}

/// Whether a WebP file uses lossy compression
///
/// Lossy WebP stores its image in a `VP8 ` chunk, lossless WebP in `VP8L`.
async fn is_lossy_webp(file: &gio::File) -> bool {
    let Ok((data, _)) = file.load_bytes_future().await else {
        return true;
    };
    let data = &data[..];
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WEBP" {
        return true;
    }

    let mut pos = 12;
    while pos + 8 <= data.len() {
        match &data[pos..pos + 4] {
            b"VP8 " => return true,
            b"VP8L" => return false,
            _ => {}
        }
        let size = u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]])
            as usize;
        // Chunks are padded to an even size
        pos += 8 + size + (size & 1);
    }

    true
}

impl LpImage {
    pub fn init(&self, file: &gio::File) {
        self.imp().file.replace(Some(file.clone()));
    }

    pub async fn reload(&self) {
        if let Some(file) = self.file() {
            self.load(&file).await;
        } else {
            tracing::error!("Trying to reload image without file");
        }
    }

    pub async fn load(&self, file: &gio::File) {
        let imp = self.imp();
        if imp.rotation_animation().state() == adw::AnimationState::Playing {
            tracing::debug!("Queueing image reload due to playing rotate animation.");
            imp.queued_reload.replace(Some(file.clone()));
            return;
        }
        imp.metadata.replace(Metadata::default());
        imp.emmit_metadata_changed();
        imp.set_file_loaded(file).await;
        self.load_source(file).await;
    }

    /// Shows the paused video frame in `source`, while the image keeps the
    /// video as its file, so file actions still apply to the video
    /// Shows a paused video frame; true once it is ready to draw, so the
    /// video over it can be hidden without showing an empty image
    pub async fn load_video_frame(&self, source: &gio::File) -> bool {
        let imp = self.imp();
        imp.video_frame.set(true);
        imp.metadata.replace(Metadata::default());
        imp.emmit_metadata_changed();
        let (sender, receiver) = async_channel::bounded(1);
        imp.draw_waiters.borrow_mut().push(sender);
        self.load_source(source).await;
        receiver.recv().await.unwrap_or(false)
    }

    async fn load_source(&self, file: &gio::File) {
        let imp = self.imp();
        tracing::debug!("Loading file {}", file.uri());

        let tiles = &self.imp().frame_buffer;

        // Delete all stored textures for reloads
        let previous_frame_buffer = tiles.reset();
        // Store previos frames to show until new texture is loaded
        self.imp()
            .previous_frame_buffer
            .swap(previous_frame_buffer.load_full());
        // Reset background color for reloads
        imp.set_background_color(None);

        let (decoder, decoder_update) = Decoder::new(file.clone(), tiles.clone()).await;

        let weak_obj = self.downgrade();
        glib::spawn_future_local(async move {
            while let Ok(update) = decoder_update.recv().await {
                if let Some(obj) = weak_obj.upgrade() {
                    obj.imp().update(update);
                }
            }
            tracing::debug!("Stopped listening to decoder since sender is gone");
        });

        imp.decoder.replace(Some(Arc::new(decoder)));
    }

    pub fn specific_error(&self) -> Option<DecoderError> {
        self.imp().specific_error.borrow().clone()
    }

    pub fn set_specific_error(&self, error: Option<DecoderError>) {
        let imp = self.imp();

        // Keeping first error instead of replacing with new error or return
        if error.is_some() == self.is_error() {
            return;
        }

        let is_err = error.is_some();
        imp.specific_error.replace(error);
        self.notify_is_error();

        if is_err {
            imp.set_loaded(false);
        }
    }
}
