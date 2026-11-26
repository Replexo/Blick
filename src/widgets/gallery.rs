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

//! The gallery: photos and videos of the Pictures and Videos folders
//!
//! A sidebar picks the library, videos, screenshots or one folder. The
//! library shows as years, months or all photos, newest first, grouped by
//! month, with a date scroller along the right edge.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use shumate::prelude::*;
use adw::subclass::prelude::*;
use chrono::Datelike;

use crate::deps::*;
use crate::library::{self, Item};
use crate::util::gettext::*;

/// Tile sizes for the zoom buttons
const TILE_SIZES: [i32; 4] = [96, 136, 184, 248];
/// Space between tiles
const TILE_GAP: i32 = 3;
/// Thumbnails loaded at the same time
fn parallel_thumbnails() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 4))
}

#[derive(Debug, Clone, PartialEq)]
enum Source {
    Library,
    Favorites,
    Videos,
    Screenshots(PathBuf),
    Albums,
    Album(PathBuf),
    /// A camera, phone or memory card
    Device(PathBuf),
    Map,
    Places,
    /// Photos taken in one square of `cell` degrees
    Area { row: i64, column: i64, cell: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum View {
    Years,
    Months,
    All,
}

/// One row of the all-photos list
#[derive(Debug, Clone)]
enum Row {
    Month { title: String, count: usize, year: i32 },
    Tiles(Vec<Item>),
}

/// Year and month of a library date
fn year_month(date: i64) -> (i32, u32) {
    chrono::DateTime::from_timestamp(date, 0)
        .map(|date| (date.year(), date.month()))
        .unwrap_or((1970, 1))
}

fn month_title(year: i32, month: u32) -> String {
    glib::DateTime::from_utc(year, month as i32, 1, 0, 0, 0.)
        .ok()
        .and_then(|date| date.format("%B %Y").ok())
        .map(|title| title.to_string())
        .unwrap_or_else(|| format!("{month}/{year}"))
}

/// Called with the path of a clicked photo or video
type OpenCallback = Box<dyn Fn(&Path)>;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct LpGallery {
        pub(super) items: RefCell<Rc<Vec<Item>>>,
        pub(super) source: RefCell<Option<Source>>,
        pub(super) view: Cell<Option<View>>,
        pub(super) zoom: Cell<usize>,
        pub(super) columns: Cell<usize>,
        /// Tile size, so a row fills the width
        pub(super) tile_px: Cell<i32>,
        pub(super) scanning: Cell<bool>,

        pub(super) split: adw::OverlaySplitView,
        /// The grid, or a photo or video opened from it
        pub(super) pages: gtk::Stack,
        pub(super) viewer: adw::Bin,
        pub(super) sidebar: gtk::ListBox,
        pub(super) sources: RefCell<Vec<Source>>,
        pub(super) switcher: adw::ToggleGroup,
        pub(super) stack: gtk::Stack,
        pub(super) years: gtk::FlowBox,
        pub(super) months: gtk::FlowBox,
        pub(super) rows: RefCell<Option<gio::ListStore>>,
        pub(super) list: RefCell<Option<gtk::ListView>>,
        pub(super) scroller: gtk::Box,

        pub(super) albums: gtk::FlowBox,
        pub(super) title_stack: gtk::Stack,
        pub(super) page_title: gtk::Label,
        pub(super) zoom_box: gtk::Box,
        pub(super) new_album_button: gtk::Button,
        pub(super) search_bar: gtk::SearchBar,
        pub(super) search: gtk::SearchEntry,

        /// Selection, started with a long press or the select button
        pub(super) select_button: gtk::ToggleButton,
        pub(super) search_button: gtk::ToggleButton,
        pub(super) select_all_button: gtk::Button,
        pub(super) actions: RefCell<Option<gio::SimpleActionGroup>>,
        pub(super) selection: RefCell<HashSet<PathBuf>>,
        pub(super) selection_bar: gtk::Revealer,
        pub(super) selection_title: gtk::Label,
        /// Dragging after a long press selects what the pointer passes
        pub(super) drag_selecting: Cell<bool>,

        pub(super) device_items: RefCell<HashMap<PathBuf, Vec<Item>>>,
        pub(super) favorites: RefCell<HashSet<PathBuf>>,

        /// Made when the map is first shown
        pub(super) map: RefCell<Option<(shumate::SimpleMap, shumate::MarkerLayer)>>,
        pub(super) map_zoom: Cell<i32>,
        pub(super) places: gtk::FlowBox,
        pub(super) volumes: RefCell<Option<gio::VolumeMonitor>>,

        pub(super) thumbnails: Rc<Thumbnails>,
        pub(super) open: RefCell<Option<OpenCallback>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LpGallery {
        const NAME: &'static str = "LpGallery";
        type Type = super::LpGallery;
        type ParentType = adw::Bin;
    }

    impl std::fmt::Debug for LpGallery {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("LpGallery").finish_non_exhaustive()
        }
    }

    impl ObjectImpl for LpGallery {
        fn constructed(&self) {
            self.parent_constructed();
            self.zoom.set(1);
            self.favorites.replace(library::favorites());
            self.build();
        }
    }

    impl WidgetImpl for LpGallery {}
    impl BinImpl for LpGallery {}

    impl LpGallery {
        fn build(&self) {
            let obj = self.obj();
            obj.add_css_class("gallery");

            // Sidebar
            self.sidebar.add_css_class("navigation-sidebar");
            // A click changes the entry; the highlight stays on the shown
            // entry, also when focus moves
            self.sidebar.connect_row_activated(glib::clone!(
                #[weak]
                obj,
                move |_, row| {
                    let imp = obj.imp();
                    let source = imp.sources.borrow().get(row.index() as usize).cloned();
                    if let Some(source) = source {
                        obj.show_grid();
                        imp.show_source(source);
                        // GTK selected the row before the source changed,
                        // and the selection handler put it back
                        imp.sidebar.select_row(Some(row));
                    }
                }
            ));
            self.sidebar.connect_row_selected(glib::clone!(
                #[weak]
                obj,
                move |sidebar, row| {
                    let imp = obj.imp();
                    let current = imp.source.borrow().clone();
                    let index = imp.sources.borrow().iter().position(|source| Some(source) == current.as_ref());
                    if let Some(index) = index
                        && row.map(|row| row.index() as usize) != Some(index)
                        && let Some(row) = sidebar.row_at_index(index as i32)
                    {
                        sidebar.select_row(Some(&row));
                    }
                }
            ));
            // An album dropped on the sidebar is pinned there
            let drop = gtk::DropTarget::new(String::static_type(), gdk::DragAction::COPY);
            drop.connect_drop(glib::clone!(
                #[weak]
                obj,
                #[upgrade_or]
                false,
                move |_, value, _, _| {
                    let Ok(path) = value.get::<String>() else {
                        return false;
                    };
                    obj.imp().pin(&path, true);
                    true
                }
            ));
            self.sidebar.add_controller(drop);

            // Cameras, phones and memory cards come and go
            let volumes = gio::VolumeMonitor::get();
            for signal in ["mount-added", "mount-removed", "mount-changed"] {
                volumes.connect_local(
                    signal,
                    false,
                    glib::clone!(
                        #[weak]
                        obj,
                        #[upgrade_or]
                        None,
                        move |_| {
                            obj.imp().fill_sidebar();
                            None
                        }
                    ),
                );
            }
            self.volumes.replace(Some(volumes));

            let sidebar_scroll = gtk::ScrolledWindow::new();
            sidebar_scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
            sidebar_scroll.set_child(Some(&self.sidebar));
            let sidebar_header = adw::HeaderBar::new();
            sidebar_header.pack_start(&self.search_button);
            sidebar_header.set_title_widget(Some(&adw::WindowTitle::new("Blick", "")));
            let sidebar_view = adw::ToolbarView::new();
            sidebar_view.add_top_bar(&sidebar_header);
            sidebar_view.set_content(Some(&sidebar_scroll));

            // Years, months or all photos
            for (name, label) in [
                ("years", gettext("Years")),
                ("months", gettext("Months")),
                ("all", gettext("All Photos")),
            ] {
                let toggle = adw::Toggle::new();
                toggle.set_name(Some(name));
                toggle.set_label(Some(&label));
                self.switcher.add(toggle);
            }
            self.switcher.set_active_name(Some("all"));
            self.switcher.connect_active_name_notify(glib::clone!(
                #[weak]
                obj,
                move |switcher| {
                    let view = match switcher.active_name().as_deref() {
                        Some("years") => View::Years,
                        Some("months") => View::Months,
                        _ => View::All,
                    };
                    obj.imp().view.set(Some(view));
                    obj.imp().show_view();
                }
            ));
            self.view.set(Some(View::All));

            let zoom_out = gtk::Button::from_icon_name("minus-large-symbolic");
            zoom_out.set_tooltip_text(Some(&gettext("Smaller Thumbnails")));
            zoom_out.connect_clicked(glib::clone!(
                #[weak]
                obj,
                move |_| obj.imp().change_zoom(-1)
            ));
            let zoom_in = gtk::Button::from_icon_name("plus-large-symbolic");
            zoom_in.set_tooltip_text(Some(&gettext("Larger Thumbnails")));
            zoom_in.connect_clicked(glib::clone!(
                #[weak]
                obj,
                move |_| obj.imp().change_zoom(1)
            ));
            let zoom = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            zoom.add_css_class("linked");
            zoom.append(&zoom_out);
            zoom.append(&zoom_in);

            let menu = gio::Menu::new();
            let section = gio::Menu::new();
            section.append(Some(&gettext("_Open…")), Some("win.open"));
            section.append(Some(&gettext("_New Window")), Some("app.new-window"));
            menu.append_section(None, &section);
            let section = gio::Menu::new();
            section.append(Some(&gettext("_Preferences")), Some("app.preferences"));
            section.append(Some(&gettext("_Keyboard Shortcuts")), Some("app.shortcuts"));
            section.append(Some(&gettext("_About Blick")), Some("win.about"));
            menu.append_section(None, &section);
            let menu_button = gtk::MenuButton::new();
            menu_button.set_icon_name("glance-more-symbolic");
            menu_button.set_menu_model(Some(&menu));
            menu_button.set_primary(true);
            menu_button.set_tooltip_text(Some(&gettext("Main Menu")));

            let sidebar_toggle = gtk::ToggleButton::new();
            sidebar_toggle.set_icon_name("glance-sidebar-symbolic");
            sidebar_toggle.set_tooltip_text(Some(&gettext("Show Sidebar")));

            let sort_section = gio::Menu::new();
            sort_section.append(Some(&gettext("_Newest First")), Some("gallery.sort::newest"));
            sort_section.append(Some(&gettext("_Oldest First")), Some("gallery.sort::oldest"));
            let sort_button = gtk::MenuButton::new();
            sort_button.set_icon_name("glance-sort-symbolic");
            sort_button.set_tooltip_text(Some(&gettext("Sort")));
            sort_button.set_menu_model(Some(&sort_section));
            self.install_actions();
            // Escape ends selecting
            let escape = gtk::EventControllerKey::new();
            escape.connect_key_pressed(glib::clone!(
                #[weak]
                obj,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |_, key, _, _| {
                    let imp = obj.imp();
                    if key == gdk::Key::Escape && imp.select_button.is_active() {
                        imp.leave_selection();
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                }
            ));
            obj.add_controller(escape);

            let search_button = &self.search_button;
            search_button.set_icon_name("glance-search-symbolic");
            search_button.set_tooltip_text(Some(&gettext("Search")));
            // Searching shows the grid, also from an open photo
            search_button.connect_toggled(glib::clone!(
                #[weak]
                obj,
                move |button| {
                    if button.is_active() {
                        obj.show_grid();
                    }
                }
            ));
            search_button
                .bind_property("active", &self.search_bar, "search-mode-enabled")
                .sync_create()
                .bidirectional()
                .build();
            self.search_bar.set_child(Some(&self.search));
            self.search_bar.connect_entry(&self.search);
            self.search_bar.set_key_capture_widget(Some(&*obj));
            self.search.set_hexpand(true);
            self.search.set_max_width_chars(40);
            self.search.set_placeholder_text(Some(&gettext("Search names, albums and dates")));
            self.search.connect_search_changed(glib::clone!(
                #[weak]
                obj,
                move |_| obj.imp().refresh()
            ));

            // A check in a circle, as on phones
            self.select_button.set_icon_name("glance-check-circle-symbolic");
            self.select_button.set_tooltip_text(Some(&gettext("Select")));
            self.select_button.connect_toggled(glib::clone!(
                #[weak]
                obj,
                move |button| {
                    button.set_tooltip_text(Some(&if button.is_active() {
                        gettext("Cancel")
                    } else {
                        gettext("Select")
                    }));
                    if button.is_active() {
                        obj.imp().enter_selection();
                    } else {
                        obj.imp().leave_selection();
                    }
                }
            ));

            self.new_album_button.set_icon_name("glance-add-symbolic");
            self.new_album_button.set_tooltip_text(Some(&gettext("New Album")));
            self.new_album_button.set_action_name(Some("gallery.new-album"));
            self.new_album_button.set_visible(false);

            self.zoom_box.append(&zoom);
            self.selection_title.add_css_class("heading");
            self.page_title.add_css_class("heading");
            self.title_stack.add_named(&self.switcher, Some("switcher"));
            self.title_stack.add_named(&self.page_title, Some("title"));
            self.title_stack.add_named(&self.selection_title, Some("selection"));
            self.title_stack.set_hhomogeneous(false);

            self.select_all_button.set_label(&gettext("Select All"));
            self.select_all_button.set_action_name(Some("gallery.select-all"));
            self.select_all_button.set_visible(false);

            let header = adw::HeaderBar::new();
            header.pack_start(&sidebar_toggle);
            header.pack_start(&self.zoom_box);
            header.pack_start(&self.select_all_button);
            header.set_title_widget(Some(&self.title_stack));
            header.pack_end(&menu_button);
            header.pack_end(&self.select_button);
            header.pack_end(&sort_button);
            self.select_button
                .bind_property("visible", &sort_button, "visible")
                .sync_create()
                .build();
            header.pack_end(&self.new_album_button);

            // Years and months as cards
            for flow in [&self.years, &self.months] {
                flow.set_selection_mode(gtk::SelectionMode::None);
                flow.set_homogeneous(true);
                flow.set_valign(gtk::Align::Start);
                flow.set_column_spacing(12);
                flow.set_row_spacing(12);
                flow.set_margin_top(18);
                flow.set_margin_bottom(18);
                flow.set_margin_start(18);
                flow.set_margin_end(18);
                flow.set_max_children_per_line(12);
            }
            let years_scroll = gtk::ScrolledWindow::new();
            years_scroll.set_child(Some(&self.years));
            let months_scroll = gtk::ScrolledWindow::new();
            months_scroll.set_child(Some(&self.months));

            // All photos: month titles and rows of tiles
            let rows = gio::ListStore::new::<glib::BoxedAnyObject>();
            let factory = gtk::SignalListItemFactory::new();
            factory.connect_setup(|_, item| {
                let item = item.downcast_ref::<gtk::ListItem>().unwrap();
                item.set_activatable(false);
                item.set_focusable(false);
                item.set_child(Some(&gtk::Box::new(gtk::Orientation::Horizontal, TILE_GAP)));
            });
            factory.connect_bind(glib::clone!(
                #[weak]
                obj,
                move |_, item| {
                    let item = item.downcast_ref::<gtk::ListItem>().unwrap();
                    let (Some(container), Some(row)) = (
                        item.child().and_downcast::<gtk::Box>(),
                        item.item().and_downcast::<glib::BoxedAnyObject>(),
                    ) else {
                        return;
                    };
                    obj.imp().fill_row(&container, &row.borrow::<Row>());
                }
            ));
            let list = gtk::ListView::new(
                Some(gtk::NoSelection::new(Some(rows.clone()))),
                Some(factory),
            );
            list.add_css_class("gallery-list");
            let all_scroll = gtk::ScrolledWindow::new();
            all_scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
            all_scroll.set_child(Some(&list));
            self.rows.replace(Some(rows));
            self.list.replace(Some(list.clone()));

            // Date scroller along the right edge
            self.scroller.set_orientation(gtk::Orientation::Vertical);
            self.scroller.add_css_class("date-scroller");
            self.scroller.set_halign(gtk::Align::End);
            self.scroller.set_valign(gtk::Align::Center);
            all_scroll.set_hexpand(true);
            let all = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            all.append(&all_scroll);
            all.append(&self.scroller);

            let empty = adw::StatusPage::new();
            empty.set_icon_name(Some("glance-library-symbolic"));
            empty.set_title(&gettext("No Photos"));
            empty.set_description(Some(&gettext(
                "Photos and videos in your Pictures and Videos folders show here",
            )));
            let loading = adw::Spinner::new();
            loading.set_size_request(32, 32);
            loading.set_halign(gtk::Align::Center);
            loading.set_valign(gtk::Align::Center);

            // Albums: one card per folder, dragged to the sidebar to pin it
            self.albums.set_selection_mode(gtk::SelectionMode::None);
            self.albums.set_homogeneous(true);
            self.albums.set_valign(gtk::Align::Start);
            self.albums.set_column_spacing(12);
            self.albums.set_row_spacing(12);
            self.albums.set_margin_top(18);
            self.albums.set_margin_bottom(18);
            self.albums.set_margin_start(18);
            self.albums.set_margin_end(18);
            self.albums.set_max_children_per_line(12);
            let albums_scroll = gtk::ScrolledWindow::new();
            albums_scroll.set_child(Some(&self.albums));
            self.stack.add_named(&albums_scroll, Some("albums"));

            // Places: one card per area photos were taken in
            self.places.set_selection_mode(gtk::SelectionMode::None);
            self.places.set_homogeneous(true);
            self.places.set_valign(gtk::Align::Start);
            self.places.set_column_spacing(12);
            self.places.set_row_spacing(12);
            self.places.set_margin_top(18);
            self.places.set_margin_bottom(18);
            self.places.set_margin_start(18);
            self.places.set_margin_end(18);
            self.places.set_max_children_per_line(12);
            let places_scroll = gtk::ScrolledWindow::new();
            places_scroll.set_child(Some(&self.places));
            self.stack.add_named(&places_scroll, Some("places"));

            // Long press, then drag over tiles to select them
            let drag_select = gtk::EventControllerLegacy::new();
            drag_select.set_propagation_phase(gtk::PropagationPhase::Capture);
            drag_select.connect_event(glib::clone!(
                #[weak]
                obj,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |controller, event| {
                    let imp = obj.imp();
                    match event.event_type() {
                        gdk::EventType::MotionNotify | gdk::EventType::TouchUpdate
                            if imp.drag_selecting.get() =>
                        {
                            if let Some(list) = controller.widget() {
                                imp.drag_select_at(&list, event);
                            }
                            return glib::Propagation::Stop;
                        }
                        gdk::EventType::ButtonRelease
                        | gdk::EventType::TouchEnd
                        | gdk::EventType::TouchCancel => imp.drag_selecting.set(false),
                        _ => {}
                    }
                    glib::Propagation::Proceed
                }
            ));
            list.add_controller(drag_select);

            let no_location = adw::StatusPage::new();
            no_location.set_icon_name(Some("glance-map-symbolic"));
            no_location.set_title(&gettext("No Photos With a Location"));
            no_location.set_description(Some(&gettext(
                "Photos taken with location turned on show here",
            )));
            self.stack.add_named(&no_location, Some("no-location"));

            self.stack.add_named(&loading, Some("loading"));
            self.stack.add_named(&empty, Some("empty"));
            self.stack.add_named(&years_scroll, Some("years"));
            self.stack.add_named(&months_scroll, Some("months"));
            self.stack.add_named(&all, Some("all"));
            self.stack.set_transition_type(gtk::StackTransitionType::Crossfade);

            let selection_box = gtk::CenterBox::new();
            selection_box.add_css_class("toolbar");
            let labelled = |icon: &str, label: &str| {
                let content = adw::ButtonContent::new();
                content.set_icon_name(icon);
                content.set_label(label);
                content.set_use_underline(true);
                content
            };
            let move_to = gtk::MenuButton::new();
            move_to.set_child(Some(&labelled("glance-albums-symbolic", &gettext("_Add to Album"))));
            move_to.set_direction(gtk::ArrowType::Up);
            move_to.add_css_class("flat");
            move_to.set_create_popup_func(glib::clone!(
                #[weak]
                obj,
                move |button| button.set_menu_model(Some(&obj.imp().move_menu()))
            ));
            let trash = gtk::Button::new();
            trash.set_child(Some(&labelled("glance-trash-symbolic", &gettext("_Delete"))));
            trash.set_action_name(Some("gallery.trash"));
            trash.add_css_class("flat");
            trash.add_css_class("error");
            let favorite = gtk::Button::new();
            favorite.set_child(Some(&labelled("glance-heart-symbolic", &gettext("_Favorite"))));
            favorite.set_action_name(Some("gallery.favorite"));
            favorite.add_css_class("flat");
            selection_box.set_start_widget(Some(&move_to));
            selection_box.set_center_widget(Some(&favorite));
            selection_box.set_end_widget(Some(&trash));
            self.selection_bar.set_child(Some(&selection_box));
            self.selection_bar.set_transition_type(gtk::RevealerTransitionType::SlideUp);

            let content = adw::ToolbarView::new();
            content.add_top_bar(&header);
            content.add_top_bar(&self.search_bar);
            content.set_content(Some(&self.stack));
            content.add_bottom_bar(&self.selection_bar);

            let split = &self.split;
            split.set_sidebar(Some(&sidebar_view));
            self.pages.add_named(&content, Some("grid"));
            self.pages.add_named(&self.viewer, Some("viewer"));
            self.pages.set_transition_type(gtk::StackTransitionType::Crossfade);
            self.pages.set_transition_duration(150);
            split.set_content(Some(&self.pages));
            split.set_min_sidebar_width(180.);
            split.set_max_sidebar_width(240.);
            split
                .bind_property("show-sidebar", &sidebar_toggle, "active")
                .sync_create()
                .bidirectional()
                .build();
            split
                .bind_property("collapsed", &sidebar_toggle, "visible")
                .sync_create()
                .build();

            // Narrow windows show the sidebar on demand
            let breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
                adw::BreakpointConditionLengthType::MaxWidth,
                600.,
                adw::LengthUnit::Sp,
            ));
            breakpoint.add_setter(split, "collapsed", Some(&true.to_value()));
            let breakpoint_bin = adw::BreakpointBin::new();
            breakpoint_bin.set_size_request(360, 294);
            breakpoint_bin.add_breakpoint(breakpoint);
            breakpoint_bin.set_child(Some(split));
            obj.set_child(Some(&breakpoint_bin));

            // The rows follow the width
            obj.add_tick_callback(|obj, _| {
                let imp = obj.imp();
                let list = imp.list.borrow().clone();
                if let Some(list) = list
                    && list.width() > 0
                {
                    let width = list.width();
                    let columns = imp.columns_for(width);
                    let size = imp.tile_px_for(width, columns);
                    if columns != imp.columns.get() {
                        imp.columns.set(columns);
                        imp.tile_px.set(size);
                        imp.fill_rows();
                    } else if size != imp.tile_px.get() {
                        imp.tile_px.set(size);
                        resize_tiles(list.upcast_ref(), size);
                    }
                }
                glib::ControlFlow::Continue
            });
        }

        fn tile_size(&self) -> i32 {
            TILE_SIZES[self.zoom.get().min(TILE_SIZES.len() - 1)]
        }

        /// Tiles grow a little so `columns` of them fill `width`
        fn tile_px_for(&self, width: i32, columns: usize) -> i32 {
            let columns = columns.max(1) as i32;
            // Row margins, plus room for the list's own row padding, so the
            // tiles never ask for more than the width they were sized for
            ((width - 24 - 12 - TILE_GAP * (columns - 1)) / columns).max(48)
        }

        fn columns_for(&self, width: i32) -> usize {
            let inner = width - 24 - 12;
            ((inner + TILE_GAP) / (self.tile_size() + TILE_GAP)).max(1) as usize
        }

        fn change_zoom(&self, step: i32) {
            let zoom = (self.zoom.get() as i32 + step).clamp(0, TILE_SIZES.len() as i32 - 1);
            self.zoom.set(zoom as usize);
            self.columns.set(0);
        }

        /// The items of the chosen sidebar entry, searched and sorted
        fn shown(&self) -> Vec<Item> {
            let source = self.source.borrow().clone().unwrap_or(Source::Library);
            let items = match &source {
                Source::Device(root) => {
                    Rc::new(self.device_items.borrow().get(root).cloned().unwrap_or_default())
                }
                _ => self.items.borrow().clone(),
            };
            let query = self.search.text().to_lowercase();
            let mut shown: Vec<Item> = items
                .iter()
                .filter(|item| match &source {
                    Source::Library | Source::Albums | Source::Device(_) => true,
                    Source::Videos => item.video,
                    Source::Favorites => self.favorites.borrow().contains(&item.path),
                    Source::Screenshots(dir) | Source::Album(dir) => item.path.starts_with(dir),
                    Source::Map | Source::Places => item.location.is_some(),
                    Source::Area { row, column, cell } => item
                        .location
                        .is_some_and(|location| cell_of(location, *cell) == (*row, *column)),
                })
                .filter(|item| query.is_empty() || matches_search(item, &query))
                .cloned()
                .collect();
            if settings().string("gallery-sort") == "oldest" {
                shown.reverse();
            }
            shown
        }

        pub(super) fn refresh(&self) {
            let source = self.source.borrow().clone().unwrap_or(Source::Library);
            self.new_album_button.set_visible(source == Source::Albums);
            if source == Source::Map {
                self.fill_map();
            } else if source == Source::Places {
                self.fill_places();
            } else if source == Source::Albums {
                self.fill_albums();
            } else if self.items.borrow().is_empty() && !matches!(source, Source::Device(_)) {
                self.stack.set_visible_child_name("empty");
                return;
            }
            self.fill_cards();
            self.fill_rows();
            self.show_view();
        }

        fn show_view(&self) {
            let source = self.source.borrow().clone().unwrap_or(Source::Library);
            let selecting = self.select_button.is_active();
            let page = match source {
                Source::Albums => Some(("albums", gettext("Albums"))),
                Source::Map => Some(("map", gettext("Map"))),
                Source::Places => Some(("places", gettext("Places"))),
                _ => None,
            };
            self.zoom_box.set_visible(page.is_none() && !selecting);
            self.select_all_button.set_visible(page.is_none() && selecting);
            self.select_button.set_visible(page.is_none());
            self.title_stack.set_visible_child_name(if selecting {
                "selection"
            } else if page.is_some() {
                "title"
            } else {
                "switcher"
            });
            if let Some((name, title)) = page {
                self.page_title.set_label(&title);
                // Without any photo taken with location on, say so
                let empty = matches!(source, Source::Map | Source::Places) && self.shown().is_empty();
                self.stack.set_visible_child_name(if empty { "no-location" } else { name });
                return;
            }
            if self.items.borrow().is_empty() && !matches!(source, Source::Device(_)) {
                return;
            }
            let name = match self.view.get().unwrap_or(View::All) {
                View::Years => "years",
                View::Months => "months",
                View::All => "all",
            };
            self.stack.set_visible_child_name(name);
        }

        /// Year and month cards
        fn fill_cards(&self) {
            let obj = self.obj();
            for flow in [&self.years, &self.months] {
                flow.remove_all();
            }
            let shown = self.shown();
            let mut years: Vec<(i32, Vec<&Item>)> = Vec::new();
            let mut months: Vec<((i32, u32), Vec<&Item>)> = Vec::new();
            for item in &shown {
                let (year, month) = year_month(item.date);
                match years.last_mut() {
                    Some((last, list)) if *last == year => list.push(item),
                    _ => years.push((year, vec![item])),
                }
                match months.last_mut() {
                    Some((last, list)) if *last == (year, month) => list.push(item),
                    _ => months.push(((year, month), vec![item])),
                }
            }
            for (year, list) in years {
                let card = self.card(Some(list[0]), &year.to_string(), list.len(), 248);
                on_click(&card, glib::clone!(
                    #[weak]
                    obj,
                    move || {
                        obj.imp().switcher.set_active_name(Some("all"));
                        obj.imp().scroll_to_year(year);
                    }
                ));
                self.years.append(&card);
            }
            for ((year, month), list) in months {
                let card = self.card(Some(list[0]), &month_title(year, month), list.len(), 184);
                on_click(&card, glib::clone!(
                    #[weak]
                    obj,
                    move || {
                        obj.imp().switcher.set_active_name(Some("all"));
                        obj.imp().scroll_to_month(year, month);
                    }
                ));
                self.months.append(&card);
            }
        }

        /// A card with a cover photo, a title and the number of items
        fn card(&self, cover: Option<&Item>, title: &str, count: usize, size: i32) -> gtk::Overlay {
            let picture = match cover {
                Some(cover) => self.picture(&cover.path, size),
                None => {
                    let sizer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                    sizer.set_size_request(size, size);
                    sizer.add_css_class("gallery-sizer");
                    let frame = gtk::Overlay::new();
                    frame.set_child(Some(&sizer));
                    frame.set_overflow(gtk::Overflow::Hidden);
                    frame
                }
            };
            let label = gtk::Label::new(Some(title));
            label.add_css_class("gallery-card-title");
            label.set_halign(gtk::Align::Start);
            label.set_valign(gtk::Align::End);
            label.set_wrap(true);
            let caption = gtk::Label::new(Some(&ngettext("{} item", "{} items", count as u32).replace("{}", &count.to_string())));
            caption.add_css_class("caption");
            caption.set_halign(gtk::Align::Start);
            let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
            text.set_valign(gtk::Align::End);
            text.add_css_class("gallery-card-text");
            text.append(&label);
            text.append(&caption);
            let overlay = gtk::Overlay::new();
            overlay.set_child(Some(&picture));
            overlay.add_overlay(&text);
            overlay.add_css_class("gallery-card");
            overlay.set_focusable(true);
            overlay.set_accessible_role(gtk::AccessibleRole::Button);
            overlay.update_property(&[gtk::accessible::Property::Label(title)]);
            overlay
        }

        /// A square showing the thumbnail of `path` once loaded
        ///
        /// The picture lies over an empty box that sets the size, so a loaded
        /// photo never makes its tile wider than the empty ones.
        fn picture(&self, path: &Path, size: i32) -> gtk::Overlay {
            let sizer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            sizer.set_size_request(size, size);
            sizer.add_css_class("gallery-sizer");
            let picture = gtk::Picture::new();
            picture.set_content_fit(gtk::ContentFit::Cover);
            picture.add_css_class("gallery-thumbnail");
            let frame = gtk::Overlay::new();
            frame.set_child(Some(&sizer));
            frame.add_overlay(&picture);
            frame.set_overflow(gtk::Overflow::Hidden);
            let path = path.to_path_buf();
            picture.set_widget_name(&path.to_string_lossy());
            let thumbnails = self.thumbnails.clone();
            glib::spawn_future_local(glib::clone!(
                #[weak]
                picture,
                async move {
                    let weak = picture.downgrade();
                    // Tiles scrolled away before their turn are skipped
                    let alive = move || weak.upgrade().is_some_and(|p| p.root().is_some());
                    if let Some(texture) = thumbnails.get(&path, alive).await
                        && *picture.widget_name() == *path.to_string_lossy()
                    {
                        picture.set_paintable(Some(&texture));
                    }
                }
            ));
            frame
        }

        /// Month titles and rows of tiles for the all-photos list
        pub(super) fn fill_rows(&self) {
            let Some(rows) = self.rows.borrow().clone() else {
                return;
            };
            let columns = self.columns.get().max(1);
            let mut new_rows = Vec::new();
            let shown = self.shown();
            let mut start = 0;
            while start < shown.len() {
                let (year, month) = year_month(shown[start].date);
                let end = shown[start..]
                    .iter()
                    .position(|item| year_month(item.date) != (year, month))
                    .map_or(shown.len(), |n| start + n);
                new_rows.push(glib::BoxedAnyObject::new(Row::Month {
                    title: month_title(year, month),
                    count: end - start,
                    year,
                }));
                for chunk in shown[start..end].chunks(columns) {
                    new_rows.push(glib::BoxedAnyObject::new(Row::Tiles(chunk.to_vec())));
                }
                start = end;
            }
            rows.splice(0, rows.n_items(), &new_rows);
            self.fill_scroller();
        }

        fn fill_row(&self, container: &gtk::Box, row: &Row) {
            while let Some(child) = container.first_child() {
                container.remove(&child);
            }
            container.set_margin_start(12);
            container.set_margin_end(12);
            match row {
                Row::Month { title, count, .. } => {
                    container.set_margin_top(18);
                    container.set_margin_bottom(6);
                    let label = gtk::Label::new(Some(title));
                    label.add_css_class("title-4");
                    label.set_hexpand(true);
                    label.set_halign(gtk::Align::Start);
                    let count = gtk::Label::new(Some(&ngettext("{} item", "{} items", *count as u32).replace("{}", &count.to_string())));
                    count.add_css_class("dimmed");
                    container.append(&label);
                    container.append(&count);
                }
                Row::Tiles(items) => {
                    container.set_margin_top(0);
                    container.set_margin_bottom(TILE_GAP);
                    let size = match self.tile_px.get() {
                        0 => self.tile_size(),
                        size => size,
                    };
                    for item in items {
                        container.append(&self.tile(item, size));
                    }
                }
            }
        }

        fn tile(&self, item: &Item, size: i32) -> gtk::Overlay {
            let obj = self.obj();
            let tile = gtk::Overlay::new();
            let picture = self.picture(&item.path, size);
            if let Some(sizer) = picture.child() {
                sizer.add_css_class("gallery-tile-picture");
            }
            tile.set_child(Some(&picture));
            if item.video {
                let badge = gtk::Image::from_icon_name("glance-play-symbolic");
                badge.add_css_class("gallery-badge");
                badge.set_halign(gtk::Align::Start);
                badge.set_valign(gtk::Align::End);
                tile.add_overlay(&badge);
            }
            if self.favorites.borrow().contains(&item.path) {
                let heart = gtk::Image::from_icon_name("glance-heart-filled-symbolic");
                heart.add_css_class("gallery-heart");
                heart.set_halign(gtk::Align::End);
                heart.set_valign(gtk::Align::End);
                heart.set_can_target(false);
                tile.add_overlay(&heart);
            }
            let check = gtk::Image::from_icon_name("check-plain-symbolic");
            check.add_css_class("gallery-check");
            check.set_halign(gtk::Align::End);
            check.set_valign(gtk::Align::End);
            check.set_can_target(false);
            tile.add_overlay(&check);
            tile.add_css_class("gallery-tile");
            tile.set_focusable(true);
            tile.set_accessible_role(gtk::AccessibleRole::Button);
            tile.set_widget_name(&item.path.to_string_lossy());
            if self.selection.borrow().contains(&item.path) {
                tile.add_css_class("selected");
            }
            let name = item
                .path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default();
            tile.update_property(&[gtk::accessible::Property::Label(&name)]);

            // A click opens it, or selects it while selecting; a right click
            // starts selecting
            let click = gtk::GestureClick::new();
            click.set_button(0);
            let path = item.path.clone();
            click.connect_released(glib::clone!(
                #[weak]
                obj,
                #[weak]
                tile,
                move |gesture, _, _, _| {
                    let imp = obj.imp();
                    if gesture.current_button() == gdk::BUTTON_SECONDARY {
                        imp.select_button.set_active(true);
                        imp.set_selected(&path, tile.upcast_ref(), true);
                    } else if imp.select_button.is_active() {
                        let selected = !imp.selection.borrow().contains(&path);
                        imp.set_selected(&path, tile.upcast_ref(), selected);
                    } else if let Some(open) = imp.open.borrow().as_ref() {
                        open(&path);
                    }
                }
            ));
            tile.add_controller(click);

            // A long press selects it, and dragging on selects more
            let long_press = gtk::GestureLongPress::new();
            let path = item.path.clone();
            long_press.connect_pressed(glib::clone!(
                #[weak]
                obj,
                #[weak]
                tile,
                move |gesture, _, _| {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    let imp = obj.imp();
                    imp.select_button.set_active(true);
                    imp.set_selected(&path, tile.upcast_ref(), true);
                    imp.drag_selecting.set(true);
                }
            ));
            tile.add_controller(long_press);

            let keys = gtk::EventControllerKey::new();
            keys.connect_key_pressed(glib::clone!(
                #[weak]
                tile,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |_, key, _, _| {
                    if matches!(key, gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space) {
                        // Same as a click
                        tile.activate_action("gallery.activate-tile", Some(&tile.widget_name().to_variant()))
                            .ok();
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                }
            ));
            tile.add_controller(keys);
            tile
        }

        /// One button per year, to jump there
        fn fill_scroller(&self) {
            while let Some(child) = self.scroller.first_child() {
                self.scroller.remove(&child);
            }
            let obj = self.obj();
            let mut years: Vec<i32> = Vec::new();
            for item in self.shown() {
                let (year, _) = year_month(item.date);
                if years.last() != Some(&year) {
                    years.push(year);
                }
            }
            if years.len() < 2 {
                return;
            }
            for year in years {
                let button = gtk::Button::with_label(&year.to_string());
                button.add_css_class("flat");
                button.add_css_class("caption");
                button.connect_clicked(glib::clone!(
                    #[weak]
                    obj,
                    move |_| obj.imp().scroll_to_year(year)
                ));
                self.scroller.append(&button);
            }
        }

        fn scroll_to_row(&self, matches: impl Fn(&Row) -> bool) {
            let (Some(rows), Some(list)) = (self.rows.borrow().clone(), self.list.borrow().clone())
            else {
                return;
            };
            for i in 0..rows.n_items() {
                if let Some(row) = rows.item(i).and_downcast::<glib::BoxedAnyObject>()
                    && matches(&row.borrow::<Row>())
                {
                    list.scroll_to(i, gtk::ListScrollFlags::NONE, None);
                    return;
                }
            }
        }

        fn scroll_to_year(&self, year: i32) {
            self.scroll_to_row(|row| matches!(row, Row::Month { year: y, .. } if *y == year));
        }

        fn scroll_to_month(&self, year: i32, month: u32) {
            let title = month_title(year, month);
            self.scroll_to_row(|row| matches!(row, Row::Month { title: t, .. } if *t == title));
        }

        /// Sidebar entries: library, videos, screenshots, albums, the
        /// pinned albums and the devices
        pub(super) fn fill_sidebar(&self) {
            let mut sources = vec![Source::Library, Source::Favorites, Source::Videos];
            if let Some(dir) = library::screenshots_dir() {
                sources.push(Source::Screenshots(dir));
            }
            sources.push(Source::Map);
            sources.push(Source::Places);
            sources.push(Source::Albums);
            let first_pinned = sources.len();
            let pinned: Vec<PathBuf> = settings()
                .strv("pinned-albums")
                .iter()
                .map(|path| PathBuf::from(path.as_str()))
                .filter(|path| path.is_dir())
                .collect();
            sources.extend(pinned.into_iter().map(Source::Album));
            let first_device = sources.len();
            let mut device_icons = HashMap::new();
            if let Some(volumes) = self.volumes.borrow().as_ref() {
                for mount in volumes.mounts() {
                    if mount.is_shadowed() || !(mount.can_unmount() || mount.can_eject()) {
                        continue;
                    }
                    let root = mount.root();
                    let Some(path) = root.path() else {
                        continue;
                    };
                    let scheme = root.uri_scheme().unwrap_or_default();
                    let icon = match scheme.as_str() {
                        "gphoto2" => "glance-camera-symbolic",
                        "mtp" | "afc" => "glance-phone-symbolic",
                        _ if mount.can_eject() => "glance-usb-symbolic",
                        _ => "glance-storage-symbolic",
                    };
                    device_icons.insert(path.clone(), (icon, mount.name().to_string()));
                    sources.push(Source::Device(path));
                }
            }

            let selected = self
                .source
                .borrow()
                .clone()
                .filter(|source| sources.contains(source))
                .unwrap_or(Source::Library);
            self.sidebar.remove_all();
            let mut select = None;
            for (index, source) in sources.iter().enumerate() {
                let (icon, label) = match source {
                    Source::Library => ("glance-library-symbolic", gettext("Library")),
                    Source::Favorites => ("glance-heart-symbolic", gettext("Favorites")),
                    Source::Videos => ("glance-video-symbolic", gettext("Videos")),
                    Source::Screenshots(_) => ("glance-screenshots-symbolic", gettext("Screenshots")),
                    Source::Albums => ("glance-albums-symbolic", gettext("Albums")),
                    Source::Map => ("glance-map-symbolic", gettext("Map")),
                    Source::Places => ("glance-places-symbolic", gettext("Places")),
                    Source::Area { .. } => ("glance-places-symbolic", gettext("Places")),
                    Source::Album(dir) => ("glance-folder-symbolic", file_name(dir)),
                    Source::Device(path) => device_icons
                        .get(path)
                        .map(|(icon, name)| (*icon, name.clone()))
                        .unwrap_or(("glance-storage-symbolic", file_name(path))),
                };
                let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                row_box.append(&gtk::Image::from_icon_name(icon));
                let text = gtk::Label::new(Some(&label));
                text.set_ellipsize(gtk::pango::EllipsizeMode::End);
                row_box.append(&text);
                let row = gtk::ListBoxRow::new();
                row.set_child(Some(&row_box));
                let header = if index == first_pinned && first_pinned < first_device {
                    Some(gettext("Pinned"))
                } else if index == first_device {
                    Some(gettext("Devices"))
                } else {
                    None
                };
                if let Some(header) = header {
                    let header = gtk::Label::new(Some(&header));
                    header.add_css_class("heading");
                    header.add_css_class("dimmed");
                    header.set_halign(gtk::Align::Start);
                    header.set_margin_top(12);
                    header.set_margin_start(12);
                    row.set_header(Some(&header));
                }
                // Pinned albums are unpinned from their menu
                if let Source::Album(dir) = source {
                    let menu = gio::Menu::new();
                    menu.append(
                        Some(&gettext("_Unpin")),
                        Some(&gio::Action::print_detailed_name(
                            "gallery.unpin",
                            Some(&dir.to_string_lossy().to_variant()),
                        )),
                    );
                    let popover = gtk::PopoverMenu::from_model(Some(&menu));
                    popover.set_parent(&row);
                    popover.set_has_arrow(false);
                    let click = gtk::GestureClick::new();
                    click.set_button(gdk::BUTTON_SECONDARY);
                    click.connect_pressed(move |_, _, x, y| {
                        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
                        popover.popup();
                    });
                    row.add_controller(click);
                }
                self.sidebar.append(&row);
                if *source == selected {
                    select = Some(row);
                }
            }
            self.sources.replace(sources);
            self.source.replace(Some(selected));
            self.sidebar.select_row(select.as_ref());
        }

        /// Shows `source`, scanning it first when it is a device
        pub(super) fn show_source(&self, source: Source) {
            self.select_button.set_active(false);
            if let Source::Device(root) = &source
                && !self.device_items.borrow().contains_key(root)
            {
                self.stack.set_visible_child_name("loading");
                let root = root.clone();
                let obj = self.obj();
                glib::spawn_future_local(glib::clone!(
                    #[weak]
                    obj,
                    async move {
                        let dcim = root.join("DCIM");
                        let start = if dcim.is_dir() { dcim } else { root.clone() };
                        let items = gio::spawn_blocking(move || library::scan_roots(vec![start], &[]))
                            .await
                            .unwrap_or_default();
                        let imp = obj.imp();
                        imp.device_items.borrow_mut().insert(root, items);
                        imp.refresh();
                    }
                ));
            }
            self.source.replace(Some(source));
            self.refresh();
        }

        fn install_actions(&self) {
            let obj = self.obj();
            let actions = gio::SimpleActionGroup::new();

            // Newest or oldest first, kept in the settings
            let sort = gio::SimpleAction::new_stateful(
                "sort",
                Some(glib::VariantTy::STRING),
                &settings().string("gallery-sort").to_variant(),
            );
            sort.connect_activate(|action, target| {
                if let Some(order) = target.and_then(|x| x.get::<String>()) {
                    let _ = settings().set_string("gallery-sort", &order);
                    action.set_state(&order.to_variant());
                }
            });
            actions.add_action(&sort);
            settings().connect_changed(
                Some("gallery-sort"),
                glib::clone!(
                    #[weak]
                    obj,
                    move |_, _| obj.imp().refresh()
                ),
            );

            let select_all = gio::SimpleAction::new("select-all", None);
            select_all.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, _| obj.imp().select_all()
            ));
            actions.add_action(&select_all);

            let favorite = gio::SimpleAction::new("favorite", None);
            favorite.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, _| {
                    let imp = obj.imp();
                    let selected: Vec<PathBuf> = imp.selection.borrow().iter().cloned().collect();
                    // All favourites already: unmark them, else mark all
                    let all = selected.iter().all(|path| imp.favorites.borrow().contains(path));
                    for path in &selected {
                        obj.set_favorite(path, !all);
                    }
                    imp.leave_selection();
                }
            ));
            actions.add_action(&favorite);

            let copy = gio::SimpleAction::new("copy", None);
            copy.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, _| obj.imp().copy_selection()
            ));
            actions.add_action(&copy);

            let trash = gio::SimpleAction::new("trash", None);
            trash.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, _| obj.imp().trash_selection()
            ));
            actions.add_action(&trash);

            let move_to = gio::SimpleAction::new("move-to", Some(glib::VariantTy::STRING));
            move_to.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, target| {
                    if let Some(album) = target.and_then(|x| x.get::<String>()) {
                        obj.imp().move_selection(PathBuf::from(album));
                    }
                }
            ));
            actions.add_action(&move_to);

            let new_album = gio::SimpleAction::new("new-album", None);
            new_album.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, _| obj.imp().new_album()
            ));
            actions.add_action(&new_album);

            let unpin = gio::SimpleAction::new("unpin", Some(glib::VariantTy::STRING));
            unpin.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, target| {
                    if let Some(path) = target.and_then(|x| x.get::<String>()) {
                        obj.imp().pin(&path, false);
                    }
                }
            ));
            actions.add_action(&unpin);

            let activate = gio::SimpleAction::new("activate-tile", Some(glib::VariantTy::STRING));
            activate.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, target| {
                    let Some(path) = target.and_then(|x| x.get::<String>()).map(PathBuf::from) else {
                        return;
                    };
                    let imp = obj.imp();
                    if imp.select_button.is_active() {
                        let selected = !imp.selection.borrow().contains(&path);
                        if let Some(list) = imp.list.borrow().as_ref() {
                            for_each_tile(list.upcast_ref(), &mut |tile| {
                                if *tile.widget_name() == *path.to_string_lossy() {
                                    imp.set_selected(&path, tile, selected);
                                }
                            });
                        }
                    } else if let Some(open) = imp.open.borrow().as_ref() {
                        open(&path);
                    }
                }
            ));
            actions.add_action(&activate);

            obj.insert_action_group("gallery", Some(&actions));
            self.actions.replace(Some(actions));
        }

        pub(super) fn enter_selection(&self) {
            self.select_button.set_active(true);
            self.obj().add_css_class("selecting");
            self.selection_bar.set_reveal_child(true);
            self.update_selection_title();
            self.show_view();
        }

        pub(super) fn leave_selection(&self) {
            self.select_button.set_active(false);
            self.selection.borrow_mut().clear();
            self.drag_selecting.set(false);
            self.obj().remove_css_class("selecting");
            self.selection_bar.set_reveal_child(false);
            if let Some(list) = self.list.borrow().as_ref() {
                for_each_tile(list.upcast_ref(), &mut |tile| tile.remove_css_class("selected"));
            }
            self.show_view();
        }

        fn set_selected(&self, path: &Path, tile: &gtk::Widget, selected: bool) {
            if selected {
                self.selection.borrow_mut().insert(path.to_path_buf());
                tile.add_css_class("selected");
            } else {
                self.selection.borrow_mut().remove(path);
                tile.remove_css_class("selected");
            }
            self.update_selection_title();
        }

        /// Selects everything shown
        fn select_all(&self) {
            if !self.select_button.is_active() {
                self.select_button.set_active(true);
            }
            let shown = self.shown();
            self.selection.borrow_mut().extend(shown.into_iter().map(|item| item.path));
            if let Some(list) = self.list.borrow().as_ref() {
                for_each_tile(list.upcast_ref(), &mut |tile| tile.add_css_class("selected"));
            }
            self.update_selection_title();
        }

        fn update_selection_title(&self) {
            let count = self.selection.borrow().len();
            if let Some(actions) = self.actions.borrow().as_ref() {
                for name in ["copy", "trash", "favorite"] {
                    if let Some(action) = actions.lookup_action(name).and_downcast::<gio::SimpleAction>() {
                        action.set_enabled(count > 0);
                    }
                }
            }
            self.selection_title.set_label(&if count == 0 {
                gettext("Select Items")
            } else {
                ngettext("{} Selected", "{} Selected", count as u32).replace("{}", &count.to_string())
            });
        }

        /// Selects the tile under the pointer of `event`, while dragging
        /// after a long press
        fn drag_select_at(&self, list: &gtk::Widget, event: &gdk::Event) {
            let (Some((x, y)), Some(native)) = (event.position(), list.native()) else {
                return;
            };
            let (offset_x, offset_y) = native.surface_transform();
            let Some(point) = native.compute_point(
                list,
                &graphene::Point::new((x - offset_x) as f32, (y - offset_y) as f32),
            ) else {
                return;
            };
            let mut widget = list.pick(point.x() as f64, point.y() as f64, gtk::PickFlags::DEFAULT);
            while let Some(current) = widget {
                if current.has_css_class("gallery-tile") {
                    let path = PathBuf::from(current.widget_name().as_str());
                    if !self.selection.borrow().contains(&path) {
                        self.set_selected(&path, &current, true);
                    }
                    return;
                }
                widget = current.parent();
            }
        }

        fn selected_files(&self) -> Vec<gio::File> {
            self.selection.borrow().iter().map(gio::File::for_path).collect()
        }

        /// Puts the selected files on the clipboard, to paste in a folder
        fn copy_selection(&self) {
            let files = self.selected_files();
            if files.is_empty() {
                return;
            }
            let list = gdk::FileList::from_array(&files);
            self.obj().clipboard().set(&list);
            self.toast(&ngettext("Copied {} item", "Copied {} items", files.len() as u32)
                .replace("{}", &files.len().to_string()));
        }

        fn trash_selection(&self) {
            let files = self.selected_files();
            if files.is_empty() {
                return;
            }
            let obj = self.obj();
            glib::spawn_future_local(glib::clone!(
                #[weak]
                obj,
                async move {
                    let mut moved = 0;
                    for file in &files {
                        if file.trash_future(glib::Priority::DEFAULT).await.is_ok() {
                            moved += 1;
                        }
                    }
                    let imp = obj.imp();
                    imp.leave_selection();
                    imp.toast(&ngettext("Moved {} item to the trash", "Moved {} items to the trash", moved)
                        .replace("{}", &moved.to_string()));
                    obj.rescan();
                }
            ));
        }

        /// Moves the selected files into `album`
        fn move_selection(&self, album: PathBuf) {
            let paths: Vec<PathBuf> = self.selection.borrow().iter().cloned().collect();
            if paths.is_empty() {
                return;
            }
            let obj = self.obj();
            glib::spawn_future_local(glib::clone!(
                #[weak]
                obj,
                async move {
                    let target = album.clone();
                    let moved = gio::spawn_blocking(move || {
                        paths.iter().filter(|path| move_into(path, &target).is_ok()).count()
                    })
                    .await
                    .unwrap_or(0);
                    let imp = obj.imp();
                    imp.leave_selection();
                    imp.toast(
                        &ngettext("Moved {} item to {}", "Moved {} items to {}", moved as u32)
                            .replacen("{}", &moved.to_string(), 1)
                            .replacen("{}", &file_name(&album), 1),
                    );
                    obj.rescan();
                }
            ));
        }

        /// Albums to move the selection to, and a new one
        fn move_menu(&self) -> gio::Menu {
            let menu = gio::Menu::new();
            let albums = gio::Menu::new();
            for album in library::albums() {
                albums.append(
                    Some(&file_name(&album)),
                    Some(&gio::Action::print_detailed_name(
                        "gallery.move-to",
                        Some(&album.to_string_lossy().to_variant()),
                    )),
                );
            }
            menu.append_section(None, &albums);
            let new = gio::Menu::new();
            new.append(Some(&gettext("_New Album…")), Some("gallery.new-album"));
            menu.append_section(None, &new);
            menu
        }

        /// Asks for a name and makes the album's folder; selected items go
        /// into it
        fn new_album(&self) {
            let obj = self.obj();
            let entry = gtk::Entry::new();
            entry.set_placeholder_text(Some(&gettext("Album Name")));
            entry.set_activates_default(true);
            let dialog = adw::AlertDialog::new(Some(&gettext("New Album")), None);
            dialog.add_response("cancel", &gettext("_Cancel"));
            dialog.add_response("create", &gettext("C_reate"));
            dialog.set_response_appearance("create", adw::ResponseAppearance::Suggested);
            dialog.set_default_response(Some("create"));
            dialog.set_close_response("cancel");
            dialog.set_response_enabled("create", false);
            dialog.set_extra_child(Some(&entry));
            entry.connect_changed(glib::clone!(
                #[weak]
                dialog,
                move |entry| {
                    let name = entry.text();
                    let valid = !name.trim().is_empty() && !name.contains('/') && !name.starts_with('.');
                    dialog.set_response_enabled("create", valid);
                }
            ));
            dialog.connect_response(
                Some("create"),
                glib::clone!(
                    #[weak]
                    obj,
                    #[weak]
                    entry,
                    move |_, _| {
                        let Some(root) = library::roots().into_iter().next() else {
                            return;
                        };
                        let album = root.join(entry.text().trim());
                        if let Err(err) = std::fs::create_dir_all(&album) {
                            obj.imp().toast(&gettext("Could not create the album"));
                            tracing::warn!("Could not create album: {err}");
                            return;
                        }
                        let imp = obj.imp();
                        if imp.selection.borrow().is_empty() {
                            imp.fill_sidebar();
                            imp.refresh();
                        } else {
                            imp.move_selection(album);
                        }
                    }
                ),
            );
            dialog.present(Some(&*obj));
        }

        /// Album cards, which open the album and are dragged to pin it
        fn fill_albums(&self) {
            self.albums.remove_all();
            let obj = self.obj();
            let items = self.items.borrow().clone();
            for album in library::albums() {
                let inside: Vec<&Item> = items.iter().filter(|item| item.path.starts_with(&album)).collect();
                let card = self.card(inside.first().copied(), &file_name(&album), inside.len(), 184);
                let target = album.clone();
                on_click(&card, glib::clone!(
                    #[weak]
                    obj,
                    move || obj.imp().show_source(Source::Album(target.clone()))
                ));
                let drag = gtk::DragSource::new();
                drag.set_actions(gdk::DragAction::COPY);
                drag.set_content(Some(&gdk::ContentProvider::for_value(
                    &album.to_string_lossy().to_string().to_value(),
                )));
                card.add_controller(drag);
                card.set_tooltip_text(Some(&gettext("Drag to the sidebar to pin it")));
                self.albums.append(&card);
            }
        }

        /// Pins `path` to the sidebar, or unpins it
        fn pin(&self, path: &str, pinned: bool) {
            let settings = settings();
            let mut list: Vec<String> = settings
                .strv("pinned-albums")
                .iter()
                .map(|x| x.to_string())
                .filter(|x| x != path)
                .collect();
            if pinned {
                if !Path::new(path).is_dir() {
                    return;
                }
                list.push(path.to_owned());
            }
            let _ = settings.set_strv("pinned-albums", list);
            self.fill_sidebar();
        }

        /// The map, made the first time it is shown
        fn ensure_map(&self) -> (shumate::SimpleMap, shumate::MarkerLayer) {
            if let Some(map) = self.map.borrow().clone() {
                return map;
            }
            let obj = self.obj();
            let map = shumate::SimpleMap::new();
            let registry = shumate::MapSourceRegistry::with_defaults();
            if let Some(source) = registry.by_id(shumate::MAP_SOURCE_OSM_MAPNIK) {
                map.set_map_source(Some(&source));
            }
            map.set_show_zoom_buttons(true);
            let viewport = map.viewport().expect("map has a viewport");
            let layer = shumate::MarkerLayer::new(&viewport);
            map.add_overlay_layer(&layer);
            viewport.set_zoom_level(3.);
            // Nearby photos join up as the map zooms out
            viewport.connect_zoom_level_notify(glib::clone!(
                #[weak]
                obj,
                move |viewport| {
                    let imp = obj.imp();
                    let zoom = viewport.zoom_level().floor() as i32;
                    if imp.map_zoom.replace(zoom) != zoom {
                        imp.fill_markers();
                    }
                }
            ));
            self.stack.add_named(&map, Some("map"));
            self.map.replace(Some((map.clone(), layer.clone())));
            (map, layer)
        }

        fn fill_map(&self) {
            let (map, _) = self.ensure_map();
            let items = self.shown();
            self.fill_markers();
            // Starts over where most photos were taken
            if let Some((lat, lon, _)) = clusters(&items, 5.).into_iter().max_by_key(|(_, _, list)| list.len())
                && let Some(viewport) = map.viewport()
            {
                if let Some(map) = map.map() {
                    map.center_on(lat, lon);
                }
                if viewport.zoom_level() < 4. {
                    viewport.set_zoom_level(5.);
                }
            }
        }

        /// One marker per group of photos, each group a square of about
        /// 50 pixels at the current zoom
        fn fill_markers(&self) {
            let Some((map, layer)) = self.map.borrow().clone() else {
                return;
            };
            let obj = self.obj();
            layer.remove_all();
            let zoom = map.viewport().map_or(3., |viewport| viewport.zoom_level());
            let cell = 360. / 2_f64.powf(zoom.floor()) * 0.2;
            let items = self.shown();
            for (lat, lon, list) in clusters(&items, cell) {
                let picture = self.picture(&list[0].path, 48);
                picture.add_css_class("map-photo");
                let marker_box = gtk::Overlay::new();
                marker_box.set_child(Some(&picture));
                if list.len() > 1 {
                    let count = gtk::Label::new(Some(&list.len().to_string()));
                    count.add_css_class("map-count");
                    count.set_halign(gtk::Align::End);
                    count.set_valign(gtk::Align::Start);
                    marker_box.add_overlay(&count);
                }
                let (row, column) = cell_of((lat, lon), cell);
                on_click(&marker_box, glib::clone!(
                    #[weak]
                    obj,
                    move || obj.imp().show_source(Source::Area { row, column, cell })
                ));
                let marker = shumate::Marker::new();
                marker.set_child(Some(&marker_box));
                marker.set_location(lat, lon);
                layer.add_marker(&marker);
            }
        }

        /// Cards for the areas photos were taken in, the largest first
        fn fill_places(&self) {
            self.places.remove_all();
            let obj = self.obj();
            let items = self.shown();
            // Squares of about 25 km
            let cell = 0.25;
            let mut places = clusters(&items, cell);
            places.sort_by_key(|(_, _, list)| std::cmp::Reverse(list.len()));
            for (lat, lon, list) in places {
                let title = format!(
                    "{:.2}° {}, {:.2}° {}",
                    lat.abs(),
                    if lat >= 0. { gettext("N") } else { gettext("S") },
                    lon.abs(),
                    if lon >= 0. { gettext("E") } else { gettext("W") },
                );
                let card = self.card(Some(list[0]), &title, list.len(), 184);
                let (row, column) = cell_of((lat, lon), cell);
                on_click(&card, glib::clone!(
                    #[weak]
                    obj,
                    move || obj.imp().show_source(Source::Area { row, column, cell })
                ));
                self.places.append(&card);
            }
        }

        fn toast(&self, text: &str) {
            if let Some(window) = self.obj().root().and_downcast::<crate::widgets::LpWindow>() {
                let toast = adw::Toast::new(text);
                toast.set_timeout(3);
                window.add_toast(toast);
            }
        }
    }
}

fn settings() -> gio::Settings {
    crate::application::LpApplication::default().settings()
}

/// The square of `cell` degrees `location` lies in
fn cell_of((lat, lon): (f64, f64), cell: f64) -> (i64, i64) {
    ((lat / cell).floor() as i64, (lon / cell).floor() as i64)
}

/// Items with a location, grouped by squares of `cell` degrees, with the
/// middle of each group
fn clusters(items: &[Item], cell: f64) -> Vec<(f64, f64, Vec<&Item>)> {
    let mut groups: HashMap<(i64, i64), Vec<&Item>> = HashMap::new();
    for item in items {
        if let Some(location) = item.location {
            groups.entry(cell_of(location, cell)).or_default().push(item);
        }
    }
    groups
        .into_values()
        .map(|list| {
            let n = list.len() as f64;
            let (lat, lon) = list.iter().filter_map(|item| item.location).fold((0., 0.), |(a, b), (lat, lon)| (a + lat, b + lon));
            (lat / n, lon / n, list)
        })
        .collect()
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// Whether `item` matches the lower-case search `query`, by its name, its
/// folder, or the month and year it was taken
fn matches_search(item: &Item, query: &str) -> bool {
    let (year, month) = year_month(item.date);
    item.path
        .iter()
        .rev()
        .take(2)
        .any(|part| part.to_string_lossy().to_lowercase().contains(query))
        || month_title(year, month).to_lowercase().contains(query)
}

/// Moves `path` into the folder `album`, keeping its name unless taken
fn move_into(path: &Path, album: &Path) -> std::io::Result<()> {
    let name = path.file_name().unwrap_or_default();
    let mut target = album.join(name);
    let mut n = 2;
    while target.exists() {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let extension = path
            .extension()
            .map(|x| format!(".{}", x.to_string_lossy()))
            .unwrap_or_default();
        target = album.join(format!("{stem} ({n}){extension}"));
        n += 1;
    }
    if std::fs::rename(path, &target).is_err() {
        // Another disk: copy, then remove
        std::fs::copy(path, &target)?;
        std::fs::remove_file(path)?;
    }
    Ok(())
}

/// Calls `f` when `widget`, a card, is clicked or activated
fn on_click(widget: &impl IsA<gtk::Widget>, f: impl Fn() + 'static) {
    let f = Rc::new(f);
    let click = gtk::GestureClick::new();
    let on_release = f.clone();
    click.connect_released(move |_, _, _, _| on_release());
    widget.add_controller(click);
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, _| {
        if matches!(key, gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space) {
            f();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    widget.add_controller(keys);
}

/// Calls `f` for each tile shown in `widget`
fn for_each_tile(widget: &gtk::Widget, f: &mut dyn FnMut(&gtk::Widget)) {
    let mut child = widget.first_child();
    while let Some(current) = child {
        if current.has_css_class("gallery-tile") {
            f(&current);
        } else {
            for_each_tile(&current, f);
        }
        child = current.next_sibling();
    }
}

glib::wrapper! {
    pub struct LpGallery(ObjectSubclass<imp::LpGallery>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for LpGallery {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl LpGallery {
    /// Shows `viewer`, the photo and video viewer, beside the sidebar
    pub fn show_viewer(&self, viewer: &impl IsA<gtk::Widget>) {
        let imp = self.imp();
        if imp.viewer.child().as_ref() != Some(viewer.upcast_ref()) {
            imp.viewer.set_child(Some(viewer));
        }
        imp.pages.set_visible_child_name("viewer");
    }

    /// The viewer, taken out of the gallery
    pub fn take_viewer(&self) -> Option<gtk::Widget> {
        let imp = self.imp();
        let viewer = imp.viewer.child();
        imp.viewer.set_child(None::<&gtk::Widget>);
        imp.pages.set_visible_child_name("grid");
        viewer
    }

    /// Back from a photo to the grid
    pub fn show_grid(&self) {
        self.imp().pages.set_visible_child_name("grid");
    }

    pub fn shows_viewer(&self) -> bool {
        self.imp().pages.visible_child_name().as_deref() == Some("viewer")
    }

    /// Shows or hides the sidebar
    pub fn toggle_sidebar(&self) {
        let split = &self.imp().split;
        split.set_show_sidebar(!split.shows_sidebar());
    }

    /// Calls `open` with the path of a clicked photo or video
    pub fn connect_open(&self, open: impl Fn(&Path) + 'static) {
        self.imp().open.replace(Some(Box::new(open)));
    }

    pub fn is_favorite(&self, path: &Path) -> bool {
        self.imp().favorites.borrow().contains(path)
    }

    /// Marks `path` as a favourite or not, and shows it
    pub fn set_favorite(&self, path: &Path, favorite: bool) {
        let imp = self.imp();
        if favorite {
            imp.favorites.borrow_mut().insert(path.to_path_buf());
        } else {
            imp.favorites.borrow_mut().remove(path);
        }
        library::save_favorites(&imp.favorites.borrow());
        imp.fill_rows();
        if imp.source.borrow().as_ref() == Some(&Source::Favorites) {
            imp.refresh();
        }
    }

    /// Scans again after files were moved or deleted
    pub fn rescan(&self) {
        self.imp().device_items.borrow_mut().clear();
        self.load();
    }

    /// Shows the cached library at once, then scans for changes
    pub fn load(&self) {
        let imp = self.imp();
        if imp.scanning.replace(true) {
            return;
        }
        // Shown again: refreshed only if something changed
        let mut known = imp.items.borrow().as_ref().clone();
        if known.is_empty() {
            imp.stack.set_visible_child_name("loading");
            known = library::cached();
            if !known.is_empty() {
                imp.items.replace(Rc::new(known.clone()));
                imp.fill_sidebar();
                imp.refresh();
            }
        }
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let scanned = gio::spawn_blocking(move || library::scan(&known))
                    .await
                    .unwrap_or_default();
                let imp = obj.imp();
                imp.scanning.set(false);
                if *imp.items.borrow().as_ref() != scanned {
                    imp.items.replace(Rc::new(scanned));
                    imp.fill_sidebar();
                    imp.refresh();
                } else if imp.items.borrow().is_empty() {
                    imp.refresh();
                }
            }
        ));
    }
}

/// Thumbnails from the system's thumbnail cache, else made and kept in
/// Blick's own cache
#[derive(Debug, Default)]
pub struct Thumbnails {
    memory: RefCell<HashMap<PathBuf, gdk::Texture>>,
    /// Thumbnails being loaded, with whoever waits for them as well
    pending: RefCell<HashMap<PathBuf, Vec<async_channel::Sender<Option<gdk::Texture>>>>>,
    running: Cell<usize>,
    waiting: RefCell<Vec<async_channel::Sender<()>>>,
}

impl Thumbnails {
    /// The thumbnail of `path`; skipped when `alive` says it is no longer
    /// needed by the time it is its turn
    async fn get(&self, path: &Path, alive: impl Fn() -> bool) -> Option<gdk::Texture> {
        if let Some(texture) = self.memory.borrow().get(path) {
            return Some(texture.clone());
        }
        // Already loading for another tile
        let receiver = self.pending.borrow_mut().get_mut(path).map(|waiters| {
            let (sender, receiver) = async_channel::bounded(1);
            waiters.push(sender);
            receiver
        });
        if let Some(receiver) = receiver {
            return receiver.recv().await.ok().flatten();
        }
        self.pending.borrow_mut().insert(path.to_path_buf(), Vec::new());

        // A few at a time, newest first, so the visible ones come quickly
        if self.running.get() >= parallel_thumbnails() {
            let (sender, receiver) = async_channel::bounded(1);
            self.waiting.borrow_mut().push(sender);
            let _ = receiver.recv().await;
        }
        let wanted = alive()
            || self
                .pending
                .borrow()
                .get(path)
                .is_some_and(|waiters| !waiters.is_empty());
        let texture = if wanted {
            self.running.set(self.running.get() + 1);
            let texture = load(path.to_path_buf()).await;
            self.running.set(self.running.get() - 1);
            texture
        } else {
            None
        };
        if self.running.get() < parallel_thumbnails() {
            let next = self.waiting.borrow_mut().pop();
            if let Some(next) = next {
                let _ = next.try_send(());
            }
        }

        let waiters = self.pending.borrow_mut().remove(path).unwrap_or_default();
        for waiter in waiters {
            let _ = waiter.try_send(texture.clone());
        }
        let texture = texture?;
        let mut memory = self.memory.borrow_mut();
        if memory.len() > 3000 {
            memory.clear();
        }
        memory.insert(path.to_path_buf(), texture.clone());
        Some(texture)
    }
}

/// Gives the tiles shown in `widget` the size `size`
fn resize_tiles(widget: &gtk::Widget, size: i32) {
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if widget.has_css_class("gallery-tile-picture") {
            widget.set_size_request(size, size);
        } else {
            resize_tiles(&widget, size);
        }
        child = widget.next_sibling();
    }
}

fn cache_file(dir: &Path, uri: &str) -> PathBuf {
    let hash = glib::compute_checksum_for_string(glib::ChecksumType::Md5, uri)
        .map(|x| x.to_string())
        .unwrap_or_default();
    dir.join(format!("{hash}.png"))
}

/// A thumbnail of `path`, from a cache when it is newer than the file
async fn load(path: PathBuf) -> Option<gdk::Texture> {
    let file = gio::File::for_path(&path);
    let uri = file.uri().to_string();
    let cache = glib::user_cache_dir();
    let own = cache_file(&cache.join("blick").join("thumbnails"), &uri);
    let candidates = [
        cache_file(&cache.join("thumbnails").join("large"), &uri),
        cache_file(&cache.join("thumbnails").join("normal"), &uri),
        own.clone(),
    ];
    let found = gio::spawn_blocking(move || {
        let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        candidates.into_iter().find_map(|candidate| {
            let cached = std::fs::metadata(&candidate).and_then(|m| m.modified()).ok()?;
            if modified.is_some_and(|modified| cached < modified) {
                return None;
            }
            gdk::Texture::from_filename(&candidate).ok()
        })
    })
    .await
    .ok()
    .flatten();
    if found.is_some() {
        return found;
    }

    let texture = if crate::widgets::image_page::is_video(&file) {
        crate::widgets::video_player::video_frame(&file, None, 256).await.ok()?
    } else {
        let mut image = glycin::Loader::new(file).load().await.ok()?;
        image
            .specific_frame(glycin::FrameRequest::new().scale(256, 256))
            .await
            .ok()?
            .texture()
    };
    let saved = texture.clone();
    gio::spawn_blocking(move || {
        if let Some(dir) = own.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = saved.save_to_png(&own);
    });
    Some(texture)
}
