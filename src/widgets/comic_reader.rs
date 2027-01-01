// Copyright (c) 2026 Blick contributors
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! The comic and manga reader: one page, two side by side, or all of them
//! one under another, read left to right or right to left

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use adw::prelude::*;
use adw::subclass::prelude::*;

use crate::comic::{self, Layout, Progress};
use crate::deps::*;
use crate::util::gettext::*;

/// The size of a page not read yet, until its own is known
const PAGE_GUESS: (f64, f64) = (1000., 1500.);
const MAX_ZOOM: f64 = 6.;

// A page, or two side by side, drawn as large as they fit

mod page_imp {
    use super::*;

    #[derive(Debug)]
    pub struct LpComicPage {
        /// Each page's own width and height, in the order drawn
        pub sizes: RefCell<Vec<(f64, f64)>>,
        pub textures: RefCell<Vec<Option<gdk::Texture>>>,
        /// One of many pages one under another, as wide as the reader
        pub strip: Cell<bool>,
        pub fit_width: Cell<bool>,
        pub zoom: Cell<f64>,
        /// The size of the visible part of the reader
        pub viewport: Cell<(f64, f64)>,
    }

    impl Default for LpComicPage {
        fn default() -> Self {
            Self {
                sizes: RefCell::default(),
                textures: RefCell::default(),
                strip: Cell::new(false),
                fit_width: Cell::new(false),
                zoom: Cell::new(1.),
                viewport: Cell::new((0., 0.)),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LpComicPage {
        const NAME: &'static str = "LpComicPage";
        type Type = super::LpComicPage;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for LpComicPage {}

    impl WidgetImpl for LpComicPage {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let aspect = self.aspect();
            if self.strip.get() {
                return match orientation {
                    gtk::Orientation::Horizontal => (0, 0, -1, -1),
                    _ => {
                        let height = if for_size > 0 { (f64::from(for_size) / aspect).ceil() as i32 } else { 0 };
                        (height, height, -1, -1)
                    }
                };
            }
            let (width, height) = self.content_size();
            let (view_width, view_height) = self.viewport.get();
            let size = match orientation {
                gtk::Orientation::Horizontal if width > view_width + 0.5 => width.ceil() as i32,
                gtk::Orientation::Vertical if height > view_height + 0.5 => height.ceil() as i32,
                _ => 0,
            };
            (size, size, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let (width, height) = (f64::from(obj.width()), f64::from(obj.height()));
            let aspect = self.aspect();
            let (content_width, content_height) = if self.strip.get() {
                (width, width / aspect)
            } else {
                self.content_size()
            };
            let mut x = ((width - content_width) / 2.).max(0.);
            let y = ((height - content_height) / 2.).max(0.);
            let textures = self.textures.borrow();
            for (index, (page_width, page_height)) in self.sizes.borrow().iter().enumerate() {
                let drawn_width = content_height * page_width / page_height;
                if let Some(Some(texture)) = textures.get(index) {
                    snapshot.append_scaled_texture(
                        texture,
                        gsk::ScalingFilter::Trilinear,
                        &graphene::Rect::new(x as f32, y as f32, drawn_width as f32, content_height as f32),
                    );
                }
                x += drawn_width;
            }
        }
    }

    impl LpComicPage {
        /// Width over height of the pages side by side, at the same height
        pub fn aspect(&self) -> f64 {
            let aspect: f64 = self.sizes.borrow().iter().map(|(w, h)| w / h).sum();
            if aspect > 0. { aspect } else { PAGE_GUESS.0 / PAGE_GUESS.1 }
        }

        /// The size the pages are drawn at, zoomed
        pub fn content_size(&self) -> (f64, f64) {
            let (view_width, view_height) = self.viewport.get();
            let aspect = self.aspect();
            let (width, height) = if self.fit_width.get() {
                (view_width, view_width / aspect)
            } else {
                let height = view_height.min(view_width / aspect);
                (height * aspect, height)
            };
            let zoom = self.zoom.get();
            (width * zoom, height * zoom)
        }
    }
}

glib::wrapper! {
    pub struct LpComicPage(ObjectSubclass<page_imp::LpComicPage>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl LpComicPage {
    fn new(strip: bool) -> Self {
        let page: Self = glib::Object::new();
        page.imp().strip.set(strip);
        page
    }

    fn set_pages(&self, sizes: Vec<(f64, f64)>, textures: Vec<Option<gdk::Texture>>) {
        let imp = self.imp();
        let resize = *imp.sizes.borrow() != sizes;
        imp.sizes.replace(sizes);
        imp.textures.replace(textures);
        if resize {
            self.queue_resize();
        }
        self.queue_draw();
    }
}

// The reader

/// The folder each open reader unpacks its comic into
static LIVE_PAGES: std::sync::Mutex<std::collections::BTreeMap<usize, String>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct LpComicReader {
        pub split: adw::OverlaySplitView,
        pub top_bar: gtk::Revealer,
        pub header: adw::HeaderBar,
        pub series_label: gtk::Label,
        pub panel_button: gtk::ToggleButton,
        /// The books of the series, in the side panel
        pub books: gtk::ListBox,
        /// How far each of them was read, beside its name
        pub book_states: RefCell<Vec<gtk::Label>>,
        pub window_title: adw::WindowTitle,
        /// The book and page at the top; a click asks which page to go to
        pub page_button: gtk::MenuButton,
        pub page_entry: gtk::SpinButton,
        /// Two pages side by side, or one
        pub two_pages: gtk::ToggleButton,
        pub scroller: gtk::ScrolledWindow,
        pub page: RefCell<Option<LpComicPage>>,
        pub strip: gtk::Box,
        /// Keeps the strip as wide as webtoon pages read well
        pub strip_clamp: adw::Clamp,
        /// A comic opened for the first time, whose layout follows its pages
        pub first_time: Cell<bool>,
        pub spinner: adw::Spinner,
        /// In place of a page that cannot be shown
        pub message: gtk::Label,
        /// Hides the bars once the pointer rests
        pub hide_timeout: RefCell<Option<glib::SourceId>>,
        pub actions: gio::SimpleActionGroup,

        pub path: RefCell<Option<PathBuf>>,
        /// The comics of its series, in order; the next opens after the end
        pub series: RefCell<Vec<PathBuf>>,
        pub files: RefCell<Vec<Option<PathBuf>>>,
        pub sizes: RefCell<Vec<Option<(f64, f64)>>>,
        pub textures: RefCell<HashMap<usize, gdk::Texture>>,
        pub loading: RefCell<HashSet<usize>>,
        /// Pages that could not be unpacked or read, not tried again
        pub broken: RefCell<HashSet<usize>>,
        pub progress: Cell<Progress>,
        /// Counts the comics opened, so work for an earlier one stops
        pub generation: Arc<AtomicU32>,
        /// The page to scroll to once the pages before it are unpacked
        pub pending_scroll: Cell<Option<usize>>,
        /// Looking at which pages of the strip show is asked for already
        pub strip_check: Cell<bool>,
        pub scroll_sum: Cell<f64>,
        pub turned_at: Cell<Option<std::time::Instant>>,
        /// Where to keep the point under a pinch or the pointer while zooming
        pub anchor: Cell<Option<(f64, f64, f64, f64)>>,
        pub zoom_start: Cell<f64>,
        pub pointer: Cell<(f64, f64)>,
        pub closed: RefCell<Option<Box<dyn Fn()>>>,
        pub fullscreen_handler: RefCell<Option<(gtk::Window, glib::SignalHandlerId)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LpComicReader {
        const NAME: &'static str = "LpComicReader";
        type Type = super::LpComicReader;
        type ParentType = adw::Bin;
    }

    impl ObjectImpl for LpComicReader {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_focusable(true);
            obj.add_css_class("comic-reader");

            // Header, see-through over the page: back and the series' name,
            // the book and page in the middle, settings and the books panel
            let back = gtk::Button::from_icon_name("glance-back-symbolic");
            back.set_tooltip_text(Some(&gettext("Back")));
            back.connect_clicked(glib::clone!(
                #[weak]
                obj,
                move |_| obj.close()
            ));
            self.header.pack_start(&back);
            self.series_label.add_css_class("comic-series-name");
            self.series_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            self.header.pack_start(&self.series_label);
            // Go to Page: the book and page at the top are a button
            self.page_button.set_child(Some(&self.window_title));
            self.page_button.add_css_class("flat");
            self.page_button.set_tooltip_text(Some(&gettext("Go to Page")));
            self.page_button.set_always_show_arrow(false);
            self.page_entry.set_numeric(true);
            self.page_entry.set_increments(1., 10.);
            self.page_entry.set_width_chars(5);
            self.page_entry.update_property(&[gtk::accessible::Property::Label(&gettext("Page"))]);
            let go = gtk::Button::with_mnemonic(&gettext("_Go"));
            go.add_css_class("suggested-action");
            let pick = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            pick.append(&self.page_entry);
            pick.append(&go);
            let page_popover = gtk::Popover::new();
            page_popover.set_child(Some(&pick));
            self.page_button.set_popover(Some(&page_popover));
            page_popover.connect_show(glib::clone!(
                #[weak]
                obj,
                move |_| {
                    let imp = obj.imp();
                    let count = obj.page_count().max(1);
                    imp.page_entry.set_range(1., count as f64);
                    imp.page_entry.set_value((imp.progress.get().page + 1) as f64);
                    imp.page_entry.grab_focus();
                    imp.page_entry.select_region(0, -1);
                }
            ));
            let jump = glib::clone!(
                #[weak]
                obj,
                #[weak]
                page_popover,
                move || {
                    let imp = obj.imp();
                    imp.page_entry.update();
                    let page = (imp.page_entry.value() as usize).saturating_sub(1);
                    page_popover.popdown();
                    obj.go_to(page);
                    obj.grab_focus();
                }
            );
            go.connect_clicked(glib::clone!(
                #[strong]
                jump,
                move |_| jump()
            ));
            // Enter goes there, as the Go button does
            let enter = gtk::EventControllerKey::new();
            enter.set_propagation_phase(gtk::PropagationPhase::Capture);
            enter.connect_key_pressed(move |_, key, _, _| {
                if matches!(key, gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter) {
                    jump();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            self.page_entry.add_controller(enter);
            self.header.set_title_widget(Some(&self.page_button));
            self.header.set_centering_policy(adw::CenteringPolicy::Strict);
            let settings_button = gtk::Button::from_icon_name("glance-adjust-symbolic");
            settings_button.set_tooltip_text(Some(&gettext("Reader Settings")));
            settings_button.connect_clicked(glib::clone!(
                #[weak]
                obj,
                move |_| obj.show_settings()
            ));
            self.panel_button.set_icon_name("glance-sidebar-symbolic");
            self.panel_button.add_css_class("comic-panel-button");
            self.panel_button.set_tooltip_text(Some(&gettext("Show Books")));
            self.header.pack_end(&self.panel_button);
            self.header.pack_end(&settings_button);
            // Side by side at a click, as in Reader Settings
            self.two_pages.set_icon_name("glance-two-pages-symbolic");
            self.two_pages.set_tooltip_text(Some(&gettext("Two Pages")));
            self.two_pages.connect_toggled(glib::clone!(
                #[weak]
                obj,
                move |button| {
                    let double = obj.imp().progress.get().layout == Layout::Double;
                    if button.is_active() != double {
                        let target = if button.is_active() { "double" } else { "single" };
                        let _ = obj.activate_action("reader.layout", Some(&target.to_variant()));
                    }
                }
            ));
            self.header.pack_end(&self.two_pages);
            self.header.add_css_class("comic-header");
            self.header.add_css_class("comic-osd");
            self.top_bar.set_child(Some(&self.header));
            self.top_bar.set_transition_type(gtk::RevealerTransitionType::Crossfade);
            self.top_bar.set_transition_duration(300);
            self.top_bar.set_valign(gtk::Align::Start);
            self.top_bar.set_reveal_child(true);

            // The books of the series, beside the pages
            self.books.add_css_class("navigation-sidebar");
            self.books.set_selection_mode(gtk::SelectionMode::Single);
            self.books.connect_row_activated(glib::clone!(
                #[weak]
                obj,
                move |_, row| {
                    let imp = obj.imp();
                    let series = imp.series.borrow().clone();
                    let name = imp.series_label.label();
                    if let Some(book) = series.get(row.index() as usize).cloned()
                        && imp.path.borrow().as_ref() != Some(&book)
                    {
                        obj.open(&book, &name, series);
                    }
                }
            ));
            let books_scroll = gtk::ScrolledWindow::new();
            books_scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
            books_scroll.set_vexpand(true);
            books_scroll.set_child(Some(&self.books));
            let books_header = adw::HeaderBar::new();
            books_header.set_title_widget(Some(&adw::WindowTitle::new(&gettext("Books"), "")));
            let books_view = adw::ToolbarView::new();
            books_view.add_top_bar(&books_header);
            books_view.set_content(Some(&books_scroll));
            self.split.set_sidebar(Some(&books_view));
            self.split.set_sidebar_position(gtk::PackType::End);
            self.split.set_show_sidebar(false);
            self.split.set_min_sidebar_width(260.);
            self.split.set_max_sidebar_width(320.);
            self.panel_button.connect_toggled(glib::clone!(
                #[weak(rename_to = split)]
                self.split,
                move |button| split.set_show_sidebar(button.is_active())
            ));
            self.split.connect_show_sidebar_notify(glib::clone!(
                #[weak(rename_to = button)]
                self.panel_button,
                move |split| button.set_active(split.shows_sidebar())
            ));

            // The pages
            let page = LpComicPage::new(false);
            self.page.replace(Some(page));
            self.strip.set_orientation(gtk::Orientation::Vertical);
            self.strip_clamp.set_maximum_size(960);
            self.strip_clamp.set_tightening_threshold(960);
            self.strip_clamp.set_child(Some(&self.strip));
            self.scroller.set_vexpand(true);
            self.scroller.set_hexpand(true);
            for adjustment in [self.scroller.hadjustment(), self.scroller.vadjustment()] {
                adjustment.connect_page_size_notify(glib::clone!(
                    #[weak]
                    obj,
                    move |_| obj.viewport_changed()
                ));
                adjustment.connect_changed(glib::clone!(
                    #[weak]
                    obj,
                    move |_| {
                        obj.apply_anchor();
                        obj.queue_strip_check();
                    }
                ));
            }
            self.scroller.vadjustment().connect_value_changed(glib::clone!(
                #[weak]
                obj,
                move |_| obj.strip_scrolled()
            ));
            self.spinner.set_halign(gtk::Align::Center);
            self.spinner.set_valign(gtk::Align::Center);
            self.spinner.set_size_request(48, 48);
            self.spinner.set_can_target(false);
            let overlay = gtk::Overlay::new();
            overlay.set_child(Some(&self.scroller));
            overlay.add_css_class("comic-pages");
            overlay.add_overlay(&self.spinner);
            self.message.set_label(&gettext("This page could not be read"));
            self.message.add_css_class("dimmed");
            self.message.set_halign(gtk::Align::Center);
            self.message.set_valign(gtk::Align::Center);
            self.message.set_can_target(false);
            self.message.set_visible(false);
            overlay.add_overlay(&self.message);
            overlay.add_overlay(&self.top_bar);
            self.split.set_content(Some(&overlay));
            // In a narrow window the books lie over the page
            let bin = adw::BreakpointBin::new();
            bin.set_size_request(300, 200);
            let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
                adw::BreakpointConditionLengthType::MaxWidth,
                640.,
                adw::LengthUnit::Sp,
            ));
            narrow.add_setter(&self.split, "collapsed", Some(&true.to_value()));
            bin.add_breakpoint(narrow);
            bin.set_child(Some(&self.split));
            obj.set_child(Some(&bin));

            self.add_actions();
            self.add_controllers();
        }

        fn dispose(&self) {
            self.generation.fetch_add(1, Ordering::SeqCst);
            self.obj().forget_pages();
            if let Some(source) = self.hide_timeout.take() {
                source.remove();
            }
            if let Some((window, handler)) = self.fullscreen_handler.take() {
                window.disconnect(handler);
            }
        }
    }

    impl WidgetImpl for LpComicReader {
        fn map(&self) {
            self.parent_map();
            let obj = self.obj();
            if self.fullscreen_handler.borrow().is_none()
                && let Some(window) = obj.root().and_downcast::<gtk::Window>()
            {
                let handler = window.connect_fullscreened_notify(glib::clone!(
                    #[weak]
                    obj,
                    move |_| obj.fullscreen_changed()
                ));
                self.fullscreen_handler.replace(Some((window, handler)));
            }
        }
    }

    impl BinImpl for LpComicReader {}

    impl LpComicReader {
        fn add_actions(&self) {
            let obj = self.obj();
            let direction = gio::SimpleAction::new_stateful(
                "direction",
                Some(glib::VariantTy::STRING),
                &"ltr".to_variant(),
            );
            direction.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |action, value| {
                    let Some(value) = value.and_then(|v| v.str().map(str::to_owned)) else { return };
                    action.set_state(&value.to_variant());
                    obj.update_progress(|p| p.right_to_left = value == "rtl");
                    obj.show_current();
                }
            ));
            let layout = gio::SimpleAction::new_stateful(
                "layout",
                Some(glib::VariantTy::STRING),
                &"single".to_variant(),
            );
            layout.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |action, value| {
                    let Some(value) = value.and_then(|v| v.str().map(str::to_owned)) else { return };
                    action.set_state(&value.to_variant());
                    let layout = match value.as_str() {
                        "double" => Layout::Double,
                        "vertical" => Layout::Vertical,
                        _ => Layout::Single,
                    };
                    obj.update_progress(|p| p.layout = layout);
                    obj.layout_changed();
                }
            ));
            let fit = gio::SimpleAction::new_stateful("fit", Some(glib::VariantTy::STRING), &"page".to_variant());
            fit.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |action, value| {
                    let Some(value) = value.and_then(|v| v.str().map(str::to_owned)) else { return };
                    action.set_state(&value.to_variant());
                    obj.update_progress(|p| p.fit_width = value == "width");
                    obj.set_zoom(1., None);
                    obj.show_current();
                }
            ));
            self.actions.add_action(&direction);
            self.actions.add_action(&layout);
            self.actions.add_action(&fit);
            obj.insert_action_group("reader", Some(&self.actions));
        }

        fn add_controllers(&self) {
            let obj = self.obj();

            let keys = gtk::EventControllerKey::new();
            keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            keys.connect_key_pressed(glib::clone!(
                #[weak]
                obj,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |_, key, _, state| obj.key_pressed(key, state)
            ));
            obj.add_controller(keys);

            // A click on the left or right of the page turns it, in the
            // middle shows or hides the bars
            let click = gtk::GestureClick::new();
            click.connect_released(glib::clone!(
                #[weak]
                obj,
                move |gesture, presses, x, _| {
                    let width = f64::from(obj.imp().scroller.width());
                    if presses == 2 && x > width * 0.3 && x < width * 0.7 {
                        obj.toggle_fullscreen();
                        gesture.set_state(gtk::EventSequenceState::Claimed);
                        return;
                    }
                    if presses != 1 {
                        return;
                    }
                    let vertical = obj.imp().progress.get().layout == Layout::Vertical;
                    if !vertical && x < width * 0.3 {
                        obj.left();
                    } else if !vertical && x > width * 0.7 {
                        obj.right();
                    } else {
                        obj.toggle_bars();
                    }
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                }
            ));
            self.scroller.add_controller(click);

            let motion = gtk::EventControllerMotion::new();
            motion.connect_motion(glib::clone!(
                #[weak]
                obj,
                move |_, x, y| obj.imp().pointer.set((x, y))
            ));
            self.scroller.add_controller(motion);

            // Moving the pointer brings the bars back for a while
            let wake = gtk::EventControllerMotion::new();
            // Only a real move: hiding the bars and the pointer sends one too
            let last = Rc::new(Cell::new((f64::NAN, f64::NAN)));
            wake.connect_motion(glib::clone!(
                #[weak]
                obj,
                move |_, x, y| {
                    let (lx, ly) = last.replace((x, y));
                    if lx.is_nan() || (x - lx).abs() + (y - ly).abs() > 3. {
                        obj.show_bars();
                    }
                }
            ));
            obj.add_controller(wake);

            // Wheel and touchpad: past the end of the page turns it
            let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
            scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
            scroll.connect_scroll(glib::clone!(
                #[weak]
                obj,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |controller, dx, dy| obj.scrolled(controller, dx, dy)
            ));
            scroll.connect_scroll_end(glib::clone!(
                #[weak]
                obj,
                move |_| obj.imp().scroll_sum.set(0.)
            ));
            self.scroller.add_controller(scroll);

            // Pinch to zoom
            let pinch = gtk::GestureZoom::new();
            pinch.connect_begin(glib::clone!(
                #[weak]
                obj,
                move |_, _| {
                    let imp = obj.imp();
                    let zoom = imp.page.borrow().as_ref().map_or(1., |page| page.imp().zoom.get());
                    imp.zoom_start.set(zoom);
                }
            ));
            pinch.connect_scale_changed(glib::clone!(
                #[weak]
                obj,
                move |gesture, scale| {
                    if obj.imp().progress.get().layout == Layout::Vertical {
                        return;
                    }
                    let center = gesture.bounding_box_center();
                    obj.set_zoom(obj.imp().zoom_start.get() * scale, center);
                }
            ));
            self.scroller.add_controller(pinch);

            // A swipe on a touch screen turns the page
            let swipe = gtk::GestureSwipe::new();
            swipe.set_touch_only(true);
            swipe.connect_swipe(glib::clone!(
                #[weak]
                obj,
                move |_, vx, vy| {
                    let imp = obj.imp();
                    let zoomed = imp.page.borrow().as_ref().is_some_and(|page| page.imp().zoom.get() > 1.01);
                    if imp.progress.get().layout == Layout::Vertical || zoomed || vx.abs() < vy.abs() || vx.abs() < 300.
                    {
                        return;
                    }
                    if vx < 0. { obj.right() } else { obj.left() }
                }
            ));
            self.scroller.add_controller(swipe);
        }
    }
}

glib::wrapper! {
    pub struct LpComicReader(ObjectSubclass<imp::LpComicReader>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for LpComicReader {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl LpComicReader {
    /// Calls `f` when the reader is left
    pub fn connect_closed(&self, f: impl Fn() + 'static) {
        self.imp().closed.replace(Some(Box::new(f)));
    }

    /// The comic at `path`, where it was left; the next of `series`, called
    /// `name`, opens after its last page
    pub fn open(&self, path: &Path, name: &str, series: Vec<PathBuf>) {
        let imp = self.imp();
        let generation = imp.generation.fetch_add(1, Ordering::SeqCst) + 1;
        imp.path.replace(Some(path.to_path_buf()));
        imp.series.replace(series);
        imp.files.replace(Vec::new());
        imp.sizes.replace(Vec::new());
        imp.textures.borrow_mut().clear();
        imp.loading.borrow_mut().clear();
        imp.broken.borrow_mut().clear();
        imp.pending_scroll.set(None);
        // Until it is known: turning pages changes nothing for the last book
        imp.progress.set(Progress::default());
        imp.window_title.set_title(&comic::title(path));
        imp.window_title.set_subtitle("");
        self.fill_books(name);
        self.show_bars();
        imp.spinner.set_visible(true);
        imp.message.set_visible(false);
        if let Some(page) = imp.page.borrow().as_ref() {
            page.set_pages(Vec::new(), Vec::new());
            page.imp().zoom.set(1.);
        }
        while let Some(child) = imp.strip.first_child() {
            imp.strip.remove(&child);
        }
        self.grab_focus();

        let source = path.to_path_buf();
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let read = source.clone();
                let found = gio::spawn_blocking(move || {
                    if crate::book::is_pdf(&read) {
                        let count = crate::pdf::Document::open(&read)?.pages();
                        if count == 0 {
                            return Err("This PDF has no pages".to_string());
                        }
                        return Ok(((0..count).map(|n| format!("{n}.jpg")).collect(), comic::Info::default()));
                    }
                    comic::pages(&read).map(|names| (names, comic::info(&read)))
                })
                .await
                .unwrap_or_else(|_| Err("Could not open the comic".into()));
                if obj.imp().generation.load(Ordering::SeqCst) != generation {
                    return;
                }
                match found {
                    Ok((names, info)) => obj.start(&source, names, &info, generation),
                    Err(err) => obj.failed(&err),
                }
            }
        ));
    }

    fn failed(&self, message: &str) {
        let imp = self.imp();
        imp.spinner.set_visible(false);
        imp.window_title.set_subtitle(message);
        self.toast(message);
    }

    fn toast(&self, text: &str) {
        if let Some(overlay) = self.root().and_then(|root| find_toast_overlay(root.upcast_ref())) {
            // Plain text, as titles may have an "&" in them
            overlay.add_toast(adw::Toast::builder().title(text).use_markup(false).timeout(3).build());
        }
    }

    fn start(&self, path: &Path, names: Vec<String>, info: &comic::Info, generation: u32) {
        let imp = self.imp();
        let count = names.len();
        let saved = comic::progress().get(path).copied();
        let opened = saved.filter(Progress::opened);
        let mut progress = opened.unwrap_or_else(|| comic::first_progress(path, &imp.series.borrow(), info));
        // Read before: from the start again, and it stays read
        progress.read = saved.is_some_and(|saved| saved.read);
        if progress.read {
            progress.page = 0;
        }
        // The first of its series, whose pages say how it is best read
        imp.first_time.set(opened.is_none() && progress.layout == Layout::Single);
        progress.pages = count;
        progress.page = progress.page.min(count.saturating_sub(1));
        imp.progress.set(progress);
        imp.files.replace(vec![None; count]);
        imp.sizes.replace(vec![None; count]);
        let set_state = |name: &str, value: &str| {
            if let Some(action) = imp.actions.lookup_action(name) {
                action.change_state(&value.to_variant());
            }
        };
        set_state("direction", if progress.right_to_left { "rtl" } else { "ltr" });
        set_state(
            "layout",
            match progress.layout {
                Layout::Single => "single",
                Layout::Double => "double",
                Layout::Vertical => "vertical",
            },
        );
        set_state("fit", if progress.fit_width { "width" } else { "page" });
        self.layout_changed();

        // Pages are unpacked on a thread, each shown as soon as it is out
        let (sender, receiver) = async_channel::unbounded::<(usize, PathBuf, Option<(f64, f64)>)>();
        // Each reader, in each running Blick, unpacks into a folder of its own
        let pid = std::process::id();
        let reader = std::sync::Arc::as_ptr(&imp.generation) as usize;
        let name = format!("{pid}-{reader}-{generation}");
        LIVE_PAGES.lock().unwrap_or_else(|err| err.into_inner()).insert(reader, name.clone());
        let dir = comic::pages_dir().join(&name);
        let source = path.to_path_buf();
        let alive = imp.generation.clone();
        let first = progress.page;
        std::thread::spawn(move || {
            // Pages of comics no reader shows any more go
            let live: Vec<String> =
                LIVE_PAGES.lock().unwrap_or_else(|err| err.into_inner()).values().cloned().collect();
            if let Ok(entries) = std::fs::read_dir(comic::pages_dir()) {
                for entry in entries.flatten() {
                    let other = entry.file_name().to_string_lossy().into_owned();
                    // Others are not named like ours, and go too
                    let owner = (other.split('-').count() == 3)
                        .then(|| other.split('-').next().and_then(|owner| owner.parse::<u32>().ok()))
                        .flatten();
                    let ours = owner == Some(pid);
                    let gone = owner.is_none_or(|owner| !Path::new(&format!("/proc/{owner}")).exists());
                    if (ours && !live.contains(&other)) || (!ours && gone) {
                        let _ = std::fs::remove_dir_all(entry.path());
                    }
                }
            }
            let still = || alive.load(Ordering::SeqCst) == generation;
            let done = |number: usize, target: PathBuf| {
                let size = gtk::gdk_pixbuf::Pixbuf::file_info(&target)
                    .map(|(_, width, height)| (f64::from(width.max(1)), f64::from(height.max(1))));
                sender.send_blocking((number, target, size)).is_ok() && still()
            };
            let result = if crate::book::is_pdf(&source) {
                draw_pdf(&source, names.len(), first, &dir, done)
            } else {
                comic::unpack(&source, &names, &dir, still, done)
            };
            if let Err(err) = result {
                tracing::warn!("Comic: {err}");
            }
        });
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                while let Ok((number, target, size)) = receiver.recv().await {
                    if obj.imp().generation.load(Ordering::SeqCst) != generation {
                        return;
                    }
                    obj.page_unpacked(number, target, size);
                }
                if obj.imp().generation.load(Ordering::SeqCst) == generation {
                    obj.unpacked();
                }
            }
        ));
    }

    /// Every page there is was unpacked: those missing are damaged
    fn unpacked(&self) {
        let imp = self.imp();
        let missing: Vec<usize> = (0..self.page_count()).filter(|n| imp.files.borrow()[*n].is_none()).collect();
        if missing.is_empty() {
            return;
        }
        imp.broken.borrow_mut().extend(missing);
        self.toast(&gettext("Part of the comic could not be read"));
        if let Some(target) = imp.pending_scroll.get() {
            self.scroll_strip_to(target);
        }
        self.show_current();
    }

    fn page_unpacked(&self, number: usize, target: PathBuf, size: Option<(f64, f64)>) {
        let imp = self.imp();
        if let Some(slot) = imp.files.borrow_mut().get_mut(number) {
            *slot = Some(target);
        }
        if let Some(slot) = imp.sizes.borrow_mut().get_mut(number) {
            *slot = size.or(Some(PAGE_GUESS));
        }
        if self.found_webtoon(number, size) {
            return;
        }
        let progress = imp.progress.get();
        if progress.layout == Layout::Vertical {
            if let Some(child) = self.strip_page(number) {
                child.set_pages(vec![self.size_of(number)], vec![imp.textures.borrow().get(&number).cloned()]);
            }
            // The pages above have their sizes now
            if let Some(target) = imp.pending_scroll.get()
                && imp.files.borrow().iter().take(target + 1).all(Option::is_some)
            {
                self.scroll_strip_to(target);
            }
            self.strip_scrolled();
        } else if self.spread(progress.page).contains(&number) || self.near(number) {
            self.show_current();
        }
    }

    /// Pages much taller than wide are a webtoon, read scrolling down:
    /// changes to that when the first page of a new comic is one
    fn found_webtoon(&self, number: usize, size: Option<(f64, f64)>) -> bool {
        let imp = self.imp();
        if number != 0
            || !imp.first_time.get()
            || imp.progress.get().layout == Layout::Vertical
            || !size.is_some_and(|(width, height)| height > width * 2.2)
        {
            return false;
        }
        if let Some(action) = imp.actions.lookup_action("layout") {
            action.change_state(&"vertical".to_variant());
        }
        self.update_progress(|p| p.layout = Layout::Vertical);
        self.layout_changed();
        true
    }

    fn size_of(&self, number: usize) -> (f64, f64) {
        self.imp().sizes.borrow().get(number).copied().flatten().unwrap_or(PAGE_GUESS)
    }

    fn page_count(&self) -> usize {
        self.imp().files.borrow().len()
    }

    /// Whether the page's spread is next to the shown one, so it is loaded early
    fn near(&self, number: usize) -> bool {
        let page = self.imp().progress.get().page;
        number + 4 >= page && number <= page + 4
    }

    /// The pages shown together with `page`, in reading order: the cover
    /// and wide pages alone, the others in pairs
    fn spread(&self, page: usize) -> Vec<usize> {
        let count = self.page_count();
        if count == 0 {
            return Vec::new();
        }
        let page = page.min(count - 1);
        if self.imp().progress.get().layout != Layout::Double {
            return vec![page];
        }
        let wide = |n: usize| {
            let (width, height) = self.size_of(n);
            width > height
        };
        let mut start = 0;
        loop {
            let pair = start > 0 && !wide(start) && start + 1 < count && !wide(start + 1);
            let end = if pair { start + 2 } else { start + 1 };
            if page < end {
                return (start..end).collect();
            }
            start = end;
        }
    }

    fn update_progress(&self, change: impl FnOnce(&mut Progress)) {
        let imp = self.imp();
        let mut progress = imp.progress.get();
        change(&mut progress);
        // Stays read, also when going back from the end
        progress.read |= progress.at_end();
        imp.progress.set(progress);
        if let Some(path) = imp.path.borrow().as_ref()
            && progress.pages > 0
        {
            comic::save_progress(path, progress);
        }
    }

    /// Shows the page where the reader is, and loads the ones around it
    fn show_current(&self) {
        let imp = self.imp();
        let progress = imp.progress.get();
        let count = self.page_count();
        if count == 0 {
            return;
        }
        let spread = self.spread(progress.page);
        let shown = match (spread.first(), spread.last()) {
            (Some(first), Some(last)) if first != last => format!("{}–{}", first + 1, last + 1),
            _ => (progress.page + 1).to_string(),
        };
        imp.window_title.set_subtitle(&if spread.len() > 1 {
            gettext_f("Pages {} of {}", [shown, count.to_string()])
        } else {
            gettext_f("Page {} of {}", [shown, count.to_string()])
        });
        let book = imp.series.borrow().iter().position(|book| Some(book) == imp.path.borrow().as_ref());
        if let Some(label) = book.and_then(|book| imp.book_states.borrow().get(book).cloned()) {
            label.set_label(&book_state(&progress));
        }
        if progress.layout == Layout::Vertical {
            let waits = imp.files.borrow().get(progress.page).is_none_or(Option::is_none);
            let broken = imp.broken.borrow().contains(&progress.page);
            imp.spinner.set_visible(waits && !broken);
            imp.message.set_visible(broken);
            return;
        }
        // Right to left: the later page on the left
        let mut drawn = spread.clone();
        if progress.right_to_left {
            drawn.reverse();
        }
        let sizes: Vec<(f64, f64)> = drawn.iter().map(|n| self.size_of(*n)).collect();
        let textures: Vec<Option<gdk::Texture>> = drawn.iter().map(|n| imp.textures.borrow().get(n).cloned()).collect();
        let broken = imp.broken.borrow().clone();
        let missing = drawn.iter().zip(&textures).any(|(n, texture)| texture.is_none() && !broken.contains(n));
        imp.spinner.set_visible(missing);
        imp.message.set_visible(!missing && textures.iter().all(Option::is_none));
        if let Some(page) = imp.page.borrow().as_ref() {
            page.imp().fit_width.set(progress.fit_width);
            page.set_pages(sizes, textures);
        }
        // This spread, then the next two and the one before
        let mut wanted = spread.clone();
        if let Some(last) = spread.last() {
            let next = self.spread(last + 1);
            if let Some(after) = next.last() {
                wanted.extend(self.spread(after + 1));
            }
            wanted.extend(next);
        }
        if let Some(first) = spread.first().filter(|first| **first > 0) {
            wanted.extend(self.spread(first - 1));
        }
        for number in &wanted {
            self.load(*number);
        }
        // Others are let go, so a long comic does not fill the memory
        imp.textures.borrow_mut().retain(|number, _| wanted.contains(number));
    }

    /// Reads page `number` into memory, then shows it if it is still wanted
    fn load(&self, number: usize) {
        let imp = self.imp();
        if imp.textures.borrow().contains_key(&number)
            || imp.loading.borrow().contains(&number)
            || imp.broken.borrow().contains(&number)
        {
            return;
        }
        let Some(file) = imp.files.borrow().get(number).cloned().flatten() else {
            return;
        };
        imp.loading.borrow_mut().insert(number);
        let generation = imp.generation.load(Ordering::SeqCst);
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let texture = load_page(file).await;
                let imp = obj.imp();
                if imp.generation.load(Ordering::SeqCst) != generation {
                    return;
                }
                imp.loading.borrow_mut().remove(&number);
                let Some(texture) = texture else {
                    imp.broken.borrow_mut().insert(number);
                    if obj.spread(imp.progress.get().page).contains(&number) {
                        obj.show_current();
                    }
                    return;
                };
                // Formats whose size was only a guess until now
                let (guess, real) = (obj.size_of(number), (f64::from(texture.width()), f64::from(texture.height())));
                if (guess.0 / guess.1 - real.0 / real.1).abs() > 0.01 {
                    if let Some(slot) = imp.sizes.borrow_mut().get_mut(number) {
                        *slot = Some(real);
                    }
                    if obj.found_webtoon(number, Some(real)) {
                        return;
                    }
                }
                let progress = imp.progress.get();
                if progress.layout == Layout::Vertical {
                    if obj.strip_wanted(number) {
                        imp.textures.borrow_mut().insert(number, texture.clone());
                        if let Some(child) = obj.strip_page(number) {
                            child.set_pages(vec![obj.size_of(number)], vec![Some(texture)]);
                        }
                    }
                    if number == progress.page {
                        imp.spinner.set_visible(false);
                    }
                } else if obj.near(number) {
                    imp.textures.borrow_mut().insert(number, texture);
                    if obj.spread(progress.page).contains(&number) {
                        obj.show_current();
                    }
                }
            }
        ));
    }

    /// Goes to `page`, its first one of a spread
    pub fn go_to(&self, page: usize) {
        let count = self.page_count();
        if count == 0 {
            return;
        }
        let page = page.min(count - 1);
        let imp = self.imp();
        if imp.progress.get().layout == Layout::Vertical {
            self.update_progress(|p| p.page = page);
            self.scroll_strip_to(page);
            self.show_current();
            return;
        }
        self.update_progress(|p| p.page = self.spread_page(page));
        self.show_current();
        self.scroll_to_start(true);
    }

    /// The page kept for the spread with `page`: its first, or the comic's
    /// last, so two pages at the end count as read
    fn spread_page(&self, page: usize) -> usize {
        let spread = self.spread(page);
        match (spread.first(), spread.last()) {
            (Some(_), Some(last)) if last + 1 == self.page_count() => *last,
            (Some(first), _) => *first,
            _ => page,
        }
    }

    /// Scrolls by `part` of the window's height; false at the end of the
    /// page, or of all pages in the strip
    fn scroll_by(&self, part: f64) -> bool {
        let adjustment = self.imp().scroller.vadjustment();
        let end = (adjustment.upper() - adjustment.page_size()).max(0.);
        let value = (adjustment.value() + adjustment.page_size() * part).clamp(0., end);
        if (value - adjustment.value()).abs() < 1. {
            return false;
        }
        adjustment.set_value(value);
        true
    }

    fn next(&self) {
        let imp = self.imp();
        let count = self.page_count();
        if count == 0 {
            return;
        }
        let progress = imp.progress.get();
        if progress.layout == Layout::Vertical {
            // Past the last page: the next book, as with single pages
            if !self.scroll_by(0.9) && imp.pending_scroll.get().is_none() && progress.page + 1 >= count {
                self.finished();
            }
            return;
        }
        let last = self.spread(progress.page).last().copied().unwrap_or(progress.page);
        if last + 1 >= count {
            self.finished();
            return;
        }
        self.go_to(last + 1);
    }

    fn previous(&self) {
        let imp = self.imp();
        let progress = imp.progress.get();
        if progress.layout == Layout::Vertical {
            self.scroll_by(-0.9);
            return;
        }
        let first = self.spread(progress.page).first().copied().unwrap_or(0);
        if first == 0 {
            return;
        }
        self.update_progress(|p| p.page = self.spread_page(first - 1));
        self.show_current();
        self.scroll_to_start(false);
    }

    /// Past the last page: the next comic of the series, if there is one
    fn finished(&self) {
        let imp = self.imp();
        let series = imp.series.borrow().clone();
        let current = imp.path.borrow().clone();
        let next = series
            .iter()
            .position(|book| Some(book) == current.as_ref())
            .and_then(|index| series.get(index + 1))
            .cloned();
        match next {
            Some(next) => {
                self.toast(&comic::title(&next));
                self.open(&next, &imp.series_label.label(), series);
            }
            // The last page stays: nothing to say
            None => {}
        }
    }

    fn left(&self) {
        if self.imp().progress.get().right_to_left { self.next() } else { self.previous() }
    }

    fn right(&self) {
        if self.imp().progress.get().right_to_left { self.previous() } else { self.next() }
    }

    /// A new page starts at its top, on the side read first; going back,
    /// at its bottom
    fn scroll_to_start(&self, forward: bool) {
        let imp = self.imp();
        let right_to_left = imp.progress.get().right_to_left;
        let scroller = imp.scroller.clone();
        glib::idle_add_local_once(move || {
            let vertical = scroller.vadjustment();
            vertical.set_value(if forward { 0. } else { vertical.upper() });
            let horizontal = scroller.hadjustment();
            horizontal.set_value(if right_to_left { horizontal.upper() } else { 0. });
        });
    }

    fn layout_changed(&self) {
        let two = self.imp().progress.get().layout == Layout::Double;
        if self.imp().two_pages.is_active() != two {
            self.imp().two_pages.set_active(two);
        }
        let imp = self.imp();
        let progress = imp.progress.get();
        imp.textures.borrow_mut().clear();
        imp.loading.borrow_mut().clear();
        if progress.layout == Layout::Vertical {
            imp.scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
            while let Some(child) = imp.strip.first_child() {
                imp.strip.remove(&child);
            }
            for number in 0..self.page_count() {
                let child = LpComicPage::new(true);
                child.set_pages(vec![self.size_of(number)], vec![None]);
                imp.strip.append(&child);
            }
            imp.scroller.set_child(Some(&imp.strip_clamp));
            let target = progress.page;
            // Pages above keep their size only once they are unpacked
            let unpacked = imp.files.borrow().iter().take(target + 1).all(Option::is_some);
            if unpacked {
                self.scroll_strip_to(target);
            } else {
                imp.pending_scroll.set(Some(target));
            }
        } else {
            imp.scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
            while let Some(child) = imp.strip.first_child() {
                imp.strip.remove(&child);
            }
            imp.scroller.set_child(imp.page.borrow().as_ref());
            self.viewport_changed();
        }
        self.show_current();
    }

    fn strip_page(&self, number: usize) -> Option<LpComicPage> {
        let mut child = self.imp().strip.first_child();
        for _ in 0..number {
            child = child?.next_sibling();
        }
        child.and_downcast()
    }

    /// Whether page `number` of the strip is on screen or close to it
    fn strip_wanted(&self, number: usize) -> bool {
        let imp = self.imp();
        let Some(child) = self.strip_page(number) else { return false };
        // Not laid out yet, all of them would seem to be at the top
        let Some(bounds) = child.compute_bounds(&imp.strip).filter(|bounds| bounds.height() > 0.) else { return false };
        let adjustment = imp.scroller.vadjustment();
        let (top, height) = (adjustment.value() as f32, adjustment.page_size() as f32);
        bounds.y() + bounds.height() >= top - height && bounds.y() <= top + 2. * height
    }

    /// Loads the pages near the screen in the strip, lets go of the others,
    /// and keeps the page at the top as where the reader is
    fn strip_scrolled(&self) {
        let imp = self.imp();
        if imp.progress.get().layout != Layout::Vertical || imp.pending_scroll.get().is_some() {
            return;
        }
        let adjustment = imp.scroller.vadjustment();
        let reading_line = (adjustment.value() + adjustment.page_size() * 0.3) as f32;
        let mut current = None;
        let mut number = 0;
        let mut child = imp.strip.first_child();
        while let Some(widget) = child {
            let page = widget.clone().downcast::<LpComicPage>().ok();
            if let (Some(page), Some(bounds)) = (page, widget.compute_bounds(&imp.strip)) {
                if bounds.y() <= reading_line && bounds.y() + bounds.height() > reading_line {
                    current = Some(number);
                }
                if self.strip_wanted(number) {
                    self.load(number);
                } else if imp.textures.borrow_mut().remove(&number).is_some() {
                    page.set_pages(vec![self.size_of(number)], vec![None]);
                }
            }
            number += 1;
            child = widget.next_sibling();
        }
        // At the bottom it is the last page, however short that is
        let bottom = adjustment.page_size() > 0. && adjustment.value() + adjustment.page_size() >= adjustment.upper() - 2.;
        let whole = imp.files.borrow().iter().enumerate().all(|(n, file)| file.is_some() || imp.broken.borrow().contains(&n));
        if bottom && whole && current.is_some() {
            current = Some(number - 1);
        }
        if let Some(current) = current
            && current != imp.progress.get().page
        {
            self.update_progress(|p| p.page = current);
            self.show_current();
        }
    }

    /// Scrolls the strip to `page` as soon as it is laid out; until then the
    /// pages on screen are not where the reader is
    fn scroll_strip_to(&self, page: usize) {
        let imp = self.imp();
        imp.pending_scroll.set(Some(page));
        let generation = imp.generation.load(Ordering::SeqCst);
        self.add_tick_callback(move |obj, _| {
            let imp = obj.imp();
            // Another page or comic was asked for meanwhile
            if imp.pending_scroll.get() != Some(page)
                || imp.generation.load(Ordering::SeqCst) != generation
                || imp.progress.get().layout != Layout::Vertical
            {
                return glib::ControlFlow::Break;
            }
            let Some(bounds) = obj
                .strip_page(page)
                .and_then(|child| child.compute_bounds(&imp.strip))
                .filter(|bounds| bounds.height() > 0.)
            else {
                return glib::ControlFlow::Continue;
            };
            imp.pending_scroll.set(None);
            imp.scroller.vadjustment().set_value(f64::from(bounds.y()));
            obj.strip_scrolled();
            glib::ControlFlow::Break
        });
    }

    /// Looks at which pages of the strip show once its new layout is done
    fn queue_strip_check(&self) {
        let imp = self.imp();
        if imp.progress.get().layout != Layout::Vertical || imp.strip_check.replace(true) {
            return;
        }
        glib::idle_add_local_once(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            move || {
                obj.imp().strip_check.set(false);
                obj.strip_scrolled();
            }
        ));
    }

    fn viewport_changed(&self) {
        let imp = self.imp();
        let size = (imp.scroller.hadjustment().page_size(), imp.scroller.vadjustment().page_size());
        if let Some(page) = imp.page.borrow().as_ref()
            && page.imp().viewport.get() != size
        {
            page.imp().viewport.set(size);
            page.queue_resize();
        }
    }

    /// Zooms the page to `zoom`, keeping the point at `center` in place
    fn set_zoom(&self, zoom: f64, center: Option<(f64, f64)>) {
        let imp = self.imp();
        let Some(page) = imp.page.borrow().clone() else { return };
        let zoom = zoom.clamp(1., MAX_ZOOM);
        let old = page.imp().zoom.get();
        if (zoom - old).abs() < 0.001 {
            return;
        }
        let (x, y) = center.unwrap_or_else(|| {
            (imp.scroller.hadjustment().page_size() / 2., imp.scroller.vadjustment().page_size() / 2.)
        });
        let (h, v) = (imp.scroller.hadjustment(), imp.scroller.vadjustment());
        let (width, height) = (h.upper().max(1.), v.upper().max(1.));
        imp.anchor.set(Some(((h.value() + x) / width, (v.value() + y) / height, x, y)));
        page.imp().zoom.set(zoom);
        page.queue_resize();
    }

    fn apply_anchor(&self) {
        let imp = self.imp();
        let Some((fx, fy, x, y)) = imp.anchor.take() else { return };
        let (h, v) = (imp.scroller.hadjustment(), imp.scroller.vadjustment());
        h.set_value(fx * h.upper() - x);
        v.set_value(fy * v.upper() - y);
        self.viewport_changed();
    }

    fn scrolled(&self, controller: &gtk::EventControllerScroll, dx: f64, dy: f64) -> glib::Propagation {
        let imp = self.imp();
        let progress = imp.progress.get();
        let state = controller.current_event_state();
        if state.contains(gdk::ModifierType::CONTROL_MASK) && progress.layout != Layout::Vertical {
            let zoom = imp.page.borrow().as_ref().map_or(1., |page| page.imp().zoom.get());
            let factor = if dy < 0. { 1.15 } else { 1. / 1.15 };
            self.set_zoom(zoom * factor, Some(imp.pointer.get()));
            return glib::Propagation::Stop;
        }
        if progress.layout == Layout::Vertical {
            return glib::Propagation::Proceed;
        }
        let (h, v) = (imp.scroller.hadjustment(), imp.scroller.vadjustment());
        let at_bottom = v.value() + v.page_size() >= v.upper() - 1.;
        let at_top = v.value() <= 1.;
        let at_right = h.value() + h.page_size() >= h.upper() - 1.;
        let at_left = h.value() <= 1.;
        // Moves inside a page larger than the window first
        let vertical = dy.abs() >= dx.abs();
        let inside = if vertical { (dy > 0. && !at_bottom) || (dy < 0. && !at_top) } else { (dx > 0. && !at_right) || (dx < 0. && !at_left) };
        if inside {
            imp.scroll_sum.set(0.);
            return glib::Propagation::Proceed;
        }
        // One page a gesture: a touchpad's fling does not run through many
        if imp.turned_at.get().is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(350)) {
            return glib::Propagation::Stop;
        }
        let step = if controller.unit() == gdk::ScrollUnit::Wheel { 1. } else { 60. };
        let delta = if vertical { dy } else { dx };
        let sum = imp.scroll_sum.get() + delta;
        if sum.abs() < step {
            imp.scroll_sum.set(sum);
            return glib::Propagation::Stop;
        }
        imp.scroll_sum.set(0.);
        imp.turned_at.set(Some(std::time::Instant::now()));
        if vertical {
            if sum > 0. { self.next() } else { self.previous() }
        } else if sum > 0. {
            self.right()
        } else {
            self.left()
        }
        glib::Propagation::Stop
    }

    fn key_pressed(&self, key: gdk::Key, state: gdk::ModifierType) -> glib::Propagation {
        let imp = self.imp();
        // Such as Alt and Left, to go back
        if state.contains(gdk::ModifierType::ALT_MASK) {
            return glib::Propagation::Proceed;
        }
        // Keys move through the list of books, and press the bar's buttons,
        // when those have the focus
        let focus = self.root().and_then(|root| root.focus());
        let in_books = focus.as_ref().is_some_and(|focus| focus.is_ancestor(&imp.books));
        // Typing a page number to go to
        if focus.as_ref().is_some_and(|focus| focus.is_ancestor(&imp.page_button)) {
            return glib::Propagation::Proceed;
        }
        let on_button = focus.is_some_and(|focus| focus.is::<gtk::Button>());
        if (in_books && !matches!(key, gdk::Key::Escape | gdk::Key::F11)) || (on_button && key == gdk::Key::space) {
            return glib::Propagation::Proceed;
        }
        let control = state.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
        let vertical = imp.progress.get().layout == Layout::Vertical;
        let zoom = imp.page.borrow().as_ref().map_or(1., |page| page.imp().zoom.get());
        match key {
            gdk::Key::Left | gdk::Key::KP_Left => self.left(),
            gdk::Key::Right | gdk::Key::KP_Right => self.right(),
            // Down a page larger than the window first, then to the next
            gdk::Key::space if shift => self.page_up(0.9),
            gdk::Key::Page_Down | gdk::Key::KP_Page_Down | gdk::Key::space => self.page_down(0.9),
            gdk::Key::Page_Up | gdk::Key::KP_Page_Up => self.page_up(0.9),
            gdk::Key::BackSpace => self.previous(),
            gdk::Key::Home | gdk::Key::KP_Home => self.go_to(0),
            // Go to Page, as in GNOME's document viewer
            gdk::Key::l | gdk::Key::L if control => {
                self.show_bars();
                imp.page_button.popup();
            }
            gdk::Key::End | gdk::Key::KP_End => self.go_to(self.page_count().saturating_sub(1)),
            gdk::Key::Down | gdk::Key::KP_Down => self.page_down(0.2),
            gdk::Key::Up | gdk::Key::KP_Up => self.page_up(0.2),
            gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add if control && !vertical => {
                self.set_zoom(zoom * 1.25, None)
            }
            gdk::Key::minus | gdk::Key::KP_Subtract if control && !vertical => self.set_zoom(zoom / 1.25, None),
            gdk::Key::_0 | gdk::Key::KP_0 if control => self.set_zoom(1., None),
            gdk::Key::F11 => self.toggle_fullscreen(),
            gdk::Key::Escape => {
                if self.root().and_downcast::<gtk::Window>().is_some_and(|w| w.is_fullscreen()) {
                    self.toggle_fullscreen();
                } else {
                    self.close();
                }
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }

    /// Down by `part` of the window's height, or to the next page
    fn page_down(&self, part: f64) {
        if !self.scroll_by(part) {
            self.next();
        }
    }

    /// Up by `part` of the window's height, or to the page before
    fn page_up(&self, part: f64) {
        if !self.scroll_by(-part) {
            self.previous();
        }
    }

    fn toggle_bars(&self) {
        if self.imp().top_bar.reveals_child() { self.set_bars(false) } else { self.show_bars() }
    }

    fn set_bars(&self, shown: bool) {
        let imp = self.imp();
        imp.top_bar.set_reveal_child(shown);
        self.set_cursor_from_name(if shown { None } else { Some("none") });
    }

    /// Shows the bars, and hides them again once the pointer rests away
    /// from them for a few seconds
    fn show_bars(&self) {
        let imp = self.imp();
        if !imp.top_bar.reveals_child() {
            self.set_bars(true);
        }
        if let Some(source) = imp.hide_timeout.take() {
            source.remove();
        }
        let source = glib::timeout_add_seconds_local_once(
            3,
            glib::clone!(
                #[weak(rename_to = obj)]
                self,
                move || {
                    let imp = obj.imp();
                    imp.hide_timeout.take();
                    // Not while a menu is open or the pointer is on a bar
                    let over_bar = imp.header.state_flags().contains(gtk::StateFlags::PRELIGHT)
                        || imp.page_button.is_active();
                    if over_bar || imp.split.shows_sidebar() {
                        obj.show_bars();
                    } else {
                        obj.set_bars(false);
                    }
                }
            ),
        );
        imp.hide_timeout.replace(Some(source));
    }

    fn toggle_fullscreen(&self) {
        if let Some(window) = self.root().and_downcast::<gtk::Window>() {
            if window.is_fullscreen() { window.unfullscreen() } else { window.fullscreen() }
        }
    }

    /// Full screen shows only the pages; a click in the middle brings the
    /// bars over them
    fn fullscreen_changed(&self) {
        if self.is_mapped() {
            self.show_bars();
        }
    }

    /// Reading direction, page layout and size, in a dialog
    fn show_settings(&self) {
        let progress = self.imp().progress.get();
        let group = adw::PreferencesGroup::new();
        let row = |title: String, choices: &[String], selected: u32, action: &'static str, values: &'static [&'static str]| {
            let choices: Vec<&str> = choices.iter().map(String::as_str).collect();
            let combo = adw::ComboRow::new();
            combo.set_title(&title);
            combo.set_model(Some(&gtk::StringList::new(&choices)));
            combo.set_selected(selected);
            combo.connect_selected_notify(glib::clone!(
                #[weak(rename_to = obj)]
                self,
                move |combo| {
                    if let Some(value) = values.get(combo.selected() as usize) {
                        let _ = obj.activate_action(action, Some(&value.to_variant()));
                    }
                }
            ));
            group.add(&combo);
            combo
        };
        let direction = row(
            gettext("Reading Direction"),
            &[gettext("Left to Right"), gettext("Right to Left")],
            u32::from(progress.right_to_left),
            "reader.direction",
            &["ltr", "rtl"],
        );
        let layout = row(
            gettext("Page Layout"),
            &[gettext("Single Page"), gettext("Two Pages"), gettext("Continuous Scroll")],
            match progress.layout {
                Layout::Single => 0,
                Layout::Double => 1,
                Layout::Vertical => 2,
            },
            "reader.layout",
            &["single", "double", "vertical"],
        );
        let size = row(
            gettext("Size"),
            &[gettext("Fit Page"), gettext("Fit Width")],
            u32::from(progress.fit_width),
            "reader.fit",
            &["page", "width"],
        );
        // Scrolling through all pages has one direction and one size
        let update = move |layout: &adw::ComboRow| {
            direction.set_sensitive(layout.selected() != 2);
            size.set_sensitive(layout.selected() != 2);
        };
        update(&layout);
        layout.connect_selected_notify(update);
        let page = adw::PreferencesPage::new();
        page.add(&group);
        let dialog = adw::PreferencesDialog::new();
        dialog.set_title(&gettext("Reader Settings"));
        dialog.set_search_enabled(false);
        dialog.set_content_width(420);
        dialog.add(&page);
        dialog.present(Some(self));
    }

    /// The books of the series called `name` in the side panel, the open one
    /// chosen
    fn fill_books(&self, name: &str) {
        let imp = self.imp();
        imp.books.remove_all();
        let series = imp.series.borrow().clone();
        let current = imp.path.borrow().clone();
        let progress = comic::progress();
        let several = series.len() > 1;
        imp.panel_button.set_visible(several);
        if !several {
            imp.split.set_show_sidebar(false);
        }
        imp.series_label.set_label(name);
        imp.series_label.set_visible(several);
        let mut states = Vec::new();
        for book in &series {
            let title = gtk::Label::new(Some(&comic::title(book)));
            title.set_xalign(0.);
            title.set_hexpand(true);
            title.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            title.set_tooltip_text(Some(&title.label()));
            let p = progress.get(book).copied().unwrap_or_default();
            let state = gtk::Label::new(Some(&book_state(&p)));
            state.add_css_class("dimmed");
            state.add_css_class("numeric");
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            line.set_margin_top(6);
            line.set_margin_bottom(6);
            line.append(&title);
            line.append(&state);
            states.push(state);
            // Read books fade, as in a list of chapters
            if p.finished() {
                line.set_opacity(0.55);
            }
            let row = gtk::ListBoxRow::new();
            row.set_child(Some(&line));
            imp.books.append(&row);
            if current.as_ref() == Some(book) {
                imp.books.select_row(Some(&row));
            }
        }
        imp.book_states.replace(states);
    }

    /// Deletes the unpacked pages of the comic shown last
    fn forget_pages(&self) {
        let reader = Arc::as_ptr(&self.imp().generation) as usize;
        let name = LIVE_PAGES.lock().unwrap_or_else(|err| err.into_inner()).remove(&reader);
        if let Some(name) = name {
            std::thread::spawn(move || {
                let _ = std::fs::remove_dir_all(comic::pages_dir().join(name));
            });
        }
    }

    /// Leaves the reader, keeping where it was
    pub fn close(&self) {
        let imp = self.imp();
        imp.generation.fetch_add(1, Ordering::SeqCst);
        imp.files.replace(Vec::new());
        imp.textures.borrow_mut().clear();
        self.forget_pages();
        if let Some(page) = imp.page.borrow().as_ref() {
            page.set_pages(Vec::new(), Vec::new());
        }
        while let Some(child) = imp.strip.first_child() {
            imp.strip.remove(&child);
        }
        if let Some(window) = self.root().and_downcast::<gtk::Window>()
            && window.is_fullscreen()
        {
            window.unfullscreen();
        }
        if let Some(source) = imp.hide_timeout.take() {
            source.remove();
        }
        self.set_bars(true);
        imp.split.set_show_sidebar(false);
        if let Some(f) = imp.closed.borrow().as_ref() {
            f();
        }
    }
}

/// How far a book of the list was read, as "3 / 14"; nothing before it is
/// begun and once it is read
fn book_state(progress: &Progress) -> String {
    if progress.begun() { format!("{} / {}", progress.page + 1, progress.pages) } else { String::new() }
}

/// The first toast overlay in `widget`, for messages
fn find_toast_overlay(widget: &gtk::Widget) -> Option<adw::ToastOverlay> {
    if let Some(overlay) = widget.downcast_ref::<adw::ToastOverlay>() {
        return Some(overlay.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = find_toast_overlay(&current) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}

/// A page from its unpacked file: JPEG and PNG by GTK, the rest by glycin
async fn load_page(file: PathBuf) -> Option<gdk::Texture> {
    let extension = file.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
    if matches!(extension.as_str(), "jpg" | "jpeg" | "png" | "tif" | "tiff") {
        let source = file.clone();
        let texture = gio::spawn_blocking(move || gdk::Texture::from_filename(&source).ok())
            .await
            .ok()
            .flatten();
        if texture.is_some() {
            return texture;
        }
    }
    let mut image = glycin::Loader::new(gio::File::for_path(&file)).load().await.ok()?;
    Some(image.next_frame().await.ok()?.texture())
}

/// Draws the pages of the PDF at `path` into `dir`: the one it is opened at
/// and those after it, then the ones before. Runs on a thread; stops when
/// `done` returns false.
fn draw_pdf(
    path: &Path,
    count: usize,
    first: usize,
    dir: &Path,
    done: impl Fn(usize, PathBuf) -> bool,
) -> Result<(), String> {
    /// Sharp on a large screen, also at the width of the window
    const LONGEST: f64 = 2200.;
    std::fs::create_dir_all(dir).map_err(|err| err.to_string())?;
    let document = crate::pdf::Document::open(path)?;
    for number in (first..count).chain((0..first).rev()) {
        let Some(jpeg) = document.page(number, LONGEST) else {
            continue;
        };
        let target = dir.join(format!("{number}.jpg"));
        std::fs::write(&target, jpeg).map_err(|err| err.to_string())?;
        if !done(number, target) {
            break;
        }
    }
    Ok(())
}
