// Copyright (c) 2020-2023 Christopher Davis
// Copyright (c) 2022-2026 Sophie Herold
// Copyright (c) 2022 Maximiliano Sandoval R
// Copyright (c) 2023 FineFindus
// Copyright (c) 2023 Huan Nguyen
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

//! A widget that shows the [`LpSlidingView`] and coordinates it's content
//!
//! This widget coordinates the content of [`LpSlidingView`] with the
//! [`LpFileModel`]. It also handles input that changes the image.
//!
//! [`LpSlidingView`]: crate::widgets::LpSlidingView
//! [`LpFileModel`]: crate::file_model::LpFileModel

use std::cell::{Cell, OnceCell, RefCell};
use std::marker::PhantomData;

use adw::prelude::*;
use adw::subclass::prelude::*;
use anyhow::Context;
#[cfg(target_os = "linux")]
use ashpd::desktop::{ResponseError, wallpaper};
#[cfg(target_os = "linux")]
use ashpd::{Error, WindowIdentifier};
use glib::{Properties, clone};
use gtk::CompositeTemplate;

use crate::decoder::DecoderError;
use crate::deps::*;
use crate::file_model::{FileEvent, LpFileModel};
use crate::util::gettext::*;
use crate::util::root::ParentWindow;
use crate::util::{self, Direction, Position};
use crate::widgets::{LpImage, LpImagePage, LpPrint, LpSlidingView, LpThumbnailStrip};

// The pages kept ready on either side of the current page: one, as each
// full size photo takes about 100 MB at 24 megapixels
const BUFFER: usize = 1;

/// The folder strip hides after this long without use
const STRIP_HIDE_DELAY: std::time::Duration = std::time::Duration::from_secs(5);
/// Moving the pointer this close to the bottom shows the folder strip
const STRIP_HOVER_AREA: f64 = 96.;

mod imp {

    use super::*;

    #[derive(Debug, Default, CompositeTemplate, Properties)]
    #[properties(wrapper_type = super::LpImageView)]
    #[template(file = "image_view.ui")]
    pub struct LpImageView {
        /// The file opened from outside, not by moving through the folder
        pub(super) opened_file: RefCell<Option<gio::File>>,
        /// Opened from the gallery rather than from the file manager
        pub(super) opened_in_gallery: Cell<bool>,
        /// The next video plays when it shows, as the last one ended
        pub(super) play_next: RefCell<Option<gio::File>>,
        /// Films and episodes from the gallery show without the strip
        pub(super) strip_hidden: Cell<bool>,

        /// Direct child of this Adw::Bin
        #[template_child]
        pub(super) bin_child: TemplateChild<gtk::Widget>,

        /// overlayed controls
        #[template_child]
        pub(super) controls_box_start: TemplateChild<gtk::Widget>,
        #[template_child]
        pub(super) zoom_toggle: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub(super) controls_box_start_events: TemplateChild<gtk::EventControllerMotion>,
        /// Thumbnails of the folder, shown instead of the previous and next buttons
        #[template_child]
        pub(super) folder_strip: TemplateChild<LpThumbnailStrip>,
        #[template_child]
        pub(super) folder_strip_events: TemplateChild<gtk::EventControllerMotion>,
        pub(super) strip_animation: std::cell::OnceCell<adw::TimedAnimation>,
        pub(super) strip_timeout: RefCell<Option<glib::SourceId>>,
        /// Holds the image and, outside fullscreen, the folder strip below it
        #[template_child]
        pub(super) view_box: TemplateChild<gtk::Box>,

        /// overlayed controls
        #[template_child]
        pub(super) controls_box_end: TemplateChild<gtk::Widget>,
        #[template_child]
        pub(super) controls_box_end_events: TemplateChild<gtk::EventControllerMotion>,
        #[template_child]
        pub(super) zoom_menu_button: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub(super) zoom_to_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(super) zoom_to_300: TemplateChild<gtk::ListBoxRow>,
        #[template_child]
        pub(super) zoom_to_200: TemplateChild<gtk::ListBoxRow>,
        #[template_child]
        pub(super) zoom_to_100: TemplateChild<gtk::ListBoxRow>,
        #[template_child]
        pub(super) zoom_to_66: TemplateChild<gtk::ListBoxRow>,
        #[template_child]
        pub(super) zoom_to_50: TemplateChild<gtk::ListBoxRow>,
        #[template_child]
        pub(super) zoom_value: TemplateChild<gtk::Entry>,
        #[template_child]
        pub(super) submit_zoom: TemplateChild<gtk::Button>,

        #[template_child]
        pub sliding_view: TemplateChild<LpSlidingView>,

        pub drag_source: gtk::DragSource,

        /// File where trash operation has been undone
        #[property(get, set, nullable)]
        trash_restore: RefCell<Option<gio::File>>,

        pub(super) model: RefCell<LpFileModel>,
        pub(super) preserve_content: Cell<bool>,

        pub(super) current_image_signals: OnceCell<glib::SignalGroup>,

        #[property(get = Self::current_page)]
        _current_page: PhantomData<Option<LpImagePage>>,

        #[property(get = Self::is_previous_available)]
        _is_previous_available: PhantomData<bool>,

        #[property(get = Self::is_next_available)]
        _is_next_available: PhantomData<bool>,

        #[property(get, set)]
        zoom_toggle_state: Cell<bool>,

        #[property(get, set, nullable)]
        pub delayed_current_file: RefCell<Option<gio::File>>,

        /// Several images were opened together; they are shown as a set
        /// without the rest of their folder
        #[property(get)]
        pub(super) multiple: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LpImageView {
        const NAME: &'static str = "LpImageView";
        type Type = super::LpImageView;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            LpThumbnailStrip::static_type();
            Self::bind_template(klass);
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for LpImageView {
        fn properties() -> &'static [glib::ParamSpec] {
            Self::derived_properties()
        }

        fn set_property(&self, id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            self.derived_set_property(id, value, pspec)
        }

        fn property(&self, id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            self.derived_property(id, pspec)
        }

        fn constructed(&self) {
            let obj = self.obj();

            self.parent_constructed();

            // Videos pause while the viewer is hidden, for example in the editor
            obj.connect_map(|obj| obj.update_videos());
            obj.connect_unmap(|obj| obj.update_videos());

            // Manually manage widget layout, see `WidgetImpl` for details
            obj.set_layout_manager(None::<gtk::LayoutManager>);

            self.sliding_view.connect_current_page_notify(glib::clone!(
                #[weak]
                obj,
                move |_| obj.page_changed()
            ));

            self.folder_strip.set_removable(false);
            self.folder_strip.set_compact(true);
            obj.setup_folder_strip_visibility();
            self.folder_strip.connect_activate_file(glib::clone!(
                #[weak]
                obj,
                move |_, file| obj.show_file(file)
            ));

            self.sliding_view.connect_target_page_reached(glib::clone!(
                #[weak]
                obj,
                move || obj.target_page_reached()
            ));

            let current_image_signal_group = obj.current_image_signals();

            let view = &*obj;

            current_image_signal_group.connect_closure(
                "notify::zoom-target",
                true,
                glib::closure_local!(
                    #[watch]
                    view,
                    move |img: LpImage, _: glib::ParamSpec| {
                        let mut percent =
                            ((img.zoom_target() * 10_000.).round() / 100.).to_string();

                        if let Some(decimal) = util::locale_settings().decimal_point {
                            percent = percent.replace('.', &decimal);
                        }

                        view.imp()
                            .zoom_value
                            .set_text(&gettext_f("{} %", [percent]));
                        view.imp().zoom_value.select_region(0, -1);
                    }
                ),
            );

            self.zoom_value
                .delegate()
                .unwrap()
                .connect_insert_text(move |entry, ins, pos| {
                    let mut text = entry.text().to_string();
                    text.insert_str(*pos as usize, ins);
                    text = text.replace('%', "");
                    text = text.trim().to_string();

                    let local_settings = util::locale_settings();

                    if let Some(thousands_sep) = local_settings.thousands_sep {
                        text = text.replace(&thousands_sep, "");
                    }

                    if let Some(decimal_point) = local_settings.decimal_point {
                        if let Some((integer_part, decimal_part)) = text.split_once(&decimal_point)
                        {
                            if integer_part.len() > 4 || decimal_part.len() > 2 {
                                entry.stop_signal_emission_by_name("insert-text");
                            }
                        } else {
                            // Complete text is integer part
                            if text.len() > 4 {
                                entry.stop_signal_emission_by_name("insert-text");
                            }
                        }
                    }
                });

            self.zoom_value.connect_changed(glib::clone!(
                #[weak]
                obj,
                move |_| {
                    if let Some(image) = obj.current_image() {
                        let imp = obj.imp();

                        // Only make submit button sensitive if entry value is tifferent from
                        // current zoom value
                        let sensitive = if let Some(value) = obj.zoom_value_f64() {
                            let a = (value * 10_000.).round() / 10_000.;
                            let b = (image.zoom_target() * 10_000.).round() / 10_000.;
                            a != b
                        } else {
                            false
                        };

                        imp.submit_zoom.set_sensitive(sensitive);
                        if sensitive {
                            imp.submit_zoom.add_css_class("suggested-action");
                        } else {
                            imp.submit_zoom.remove_css_class("suggested-action");
                        }
                    }
                }
            ));

            self.zoom_toggle.connect_clicked(clone!(
                #[weak]
                obj,
                move |button| {
                    if let Some(page) = obj.current_page() {
                        if button.is_active() {
                            page.image().zoom_in_center()
                        } else {
                            page.image().zoom_best_fit()
                        };
                    }
                }
            ));

            self.zoom_to_list.connect_row_activated(clone!(
                #[weak]
                obj,
                move |_, row| {
                    let imp = obj.imp();
                    let value = if row == &*imp.zoom_to_300 {
                        3.
                    } else if row == &*imp.zoom_to_200 {
                        2.
                    } else if row == &*imp.zoom_to_100 {
                        1.
                    } else if row == &*imp.zoom_to_66 {
                        0.66
                    } else if row == &*imp.zoom_to_50 {
                        0.5
                    } else {
                        tracing::error!("Activated unknown entry in zoom to popover.");
                        return;
                    };

                    if let Some(image) = obj.current_image() {
                        image.zoom_to_center_no_best_fit(value);
                    }

                    // Close popover after click
                    imp.zoom_menu_button.set_active(false);
                }
            ));

            self.submit_zoom.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| {
                    if let Some(page) = obj.current_page()
                        && let Some(value) = obj.zoom_value_f64()
                    {
                        page.image().zoom_to_no_best_fit(value);
                    }
                }
            ));

            self.drag_source.set_exclusive(true);

            self.drag_source.connect_prepare(glib::clone!(
                #[weak]
                obj,
                #[upgrade_or_default]
                move |gesture, _, _| {
                    let is_scrollable = obj
                        .current_page()
                        .map(|p| p.image().is_hscrollable() || p.image().is_vscrollable());

                    if is_scrollable == Some(true)
                        || gesture.device().map(|x| x.source())
                            == Some(gdk::InputSource::Touchscreen)
                    {
                        // Do scrolling if scrollable and no drag and drop on touchscreen
                        gesture.set_state(gtk::EventSequenceState::Denied);
                        None
                    } else {
                        gesture.set_state(gtk::EventSequenceState::Claimed);
                        obj.current_page().and_then(|p| p.content_provider())
                    }
                }
            ));

            self.drag_source.connect_drag_begin(glib::clone!(
                #[weak]
                obj,
                move |source, _| {
                    if let Some(paintable) = obj.current_image().and_then(|p| p.thumbnail()) {
                        // -6 for cursor width, +16 for margin in .drag-icon
                        source.set_icon(
                            Some(&paintable),
                            paintable.intrinsic_width() / 2 - 6 + 16,
                            -12,
                        );
                        if let Some(drag) = source.drag() {
                            let drag_icon = gtk::DragIcon::for_drag(&drag);
                            // Rounds corners, adds outline and shadow
                            drag_icon.add_css_class("drag-icon");
                            // Make border-radius clip the image
                            drag_icon.set_overflow(gtk::Overflow::Hidden);
                        }
                    };
                }
            ));

            // Adjust overlays margins to always visible scrollbars
            obj.update_scrollbar_styles();
            obj.settings()
                .connect_gtk_overlay_scrolling_notify(glib::clone!(
                    #[weak]
                    obj,
                    move |_| obj.update_scrollbar_styles()
                ));

            obj.add_controller(self.drag_source.clone());
        }
    }

    impl WidgetImpl for LpImageView {
        /// This manual implementation makes sure left an right overlay both fit
        /// into the window
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            // Measure child of AdwBin
            let (child_min, child_natural, _, _) = self.bin_child.measure(orientation, for_size);

            // measure size of controls overlays
            let (overlay1_min, _, _, _) = self.controls_box_start.measure(orientation, for_size);
            let (overlay2_min, _, _, _) = self.controls_box_end.measure(orientation, for_size);

            let overlay_min = match orientation {
                gtk::Orientation::Horizontal => overlay1_min + overlay2_min,
                gtk::Orientation::Vertical => i32::max(overlay1_min, overlay2_min),
                _ => unreachable!(),
            };

            // take as minimum whatever is larger
            let min = i32::max(child_min, overlay_min);
            // take as natural whatever is larger
            let natural = i32::max(child_natural, min);

            (min, natural, -1, -1)
        }

        /// this is necessary because we do layout manually
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.bin_child.allocate(width, height, baseline, None);
        }
    }

    impl BinImpl for LpImageView {}

    impl LpImageView {
        pub fn current_page(&self) -> Option<LpImagePage> {
            self.sliding_view.current_page()
        }

        /// Returns `true` if there is an image before the current one
        pub fn is_previous_available(&self) -> bool {
            let obj = self.obj();

            obj.current_file()
                .is_some_and(|file| obj.model().before(&file).is_some())
        }

        /// Returns `true` if there is an image after the current one
        pub fn is_next_available(&self) -> bool {
            let obj = self.obj();

            obj.current_file()
                .is_some_and(|file| obj.model().after(&file).is_some())
        }
    }
}

glib::wrapper! {
    pub struct LpImageView(ObjectSubclass<imp::LpImageView>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable, gtk::Accessible;
}

impl LpImageView {
    pub fn set_images_from_files(&self, files: Vec<gio::File>) {
        // Add image to recently used file. Does not work in Flatpaks:
        // <https://github.com/flatpak/xdg-desktop-portal/issues/215>
        let recent_manager = gtk::RecentManager::default();
        for file in files.iter() {
            recent_manager.add_item(&file.uri());
        }

        self.imp().opened_file.replace(files.first().cloned());
        self.imp().opened_in_gallery.set(false);
        self.imp().strip_hidden.set(false);
        if files.len() == 1 {
            self.set_multiple(false);
            self.load_file(files[0].clone());
        } else {
            self.load_files(files, None);
        }
    }

    /// Shows `current` from the gallery, moving through `files`, the
    /// gallery's list, instead of its folder; the chosen video plays
    pub fn set_images_from_gallery(&self, files: Vec<gio::File>, current: gio::File, strip: bool) {
        let imp = self.imp();
        imp.strip_hidden.set(!strip);
        imp.opened_file.replace(Some(current.clone()));
        imp.opened_in_gallery.set(true);
        self.set_multiple(false);
        glib::spawn_future_local(glib::clone!(
            #[strong(rename_to = obj)]
            self,
            async move {
                let sliding_view = obj.sliding_view().editor();
                let model = LpFileModel::from_files_in_order(files);
                obj.set_model(model);
                let page = obj.new_image_page(&current);
                sliding_view.clear_lazy();
                sliding_view.append(&page);
                obj.update_sliding_view(&current);
                obj.update_folder_strip();
                // The photos shown before are let go: their pixels go back
                // to the system, so opening one after another does not pile up
                trim_memory_soon();
            }
        ));
    }

    /// Lets go of the photos shown and the ones around them, with their
    /// pixels, once the gallery shows again: opening one from the gallery
    /// loads it anew all the same
    pub fn unload(&self) {
        self.sliding_view().editor().clear_all();
        self.imp().opened_file.replace(None);
        trim_memory_soon();
    }

    /// Keeps the gallery's way of showing files after a reload
    pub fn keep_in_gallery(&self) {
        self.imp().opened_in_gallery.set(true);
        self.update_folder_strip();
    }

    /// Whether a file comes after the one shown
    /// The file after the current one
    pub fn next_file(&self) -> Option<gio::File> {
        self.current_file().and_then(|file| self.model().after(&file))
    }

    pub fn has_next_file(&self) -> bool {
        self.current_file().is_some_and(|file| self.model().after(&file).is_some())
    }

    pub fn opened_in_gallery(&self) -> bool {
        self.imp().opened_in_gallery.get()
    }

    pub fn opened_file(&self) -> Option<gio::File> {
        self.imp().opened_file.borrow().clone()
    }

    fn set_multiple(&self, multiple: bool) {
        if self.multiple() != multiple {
            self.imp().multiple.set(multiple);
            self.notify_multiple();
        }
        self.update_folder_strip();
    }

    /// Shows the folder's thumbnails instead of the previous and next buttons
    fn update_folder_strip(&self) {
        let imp = self.imp();
        let files: Vec<gio::File> = if self.multiple() { Vec::new() } else { self.files() };
        // A video opened from the file manager shows like in a video player
        let opened_video = self.current_video().is_some()
            && !imp.opened_in_gallery.get()
            && self
                .current_file()
                .zip(self.opened_file())
                .is_some_and(|(current, opened)| current.equal(&opened));
        let show = files.len() > 1 && !opened_video && !imp.strip_hidden.get();

        imp.folder_strip.set_files(if show { &files } else { &[] });
        imp.folder_strip.set_current(self.current_file().as_ref());
        imp.folder_strip.set_visible(show);
        // The folder may load after the file shows: the Next Episode
        // button looks again at what comes next
        if let Some(window) = self
            .ancestor(crate::widgets::LpImageWindow::static_type())
            .and_downcast::<crate::widgets::LpImageWindow>()
        {
            window.update_gallery_buttons();
        }
        // A video's controls sit above the strip, not under it
        if let Some(video) = self.current_video() {
            let height = if show {
                imp.folder_strip.measure(gtk::Orientation::Vertical, -1).1
            } else {
                0
            };
            video.set_bottom_inset(height);
        }
        // The strips replace the previous and next buttons, and a lone
        // image has nothing to move to
        imp.controls_box_start.set_visible(false);
    }

    /// Files of the current set, or of the folder
    pub fn files(&self) -> Vec<gio::File> {
        self.model().files()
    }

    /// Shows `files` as a set, starting with `current` or the first file
    pub fn set_images_as_set(&self, files: Vec<gio::File>, current: Option<gio::File>) {
        self.load_files(files, current);
    }

    /// Shows `file`, which has to be one of [`Self::files`]
    pub fn show_file(&self, file: &gio::File) {
        self.navigate_to_file(file);
    }

    /// Removes `file` from the set of opened images, the file itself stays
    pub fn remove_from_set(&self, file: &gio::File) {
        let model = self.model();
        if model.n_files() <= 1 {
            return;
        }

        let current = self.current_file();
        let show = if current.as_ref().is_some_and(|x| x.equal(file)) {
            model.after(file).or_else(|| model.before(file))
        } else {
            current
        };

        model.remove(file);

        if let Some(show) = show {
            self.update_sliding_view(&show);
            self.scroll_sliding_view(&show, false);
        }

        if model.n_files() <= 1 {
            self.set_multiple(false);
        }
    }

    fn load_files(&self, files: Vec<gio::File>, current: Option<gio::File>) {
        let first = current
            .filter(|current| files.iter().any(|x| x.equal(current)))
            .or_else(|| files.first().cloned());
        if let Some(first) = first {
            self.set_multiple(files.len() > 1);
            glib::spawn_future_local(glib::clone!(
                #[strong(rename_to=obj)]
                self,
                async move {
                    let sliding_view = obj.sliding_view().editor();

                    let model = LpFileModel::from_files(files).await;
                    obj.set_model(model);
                    let page = obj.new_image_page(&first);

                    sliding_view.clear_lazy();
                    sliding_view.append(&page);
                    obj.update_sliding_view(&first);
                }
            ));
        } else {
            tracing::error!("File list was empty");
        }
    }

    // Builds an `LpFileModel`, which is an implementation of `gio::ListModel`
    // that holds a `gio::File` for each child within the same directory as the
    // file we pass. This model will update with changes to the directory,
    // and in turn we'll update our `adw::Carousel`.
    fn load_file(&self, file: gio::File) {
        let directory = file.parent();

        let is_same_directory = if let (Some(d1), Some(d2)) = (&directory, self.model().directory())
        {
            d1.equal(&d2)
        } else {
            false
        };

        if is_same_directory {
            tracing::debug!("Re-using old model and navigating to the current file");
            self.navigate_to_file(&file);
            return;
        }

        glib::spawn_future_local(glib::clone!(
            #[strong(rename_to = obj)]
            self,
            async move {
                let model = LpFileModel::from_file(file.clone()).await;
                obj.set_model(model);
                tracing::debug!("New model created");

                obj.update_sliding_view(&file);

                // List other files in directory
                if let Some(directory) = directory {
                    if let Err(err) = obj.model().load_directory(directory.clone()).await {
                        tracing::warn!("Failed to load directory: {}", err.root_cause());
                        obj.window_show_toast(
                            &format!("{} {}", err, err.root_cause()),
                            adw::ToastPriority::High,
                        );
                        return;
                    }

                    obj.update_sliding_view(&file);
                    obj.update_folder_strip();
                }
            }
        ));
    }

    /// Move forward or backwards
    pub fn navigate(&self, direction: Direction, animated: bool) {
        if let Some(current_file) = self.current_file() {
            let new_file = match direction {
                Direction::Forward => self.model().after(&current_file),
                Direction::Back => self.model().before(&current_file),
            };

            if let Some(new_file) = new_file {
                self.scroll_sliding_view(&new_file, animated);
            }
        }
    }

    /// Jump to position
    pub fn jump(&self, position: Position) {
        let new_file = match position {
            Position::First => self.model().first(),
            Position::Last => self.model().last(),
        };

        if let Some(new_file) = new_file {
            self.navigate_to_file(&new_file);
        }
    }

    /// Used for drag and drop
    fn navigate_to_file(&self, new_file: &gio::File) {
        let sliding_view = self.sliding_view();

        if self
            .current_file()
            .is_some_and(|current_file| current_file.equal(new_file))
        {
            return;
        }

        let Some(new_index) = self.model().index_of(new_file) else {
            tracing::debug!(
                "Could not navigate to file that's not in model '{}': Delaying insertion",
                new_file.uri()
            );
            self.set_delayed_current_file(Some(new_file));
            return;
        };

        let current_index = self
            .current_file()
            .and_then(|x| self.model().index_of(&x))
            .unwrap_or_default();

        let page = if let Some(page) = sliding_view.get(new_file) {
            page
        } else {
            let page = self.new_image_page(new_file);

            if new_index > current_index {
                sliding_view.append(&page);
            } else {
                sliding_view.prepend(&page);
            }

            page
        };

        tracing::debug!("Scrolling to page for {}", new_file.uri());
        self.imp().preserve_content.set(true);
        sliding_view.animate_to(&page);

        self.set_delayed_current_file(gio::File::NONE);
    }

    /// Ensures the sliding view contains the correct images
    fn update_sliding_view(&self, current_file: &gio::File) {
        tracing::debug!(
            "Updating sliding_view neighbors for current path {}",
            current_file.uri()
        );
        let sliding_view = self.sliding_view().editor();

        self.imp().preserve_content.set(false);

        let existing = sliding_view.pages();
        let target = self.model().files_around(current_file, BUFFER);

        let Ok(target) = target else {
            return;
        };

        // remove old pages
        for (uri, page) in &existing {
            if !target.contains_key(uri) {
                sliding_view.remove_lazy(page);
            }
        }

        // add missing pages or put in correct position
        for (position, (_, file)) in target.iter().enumerate() {
            if let Some(page) = existing.get(&file.uri()) {
                sliding_view.move_to(page, position);
            } else {
                sliding_view.insert(&self.new_image_page(file), position);
            }
        }

        self.notify_is_previous_available();
        self.notify_is_next_available();
    }

    fn scroll_sliding_view(&self, file: &gio::File, animated: bool) {
        let Some(current_page) = self.sliding_view().pages().swap_remove(&file.uri()) else {
            tracing::error!(
                "Current path not available in sliding_view for scrolling: {}",
                file.uri()
            );
            return;
        };

        if animated {
            self.sliding_view().animate_to(&current_page);
        } else {
            self.sliding_view().instant_to(&current_page);
        }

        self.set_delayed_current_file(gio::File::NONE);
    }

    fn sliding_view(&self) -> LpSlidingView {
        self.imp().sliding_view.clone()
    }

    pub fn controls_box_start(&self) -> gtk::Widget {
        self.imp().controls_box_start.clone()
    }

    pub fn controls_box_start_events(&self) -> gtk::EventControllerMotion {
        self.imp().controls_box_start_events.clone()
    }

    pub fn folder_strip(&self) -> LpThumbnailStrip {
        self.imp().folder_strip.clone()
    }

    pub fn folder_strip_events(&self) -> gtk::EventControllerMotion {
        self.imp().folder_strip_events.clone()
    }

    /// The folder strip floats over the photo. It shows when the pointer
    /// comes near the bottom or the photo changes, and fades out after
    /// `STRIP_HIDE_DELAY` unless the pointer is on it.
    fn setup_folder_strip_visibility(&self) {
        let imp = self.imp();
        self.set_folder_strip_overlay(true);
        imp.folder_strip.set_opacity(0.);
        imp.folder_strip.set_can_target(false);

        let target = adw::PropertyAnimationTarget::new(&*imp.folder_strip, "opacity");
        let animation = adw::TimedAnimation::new(&*imp.folder_strip, 0., 1., 200, target);
        let _ = imp.strip_animation.set(animation);

        // The folder loads after the first photo, so the strip shows when
        // it first appears; later only hovering the bottom shows it
        let shown_once = std::cell::Cell::new(false);
        imp.folder_strip.connect_map(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                if !shown_once.replace(true) {
                    obj.show_folder_strip();
                }
            }
        ));

        let motion = gtk::EventControllerMotion::new();
        // Before the photo and its gestures see the pointer
        motion.set_propagation_phase(gtk::PropagationPhase::Capture);
        motion.connect_motion(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            move |_, _, y| {
                if y > obj.height() as f64 - STRIP_HOVER_AREA {
                    obj.show_folder_strip();
                }
            }
        ));
        self.add_controller(motion);
    }

    pub fn show_folder_strip(&self) {
        let imp = self.imp();
        if !imp.folder_strip.is_visible() {
            return;
        }
        if let Some(video) = self.current_video() {
            video.show_controls();
        }
        imp.folder_strip.set_can_target(true);
        self.fade_folder_strip(1.);

        if let Some(source) = imp.strip_timeout.take() {
            source.remove();
        }
        let source = glib::timeout_add_local_once(
            STRIP_HIDE_DELAY,
            glib::clone!(
                #[weak(rename_to = obj)]
                self,
                move || {
                    let imp = obj.imp();
                    imp.strip_timeout.take();
                    if imp.folder_strip_events.contains_pointer() {
                        obj.show_folder_strip();
                    } else {
                        imp.folder_strip.set_can_target(false);
                        obj.fade_folder_strip(0.);
                    }
                }
            ),
        );
        imp.strip_timeout.replace(Some(source));
    }

    fn fade_folder_strip(&self, to: f64) {
        let imp = self.imp();
        let Some(animation) = imp.strip_animation.get() else {
            return;
        };
        if (animation.value_to() - to).abs() < f64::EPSILON
            && animation.state() == adw::AnimationState::Playing
        {
            return;
        }
        animation.set_value_from(imp.folder_strip.opacity());
        animation.set_value_to(to);
        animation.play();
    }

    /// Floats the folder strip over the photo, or docks it below
    pub fn set_folder_strip_overlay(&self, overlay: bool) {
        let imp = self.imp();
        let strip = imp.folder_strip.get();
        let Some(bin) = imp.bin_child.downcast_ref::<gtk::Overlay>() else {
            return;
        };
        let in_overlay = strip.parent().as_ref() == Some(bin.upcast_ref());
        if in_overlay == overlay {
            return;
        }

        if overlay {
            imp.view_box.remove(&strip);
            strip.set_valign(gtk::Align::End);
            bin.add_overlay(&strip);
        } else {
            bin.remove_overlay(&strip);
            strip.set_valign(gtk::Align::Fill);
            strip.set_opacity(1.);
            imp.view_box.append(&strip);
        }
    }

    pub fn controls_box_end(&self) -> gtk::Widget {
        self.imp().controls_box_end.clone()
    }

    pub fn controls_box_end_events(&self) -> gtk::EventControllerMotion {
        self.imp().controls_box_end_events.clone()
    }

    fn model(&self) -> LpFileModel {
        self.imp().model.borrow().clone()
    }

    /// Create new image that communicates updates to file model
    fn new_image_page(&self, file: &gio::File) -> LpImagePage {
        let page = LpImagePage::from_file(file);

        // Optionally the next video plays when one ends
        if let Some(video) = page.video() {
            video.connect_ended(glib::clone!(
                #[weak(rename_to = obj)]
                self,
                move |video| {
                    // Episodes always go on to the next one, as in any player
                    let episode = video
                        .file()
                        .and_then(|file| file.path())
                        .is_some_and(|path| crate::library::episode(&path).is_some());
                    let autoplay = episode
                        || crate::application::LpApplication::default()
                            .settings()
                            .boolean("autoplay-next");
                    if autoplay && video.is_active() && obj.next_is_video() {
                        let next = obj.current_file().and_then(|file| obj.model().after(&file));
                        obj.imp().play_next.replace(next);
                        obj.navigate(Direction::Forward, true);
                    }
                }
            ));
        }

        page.image().connect_is_error_notify(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            move |image| {
                if matches!(
                    image.specific_error(),
                    Some(DecoderError::UnsupportedFormat(_, _))
                ) {
                    if obj.current_image().as_ref() == Some(image) {
                        tracing::debug!(
                            "Image format unsupported but not removing since current image"
                        );
                        return;
                    }

                    if let Some(file) = image.file() {
                        tracing::debug!("Removing image with unsupported format {:?}", file.uri());
                        obj.model().remove(&file);
                        if let Some(current_file) = obj.current_file() {
                            obj.update_sliding_view(&current_file);
                        }
                    }
                }
            }
        ));

        page
    }

    fn set_model(&self, model: LpFileModel) {
        model.connect_changed(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            move |change| obj.model_content_changed_cb(change)
        ));
        self.imp().model.replace(model);
    }

    /// Handle files are added or removed from directory
    fn model_content_changed_cb(&self, file_event: &FileEvent) {
        self.update_folder_strip();

        // Animate to image that was restored from trash
        if let Some(trash_restore) = self.trash_restore()
            && self.model().contains_file(&trash_restore)
        {
            self.set_trash_restore(gio::File::NONE);
            self.update_sliding_view(&trash_restore);
            self.scroll_sliding_view(&trash_restore, true);
            return;
        }

        let Some(current_file) = self.current_file() else {
            return;
        };

        match file_event {
            FileEvent::Removed(removed) if removed == &current_file.uri() => {
                self.sliding_view().scroll_to_neighbor();
                return;
            }
            FileEvent::Moved(src, target) => {
                let target_file = gio::File::for_uri(target);
                // Set new filename for image
                if let Some(page) = self.sliding_view().get(&gio::File::for_uri(src)) {
                    page.image().init(&target_file);
                }
                // File that delayed move is set for is now available
                if let Some(delayed_current_file) = self.delayed_current_file()
                    && target_file.equal(&delayed_current_file)
                {
                    self.navigate_to_file(&delayed_current_file);
                }
            }
            FileEvent::New(new) => {
                // File that delayed move is set for is now available
                if let Some(delayed_current_file) = self.delayed_current_file() {
                    let new_file = gio::File::for_uri(new);
                    if new_file.equal(&delayed_current_file) {
                        self.navigate_to_file(&delayed_current_file);
                    }
                }
            }
            _ => {}
        }

        if !self.imp().preserve_content.get() {
            self.update_sliding_view(&current_file);
        }
    }

    pub fn current_image(&self) -> Option<LpImage> {
        self.imp().sliding_view.current_page().map(|x| x.image())
    }

    pub fn current_image_signals(&self) -> &glib::SignalGroup {
        self.imp().current_image_signals.get_or_init(move || {
            let signal_group = glib::SignalGroup::new::<LpImage>();
            self.connect_current_page_notify(clone!(
                #[weak]
                signal_group,
                move |obj| {
                    signal_group.set_target(obj.current_image().as_ref());
                }
            ));
            signal_group
        })
    }

    pub fn current_uri(&self) -> Option<glib::GString> {
        self.imp()
            .sliding_view
            .current_page()
            .map(|x: LpImagePage| x.file().uri())
    }

    pub fn current_file(&self) -> Option<gio::File> {
        self.current_uri().map(|x| gio::File::for_uri(&x))
    }

    pub fn drag_source(&self) -> gtk::DragSource {
        self.imp().drag_source.clone()
    }

    /// Only the shown video plays
    pub fn update_videos(&self) {
        let current = self.current_page();
        let shown = self.is_mapped();
        for page in self.imp().sliding_view.pages().values() {
            let is_current = shown && Some(page) == current.as_ref();
            if let Some(video) = page.video() {
                // Only the video that was opened plays at once, also from
                // the gallery; moving to one shows it paused
                if is_current
                    && !self.imp().strip_hidden.get()
                    && !self.opened_file().is_some_and(|opened| opened.equal(&page.file()))
                    && !self.imp().play_next.borrow().as_ref().is_some_and(|next| next.equal(&page.file()))
                {
                    video.start_paused();
                }
                if is_current && self.imp().play_next.borrow().as_ref().is_some_and(|next| next.equal(&page.file())) {
                    self.imp().play_next.replace(None);
                }
                video.set_active(is_current);
            }
            if !is_current {
                page.stop_motion();
            }
        }
    }

    /// The player of the shown page, if it is a video
    pub fn current_video(&self) -> Option<crate::widgets::LpVideoPlayer> {
        self.current_page().and_then(|page| page.video())
    }

    fn next_is_video(&self) -> bool {
        let Some(current) = self.current_file() else {
            return false;
        };
        self.current_video().is_some()
            && self
                .model()
                .after(&current)
                .is_some_and(|next| crate::widgets::image_page::is_video(&next))
    }

    fn page_changed(&self) {
        self.update_videos();
        self.update_folder_strip();
        // Only hovering the bottom shows the strip; a video hides it
        if self.current_video().is_some() {
            self.show_folder_strip();
        }
        self.notify_current_page();
        self.notify_is_next_available();
        self.notify_is_previous_available();

        let Some(new_page) = self.current_page() else {
            tracing::debug!("Page changed but no current page");
            return;
        };

        if !self.imp().preserve_content.get() {
            self.update_sliding_view(&new_page.file());
        }
    }

    /// Called when page change animation completed
    fn target_page_reached(&self) {
        let current_page = self.current_page();

        if self.imp().preserve_content.get() {
            if let Some(new_page) = &current_page {
                self.update_sliding_view(&new_page.file());
            } else {
                tracing::error!("No LpImagePage");
            }
        }

        // Reset zoom and rotation of other pages
        if let Some(new_page) = &current_page {
            let mut other_pages = self.sliding_view().pages();
            other_pages.swap_remove(&new_page.file().uri());
            for (_, page) in other_pages {
                let image = page.image();
                image.reset_rotation();
                image.set_best_fit(true);
                image.zoom_best_fit();
            }
        }
    }

    pub fn rotate_image(&self, angle: f64) {
        if let Some(current_page) = self.current_page() {
            current_page.image().rotate_by(angle);
        }
    }

    #[cfg(windows)]
    pub async fn set_background(&self) -> anyhow::Result<()> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SystemParametersInfoW,
        };
        let path = self.current_file().and_then(|file| file.path()).context("No file")?;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: the path is a NUL-terminated wide string that outlives the call
        let done = unsafe {
            SystemParametersInfoW(
                SPI_SETDESKWALLPAPER,
                0,
                wide.as_ptr() as *mut _,
                SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
            )
        } != 0;
        self.window_show_toast(
            &if done { gettext("Set as background.") } else { gettext("Could not set background.") },
            adw::ToastPriority::High,
        );
        Ok(())
    }

    #[cfg(not(windows))]
    pub async fn set_background(&self) -> anyhow::Result<()> {
        let uri = self
            .current_uri()
            .and_then(|x| ashpd::Uri::parse(x.as_str()).ok())
            .context("Invalid URL for background image")?;
        let native = self.native().context("View should have a GtkNative")?;
        let id = WindowIdentifier::from_native(&native).await;

        match wallpaper::WallpaperRequest::default()
            .set_on(wallpaper::SetOn::Background)
            .show_preview(true)
            .identifier(id)
            .build_uri(&uri)
            .await
            .and_then(|req| req.response())
        {
            Ok(_) => self.window_show_toast(
                // Translators: This is a toast notification, informing the user that
                // an image has been set as background.
                &gettext("Set as background."),
                adw::ToastPriority::High,
            ),
            Err(err) => {
                if !matches!(err, Error::Response(ResponseError::Cancelled)) {
                    self.window_show_toast(
                        &gettext("Could not set background."),
                        adw::ToastPriority::High,
                    );
                }
            }
        };

        Ok(())
    }

    pub fn print(&self) -> anyhow::Result<()> {
        let image = self
            .current_image()
            .context("No current image for printing")?;

        let root = self.root().context("Could not get root for widget")?;
        let window = root
            .downcast_ref::<gtk::Window>()
            .context("Could not downcast to GtkWindow")?;

        LpPrint::show_print_dialog(image, window.clone(), None);

        Ok(())
    }

    pub fn copy(&self) -> anyhow::Result<()> {
        let clipboard = self.clipboard();

        let content_provider = self
            .current_page()
            .context("No current page")?
            .content_provider();
        clipboard.set_content(content_provider.as_ref())?;

        Ok(())
    }

    pub fn zoom_menu_button(&self) -> gtk::MenuButton {
        self.imp().zoom_menu_button.clone()
    }

    pub fn zoom_toggle(&self) -> gtk::ToggleButton {
        self.imp().zoom_toggle.clone()
    }

    pub fn zoom_value_f64(&self) -> Option<f64> {
        let mut value = self.imp().zoom_value.text().to_string();
        let locale_settings = util::locale_settings();

        if let Some(thousands) = locale_settings.thousands_sep {
            value = value.replace(&thousands, "");
        }

        if let Some(decimal) = locale_settings.decimal_point {
            value = value.replace(&decimal, ".");
        }

        value = value.replace('%', "");
        value = value.trim().to_string();

        value.parse::<f64>().ok().map(|x| x / 100.)
    }

    fn update_scrollbar_styles(&self) {
        if self.settings().is_gtk_overlay_scrolling() {
            self.remove_css_class("always-show-scrollbars");
        } else {
            self.add_css_class("always-show-scrollbars");
        }
    }
}

/// Gives memory freed by photos back to the system, once they are drawn no
/// more: their pixels are tens of megabytes the allocator would keep
fn trim_memory_soon() {
    glib::timeout_add_local_once(std::time::Duration::from_millis(500), || {
        crate::dynlib::trim_memory();
    });
}
