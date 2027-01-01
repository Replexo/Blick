// Copyright (c) 2022-2026 Sophie Herold
// Copyright (c) 2022, 2024 Christopher Davis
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

//! A widget that shows the image, a loading screen, or an error page
//!
//! This widget also handles showing the context menu.

use std::cell::{OnceCell, RefCell};
use std::time::Duration;

use adw::subclass::prelude::*;
use glib::{Properties, clone};
use gtk::CompositeTemplate;
use gtk::prelude::*;

use super::LpErrorDetails;
use crate::decoder::DecoderError;
use crate::deps::*;
use crate::util::ErrorType;
use crate::util::gettext::*;
use crate::widgets::sphere_view::LpSphereView;
use crate::widgets::{LpImage, LpTextLayer, LpVideoPlayer};

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate, Properties)]
    #[properties(wrapper_type = super::LpImagePage)]
    #[template(file = "image_page.ui")]
    pub struct LpImagePage {
        #[template_child]
        pub(super) stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub(super) spinner_page: TemplateChild<gtk::Widget>,
        #[template_child]
        pub(super) spinner_revealer: TemplateChild<gtk::Revealer>,

        #[template_child]
        pub(super) error_page: TemplateChild<adw::StatusPage>,
        #[template_child]
        pub(super) error_more_info: TemplateChild<gtk::Button>,

        #[template_child]
        pub(super) image_stack_page: TemplateChild<gtk::Widget>,
        #[template_child]
        pub(super) spinner: TemplateChild<gtk::Widget>,
        #[template_child]
        pub(super) scrolled_window: TemplateChild<gtk::ScrolledWindow>,
        #[template_child]
        #[property(type = LpImage, get = Self::image)]
        pub(super) image: TemplateChild<LpImage>,
        #[template_child]
        pub(super) overlay: TemplateChild<gtk::Overlay>,
        #[template_child]
        pub(super) text_layer: TemplateChild<LpTextLayer>,
        #[template_child]
        pub(super) popover: TemplateChild<gtk::PopoverMenu>,
        #[template_child]
        pub(super) right_click_gesture: TemplateChild<gtk::GestureClick>,
        #[template_child]
        pub(super) press_gesture: TemplateChild<gtk::GestureLongPress>,

        /// Plays the file if it is a video
        pub(super) video: OnceCell<LpVideoPlayer>,

        /// The video part of a motion photo, its button and its player
        pub(super) motion_file: RefCell<Option<gio::File>>,
        pub(super) motion_button: gtk::Button,
        pub(super) motion_player: RefCell<Option<LpVideoPlayer>>,

        /// Turns a 360° photo into a view to look around in, and back
        pub(super) sphere_button: gtk::ToggleButton,
        pub(super) sphere: RefCell<Option<LpSphereView>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LpImagePage {
        const NAME: &'static str = "LpImagePage";
        type Type = super::LpImagePage;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            LpTextLayer::ensure_type();
            Self::bind_template(klass);
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    #[glib::derived_properties]
    impl ObjectImpl for LpImagePage {
        fn constructed(&self) {
            let obj = self.obj();

            self.parent_constructed();

            self.text_layer.set_image(&self.image);

            // Play button for motion photos
            self.motion_button
                .set_icon_name("glance-play-symbolic");
            self.motion_button
                .set_tooltip_text(Some(&gettext("Play Motion Photo")));
            self.motion_button.add_css_class("osd");
            self.motion_button.add_css_class("circular");
            self.motion_button.set_halign(gtk::Align::Start);
            self.motion_button.set_valign(gtk::Align::Start);
            self.motion_button.set_margin_start(12);
            self.motion_button.set_margin_top(12);
            self.motion_button.set_visible(false);
            self.motion_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| obj.play_motion()
            ));
            self.overlay.add_overlay(&self.motion_button);

            // Looking around in 360° photos
            self.sphere_button.set_icon_name("glance-sphere-symbolic");
            self.sphere_button.set_tooltip_text(Some(&gettext("Look Around")));
            self.sphere_button.add_css_class("osd");
            self.sphere_button.add_css_class("circular");
            self.sphere_button.set_halign(gtk::Align::Start);
            self.sphere_button.set_valign(gtk::Align::Start);
            self.sphere_button.set_margin_start(12);
            self.sphere_button.set_margin_top(12);
            self.sphere_button.set_visible(false);
            self.sphere_button.connect_toggled(clone!(
                #[weak]
                obj,
                move |button| obj.look_around(button.is_active())
            ));
            self.overlay.add_overlay(&self.sphere_button);

            self.text_layer.attach_input(&*self.overlay);

            self.right_click_gesture.connect_pressed(clone!(
                #[weak]
                obj,
                move |gesture, _, x, y| {
                    obj.show_popover_at(x, y);
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                }
            ));

            self.press_gesture.connect_pressed(clone!(
                #[weak]
                obj,
                move |gesture, x, y| {
                    tracing::debug!("Long press triggered");
                    obj.show_popover_at(x, y);
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                }
            ));

            self.stack.connect_visible_child_notify(clone!(
                #[weak]
                obj,
                move |stack| {
                    let imp = obj.imp();
                    let spinner_visible =
                        stack.visible_child().as_ref() == Some(imp.spinner_page.upcast_ref());
                    // Hide spinner for crossfading into other content since it does not look great
                    imp.spinner.set_visible(spinner_visible);
                }
            ));

            obj.image().connect_is_loaded_notify(clone!(
                #[weak]
                obj,
                move |_| {
                    if obj.image().is_loaded() {
                        tracing::debug!("Revealing image");
                        obj.imp()
                            .stack
                            .set_visible_child(&*obj.imp().image_stack_page);
                    }
                }
            ));

            obj.image().connect_is_error_notify(clone!(
                #[weak]
                obj,
                move |_| {
                    glib::spawn_future_local(async move { obj.show_error().await });
                }
            ));

            self.spinner_revealer.connect_map(|revealer| {
                let revealer = revealer.clone();
                glib::timeout_add_local_once(Duration::from_millis(200), move || {
                    revealer.set_reveal_child(true);
                });
            });
        }
    }

    impl WidgetImpl for LpImagePage {}
    impl BinImpl for LpImagePage {}

    impl LpImagePage {
        pub fn image(&self) -> LpImage {
            self.image.get()
        }
    }
}

glib::wrapper! {
    pub struct LpImagePage(ObjectSubclass<imp::LpImagePage>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable, gtk::Accessible;
}

impl LpImagePage {
    pub fn from_file(file: &gio::File) -> Self {
        let obj = glib::Object::new::<Self>();

        obj.imp().image.init(file);

        // A cloud photo is downloaded first
        if let Some(path) = file.path()
            && crate::cloud::is_missing(&path)
            // Films on a server play from there
            && !crate::cloud::is_streamed(&path)
        {
            glib::spawn_future_local(clone!(
                #[weak]
                obj,
                #[strong]
                file,
                async move {
                    match crate::cloud::fetch(&path).await {
                        Ok(()) => obj.start(&file),
                        Err(err) => {
                            let imp = obj.imp();
                            imp.error_page.set_title(&gettext("Could not Download Photo"));
                            imp.error_page.set_description(Some(&glib::markup_escape_text(&err)));
                            imp.error_more_info.set_visible(false);
                            imp.stack.set_visible_child(&*imp.error_page);
                        }
                    }
                }
            ));
            return obj;
        }
        obj.start(file);
        obj
    }

    /// Shows `file`, once it is on this computer
    fn start(&self, file: &gio::File) {
        let obj = self.clone();
        if is_video(file) {
            // Black bars around the picture, as in any video player, also
            // in the light style
            obj.add_css_class("video-player");
            obj.init_video(file);
            return;
        }

        glib::spawn_future_local(clone!(
            #[weak]
            obj,
            #[strong]
            file,
            async move {
                let imp = obj.imp();
                imp.image.load(&file).await;
                obj.find_motion().await;
                obj.find_sphere().await;
            }
        ));
    }

    fn init_video(&self, file: &gio::File) {
        let imp = self.imp();
        // Black around the picture, as in any video player
        imp.image.set_fixed_background_color(Some(gdk::RGBA::BLACK));
        let player = LpVideoPlayer::new(file, &imp.overlay, Some(&imp.image));
        imp.stack.set_visible_child(&*imp.image_stack_page);

        player.connect_error(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            move |_, description, details| {
                let imp = obj.imp();
                imp.error_page.set_title(&gettext("Could not Play Video"));
                imp.error_page.set_icon_name(Some("video-x-generic-symbolic"));
                imp.error_page.set_description(Some(&description));
                imp.error_more_info.connect_clicked(glib::clone!(
                    #[weak]
                    obj,
                    move |_| {
                        LpErrorDetails::new(&obj.root().unwrap(), &details, ErrorType::General);
                    }
                ));
                imp.error_more_info.set_visible(true);
                imp.stack.set_visible_child(&*imp.error_page);
            }
        ));

        let _ = imp.video.set(player);
    }

    /// The player, if the file is a video
    pub fn video(&self) -> Option<LpVideoPlayer> {
        self.imp().video.get().cloned()
    }

    /// Looks for the video part of a motion photo and offers to play it
    async fn find_motion(&self) {
        let file = self.file();
        let motion = crate::widgets::motion_photo::find(&file).await;
        let imp = self.imp();
        imp.motion_button.set_visible(motion.is_some());
        imp.motion_file.replace(motion);
    }

    /// Offers to look around in a 360° photo
    async fn find_sphere(&self) {
        let Some(path) = self.file().path() else {
            return;
        };
        let sphere = gio::spawn_blocking(move || crate::library::is_sphere(&path)).await.unwrap_or(false);
        self.imp().sphere_button.set_visible(sphere);
    }

    fn look_around(&self, on: bool) {
        tracing::debug!("Looking around: {on}");
        let imp = self.imp();
        if let Some(sphere) = imp.sphere.take() {
            imp.overlay.remove_overlay(&sphere);
        }
        if !on {
            return;
        }
        glib::spawn_future_local(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let sphere = LpSphereView::load(&obj.file()).await;
                let imp = obj.imp();
                match sphere {
                    // Unless it was turned off again meanwhile
                    Some(sphere) if imp.sphere_button.is_active() && imp.sphere.borrow().is_none() => {
                        imp.overlay.add_overlay(&sphere);
                        // The button stays over it
                        imp.overlay.remove_overlay(&imp.sphere_button);
                        imp.overlay.add_overlay(&imp.sphere_button);
                        imp.sphere.replace(Some(sphere));
                    }
                    Some(_) => {}
                    None => imp.sphere_button.set_active(false),
                }
            }
        ));
    }

    fn play_motion(&self) {
        let imp = self.imp();
        let Some(file) = imp.motion_file.borrow().clone() else {
            return;
        };
        self.stop_motion();
        let player = LpVideoPlayer::new(&file, &imp.overlay, None);
        player.connect_ended(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| obj.stop_motion()
        ));
        player.set_active(true);
        imp.motion_button.set_visible(false);
        imp.motion_player.replace(Some(player));
    }

    /// Back to the still photo
    pub fn stop_motion(&self) {
        let imp = self.imp();
        if let Some(player) = imp.motion_player.take() {
            player.detach(&imp.overlay);
            imp.motion_button
                .set_visible(imp.motion_file.borrow().is_some());
        }
    }

    pub fn file(&self) -> gio::File {
        self.image().file().unwrap()
    }

    pub fn text_layer(&self) -> LpTextLayer {
        self.imp().text_layer.clone()
    }

    pub fn scrolled_window(&self) -> gtk::ScrolledWindow {
        self.imp().scrolled_window.clone()
    }

    pub fn content_provider(&self) -> Option<gdk::ContentProvider> {
        // A video gives the frame on screen
        if let Some(video) = self.video() {
            return video
                .frame_texture()
                .map(|texture| gdk::ContentProvider::for_value(&texture.to_value()));
        }
        self.imp().image.content_provider()
    }

    pub fn show_popover_at(&self, x: f64, y: f64) {
        let imp = self.imp();

        let rect = gdk::Rectangle::new(x as i32, y as i32, 0, 0);

        imp.popover.set_pointing_to(Some(&rect));
        imp.popover.popup();
    }

    pub async fn show_error(&self) {
        let imp = self.imp();
        let image = self.image();

        if let Some(error) = image.specific_error() {
            
            

            let (description, details) = match error {
                DecoderError::NoLoadersConfigured(err) => {
                    // Translators: {} is replaced with a version number
                    (gettext_f(
                        "No image loaders available. Maybe the “glycin-loaders” package with compatibility version “{}” is not installed.",
                        [format!("{}+", glycin::COMPAT_VERSION)],
                    ), err.to_string())
                }
                DecoderError::UnsupportedFormat(mime_type, err) => {
                    let content_type =
                        gio::content_type_from_mime_type(&mime_type).unwrap_or_default();
                    let mime_type_description =
                        gio::content_type_get_description(&content_type).to_string();

                    (if glycin::Loader::DEFAULT_MIME_TYPES.contains(&mime_type.as_str()) {
                            // Translators: The first occurance of {} is replace with a description
                            // of the format and the second with an id
                            // (mime-type) of the format.
                            gettext_f(
                                "The image format “{} ({})” is known but not installed.",
                                [&mime_type_description, &mime_type],
                            )
                        } else {
                            // Translators: The first occurance of {} is replace with a description
                            // of the format and the second with an id
                            // (mime-type) of the format.
                            gettext_f(
                                "Unknown image format “{} ({}).”",
                                [&mime_type_description, &mime_type],
                            )
                        }, err.to_string())
                }
                DecoderError::OutOfMemory(err) => {
                    (gettext("There is not enough free memory available to load this image."), err.to_string())
                }
                DecoderError::ImageSource(glib_err, err) => {
                    // Translators: The first occurance of {} is replace with a
                    // translated, more detailled error message.
                    (gettext_f("Failed to load image file: {}", [&glib_err.to_string()]), err.to_string())
                }
                DecoderError::Generic(err) => {
                    (gettext(
                        "Either the image file is corrupted or it contains unsupported elements.",
                    ), err.to_string())
                }
            };

            imp.error_more_info.connect_clicked(glib::clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| {
                    LpErrorDetails::new(&obj.root().unwrap(), &details, ErrorType::Loader);
                }
            ));

            imp.error_page.set_description(Some(&description));

            imp.error_more_info.set_visible(true);
            imp.stack.set_visible_child(&*imp.error_page);
        }
    }
}

/// Whether `file` is a video, from its name and the start of its content
pub fn is_video(file: &gio::File) -> bool {
    // One still on a server has only its name
    if let Some(path) = file.path().filter(|path| crate::cloud::is_missing(path)) {
        return crate::library::is_video_name(&path);
    }
    file.query_info(
        gio::FILE_ATTRIBUTE_STANDARD_CONTENT_TYPE,
        gio::FileQueryInfoFlags::NONE,
        gio::Cancellable::NONE,
    )
    .ok()
    .and_then(|info| crate::library::mime_type(info.content_type().as_deref(), &file.path().unwrap_or_default()))
    .is_some_and(|mime| mime.starts_with("video/"))
}
