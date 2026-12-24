// Copyright (c) 2024-2026 Sophie Herold
// Copyright (c) 2026 Abhinandan Thakur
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

use std::ops::Deref;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gio::glib::VariantTy;
use gtk::CompositeTemplate;
use strum::IntoEnumIterator;

use super::LpErrorDetails;
use crate::deps::*;
use crate::util::gettext::*;
use crate::util::{Direction, ErrorType};
use crate::widgets::{LpEditWindow, LpImageView, LpImageWindow};

/// Show window after X milliseconds even if image dimensions are not known yet
const SHOW_WINDOW_AFTER: u64 = 2000;

/// Smallest window size, as in the template
use crate::widgets::image::MAX_SCREEN_SHARE;

pub const MIN_WIDTH: i32 = 360;
pub const MIN_HEIGHT: i32 = 294;

mod imp {
    use std::cell::{Cell, RefCell};

    use super::*;

    // To use composite templates, you need
    // to use derive macro. Derive macros generate
    // code to e.g. implement a trait on something.
    // In this case, code is generated for Debug output
    // and to handle binding the template children.
    //
    // For this derive macro, you need to have
    // `use gtk::CompositeTemplate` in your code.
    //
    // Because all of our member fields implement the
    // `Default` trait, we can use `#[derive(Default)]`.
    // If some member fields did not implement default,
    // we'd need to have a `new()` function in the
    // `impl ObjectSubclass for $TYPE` section.
    #[derive(Default, Debug, CompositeTemplate, glib::Properties)]
    #[template(file = "window.ui")]
    #[properties(wrapper_type=super::LpWindow)]
    pub struct LpWindow {
        #[template_child]
        pub(super) toast_overlay: TemplateChild<adw::ToastOverlay>,
        #[template_child]
        pub(super) stack: TemplateChild<adw::ViewStack>,

        #[template_child]
        pub(super) image_window: TemplateChild<LpImageWindow>,
        #[template_child]
        pub(super) edit_window_child: TemplateChild<adw::Bin>,
        #[template_child]
        pub(super) gallery: TemplateChild<crate::widgets::gallery::LpGallery>,

        #[property(get, set)]
        narrow_layout: Cell<bool>,
        #[property(get, set)]
        wide_layout: Cell<bool>,
        #[property(get, set)]
        layout_name: RefCell<String>,
        #[property(get, set)]
        not_fullscreened: Cell<bool>,
        /// The window took the size of the first video
        pub(super) sized_for_video: Cell<bool>,
        /// The gallery was shown, so photos and videos lead back to it
        pub(super) shown_gallery: Cell<bool>,
        /// The viewer shows inside the gallery, beside its sidebar
        pub(super) viewer_in_gallery: Cell<bool>,
        // Keep the file available for lazy decoding, zoom and Live Text.
        pub(super) pasted_image: std::cell::OnceCell<tempfile::TempDir>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LpWindow {
        const NAME: &'static str = "LpWindow";
        type Type = super::LpWindow;
        type ParentType = adw::ApplicationWindow;

        fn class_init(klass: &mut Self::Class) {
            crate::widgets::gallery::LpGallery::ensure_type();
            Self::bind_template(klass);

            klass.install_action_async("win.paste-image", None, |window, _, _| async move {
                window.paste_image().await;
            });
            klass.install_action("win.show-gallery", None, |window, _, _| window.show_gallery());
            klass.install_action_async("win.save-frame", None, |window, _, _| async move {
                window.save_frame().await;
            });
            klass.install_action("win.play-motion", None, |window, _, _| window.play_motion());
            // The gallery's menu reaches these here; the viewer has its own
            klass.install_action("win.open", None, |window, _, _| {
                let _ = window.image_window().activate_action("win.open", None);
            });
            klass.install_action("win.about", None, |window, _, _| {
                let _ = window.image_window().activate_action("win.about", None);
            });
            klass.install_action_async("win.revert-original", None, |window, _, _| async move {
                window.revert_original().await;
            });
            klass.install_action("win.next-episode", None, |window, _, _| {
                window.image_view().navigate(crate::util::Direction::Forward, true);
            });
            klass.install_action("win.toggle-favorite", None, |window, _, _| {
                if let Some(path) = window.image_view().current_file().and_then(|file| file.path()) {
                    let gallery = window.imp().gallery.get();
                    gallery.set_favorite(&path, !gallery.is_favorite(&path));
                    window.image_window().update_gallery_buttons();
                }
            });
            klass.install_action("win.toggle-gallery-sidebar", None, |window, _, _| {
                window.imp().gallery.toggle_sidebar();
            });

            WindowAction::init_actions_and_bindings(klass);

            ActionPartGlobal::init_actions_and_bindings(klass);

            // Don't use an action since we want to control propagation
            klass.add_binding(gdk::Key::c, gdk::ModifierType::CONTROL_MASK, |window| {
                // In the editor it copies the image with its edits
                let imp = window.imp();
                if imp.stack.visible_child().as_ref() == Some(imp.edit_window_child.upcast_ref())
                    && let Some(edit_window) = window.edit_window()
                {
                    if edit_window.edit_crop().markup_canvas().is_typing() {
                        return glib::Propagation::Proceed;
                    }
                    let _ = edit_window.activate_action("edit.copy", None);
                    return glib::Propagation::Stop;
                }
                let image_window = window.image_window();
                if image_window.has_metadata_selected() {
                    // Pass on to normal copy handler to copy selected metadata
                    glib::Propagation::Proceed
                } else if image_window.copy_selected_text() {
                    glib::Propagation::Stop
                } else {
                    image_window.copy_image();
                    glib::Propagation::Stop
                }
            });

            // Only add shortcut since action is created by libadwaita
            klass.add_binding_action(
                gdk::Key::question,
                gdk::ModifierType::CONTROL_MASK,
                "app.shortcuts",
            );
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    #[glib::derived_properties]
    impl ObjectImpl for LpWindow {
        fn constructed(&self) {
            self.parent_constructed();

            // A photo opened from the gallery shows with its folder
            let obj = self.obj();
            self.gallery.connect_open(glib::clone!(
                #[weak]
                obj,
                move |path, list, strip| {
                    obj.dock_viewer_in_gallery(true);
                    let files = list.iter().map(gio::File::for_path).collect();
                    obj.image_view()
                        .set_images_from_gallery(files, gio::File::for_path(path), strip);
                    obj.show_image();
                }
            ));

            let obj = self.obj();

            obj.connect_fullscreened_notify(|window| {
                if window.viewer_in_gallery() {
                    window.imp().gallery.set_fullscreen(window.is_fullscreen());
                }
            });

            // Limit effect of modal dialogs to this window
            // and keeps the others usable
            gtk::WindowGroup::new().add_window(&*obj);

            obj.connect_close_request(|win| {
                win.imp().close_request();
                glib::Propagation::Stop
            });

            glib::timeout_add_local_once(
                std::time::Duration::from_millis(SHOW_WINDOW_AFTER),
                glib::clone!(
                    #[weak]
                    obj,
                    move || if !obj.is_visible() {
                        tracing::debug!("Showing window after timeout");
                        obj.present()
                    }
                ),
            );

            obj.connect_map(|win| {
                win.resize_default();
            });
        }
    }

    impl WidgetImpl for LpWindow {}
    impl WindowImpl for LpWindow {}
    impl ApplicationWindowImpl for LpWindow {}
    impl AdwApplicationWindowImpl for LpWindow {}

    impl LpWindow {
        pub fn close_request(&self) {
            let obj = self.obj().to_owned();
            glib::MainContext::default().spawn_local(async move {
                // A saved or closed editor stays until the next one opens;
                // only one on screen can hold unsaved changes
                let imp = obj.imp();
                let editing = imp.stack.visible_child().as_ref()
                    == Some(imp.edit_window_child.upcast_ref());
                if let Some(edit_window) = obj.edit_window().filter(|_| editing) {
                    if matches!(edit_window.ensure_saved().await, glib::Propagation::Proceed) {
                        obj.destroy();
                    }
                } else {
                    // Without editing window, we can always close
                    obj.destroy();
                }
            });
        }
    }
}

glib::wrapper! {
    pub struct LpWindow(ObjectSubclass<imp::LpWindow>)
        @extends gtk::Widget, gtk::Window, gtk::ApplicationWindow, adw::ApplicationWindow,
        @implements gio::ActionMap, gio::ActionGroup, gtk::Native, gtk::Root, gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

impl LpWindow {
    pub fn new<A: IsA<gtk::Application>>(app: &A) -> Self {
        glib::Object::builder().property("application", app).build()
    }

    pub fn toggle_fullscreen(&self, fullscreen: bool) {
        self.set_fullscreened(fullscreen);
    }

    pub fn edit_window(&self) -> Option<LpEditWindow> {
        self.imp()
            .edit_window_child
            .child()
            .and_then(|w| w.downcast::<LpEditWindow>().ok())
    }

    pub fn resize_default(&self) {
        let imp = self.imp();

        if self
            .image_view()
            .current_image()
            .is_some_and(|img| img.image_size_available())
        {
            let shows_properties = imp.image_window.properties_button().is_active();

            let (_, window_natural_width, _, _) = self.measure(gtk::Orientation::Horizontal, -1);
            let (_, window_natural_height, _, _) = self.measure(gtk::Orientation::Vertical, -1);

            // These have to be in sync with the "conditions" for the "overlay-properties"
            // breakpoint
            let min_width_for_overlay = adw::LengthUnit::Sp.to_px(590., None).ceil() as i32;
            let min_height_for_overlay = adw::LengthUnit::Sp.to_px(550., None).ceil() as i32;

            let (width, height) = if shows_properties
                && window_natural_width < min_width_for_overlay
                && window_natural_height < min_height_for_overlay
            {
                // Avoid overlaying bottom sheet being triggered for the image properties by
                // using a window wide enough to allow for a sidebar
                (min_width_for_overlay.saturating_add(1), -1)
            } else {
                // this lets the window determine the default size from LpImage's natural size
                (-1, -1)
            };

            self.set_default_size(width, height);
        } else if let Some((width, height)) =
            self.image_view().current_video().and_then(|video| video.video_size())
        {
            self.imp().sized_for_video.set(true);
            let (width, height) = self.fit_to_display(width, height);
            self.set_default_size(width, height);
        }
    }

    /// The first video's size became known; the window takes it unless it
    /// already showed something else
    pub fn video_size_known(&self, video: &crate::widgets::LpVideoPlayer) {
        let imp = self.imp();
        // Only the video the window opened with sizes it
        let opened = self.image_view().opened_file();
        if !opened.zip(video.file()).is_some_and(|(a, b)| a.equal(&b)) {
            return;
        }
        if !imp.sized_for_video.get()
            && !self.is_maximized()
            && !self.is_fullscreen()
            && let Some((width, height)) = video.video_size()
        {
            imp.sized_for_video.set(true);
            let (width, height) = self.fit_to_display(width, height);
            self.set_default_size(width, height);
        }
        // Shown once its size is known, so it opens centred at that size
        if !self.is_visible() {
            tracing::debug!("Showing window because the video size is known");
            self.present();
        }
    }

    /// Window size for a video of `width` × `height`, as large as the video
    /// but within 60% of the display, and at least the smallest window size
    fn fit_to_display(&self, width: i32, height: i32) -> (i32, i32) {
        let display = WidgetExt::display(self);
        let monitor = gtk::prelude::NativeExt::surface(self)
            .and_then(|surface| display.monitor_at_surface(&surface))
            .or_else(|| {
                display
                    .monitors()
                    .item(0)
                    .and_downcast::<gdk::Monitor>()
            });
        let (max_width, max_height) = monitor.map_or((width, height), |monitor| {
            let area = monitor.geometry();
            (
                (area.width() as f64 * MAX_SCREEN_SHARE) as i32,
                (area.height() as f64 * MAX_SCREEN_SHARE) as i32,
            )
        });
        let scale = (max_width as f64 / width as f64)
            .min(max_height as f64 / height as f64)
            .min(1.);
        (
            ((width as f64 * scale).round() as i32).max(MIN_WIDTH),
            ((height as f64 * scale).round() as i32).max(MIN_HEIGHT),
        )
    }

    async fn paste_image(&self) {
        let Ok(Some(texture)) = self.clipboard().read_texture_future().await else {
            self.show_toast(
                &gettext("No image on the clipboard"),
                adw::ToastPriority::Normal,
            );
            return;
        };
        // Use a private runtime directory so the normal file-based viewer and OCR
        // work without saving anything to the user's photo library.
        let result = gio::spawn_blocking(move || -> anyhow::Result<_> {
            let dir = tempfile::Builder::new()
                .prefix("blick-paste-")
                .tempdir_in(glib::user_runtime_dir())?;
            let path = dir.path().join("Clipboard.png");
            texture.save_to_png(&path)?;
            Ok((dir, path))
        })
        .await;
        let Ok(Ok((dir, path))) = result else {
            self.show_toast(
                &gettext("Could not open the pasted image"),
                adw::ToastPriority::High,
            );
            return;
        };
        let Some(app) = self.application() else {
            return;
        };
        let viewer = Self::new(&app);
        viewer.imp().pasted_image.set(dir).unwrap();
        viewer
            .image_view()
            .set_images_from_files(vec![gio::File::for_path(path)]);
    }

    pub fn add_toast(&self, toast: adw::Toast) {
        self.imp().toast_overlay.add_toast(toast);
    }

    pub fn show_toast(&self, text: &str, priority: adw::ToastPriority) {
        let toast = adw::Toast::new(text);
        toast.set_priority(priority);

        self.add_toast(toast);
    }

    pub fn show_error(&self, stub: &str, details: &str, type_: ErrorType) {
        let action = match type_ {
            ErrorType::General => WindowAction::ShowError,
            ErrorType::Loader => WindowAction::ShowLoaderError,
        };

        let toast = adw::Toast::builder()
            .title(stub)
            .priority(adw::ToastPriority::High)
            .button_label(gettext("Show Details"))
            .action_name(action.to_string())
            .action_target(&details.to_variant())
            .build();

        self.add_toast(toast);
    }

    pub fn show_error_details(&self, details: &str) {
        LpErrorDetails::new(self, details, ErrorType::General);
    }

    pub fn show_loader_error_details(&self, details: &str) {
        LpErrorDetails::new(self, details, ErrorType::Loader);
    }

    pub async fn show_about(&self) {
        let about = crate::about::dialog().await;
        tracing::debug!("Showing about dialog");
        about.present(Some(self));
    }

    /// Moves the viewer into the gallery, beside its sidebar, or back to
    /// a window of its own
    pub fn dock_viewer_in_gallery(&self, in_gallery: bool) {
        let imp = self.imp();
        if imp.viewer_in_gallery.replace(in_gallery) == in_gallery {
            return;
        }
        let image_window = imp.image_window.get();
        if in_gallery {
            imp.stack.remove(&image_window);
            imp.gallery.show_viewer(&image_window);
        } else {
            imp.gallery.take_viewer();
            imp.stack.add(&image_window);
        }
        image_window.update_gallery_buttons();
    }

    /// Save Frame for videos, Play Motion Photo for motion photos
    pub fn update_media_actions(&self) {
        let video = self.image_view().current_video().is_some();
        self.action_set_enabled("win.save-frame", video);
        let motion = !video
            && self
                .image_view()
                .current_file()
                .and_then(|file| file.path())
                .is_some_and(|path| crate::library::is_motion_photo(&path));
        self.action_set_enabled("win.play-motion", motion);
        let edited = !video
            && self
                .image_view()
                .current_file()
                .and_then(|file| file.path())
                .is_some_and(|path| crate::library::kept_original(&path).is_some());
        self.action_set_enabled("win.revert-original", edited);
    }

    /// Puts back the photo as it was before it was first edited; the
    /// edited one goes to the trash
    async fn revert_original(&self) {
        let Some(file) = self.image_view().current_file() else {
            return;
        };
        let Some(path) = file.path() else {
            return;
        };
        let Some(kept) = crate::library::kept_original(&path) else {
            return;
        };
        let target = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        // In the trash, the edited version can still be restored
        let _ = gio::File::for_path(&target).trash_future(glib::Priority::DEFAULT).await;
        let restored = gio::spawn_blocking(move || -> std::io::Result<()> {
            if std::fs::rename(&kept, &target).is_err() {
                std::fs::copy(&kept, &target)?;
                std::fs::remove_file(&kept)?;
            }
            Ok(())
        })
        .await;
        if matches!(restored, Ok(Ok(()))) {
            crate::library::forget_original(&path);
            self.show_toast(&gettext("Reverted to the original"), adw::ToastPriority::Normal);
            self.show_specific_image(file);
        } else {
            self.show_toast(&gettext("Could not revert to the original"), adw::ToastPriority::Normal);
        }
        self.update_media_actions();
    }

    /// Saves the video's current frame as a PNG next to it
    async fn save_frame(&self) {
        let Some(video) = self.image_view().current_video() else {
            return;
        };
        let (Some(file), Some(path)) = (video.file(), video.file().and_then(|file| file.path())) else {
            return;
        };
        let position = video.position();
        let width = video.video_size().map_or(1920, |(width, _)| width.max(1) as u32);
        let Ok(texture) = crate::widgets::video_player::video_frame(&file, position, width).await else {
            self.show_toast(&gettext("Could not save the frame"), adw::ToastPriority::Normal);
            return;
        };
        let seconds = position.map_or(0, |position| position.seconds());
        let stem = path.file_stem().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
        let dir = path.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
        let mut target = dir.join(format!("{stem} {}-{:02}.png", seconds / 60, seconds % 60));
        let mut n = 2;
        while target.exists() {
            target = dir.join(format!("{stem} {}-{:02} ({n}).png", seconds / 60, seconds % 60));
            n += 1;
        }
        if texture.save_to_png(&target).is_ok() {
            let name = target.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
            self.show_toast(&gettext_f("Saved {}", [name]), adw::ToastPriority::Normal);
        } else {
            self.show_toast(&gettext("Could not save the frame"), adw::ToastPriority::Normal);
        }
    }

    /// Plays the short video of a motion photo in a dialog
    fn play_motion(&self) {
        let Some(path) = self.image_view().current_file().and_then(|file| file.path()) else {
            return;
        };
        let Some(video_path) = crate::library::motion_video(&path) else {
            self.show_toast(&gettext("This photo has no motion"), adw::ToastPriority::Normal);
            return;
        };
        let media = gtk::MediaFile::for_filename(&video_path);
        media.set_loop(true);
        media.play();
        let picture = gtk::Picture::for_paintable(&media);
        picture.set_size_request(480, 360);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&picture));
        let dialog = adw::Dialog::new();
        dialog.set_title(&gettext("Motion Photo"));
        dialog.set_child(Some(&toolbar));
        dialog.set_content_width(720);
        dialog.set_content_height(560);
        dialog.connect_closed(move |_| media.pause());
        dialog.present(Some(self));
    }

    pub fn gallery(&self) -> crate::widgets::gallery::LpGallery {
        self.imp().gallery.get()
    }

    pub fn viewer_in_gallery(&self) -> bool {
        self.imp().viewer_in_gallery.get()
    }

    pub fn show_image(&self) {
        let imp = self.imp();

        // Opened from the file manager or Open…: a window of its own again
        if imp.viewer_in_gallery.get() && !self.image_view().opened_in_gallery() {
            self.dock_viewer_in_gallery(false);
        }
        if imp.viewer_in_gallery.get() {
            imp.gallery.show_viewer(&*imp.image_window);
            imp.stack.set_visible_child(&*imp.gallery);
        } else {
            imp.stack.set_visible_child(&*imp.image_window);
        }
        // A closed editor's player and pipelines go away, and the photo
        // fits the viewer again
        let edit_child = self.imp().edit_window_child.clone();
        let image = self.image_view().current_image();
        glib::idle_add_local_once(move || {
            if !edit_child.is_child_visible() {
                edit_child.set_child(None::<&gtk::Widget>);
            }
            if let Some(image) = image {
                image.refit();
            }
        });
        // The editor may have asked for more room
        self.set_size_request(MIN_WIDTH, MIN_HEIGHT);
    }

    /// The photos and videos of the Pictures and Videos folders
    pub fn show_gallery(&self) {
        let imp = self.imp();
        imp.gallery.load();
        imp.gallery.show_grid();
        imp.stack.set_visible_child(&*imp.gallery);
        imp.shown_gallery.set(true);
        // Videos opened from the gallery keep the window's size
        imp.sized_for_video.set(true);
        // Opening with the gallery, the window is as large as Verso's,
        // or nearly the whole screen when that is smaller
        if !self.is_visible() {
            let display = WidgetExt::display(self);
            let (width, height) = display
                .monitors()
                .item(0)
                .and_downcast::<gdk::Monitor>()
                .map_or((1180, 780), |monitor| {
                    let area = monitor.geometry();
                    (
                        1180.min(area.width() * 9 / 10),
                        780.min(area.height() * 9 / 10),
                    )
                });
            self.set_default_size(width.max(MIN_WIDTH), height.max(MIN_HEIGHT));
        }
        self.set_title(Some(&gettext("Blick")));
        self.set_fullscreened(false);
    }

    pub fn shown_gallery(&self) -> bool {
        self.imp().shown_gallery.get()
    }

    pub fn show_specific_image(&self, file: gio::File) {
        tracing::debug!("Showing specific image: {}", file.uri());
        // Back from editing a photo of the gallery, it stays in the gallery
        let in_gallery = self.image_view().opened_in_gallery();
        self.image_view().set_images_from_files(vec![file]);
        if in_gallery && self.viewer_in_gallery() {
            self.image_view().keep_in_gallery();
        }
        self.show_image();
    }

    pub fn show_edit(&self) {
        // A video opens on its paused frame, with a Video tab for trimming
        let video = self.image_view().current_video();
        if let Some(video) = &video {
            video.set_playing(false);
            video.hand_frame_to_image();
        }
        // Asked for before the file finished loading: the editor opens
        // once it has
        let ready = video.is_none()
            && self
                .image_view()
                .current_image()
                .is_some_and(|image| image.is_loaded() && image.editable());
        if !ready {
            let file = self.image_view().current_file();
            let tries = std::cell::Cell::new(0);
            glib::timeout_add_local(
                std::time::Duration::from_millis(50),
                glib::clone!(
                    #[weak(rename_to = win)]
                    self,
                    #[upgrade_or]
                    glib::ControlFlow::Break,
                    move || {
                        tries.set(tries.get() + 1);
                        let image = win.image_view().current_image();
                        // Still on the file, which may not be known yet
                        // right after opening
                        let same = file.as_ref().is_none_or(|file| {
                            win.image_view().current_file().is_some_and(|current| current.equal(file))
                        });
                        let settled = win
                            .image_view()
                            .current_video()
                            .is_none_or(|video| video.frame_settled());
                        let loaded =
                            settled && image.as_ref().is_some_and(|image| image.is_loaded());
                        let failed = image.as_ref().is_some_and(|image| image.is_error());
                        if same && loaded {
                            win.open_editor();
                        }
                        if !same || loaded || failed || tries.get() > 200 {
                            glib::ControlFlow::Break
                        } else {
                            glib::ControlFlow::Continue
                        }
                    }
                ),
            );
            return;
        }
        self.open_editor();
    }

    fn open_editor(&self) {
        let imp = self.imp();
        if imp.stack.visible_child().as_ref() == Some(imp.edit_window_child.upcast_ref()) {
            return;
        }
        let is_video = self.image_view().current_video().is_some();
        if let Some(image) = self.image_view().current_image()
            && (is_video || image.editable())
        {
            let edit_child = &*self.imp().edit_window_child;

            edit_child.set_child(Some(&LpEditWindow::new(image)));
            self.imp().stack.set_visible_child(edit_child);
            self.set_fullscreened(false);
        } else {
            tracing::error!("Can't open image editor since no current image exists");
        }
    }

    /// Shows `file` and opens it in the image editor once it has loaded
    pub fn open_in_editor(&self, file: gio::File) {
        self.show_specific_image(file.clone());
        let tries = std::cell::Cell::new(0);
        glib::timeout_add_local(
            std::time::Duration::from_millis(100),
            glib::clone!(
                #[weak(rename_to = win)]
                self,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    tries.set(tries.get() + 1);
                    let ready = win
                        .image_view()
                        .current_image()
                        .is_some_and(|image| image.file().as_ref() == Some(&file) && image.editable());
                    if ready {
                        win.show_edit();
                    }
                    if ready || tries.get() > 50 {
                        glib::ControlFlow::Break
                    } else {
                        glib::ControlFlow::Continue
                    }
                }
            ),
        );
    }

    pub fn image_view(&self) -> LpImageView {
        self.imp().image_window.image_view()
    }

    pub fn image_window(&self) -> LpImageWindow {
        self.imp().image_window.clone()
    }
}

/// Actions that need some global accels
///
/// The app level accels are needed for arrow key bindings. Because the arrow
/// keys are usually used for widget navigation, it's not possible to overwrite
/// them on key-binding level.
///
/// These have to be registered at window level to be callable from
/// GtkApplication.
#[derive(strum::Display, strum::AsRefStr, strum::EnumIter)]
pub enum ActionPartGlobal {
    #[strum(to_string = "win.image-left-instant")]
    ImageLeftInstant,
    #[strum(to_string = "win.image-right-instant")]
    ImageRightInstant,
    /// Skips in a video, otherwise like the instant image actions
    #[strum(to_string = "win.arrow-left")]
    ArrowLeft,
    #[strum(to_string = "win.arrow-right")]
    ArrowRight,
    // Pan
    #[strum(to_string = "win.pan-up")]
    PanUp,
    #[strum(to_string = "win.pan-right")]
    PanRight,
    #[strum(to_string = "win.pan-down")]
    PanDown,
    #[strum(to_string = "win.pan-left")]
    PanLeft,
}

impl Deref for ActionPartGlobal {
    type Target = str;
    fn deref(&self) -> &Self::Target {
        self.as_ref()
    }
}

impl ActionPartGlobal {
    pub fn add_accels(application: &gtk::Application) {
        for action in Self::iter() {
            match action {
                Self::ImageRightInstant | Self::ImageLeftInstant => {}
                Self::ArrowRight => application.set_accels_for_action(&action, &["Right"]),
                Self::ArrowLeft => application.set_accels_for_action(&action, &["Left"]),
                Self::PanUp => application.set_accels_for_action(&action, &["<Ctrl>Up"]),
                Self::PanRight => application.set_accels_for_action(&action, &["<Ctrl>Right"]),
                Self::PanDown => application.set_accels_for_action(&action, &["<Ctrl>Down"]),
                Self::PanLeft => application.set_accels_for_action(&action, &["<Ctrl>Left"]),
            }
        }
    }

    pub fn remove_accels(application: &gtk::Application) {
        for action in Self::iter() {
            application.set_accels_for_action(&action, &[]);
        }
    }

    pub fn init_actions_and_bindings(klass: &mut <imp::LpWindow as ObjectSubclass>::Class) {
        for action in Self::iter() {
            match action {
                ActionPartGlobal::ImageLeftInstant => {
                    klass.install_action(&action, None, move |win, _, _| {
                        if win.direction() == gtk::TextDirection::Rtl {
                            win.image_view().navigate(Direction::Forward, false);
                        } else {
                            win.image_view().navigate(Direction::Back, false);
                        }
                    });
                    klass.add_binding_action(
                        gdk::Key::Page_Down,
                        gdk::ModifierType::empty(),
                        &action,
                    );
                }

                ActionPartGlobal::ImageRightInstant => {
                    klass.install_action(&action, None, move |win, _, _| {
                        if win.direction() == gtk::TextDirection::Rtl {
                            win.image_view().navigate(Direction::Back, false);
                        } else {
                            win.image_view().navigate(Direction::Forward, false);
                        }
                    });
                    klass.add_binding_action(
                        gdk::Key::Page_Up,
                        gdk::ModifierType::empty(),
                        &action,
                    );
                }

                ActionPartGlobal::ArrowLeft | ActionPartGlobal::ArrowRight => {
                    let right = matches!(action, ActionPartGlobal::ArrowRight);
                    klass.install_action(&action, None, move |win, _, _| {
                        let forward = right != (win.direction() == gtk::TextDirection::Rtl);
                        // Arrows move between files; once a video was played they seek in it
                        if let Some(video) =
                            win.image_view().current_video().filter(|video| video.was_played())
                        {
                            video.skip(forward);
                        } else if forward {
                            win.image_view().navigate(Direction::Forward, false);
                        } else {
                            win.image_view().navigate(Direction::Back, false);
                        }
                    });
                }

                // Pan
                ActionPartGlobal::PanUp => {
                    klass.install_action(&action, None, move |win, _, _| {
                        win.image_window().pan(&gtk::PanDirection::Up);
                    });
                }
                ActionPartGlobal::PanRight => {
                    klass.install_action(&action, None, move |win, _, _| {
                        win.image_window().pan(&gtk::PanDirection::Right);
                    });
                }
                ActionPartGlobal::PanDown => {
                    klass.install_action(&action, None, move |win, _, _| {
                        win.image_window().pan(&gtk::PanDirection::Down);
                    });
                }
                ActionPartGlobal::PanLeft => {
                    klass.install_action(&action, None, move |win, _, _| {
                        win.image_window().pan(&gtk::PanDirection::Left);
                    });
                }
            }
        }
    }
}

#[derive(strum::Display, strum::AsRefStr, strum::EnumIter)]
enum WindowAction {
    #[strum(to_string = "win.show-error")]
    ShowError,
    #[strum(to_string = "win.show-loader-error")]
    ShowLoaderError,
}

impl Deref for WindowAction {
    type Target = str;
    fn deref(&self) -> &Self::Target {
        self.as_ref()
    }
}

impl WindowAction {
    pub fn init_actions_and_bindings(klass: &mut <imp::LpWindow as ObjectSubclass>::Class) {
        for action in Self::iter() {
            match action {
                Self::ShowError => {
                    klass.install_action(
                        &action,
                        Some(VariantTy::STRING),
                        move |win, _, variant| {
                            if let Some(message) = variant.and_then(String::from_variant) {
                                win.show_error_details(&message);
                            }
                        },
                    );
                }
                Self::ShowLoaderError => {
                    klass.install_action(
                        &action,
                        Some(VariantTy::STRING),
                        move |win, _, variant| {
                            if let Some(message) = variant.and_then(String::from_variant) {
                                win.show_loader_error_details(&message);
                            }
                        },
                    );
                }
            }
        }
    }
}
